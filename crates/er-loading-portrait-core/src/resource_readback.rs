use crate::prelude::*;

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_FLAG_NONE,
    D3D12_CPU_PAGE_PROPERTY_UNKNOWN, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_MEMORY_POOL_UNKNOWN,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_R10G10B10A2_UNORM,
    DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleA;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{IUnknown, Interface, PCSTR};

/// Bytes per RGBA8 texel.
pub const RGBA8_BPP: usize = 4;

/// Pack one straight (non-premultiplied) RGBA8 texel into a little-endian `DXGI_FORMAT_R10G10B10A2_UNORM`
/// u32: bits 0-9 = R, 10-19 = G, 20-29 = B, 30-31 = A. Widens each 8-bit channel to 10 bits by
/// `v*1023/255` (rounded) so full-scale white stays full-scale; alpha 8->2 bits by `a*3/255`. A plain
/// UNORM widen without scRGB/PQ, so on an HDR display it reads slightly dim.
#[inline]
pub fn pack_rgba8_to_r10g10b10a2(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let w10 = |v: u8| ((v as u32 * 1023 + 127) / 255) & 0x3ff;
    let a2 = ((a as u32 * 3 + 127) / 255) & 0x3;
    w10(r) | (w10(g) << 10) | (w10(b) << 20) | (a2 << 30)
}

/// How a straight RGBA8 texel must be written into a swapchain backbuffer of a given format, for the
/// CPU raw-copy composite paths (boot bar, effect-selector HUD). `Straight`/`SwapRb` are 8-bit byte
/// copies; `Pack10` packs into `R10G10B10A2` (native-Windows HDR/10-bit swapchain). GPU-PSO composite
/// paths do not use this -- the ROP float-converts to the RTV format for them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BackbufferEncoding {
    /// 8-bit RGBA: copy the tight bytes unchanged.
    Straight,
    /// 8-bit BGRA: copy then swap R/B per texel.
    SwapRb,
    /// 10-bit R10G10B10A2: pack each texel via `pack_rgba8_to_r10g10b10a2`.
    Pack10,
}

/// Classify a backbuffer format for the CPU raw-copy composite, or `None` if we cannot write it safely.
pub fn boot_view_backbuffer_encoding(format: DXGI_FORMAT) -> Option<BackbufferEncoding> {
    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => {
            Some(BackbufferEncoding::SwapRb)
        }
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => {
            Some(BackbufferEncoding::Straight)
        }
        DXGI_FORMAT_R10G10B10A2_UNORM => Some(BackbufferEncoding::Pack10),
        _ => None,
    }
}

/// Reject absurd render-target dimensions (corrupt/unexpected desc -> bail).
pub const MAX_RT_DIM: u32 = 16384;
/// Bounded fence wait, so a GPU stall never hangs the game thread (timeout -> `None`).
pub const READBACK_FENCE_WAIT_MS: u32 = 2000;
/// The fence value our single command-list submission signals.
pub const READBACK_FENCE_TARGET: u64 = 1;

/// Monotonic fence value for the shared `execute_and_wait` submit helper (gpu_draw_shared.rs).
pub static OVERLAY_FENCE_VAL: AtomicU64 = AtomicU64::new(0);
/// PE image range `[base, base+SizeOfImage)` read from the in-memory PE headers at `base`.
unsafe fn pe_image_range(base: usize) -> Option<(usize, usize)> {
    if base == 0 {
        return None;
    }
    let e_lfanew = (unsafe { safe_read_usize(base + 0x3c) }? & 0xffff_ffff) as usize;
    let size = (unsafe { safe_read_usize(base + e_lfanew + 0x50) }? & 0xffff_ffff) as usize;
    if size == 0 || size > 0x1000_0000 {
        return None; // sanity: image < 256MB
    }
    Some((base, base + size))
}

/// `[base, base+SizeOfImage)` for a loaded module by null-terminated ASCII name, or `None`.
///
/// # Safety
///
/// `name` must be NUL-terminated (a `b"...\0"` literal): `GetModuleHandleA` reads to the first
/// zero byte. The PE header walk uses fault-tolerant reads.
pub unsafe fn module_range(name: &[u8]) -> Option<(usize, usize)> {
    let h = unsafe { GetModuleHandleA(PCSTR(name.as_ptr())) }.ok()?;
    unsafe { pe_image_range(h.0 as usize) }
}

/// `QueryInterface` `ptr` for `ID3D12Resource` and accept it only if it is a non-trivial TEXTURE2D.
/// QI both validates the COM type (no blind vtable call on a non-resource) and returns an owned ref
/// (the QI AddRef is balanced by the returned value's `Drop`).
unsafe fn try_texture2d(ptr: usize) -> Option<(ID3D12Resource, u64)> {
    let raw = ptr as *mut c_void;
    let unk = unsafe { IUnknown::from_raw_borrowed(&raw) }?;
    let res: ID3D12Resource = match unk.cast() {
        Ok(r) => r,
        // No per-candidate log: one line per scanned object was 90% of the debug log.
        Err(_) => return None,
    };
    let desc = unsafe { res.GetDesc() };
    // Color formats only: the color RT has a same-size depth sibling (256x256 fmt=28 next to
    // fmt=19 R32G8X24), which "largest" must not pick.
    let is_color = matches!(
        desc.Format,
        DXGI_FORMAT_R8G8B8A8_UNORM
            | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
            | DXGI_FORMAT_B8G8R8A8_UNORM
            | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
    );
    if is_color
        && desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.Width >= 8
        && desc.Width <= MAX_RT_DIM as u64
        && desc.Height >= 8
        && desc.Height <= MAX_RT_DIM
    {
        Some((res, desc.Width * desc.Height as u64))
    } else {
        None
    }
}

/// Find the VKD3D `ID3D12Resource` (a TEXTURE2D whose vtable lives in d3d12core/d3d12/dxgi) by a
/// bounded BFS over the wrapper nest reachable from `start` (the CSGxTexture's GPU child). The
/// resource sits several wrappers deep at run-varying offsets, so the scan matches by vtable module.
/// Returns the QI-owned resource.
///
/// # Safety
///
/// Every pointer hop is a fault-tolerant `safe_read_*`, but the walk ends in a real
/// `QueryInterface`, and a QI on an object the game already freed is an access violation. Call only
/// while the renderer owning the nest is live (the draw tick's model/vtable gate), never across
/// menu->world teardown, and only on the render thread: the resolve caches and the `RB_*` D3D12
/// objects are unlocked.
pub unsafe fn find_d3d12_resource(start: usize) -> Option<ID3D12Resource> {
    unsafe { find_d3d12_resource_ex(start, 0, false, 0) }.map(|(r, _)| r)
}

// Candidate pins. The nest BFS reaches every profile slot's same-size 1024x1024 RT through shared
// GX structures, so "largest, first found" can flip to a foreign slot's RT mid-load. Once candidate
// `v` publishes a confirmed head it is pinned and preferred while reachable. The pin is the
// candidate pointer, re-QI'd each frame, never a cached resource handle (which dangles when the RT
// is recreated).
/// Pinned depth-sibling candidate pointer (0 = unpinned); latched when a depth readback yields a mask
/// with clean bg/head separation, so the alpha cutout can't sample a foreign slot's depth buffer.
pub use er_telemetry_core::counters::PROFILE_DEPTH_PIN;
/// Pinned content-RT candidate object pointer (0 = unpinned). `oracle_portrait_rt_pin`.
pub use er_telemetry_core::counters::PROFILE_RT_PIN;
/// Times the pin moved after first latch; > 0 in one window means the content source was unstable.
pub use er_telemetry_core::counters::PROFILE_RT_PIN_SWITCHES;
// Color/depth provenance. The nest holds same-size same-format intermediate targets (G-buffer: a
// flat-green face, orange emissive) that the scan fallback can pick and the keyed/tear gates cannot
// tell apart, so only scene-bundle color is published; scan-resolved frames hold the bridge.
/// Cumulative ticks whose color resolved from the scene bundle vs the scan fallback.
pub use er_telemetry_core::counters::PROFILE_COLOR_FROM_BUNDLE;
pub use er_telemetry_core::counters::PROFILE_COLOR_FROM_SCAN;
/// Per-tick color provenance: 1 = scene-bundle RTV (identity-proven), 0 = whole-nest scan fallback.
/// Written by the readback, consumed immediately by the same-thread draw tick.
pub use er_telemetry_core::counters::PROFILE_COLOR_SRC_BUNDLE_LAST;
pub use er_telemetry_core::counters::PROFILE_DEPTH_FROM_BFS;
/// Cumulative depth resolutions via the deterministic bundle chain vs the heuristic BFS fallback.
pub use er_telemetry_core::counters::PROFILE_DEPTH_FROM_CHAIN;
/// Keyed+clean frames not displayed because their color was scan-resolved (no bundle provenance).
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_UNPAIRED;

// Offscreen scene-target member chain (1.16.1 Ghidra dump decompiles, 2026-07-03; addresses are
// 2.7.2.0 except the one labelled 1.16.1). The CSEzOffscreenRend stores its GXSgCompositeScene facade
// at +0x48 (0x140bb8f30 wraps the GXSgSceneFactory product into `field9_0x48`); the facade's
// vt+0x18 getter (1.16.1 dump FUN_141b64640) is the trivial member read `*(facade+0x38)` = the
// 0xc4b0-byte GXSceneContext; the context's render-target bundle sits at +0x248 (0x140bb8e90 clears
// its RTV via the 0x141a1e300 accessor) with the color RTV view at bundle+0x30 and the depth DSV view
// at bundle+0x40 -- proven by the engine's own target bind 0x141a0bc00:
// `0x1419eda00(cmdlist, 1, &*(bundle+0x30), *(bundle+0x40))` (count, RTV array, DSV).
// bundle+0x548 is the redirect-to-global-target flag the accessor checks; when set the local views
// are not authoritative, so the chain fails closed.
const OFFSCREEN_SCENE_FACADE_OFFSET: usize = 0x48;
const SCENE_FACADE_CONTEXT_OFFSET: usize = 0x38;
const SCENE_CONTEXT_TARGET_BUNDLE_OFFSET: usize = 0x248;
const TARGET_BUNDLE_REDIRECT_FLAG_OFFSET: usize = 0x548;
const TARGET_BUNDLE_DSV_VIEW_OFFSET: usize = 0x40;
/// Color RTV view; resolving it and the DSV from one bundle makes them the same pass's siblings.
const TARGET_BUNDLE_RTV_VIEW_OFFSET: usize = 0x30;
/// One-shot diagnostic latch for the deterministic depth-view chain (first resolve + first miss).
pub use er_telemetry_core::counters::DEPTH_CHAIN_DIAG;

/// Find the offscreen scene's depth-STENCIL resource (same-size sibling of the color RT, observed
/// format 19 = R32G8X24_TYPELESS) for the depth key: background = pixels the character never wrote.
///
/// The member chain to our scene's DSV view comes first: the nest BFS reaches the depth buffer only
/// when the allocator places it inside the scan window, which fails for renderers built mid-load.
/// The BFS is the fallback when a chain link is null or redirected.
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`].
pub unsafe fn find_depth_resource(start: usize) -> Option<(ID3D12Resource, usize)> {
    // The bundle's DSV is walked with no pin: it is the scene's own depth sibling, and a drifting
    // DEPTH_PIN could override it with a foreign larger buffer. The pin applies only to the BFS.
    if let Some(dsv_view) = unsafe { offscreen_depth_view(start) }
        && let Some(found) = unsafe { find_d3d12_resource_ex(dsv_view, 0, true, 0) }
    {
        PROFILE_DEPTH_FROM_CHAIN.fetch_add(1, Ordering::SeqCst);
        if DEPTH_CHAIN_DIAG.fetch_or(1, Ordering::SeqCst) & 1 == 0 {
            append_autoload_debug(format_args!(
                "depth-chain: resolved DSV view 0x{dsv_view:x} from off=0x{start:x} -> depth resource cand 0x{:x}",
                found.1
            ));
        }
        return Some(found);
    }
    let prefer = PROFILE_DEPTH_PIN.load(Ordering::SeqCst);
    if DEPTH_CHAIN_DIAG.fetch_or(2, Ordering::SeqCst) & 2 == 0 {
        append_autoload_debug(format_args!(
            "depth-chain: MISS (facade/ctx/dsv null, redirected, or view nest yielded no depth texture) off=0x{start:x} -- falling back to heuristic nest BFS"
        ));
    }
    let r = unsafe { find_d3d12_resource_ex(start, 0, true, prefer) };
    if r.is_some() {
        PROFILE_DEPTH_FROM_BFS.fetch_add(1, Ordering::SeqCst);
    }
    r
}

/// Alpha-0 clear of the offscreen scene's color RT: the engine's per-slot clear (0x140bb8e90) with
/// clear color {0,0,0,0}, so alpha == model coverage. Every link fails closed, and a bundle
/// redirected to the global target is refused, so the swapchain is never cleared.
///
/// # Safety
///
/// Calls three `base + RVA` game functions (frame-context pop, ClearRTV wrapper, release). The
/// caller guarantees `base` is the running 2.7.2.0 image base, `off` is a live renderer's offscreen
/// object, and the call is on the render thread just before this frame's model update and draw.
pub unsafe fn portrait_alpha0_clear(base: usize, off: usize) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let Some(bundle) = (unsafe { offscreen_target_bundle(off) }) else {
        return false;
    };
    let rtv = unsafe { safe_read_usize(bundle + TARGET_BUNDLE_RTV_VIEW_OFFSET) }.unwrap_or(0);
    if !valid(rtv) {
        return false;
    }
    let gx = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GX_DRAW_CONTEXT_RVA,
            "GX_DRAW_CONTEXT_RVA",
        ))
    }
    .unwrap_or(0);
    if !valid(gx) {
        return false;
    }
    // Resolve all three before the pop: refusing halfway would leak a frame context.
    let (Ok(pop_addr), Ok(clear_addr), Ok(release_addr)) = (
        er_game_base::mem::game_rva_named(GX_FRAME_CTX_POP_RVA as u32, "GX_FRAME_CTX_POP_RVA"),
        er_game_base::mem::game_rva_named(
            GX_CLEAR_RTV_WRAPPER_RVA as u32,
            "GX_CLEAR_RTV_WRAPPER_RVA",
        ),
        er_game_base::mem::game_rva_named(
            GX_FRAME_CTX_RELEASE_RVA as u32,
            "GX_FRAME_CTX_RELEASE_RVA",
        ),
    ) else {
        return false;
    };
    let pop: unsafe extern "system" fn(usize) -> usize = unsafe { core::mem::transmute(pop_addr) };
    let frame = unsafe { pop(gx) };
    if !valid(frame) {
        return false;
    }
    let sub = unsafe { safe_read_usize(frame + GX_FRAME_SUBCTX_OFFSET) }.unwrap_or(0);
    let ok = if valid(sub) {
        let color: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
        let clear: unsafe extern "system" fn(usize, usize, *const f32) =
            unsafe { core::mem::transmute(clear_addr) };
        unsafe { clear(sub, rtv, color.as_ptr()) };
        true
    } else {
        false
    };
    // Release even when the subcontext was missing: pop and release must balance.
    let release: unsafe extern "system" fn(usize, usize) =
        unsafe { core::mem::transmute(release_addr) };
    unsafe { release(gx, frame) };
    ok
}

/// The offscreen scene's DSV view object, or `None` when a link is implausible or the bundle is
/// redirected.
unsafe fn offscreen_depth_view(off: usize) -> Option<usize> {
    let bundle = unsafe { offscreen_target_bundle(off) }?;
    let dsv = unsafe { safe_read_usize(bundle + TARGET_BUNDLE_DSV_VIEW_OFFSET) }?;
    (dsv > 0x10000 && dsv < 0x8000_0000_0000).then_some(dsv)
}

/// The offscreen scene's render-target bundle (facade -> ctx -> bundle); a bundle redirected to the
/// global target fails closed.
unsafe fn offscreen_target_bundle(off: usize) -> Option<usize> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let plausible = |v: usize| v > 0x10000 && v < 0x8000_0000_0000 && v != null;
    if !plausible(off) {
        return None;
    }
    let facade = unsafe { safe_read_usize(off + OFFSCREEN_SCENE_FACADE_OFFSET) }?;
    if !plausible(facade) {
        return None;
    }
    let ctx = unsafe { safe_read_usize(facade + SCENE_FACADE_CONTEXT_OFFSET) }?;
    if !plausible(ctx) {
        return None;
    }
    let bundle = ctx + SCENE_CONTEXT_TARGET_BUNDLE_OFFSET;
    if unsafe { safe_read_usize(bundle + TARGET_BUNDLE_REDIRECT_FLAG_OFFSET) }? & 0xff != 0 {
        return None;
    }
    Some(bundle)
}

/// The offscreen scene's color RTV view object, the sibling of `offscreen_depth_view`'s DSV.
unsafe fn offscreen_color_view(off: usize) -> Option<usize> {
    let bundle = unsafe { offscreen_target_bundle(off) }?;
    let rtv = unsafe { safe_read_usize(bundle + TARGET_BUNDLE_RTV_VIEW_OFFSET) }?;
    (rtv > 0x10000 && rtv < 0x8000_0000_0000).then_some(rtv)
}

/// `try_texture2d` for depth and typeless-depth formats.
unsafe fn try_depth_texture2d(ptr: usize) -> Option<(ID3D12Resource, u64)> {
    let raw = ptr as *mut c_void;
    let unk = unsafe { IUnknown::from_raw_borrowed(&raw) }?;
    let res: ID3D12Resource = unk.cast().ok()?;
    let desc = unsafe { res.GetDesc() };
    // Depth formats: R32G8X24_TYPELESS(19), D32_FLOAT_S8X24(20), R32_FLOAT_X8X24(21), R24G8_TYPELESS(44),
    // D24_UNORM_S8(45), R32_TYPELESS(39), D32_FLOAT(40), R16_TYPELESS(53), D16_UNORM(55).
    let f = desc.Format.0;
    let is_depth = matches!(f, 19 | 20 | 21 | 44 | 45 | 39 | 40 | 53 | 55);
    if is_depth
        && desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.Width >= 8
        && desc.Width <= MAX_RT_DIM as u64
        && desc.Height >= 8
        && desc.Height <= MAX_RT_DIM
    {
        Some((res, desc.Width * desc.Height as u64))
    } else {
        None
    }
}

/// What a resolve was asked for: every argument that steers the walk. `window` is
/// [`crate::portrait_load_windows::LOADWIN_INDEX`], so an entry expires with its loading window.
#[derive(Clone, Copy, PartialEq, Eq)]
struct ResolveKey {
    window: usize,
    start: usize,
    exclude_v: usize,
    want_depth: bool,
}

/// Where a candidate was found: `obj + off` is the slot `v` was read from, so a cached answer can
/// prove the candidate is still reachable before anything is dereferenced.
#[derive(Clone, Copy)]
struct ResolveSite {
    obj: usize,
    off: usize,
    v: usize,
}

/// Resolutions from earlier walks: a handful of nests are in flight, so a small bounded list.
static RESOLVE_CACHE: std::sync::Mutex<Vec<(ResolveKey, ResolveSite)>> =
    std::sync::Mutex::new(Vec::new());

/// Cached resolves served and walks performed, printed on the `portrait-scan` line.
static RESOLVE_CACHE_HITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static RESOLVE_CACHE_WALKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Entries retained; the oldest are evicted first.
const RESOLVE_CACHE_MAX: usize = 16;

fn resolve_cache_get(key: ResolveKey) -> Option<ResolveSite> {
    let cache = RESOLVE_CACHE.lock().ok()?;
    cache.iter().find(|(k, _)| *k == key).map(|(_, site)| *site)
}

fn resolve_cache_put(key: ResolveKey, site: ResolveSite) {
    let Ok(mut cache) = RESOLVE_CACHE.lock() else {
        return;
    };
    cache.retain(|(k, _)| k.window == key.window && *k != key);
    cache.push((key, site));
    while cache.len() > RESOLVE_CACHE_MAX {
        cache.remove(0);
    }
}

/// `find_d3d12_resource` that also returns the candidate pointer and skips `exclude_v`, so the
/// RT->SRV copy can take the largest texture other than the SRV. `prefer_v` (0 = none) is a pinned
/// candidate that wins over "largest" when reached and still a valid texture.
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`]. `exclude_v` and `prefer_v` are compared as raw
/// pointers and validated by the same QI, so a stale pin is a miss, not a fault.
pub unsafe fn find_d3d12_resource_ex(
    start: usize,
    exclude_v: usize,
    want_depth: bool,
    prefer_v: usize,
) -> Option<(ID3D12Resource, usize)> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if start == 0 || start == null {
        return None;
    }
    // No scan once a switch epoch's world is live: an in-world caller ran it ~3400x on reloads at
    // ~30ms/frame. Epoch 0 is exempt because its world clock goes live mid boot screen; its callers
    // idle through `portrait_pipeline_idle_in_gameplay`.
    {
        use std::sync::atomic::Ordering as RbOrd;
        let cur = er_telemetry_core::counters::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT
            .load(RbOrd::SeqCst);
        if cur != 0
            && er_telemetry_core::counters::BOOT_VIEW_EPOCH_WORLD_LIVE.load(RbOrd::SeqCst) == cur
        {
            return None;
        }
    }
    let er = match unsafe { pe_image_range(game_module_base().ok()?) } {
        Some(r) => r,
        None => {
            append_autoload_debug(format_args!(
                "portrait-scan: pe_image_range(eldenring) failed -- cannot bound EXE"
            ));
            return None;
        }
    };
    let d3d: Vec<(usize, usize)> = [
        b"d3d12core.dll\0".as_slice(),
        b"d3d12.dll\0".as_slice(),
        b"dxgi.dll\0".as_slice(),
    ]
    .iter()
    .filter_map(|n| unsafe { module_range(n) })
    .collect();
    if d3d.is_empty() {
        append_autoload_debug(format_args!(
            "portrait-scan: NO d3d modules resolved (GetModuleHandleA failed for d3d12core/d3d12/dxgi)"
        ));
        return None;
    }
    let in_ranges = |v: usize, r: &[(usize, usize)]| r.iter().any(|&(lo, hi)| lo <= v && v < hi);
    // A COM vtable lies past its module's PE header page, and its slot 0 (QueryInterface) points
    // into d3d code. A freed chunk holding a module base passed a plain range check, and the QI
    // vcall executed the PE header (crash RIP 0x300905a4d, the 'MZ\x90' bytes). Require both the
    // vtable and its QI slot to sit >= 0x1000 into a d3d module.
    let d3d_vtable_ok = |vt: usize, r: &[(usize, usize)]| {
        r.iter().any(|&(lo, hi)| lo + 0x1000 <= vt && vt < hi)
            && unsafe { safe_read_usize(vt) }
                .is_some_and(|qi| r.iter().any(|&(lo, hi)| lo + 0x1000 <= qi && qi < hi))
    };

    // Reuse the previous walk's answer while it holds. Each `safe_read_usize` is a
    // `ReadProcessMemory` syscall and a walk makes six to nine thousand; measured 2026-09-21 on an
    // autoload boot, it ran every 8.6ms and 77 of 127 sampled main-thread rips outside the game
    // landed in `ntdll.dll`. Revalidation is three reads and one QI: the slot still holds the
    // candidate, its vtable is still a d3d12 module's, and it is still the asked-for texture kind.
    let key = ResolveKey {
        window: crate::portrait_load_windows::LOADWIN_INDEX.load(Ordering::SeqCst),
        start,
        exclude_v,
        want_depth,
    };
    if let Some(site) = resolve_cache_get(key)
        && (prefer_v == 0 || prefer_v == site.v)
        && unsafe { safe_read_usize(site.obj + site.off) } == Some(site.v)
        && unsafe { safe_read_usize(site.v) }.is_some_and(|vt| d3d_vtable_ok(vt, &d3d))
        && let Some((res, _)) = unsafe {
            if want_depth {
                try_depth_texture2d(site.v)
            } else {
                try_texture2d(site.v)
            }
        }
    {
        RESOLVE_CACHE_HITS.fetch_add(1, Ordering::SeqCst);
        return Some((res, site.v));
    }
    RESOLVE_CACHE_WALKS.fetch_add(1, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "portrait-scan: start=0x{start:x} er=[0x{:x},0x{:x}) d3d_modules={} walks={} hits={}",
        er.0,
        er.1,
        d3d.len(),
        RESOLVE_CACHE_WALKS.load(Ordering::SeqCst),
        RESOLVE_CACHE_HITS.load(Ordering::SeqCst)
    ));

    let mut visited: Vec<usize> = Vec::new();
    let mut queue: Vec<(usize, u32)> = vec![(start, 0)];
    let mut budget = 0u32;
    let mut d3d_hits = 0u32; // pointers whose vtable is in a d3d module
    let mut qi_fails = 0u32; // d3d candidates that failed the ID3D12Resource TEXTURE2D QI
    // The largest TEXTURE2D: vkd3d leaves 1x1 dummies bound on unused descriptor slots.
    let mut best: Option<(ID3D12Resource, u64, usize, ResolveSite)> = None;
    while let Some((obj, depth)) = queue.pop() {
        if budget >= 256 {
            break;
        }
        budget += 1;
        if obj == 0 || visited.contains(&obj) {
            continue;
        }
        visited.push(obj);
        let mut off = 0usize;
        while off < 0x60 {
            if let Some(v) = unsafe { safe_read_usize(obj + off) }
                && v > 0x10000
                && v < 0x8000_0000_0000
                && let Some(vt) = unsafe { safe_read_usize(v) }
            {
                if d3d_vtable_ok(vt, &d3d) {
                    d3d_hits += 1;
                    if v == exclude_v {
                        // Excluded by the caller (the SRV).
                    } else if let Some((res, area)) = unsafe {
                        if want_depth {
                            try_depth_texture2d(v)
                        } else {
                            try_texture2d(v)
                        }
                    } {
                        let site = ResolveSite { obj, off, v };
                        if prefer_v != 0 && v == prefer_v {
                            resolve_cache_put(key, site);
                            return Some((res, v));
                        }
                        if best.as_ref().is_none_or(|&(_, a, _, _)| area > a) {
                            best = Some((res, area, v, site));
                        }
                    } else {
                        qi_fails += 1;
                    }
                } else if depth < 6 && in_ranges(vt, std::slice::from_ref(&er)) {
                    queue.push((v, depth + 1));
                }
            }
            off += 8;
        }
    }
    if let Some((res, area, v, site)) = best {
        resolve_cache_put(key, site);
        append_autoload_debug(format_args!(
            "portrait-scan: FOUND largest TEXTURE2D at 0x{v:x} area={area} objs={budget} d3d_hits={d3d_hits} qi_fails={qi_fails}"
        ));
        return Some((res, v));
    }
    append_autoload_debug(format_args!(
        "portrait-scan: no TEXTURE2D RT found -- objs={budget} d3d_hits={d3d_hits} qi_fails={qi_fails} (all d3d textures were 1x1 dummies or non-resources => offscreen not composited)"
    ));
    None
}

/// Record a one-subresource state transition into `list` for `res`, balancing the AddRef the
/// `ManuallyDrop<Option<ID3D12Resource>>` field requires (clone + explicit drop = net zero on `res`).
///
/// # Safety
///
/// `list` must be recording, and `before` must be the resource's actual state on the GPU timeline
/// (a wrong one is a device-removal-class error). `res` must stay alive until the list has executed.
pub unsafe fn record_transition(
    list: &ID3D12GraphicsCommandList,
    res: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) {
    let mut barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(res.clone())),
                Subresource: 0,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    };
    unsafe { list.ResourceBarrier(std::slice::from_ref(&barrier)) };
    // Only `pResource` owns a COM ref, so dropping it balances the clone.
    unsafe { ManuallyDrop::drop(&mut (*barrier.Anonymous.Transition).pResource) };
}

/// D3D12 readback of the offscreen render target behind `gpu_child` into tightly-packed RGBA8.
///
/// `None` on any failure. Never releases the game's resource or touches the game's command queue.
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`].
pub unsafe fn readback_offscreen_rgba8(gpu_child: usize) -> Option<(u32, u32, Vec<u8>)> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        readback_offscreen_rgba8_inner(gpu_child)
    }))
    .ok()
    .flatten()
}

/// Standalone color readback (uncalled): resolves the content RT fresh, preferring the pinned
/// `PROFILE_RT_PIN`, and copies with the cached `RB_FAST_*` objects. Returns the candidate pointer
/// for the caller to pin.
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`].
#[allow(dead_code)]
pub unsafe fn readback_offscreen_fast(gpu_child: usize) -> Option<(u32, u32, Vec<u8>, usize)> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let prefer = PROFILE_RT_PIN.load(Ordering::SeqCst);
        let (resource, cand) = find_d3d12_resource_ex(gpu_child, 0, false, prefer)?;
        readback_resource_cached_fast(resource).map(|(w, h, px)| (w, h, px, cand))
    }))
    .ok()
    .flatten()
}

/// Take the coherently-captured depth, once (uncalled: nothing writes `COHERENT_DEPTH`).
#[allow(dead_code)]
pub fn take_coherent_depth() -> Option<(u32, u32, Vec<f32>, usize)> {
    COHERENT_DEPTH.lock().ok().and_then(|mut g| g.take())
}

/// A staged readback: color and depth were copied into ring `slot`'s staging buffers and waited on,
/// but not mapped or de-swizzled; the worker does that from this footprint metadata. Holds no game
/// pointer and no D3D12 object.
pub struct StagedReadback {
    pub slot: usize,
    pub cw: u32,
    pub ch: u32,
    /// `DXGI_FORMAT.0` of the color RT (the worker reconstructs the B/R-swap decision from it).
    pub cformat: u32,
    pub c_rowpitch: u32,
    pub c_total: u64,
    pub dw: u32,
    pub dh: u32,
    pub d_rowpitch: u32,
    pub d_total: u64,
    /// The color RT candidate pointer (the job's `rt_cand`, used for the content-RT pin).
    pub color_cand: usize,
    pub color_from_bundle: bool,
}

/// Frees a claimed ring slot on drop unless committed; a committed slot is freed by the worker after
/// it publishes.
struct SlotGuard {
    slot: usize,
    committed: bool,
}
impl Drop for SlotGuard {
    fn drop(&mut self) {
        if !self.committed {
            RB_COH_SLOT_STATE[self.slot].store(RB_SLOT_FREE, Ordering::SeqCst);
        }
    }
}

/// Staged readback of the offscreen color RT and its depth sibling into the next ring slot, waited
/// on here so the game RT is released on the render thread. A busy slot drops the frame
/// (`RB_COH_SLOT_BUSY_DROPS`); the render thread never blocks.
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`]. The returned slot must be handed to the worker exactly
/// once, or it stays busy and every later frame is dropped.
pub unsafe fn readback_offscreen_color_depth_staged(gpu_child: usize) -> Option<StagedReadback> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let slot = RB_COH_FRAME.fetch_add(1, Ordering::SeqCst) % RB_COH_RING;
        if RB_COH_SLOT_STATE[slot]
            .compare_exchange(
                RB_SLOT_FREE,
                RB_SLOT_BUSY,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_err()
        {
            RB_COH_SLOT_BUSY_DROPS.fetch_add(1, Ordering::SeqCst);
            return None;
        }
        let mut guard = SlotGuard {
            slot,
            committed: false,
        };
        match unsafe { readback_resolve_copy_wait(gpu_child, slot) } {
            Some(staged) => {
                COHERENT_READ_OK.fetch_add(1, Ordering::SeqCst);
                guard.committed = true;
                Some(staged)
            }
            None => {
                COHERENT_READ_FALLBACK.fetch_add(1, Ordering::SeqCst);
                None
            }
        }
    }))
    .ok()
    .flatten()
}

/// Render-thread half of the staged readback: record both copies into `slot`'s staging buffers on
/// one list, execute, and wait on one fence. The game RT refs drop at the end, after the wait.
unsafe fn readback_resolve_copy_wait(gpu_child: usize, slot: usize) -> Option<StagedReadback> {
    unsafe {
        // Color from the depth's own bundle, so they are one pass's pair; the pin scan only when the
        // bundle chain is unavailable.
        let bundle_color = offscreen_color_view(gpu_child)
            .and_then(|rtv| find_d3d12_resource_ex(rtv, 0, false, 0));
        let (color_res, color_cand, color_identity_proven) = match bundle_color {
            Some((r, c)) => (r, c, true),
            None => {
                let prefer_c = PROFILE_RT_PIN.load(Ordering::SeqCst);
                let (r, c) = find_d3d12_resource_ex(gpu_child, 0, false, prefer_c)?;
                // A scan that returns the pin is still identity-proven: the pin is latched only
                // after a bundle frame published.
                (r, c, prefer_c != 0 && c == prefer_c)
            }
        };

        let mut device_opt: Option<ID3D12Device> = None;
        color_res.GetDevice(&mut device_opt).ok()?;
        let device = device_opt?;

        // Color footprint (subresource 0).
        let cdesc: D3D12_RESOURCE_DESC = color_res.GetDesc();
        let cw = cdesc.Width as u32;
        let ch = cdesc.Height;
        let cformat = cdesc.Format;
        if cw == 0 || ch == 0 || cw > MAX_RT_DIM || ch > MAX_RT_DIM {
            return None;
        }
        LOADING_BG_PORTRAIT_FORMAT.store(cformat.0 as usize, Ordering::SeqCst);

        let (depth_res, _depth_cand) = find_depth_resource(gpu_child)?;
        let mut cfoot = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut ctotal: u64 = 0;
        device.GetCopyableFootprints(
            &cdesc,
            0,
            1,
            0,
            Some(&mut cfoot),
            None,
            None,
            Some(&mut ctotal),
        );
        if ctotal == 0 || cfoot.Footprint.RowPitch == 0 {
            return None;
        }

        // Depth footprint (plane 0 = R32 float).
        let ddesc: D3D12_RESOURCE_DESC = depth_res.GetDesc();
        let dw = ddesc.Width as u32;
        let dh = ddesc.Height;
        if dw == 0 || dh == 0 || dw > MAX_RT_DIM || dh > MAX_RT_DIM {
            return None;
        }
        // A pair must share dimensions; a mismatch means the depth is not this color's sibling.
        if dw != cw || dh != ch {
            return None;
        }
        let mut dfoot = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut dtotal: u64 = 0;
        device.GetCopyableFootprints(
            &ddesc,
            0,
            1,
            0,
            Some(&mut dfoot),
            None,
            None,
            Some(&mut dtotal),
        );
        if dtotal == 0 || dfoot.Footprint.RowPitch == 0 {
            return None;
        }

        // Create the shared queue/allocator/list/fence once (list left Closed so the first Reset works).
        if RB_COH_QUEUE.load(Ordering::SeqCst) == 0 {
            let queue_desc = D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                Priority: 0,
                Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                NodeMask: 0,
            };
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&queue_desc).ok()?;
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .ok()?;
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .ok()?;
            list.Close().ok()?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            RB_COH_QUEUE.store(queue.into_raw() as usize, Ordering::SeqCst);
            RB_COH_ALLOC.store(allocator.into_raw() as usize, Ordering::SeqCst);
            RB_COH_LIST.store(list.into_raw() as usize, Ordering::SeqCst);
            RB_COH_FENCE.store(fence.into_raw() as usize, Ordering::SeqCst);
        }
        // (Re)create the readback buffers when the footprint size changes.
        let heap_props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
            MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
        };
        let buffer_desc = |bytes: u64| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        if RB_COH_CBUFSIZE[slot].load(Ordering::SeqCst) != ctotal {
            let bd = buffer_desc(ctotal);
            let mut b: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &heap_props,
                    D3D12_HEAP_FLAG_NONE,
                    &bd,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut b,
                )
                .ok()?;
            let old = RB_COH_CBUF[slot].swap(b?.into_raw() as usize, Ordering::SeqCst);
            if old != 0 {
                drop(ID3D12Resource::from_raw(old as *mut c_void));
            }
            RB_COH_CBUFSIZE[slot].store(ctotal, Ordering::SeqCst);
        }
        if RB_COH_DBUFSIZE[slot].load(Ordering::SeqCst) != dtotal {
            let bd = buffer_desc(dtotal);
            let mut b: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &heap_props,
                    D3D12_HEAP_FLAG_NONE,
                    &bd,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut b,
                )
                .ok()?;
            let old = RB_COH_DBUF[slot].swap(b?.into_raw() as usize, Ordering::SeqCst);
            if old != 0 {
                drop(ID3D12Resource::from_raw(old as *mut c_void));
            }
            RB_COH_DBUFSIZE[slot].store(dtotal, Ordering::SeqCst);
        }

        // Borrow the cached COM objects (no refcount change; the statics own them).
        let q_raw = RB_COH_QUEUE.load(Ordering::SeqCst) as *mut c_void;
        let a_raw = RB_COH_ALLOC.load(Ordering::SeqCst) as *mut c_void;
        let l_raw = RB_COH_LIST.load(Ordering::SeqCst) as *mut c_void;
        let f_raw = RB_COH_FENCE.load(Ordering::SeqCst) as *mut c_void;
        let cb_raw = RB_COH_CBUF[slot].load(Ordering::SeqCst) as *mut c_void;
        let db_raw = RB_COH_DBUF[slot].load(Ordering::SeqCst) as *mut c_void;
        let (Some(queue), Some(allocator), Some(list), Some(fence), Some(cbuf), Some(dbuf)) = (
            ID3D12CommandQueue::from_raw_borrowed(&q_raw),
            ID3D12CommandAllocator::from_raw_borrowed(&a_raw),
            ID3D12GraphicsCommandList::from_raw_borrowed(&l_raw),
            ID3D12Fence::from_raw_borrowed(&f_raw),
            ID3D12Resource::from_raw_borrowed(&cb_raw),
            ID3D12Resource::from_raw_borrowed(&db_raw),
        ) else {
            return None;
        };
        // Previous frame's fence wait guarantees the GPU is idle, so resetting the allocator is safe.
        if allocator.Reset().is_err() || list.Reset(allocator, None).is_err() {
            return None;
        }

        // Color copy: Common -> COPY_SOURCE, copy subresource 0, back to common.
        record_transition(
            list,
            &color_res,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        );
        let mut csrc = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(color_res.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let mut cdst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(cbuf.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: cfoot,
            },
        };
        list.CopyTextureRegion(&cdst, 0, 0, 0, &csrc, None);
        ManuallyDrop::drop(&mut csrc.pResource);
        ManuallyDrop::drop(&mut cdst.pResource);
        record_transition(
            list,
            &color_res,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        );

        // Depth copy: plane 0, same list -> same fence -> same GPU moment as the color copy.
        record_transition(
            list,
            &depth_res,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        );
        let mut dsrc = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(depth_res.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let mut ddst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(dbuf.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: dfoot,
            },
        };
        list.CopyTextureRegion(&ddst, 0, 0, 0, &dsrc, None);
        ManuallyDrop::drop(&mut dsrc.pResource);
        ManuallyDrop::drop(&mut ddst.pResource);
        record_transition(
            list,
            &depth_res,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        );

        if list.Close().is_err() {
            return None;
        }
        let base_list: ID3D12CommandList = list.cast().ok()?;
        let rb_wait_t0 = std::time::Instant::now();
        queue.ExecuteCommandLists(&[Some(base_list)]);
        let val = RB_COH_FENCEVAL.fetch_add(1, Ordering::SeqCst) + 1;
        queue.Signal(fence, val).ok()?;
        if fence.GetCompletedValue() < val {
            let event: HANDLE = CreateEventW(None, false, false, None).ok()?;
            fence.SetEventOnCompletion(val, event).ok()?;
            let wait = WaitForSingleObject(event, READBACK_FENCE_WAIT_MS);
            let _ = CloseHandle(event);
            if wait != WAIT_OBJECT_0 {
                return None;
            }
        }
        PORTRAIT_RB_WAIT_US_SUM
            .fetch_add(rb_wait_t0.elapsed().as_micros() as usize, Ordering::SeqCst);
        PORTRAIT_RB_COUNT.fetch_add(1, Ordering::SeqCst);

        // Color provenance for the strict publish gate.
        PROFILE_COLOR_SRC_BUNDLE_LAST.store(color_identity_proven as usize, Ordering::SeqCst);
        if color_identity_proven {
            PROFILE_COLOR_FROM_BUNDLE.fetch_add(1, Ordering::SeqCst);
        } else {
            PROFILE_COLOR_FROM_SCAN.fetch_add(1, Ordering::SeqCst);
        }
        Some(StagedReadback {
            slot,
            cw,
            ch,
            cformat: cformat.0 as u32,
            c_rowpitch: cfoot.Footprint.RowPitch,
            c_total: ctotal,
            dw,
            dh,
            d_rowpitch: dfoot.Footprint.RowPitch,
            d_total: dtotal,
            color_cand,
            color_from_bundle: color_identity_proven,
        })
    }
}
