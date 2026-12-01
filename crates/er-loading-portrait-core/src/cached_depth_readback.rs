use crate::prelude::*;

/// Readback the largest TEXTURE2D in `start`'s nest excluding whichever texture is found from
/// `exclude_start` (e.g. the content RT excluding the SRV), to see which texture holds the portrait.
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`].
pub unsafe fn readback_excluding_rgba8(
    start: usize,
    exclude_start: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let exclude_v = find_d3d12_resource_ex(exclude_start, 0, false, 0)
            .map(|(_, v)| v)
            .unwrap_or(0);
        let (resource, _) = find_d3d12_resource_ex(start, exclude_v, false, 0)?;
        readback_resource_rgba8_inner(resource)
    }))
    .ok()
    .flatten()
}

/// Counter so the deterministic-resolve diagnostic logs only the first few attempts.
pub use er_telemetry_core::counters::PROFILE_DET_RESOLVE_DIAG;
/// Cached AddRef'd content-RT `ID3D12Resource` raw pointer (0 = not yet resolved). Set once by the first
/// `readback_cached_content_rgba8` scan; re-copied every frame after without re-scanning.
pub use er_telemetry_core::counters::PROFILE_LIVE_RT_RES;
pub use er_telemetry_core::counters::RB_FAST_ALLOC;
pub use er_telemetry_core::counters::RB_FAST_BUFFER;
pub use er_telemetry_core::counters::RB_FAST_BUFSIZE;
pub use er_telemetry_core::counters::RB_FAST_FENCE;
pub use er_telemetry_core::counters::RB_FAST_FENCEVAL;
pub use er_telemetry_core::counters::RB_FAST_LIST;
/// Per-frame readback objects, created once on the game device: per-call command-queue creation
/// mostly failed during the loading screen. Raw COM pointers owned here, released on a dims change.
pub use er_telemetry_core::counters::RB_FAST_QUEUE;

/// Published frames where the depth key cut out a background (`oracle_depth_key_applied`).
pub use er_telemetry_core::counters::DEPTH_KEY_APPLIED;
/// Last frame's background-masked fraction, whole percent (`oracle_depth_key_bg_pct`).
pub use er_telemetry_core::counters::DEPTH_KEY_BG_PCT;
/// Frames whose fresh depth was degenerate for masking (no histogram gap, or a cut under the publish
/// floor); throttles the recurring depth diagnostic. `oracle_depth_key_degenerate`.
pub use er_telemetry_core::counters::DEPTH_KEY_DEGENERATE;
/// One-shot `depth-key` diagnostic latch (logs corner/center/min/max depth + masked fraction once).
pub use er_telemetry_core::counters::DEPTH_KEY_DIAG_LOGGED;
/// Frames whose mask was recomputed from fresh depth (`oracle_depth_key_fresh`); `applied - fresh` =
/// cached reuses.
pub use er_telemetry_core::counters::DEPTH_KEY_FRESH;
/// One-shot latch for the interior-histogram ground-truth dump when even the valley pass fails.
pub use er_telemetry_core::counters::DEPTH_KEY_HIST_DUMPED;
/// One-shot latch for the no-gap / dims-mismatch `depth-key` skip diagnostic.
pub use er_telemetry_core::counters::DEPTH_KEY_NOGAP_LOGGED;
/// Degenerate frames recovered by the second-pass histogram (clear-plane extremes excluded) --
/// the backdrop-geometry windows' masks. `oracle_depth_key_second_pass`.
pub use er_telemetry_core::counters::DEPTH_KEY_SECOND_PASS;
pub use er_telemetry_core::counters::PROFILE_LOWMASK_SHARE_MAX;
/// Per-window min transparent share (percent) among published frames (usize::MAX = none) and max
/// among lowmask-held frames: the two sides of the floor.
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SHARE_MIN;
/// Keyed+clean frames held because their mask/head IoU was below MASK_HEAD_IOU_MIN: the share floor
/// checks how much is cut, IoU checks where.
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_BADIOU;
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_BADIOU_WINDOW_MARK;
pub use er_telemetry_core::counters::RB_DEPTH_ALLOC;
pub use er_telemetry_core::counters::RB_DEPTH_BUFFER;
pub use er_telemetry_core::counters::RB_DEPTH_BUFSIZE;
pub use er_telemetry_core::counters::RB_DEPTH_FENCE;
pub use er_telemetry_core::counters::RB_DEPTH_FENCEVAL;
pub use er_telemetry_core::counters::RB_DEPTH_LIST;
/// Per-frame depth readback objects, separate from RB_FAST_* so the two readbacks never share a list
/// or fence. The depth sibling is `R32G8X24_TYPELESS` (fmt 19); plane 0 (R32 float) is copied and
/// read as `f32`. Raw COM pointers owned here, released on a footprint change.
pub use er_telemetry_core::counters::RB_DEPTH_QUEUE;
/// Last computed depth-key mask (w, h, per pixel: 1 = background/cut, 0 = keep). Depth carries
/// content only on re-render frames; on frames it reads back cleared, this mask is re-applied.
pub static LAST_DEPTH_MASK: Mutex<Option<(usize, usize, Vec<u8>)>> = Mutex::new(None);
/// Incarnation the currently-cached `LAST_DEPTH_MASK` was computed for (0 = none / cleared).
pub use er_telemetry_core::counters::LAST_DEPTH_MASK_INCARNATION;
/// Frames that reused the cached mask under a different portrait incarnation: a prior character's
/// mask on the new head (`oracle_portrait_mask_stale_reuse`).
pub use er_telemetry_core::counters::PROFILE_MASK_STALE_REUSE;
pub use er_telemetry_core::counters::PROFILE_MASK_STALE_REUSE_LOGGED;
/// Current portrait incarnation (drive slot + 1; 0 = unset), tagged onto the mask cache. See
/// `PROFILE_MASK_STALE_REUSE`.
pub use er_telemetry_core::counters::PROFILE_PORTRAIT_INCARNATION;
/// Mask/head coherence: per published frame, the IoU of the kept region (mask == 0) against the
/// color's own head (pixels far from the background color). A fresh mask of a wrong depth
/// silhouette scores low. For dark characters whose color head is a sliver the score is head
/// coverage instead (see `mask_head_iou`). `_total` counts gross mismatches; a sustained streak
/// aborts the run.
pub const MASK_HEAD_IOU_MIN: usize = 25;
pub const MASK_HEAD_ABORT_STREAK: usize = 20;
pub static PROFILE_MASK_HEAD_IOU_LAST: AtomicUsize = AtomicUsize::new(100);
pub use er_telemetry_core::counters::PROFILE_MASK_HEAD_MISMATCH_STREAK;
pub use er_telemetry_core::counters::PROFILE_MASK_HEAD_MISMATCH_TOTAL;

pub use er_telemetry_core::counters::RB_COH_ALLOC;
pub use er_telemetry_core::counters::RB_COH_FENCE;
pub use er_telemetry_core::counters::RB_COH_FENCEVAL;
pub use er_telemetry_core::counters::RB_COH_LIST;
/// Coherent color+depth readback objects: one list and fence record both copies, so they capture
/// the same GPU submission (with separate fences the game can advance the RT between them). The
/// render thread waits each frame, so one allocator is safe to reset; only the staging buffers ring,
/// because the worker de-swizzles one slot while the next frame copies into another. Raw COM owned
/// here.
pub use er_telemetry_core::counters::RB_COH_QUEUE;
/// Staging ring size: one slot being copied, one being consumed, and headroom.
pub const RB_COH_RING: usize = 3;
/// Ring slot state. The render thread claims free->busy with a CAS; the worker frees it after
/// publishing (even on panic).
pub const RB_SLOT_FREE: usize = 0;
pub const RB_SLOT_BUSY: usize = 1;
pub static RB_COH_SLOT_STATE: [AtomicUsize; RB_COH_RING] =
    [const { AtomicUsize::new(RB_SLOT_FREE) }; RB_COH_RING];
/// Per-slot color/depth staging buffers and their footprint sizes. Raw COM owned here.
pub static RB_COH_CBUF: [AtomicUsize; RB_COH_RING] = [const { AtomicUsize::new(0) }; RB_COH_RING];
pub static RB_COH_CBUFSIZE: [AtomicU64; RB_COH_RING] = [const { AtomicU64::new(0) }; RB_COH_RING];
pub static RB_COH_DBUF: [AtomicUsize; RB_COH_RING] = [const { AtomicUsize::new(0) }; RB_COH_RING];
pub static RB_COH_DBUFSIZE: [AtomicU64; RB_COH_RING] = [const { AtomicU64::new(0) }; RB_COH_RING];
/// Round-robin frame counter for choosing the next ring slot.
pub use er_telemetry_core::counters::RB_COH_FRAME;
/// Frames dropped because the chosen ring slot was still busy.
pub use er_telemetry_core::counters::RB_COH_SLOT_BUSY_DROPS;
/// One coherently-captured depth frame: `(dw, dh, depth, depth_cand)` -- dimensions, the de-swizzled
/// f32 depth plane, and the candidate pointer the plane was read from (identity proof).
pub type CoherentDepth = (u32, u32, Vec<f32>, usize);
/// Depth captured with the current color frame (uncalled: nothing writes it now; the worker reads
/// depth from the staging slot).
#[allow(dead_code)]
pub static COHERENT_DEPTH: Mutex<Option<CoherentDepth>> = Mutex::new(None);
pub use er_telemetry_core::counters::COHERENT_READ_FALLBACK;
/// Draw ticks where the coherent readback succeeded (`_OK`) or fell back (`_FALLBACK`).
pub use er_telemetry_core::counters::COHERENT_READ_OK;

/// Resolve the content RT's vkd3d `ID3D12Resource` from a CSGxTexture by the fixed wrapper chain
/// (see `GX_RES_CHAIN_*`), validating each hop's vtable; no scan, so nothing races the teardown
/// free. Returns an AddRef'd ref.
///
/// # Safety
///
/// Any `srv_gx` is accepted: every hop is `safe_read_*` and vtable-checked. The final
/// `QueryInterface` faults uncatchably on a freed object, so the owning renderer must be live.
/// Render thread only.
pub unsafe fn resolve_content_resource_deterministic(srv_gx: usize) -> Option<ID3D12Resource> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null && p > 0x10000;
    let base = game_module_base().ok()?;
    if !valid(srv_gx) {
        return None;
    }
    let d3d: Vec<(usize, usize)> = [
        b"d3d12core.dll\0".as_slice(),
        b"d3d12.dll\0".as_slice(),
        b"dxgi.dll\0".as_slice(),
    ]
    .iter()
    .filter_map(|n| unsafe { module_range(n) })
    .collect();
    let in_d3d = |vt: usize| d3d.iter().any(|&(lo, hi)| lo <= vt && vt < hi);
    // RVA of a vtable (vt - base) for logging; usize::MAX if not in the game image.
    let rva = |vt: usize| if vt >= base { vt - base } else { usize::MAX };
    let read = |p: usize| unsafe { safe_read_usize(p) }.unwrap_or(0);
    // First 4 attempts: dump the CSOffscreenGxTexture's qwords 0x08..0x60 with each pointee's vtable
    // RVA, since our own renderer's layout differs from the menu one the chain was taken from.
    let h1d = read(srv_gx + 0x10);
    if h1d != 0
        && read(h1d)
            == er_game_base::mem::game_data_addr(
                base,
                PROFILE_GX_GPU_WRAPPER_VTABLE_RVA,
                "PROFILE_GX_GPU_WRAPPER_VTABLE_RVA",
            )
        && PROFILE_DET_RESOLVE_DIAG.fetch_add(1, Ordering::SeqCst) < 4
    {
        for off in (0x08..=0x60usize).step_by(0x08) {
            let p = read(h1d + off);
            let vt = if p != 0 { read(p) } else { 0 };
            append_autoload_debug(format_args!(
                "det-resolve-dump: h1=0x{h1d:x} +0x{off:02x}=0x{p:x} vt_rva=0x{:x} in_d3d={}",
                rva(vt),
                in_d3d(vt)
            ));
        }
    }
    // hop 1: srv_gx +0x10 -> CSOffscreenGxTexture (validate vtable)
    let h1 = unsafe { safe_read_usize(srv_gx + GX_TEXTURE_GPU_RESOURCE_OFFSET) }?;
    if !valid(h1)
        || unsafe { safe_read_usize(h1) }?
            != er_game_base::mem::game_data_addr(
                base,
                PROFILE_GX_GPU_WRAPPER_VTABLE_RVA,
                "PROFILE_GX_GPU_WRAPPER_VTABLE_RVA",
            )
    {
        return None;
    }
    // hop 2: +0x18 -> holder A
    let h2 = unsafe { safe_read_usize(h1 + GX_RES_CHAIN_HOLDER_A_OFFSET) }?;
    if !valid(h2)
        || unsafe { safe_read_usize(h2) }?
            != er_game_base::mem::game_data_addr(
                base,
                GX_RES_CHAIN_HOLDER_A_VTABLE_RVA,
                "GX_RES_CHAIN_HOLDER_A_VTABLE_RVA",
            )
    {
        return None;
    }
    // hop 3: +0x40 -> holder B
    let h3 = unsafe { safe_read_usize(h2 + GX_RES_CHAIN_HOLDER_B_OFFSET) }?;
    if !valid(h3)
        || unsafe { safe_read_usize(h3) }?
            != er_game_base::mem::game_data_addr(
                base,
                GX_RES_CHAIN_HOLDER_B_VTABLE_RVA,
                "GX_RES_CHAIN_HOLDER_B_VTABLE_RVA",
            )
    {
        return None;
    }
    // hop 4: +0x20 -> the ID3D12Resource; its vtable must land in a d3d12 module.
    let res_ptr = unsafe { safe_read_usize(h3 + GX_RES_CHAIN_RESOURCE_OFFSET) }?;
    if !valid(res_ptr) {
        return None;
    }
    let vt = unsafe { safe_read_usize(res_ptr) }?;
    if !in_d3d(vt) {
        return None;
    }
    let raw = res_ptr as *mut c_void;
    let res = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }?;
    Some(res.clone()) // AddRef -- caller owns this ref
}

/// Resolve the built renderer's content RT once, cache it AddRef'd, and re-copy it every frame with
/// the `RB_FAST_*` objects. A per-frame scan QI'd a freed object during the menu->world teardown;
/// the cached resource is our own renderer's RT. `srv_gx` is the offscreen's CSGxTexture, `start`
/// the offscreen nest (`renderer+0xa8`).
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`]. Later calls borrow the pointer cached in
/// `PROFILE_LIVE_RT_RES` without revalidating it, so tearing that renderer down without clearing
/// the cache makes this a use-after-free.
pub unsafe fn readback_cached_content_rgba8(
    start: usize,
    srv_gx: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let cached = PROFILE_LIVE_RT_RES.load(Ordering::SeqCst);
        if cached != 0 {
            let raw = cached as *mut c_void;
            let res = ID3D12Resource::from_raw_borrowed(&raw)?;
            return readback_resource_cached_fast(res.clone());
        }
        // The chain first, else one scan of the offscreen nest (our renderer's h1+0x18 is null, so
        // hop 2 fails there). A one-time scan while the renderer is alive cannot race the teardown.
        let (resource, how) = match resolve_content_resource_deterministic(srv_gx) {
            Some(r) => (r, "deterministic chain"),
            None => (find_d3d12_resource(start)?, "one-time offscreen nest scan"),
        };
        PROFILE_LIVE_RT_RES.store(resource.clone().into_raw() as usize, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "live-feed: content RT resolved from start=0x{start:x} srv_gx=0x{srv_gx:x} via {how} -> cached resource -- per-frame tracking now safe"
        ));
        readback_resource_cached_fast(resource)
    }))
    .ok()
    .flatten()
}

/// # Safety
///
/// Same contract as [`find_d3d12_resource`], and no `catch_unwind` of its own: call it only from
/// inside one, as `readback_offscreen_rgba8` does.
pub unsafe fn readback_offscreen_rgba8_inner(gpu_child: usize) -> Option<(u32, u32, Vec<u8>)> {
    let resource = unsafe { find_d3d12_resource(gpu_child) }?;
    unsafe { readback_resource_rgba8_inner(resource) }
}

unsafe fn readback_resource_rgba8_inner(resource: ID3D12Resource) -> Option<(u32, u32, Vec<u8>)> {
    // GetDevice AddRefs the device; that ref is ours, dropped normally at scope end.
    let mut device_opt: Option<ID3D12Device> = None;
    unsafe { resource.GetDevice(&mut device_opt) }.ok()?;
    let device = device_opt?;

    let desc: D3D12_RESOURCE_DESC = unsafe { resource.GetDesc() };
    let width = desc.Width as u32;
    let height = desc.Height;
    let format = desc.Format;
    LOADING_BG_PORTRAIT_FORMAT.store(format.0 as usize, Ordering::SeqCst);
    if width == 0 || height == 0 || width > MAX_RT_DIM || height > MAX_RT_DIM {
        append_autoload_debug(format_args!(
            "portrait-readback: rejected dims {width}x{height} format={}",
            format.0
        ));
        return None;
    }

    // Copyable footprint of subresource 0 (row pitch is 256-aligned, total bytes for the buffer).
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut num_rows: u32 = 0;
    let mut row_size_bytes: u64 = 0;
    let mut total_bytes: u64 = 0;
    unsafe {
        device.GetCopyableFootprints(
            &desc,
            0,
            1,
            0,
            Some(&mut footprint),
            Some(&mut num_rows),
            Some(&mut row_size_bytes),
            Some(&mut total_bytes),
        )
    };
    if total_bytes == 0 || footprint.Footprint.RowPitch == 0 {
        return None;
    }

    // On the game's device, so CopyTextureRegion is valid across resources.
    let heap_props = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
        MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
    };
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: total_bytes,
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
    let mut readback_opt: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &heap_props,
            D3D12_HEAP_FLAG_NONE,
            &buffer_desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut readback_opt,
        )
    }
    .ok()?;
    let readback = readback_opt?;

    // Our own direct queue/allocator/list/fence -- never the game's.
    let queue_desc = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        Priority: 0,
        Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
        NodeMask: 0,
    };
    let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&queue_desc) }.ok()?;
    let allocator: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.ok()?;
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .ok()?;

    // Barrier source common -> COPY_SOURCE, copy subresource 0 into the readback footprint, barrier
    // back COPY_SOURCE -> common.
    unsafe {
        record_transition(
            &list,
            &resource,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )
    };

    let mut src_location = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let mut dst_location = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(readback.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    };
    unsafe { list.CopyTextureRegion(&dst_location, 0, 0, 0, &src_location, None) };
    // Release the clones we put into the copy locations (the command list holds its own refs).
    unsafe { ManuallyDrop::drop(&mut src_location.pResource) };
    unsafe { ManuallyDrop::drop(&mut dst_location.pResource) };

    unsafe {
        record_transition(
            &list,
            &resource,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        )
    };

    unsafe { list.Close() }.ok()?;
    let base_list: ID3D12CommandList = list.cast().ok()?;
    unsafe { queue.ExecuteCommandLists(&[Some(base_list)]) };

    // Fence + bounded wait for GPU completion.
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
    unsafe { queue.Signal(&fence, READBACK_FENCE_TARGET) }.ok()?;
    if unsafe { fence.GetCompletedValue() } < READBACK_FENCE_TARGET {
        let event: HANDLE = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        unsafe { fence.SetEventOnCompletion(READBACK_FENCE_TARGET, event) }.ok()?;
        let wait = unsafe { WaitForSingleObject(event, READBACK_FENCE_WAIT_MS) };
        let _ = unsafe { CloseHandle(event) };
        if wait != WAIT_OBJECT_0 {
            append_autoload_debug(format_args!(
                "portrait-readback: fence wait did not signal (wait={:#x})",
                wait.0
            ));
            return None;
        }
    }

    // Map the readback buffer and de-swizzle each (256-aligned) row into a tightly packed RGBA8 Vec.
    let read_range = D3D12_RANGE {
        Begin: 0,
        End: total_bytes as usize,
    };
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { readback.Map(0, Some(&read_range), Some(&mut mapped)) }.ok()?;
    if mapped.is_null() {
        return None;
    }

    let w = width as usize;
    let h = height as usize;
    let row_pitch = footprint.Footprint.RowPitch as usize;
    let out_row = w * RGBA8_BPP;
    let mut out = vec![0u8; w * h * RGBA8_BPP];
    let total = total_bytes as usize;
    let src = mapped as *const u8;

    let swap_rb = matches!(
        format,
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
    );
    for y in 0..h {
        let row_off = y * row_pitch;
        // Never read past the mapped buffer (bound by the footprint total).
        if row_off >= total {
            break;
        }
        let avail = total - row_off;
        let copy_bytes = out_row.min(row_pitch).min(avail);
        let src_row = unsafe { src.add(row_off) };
        let dst_row = &mut out[y * out_row..y * out_row + copy_bytes];
        unsafe { std::ptr::copy_nonoverlapping(src_row, dst_row.as_mut_ptr(), copy_bytes) };
        if swap_rb {
            // BGRA -> RGBA: swap byte 0 and 2 of each whole texel that landed in this row.
            let texels = copy_bytes / RGBA8_BPP;
            for t in 0..texels {
                dst_row.swap(t * RGBA8_BPP, t * RGBA8_BPP + 2);
            }
        }
    }

    // Unmap with an empty written-range (we wrote nothing back to the buffer).
    let write_range = D3D12_RANGE { Begin: 0, End: 0 };
    unsafe { readback.Unmap(0, Some(&write_range)) };

    Some((width, height, out))
}

/// `readback_resource_rgba8_inner` with the cached `RB_FAST_*` objects instead of new ones per call.
/// `None` on any failure.
///
/// # Safety
///
/// `resource` must be a live `ID3D12Resource` on the device the `RB_FAST_*` objects were created
/// on. Those objects are unlocked, so render thread only: two concurrent calls corrupt the shared
/// allocator.
pub unsafe fn readback_resource_cached_fast(
    resource: ID3D12Resource,
) -> Option<(u32, u32, Vec<u8>)> {
    let mut device_opt: Option<ID3D12Device> = None;
    unsafe { resource.GetDevice(&mut device_opt) }.ok()?;
    let device = device_opt?;
    let desc: D3D12_RESOURCE_DESC = unsafe { resource.GetDesc() };
    let width = desc.Width as u32;
    let height = desc.Height;
    let format = desc.Format;
    LOADING_BG_PORTRAIT_FORMAT.store(format.0 as usize, Ordering::SeqCst);
    if width == 0 || height == 0 || width > MAX_RT_DIM || height > MAX_RT_DIM {
        return None;
    }
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut num_rows: u32 = 0;
    let mut row_size_bytes: u64 = 0;
    let mut total_bytes: u64 = 0;
    unsafe {
        device.GetCopyableFootprints(
            &desc,
            0,
            1,
            0,
            Some(&mut footprint),
            Some(&mut num_rows),
            Some(&mut row_size_bytes),
            Some(&mut total_bytes),
        )
    };
    if total_bytes == 0 || footprint.Footprint.RowPitch == 0 {
        return None;
    }
    // Created once; the list is left closed so the first Reset works.
    if RB_FAST_QUEUE.load(Ordering::SeqCst) == 0 {
        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            Priority: 0,
            Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
            NodeMask: 0,
        };
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&queue_desc) }.ok()?;
        let allocator: ID3D12CommandAllocator =
            unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.ok()?;
        let list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        }
        .ok()?;
        unsafe { list.Close() }.ok()?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        RB_FAST_QUEUE.store(queue.into_raw() as usize, Ordering::SeqCst);
        RB_FAST_ALLOC.store(allocator.into_raw() as usize, Ordering::SeqCst);
        RB_FAST_LIST.store(list.into_raw() as usize, Ordering::SeqCst);
        RB_FAST_FENCE.store(fence.into_raw() as usize, Ordering::SeqCst);
    }
    if RB_FAST_BUFSIZE.load(Ordering::SeqCst) != total_bytes {
        let heap_props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
            MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
        };
        let buffer_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: total_bytes,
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
        let mut readback_opt: Option<ID3D12Resource> = None;
        unsafe {
            device.CreateCommittedResource(
                &heap_props,
                D3D12_HEAP_FLAG_NONE,
                &buffer_desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut readback_opt,
            )
        }
        .ok()?;
        let buf = readback_opt?;
        let old = RB_FAST_BUFFER.swap(buf.into_raw() as usize, Ordering::SeqCst);
        if old != 0 {
            drop(unsafe { ID3D12Resource::from_raw(old as *mut c_void) });
        }
        RB_FAST_BUFSIZE.store(total_bytes, Ordering::SeqCst);
    }
    // Borrow the cached COM objects (no refcount change; the statics own them).
    let q_raw = RB_FAST_QUEUE.load(Ordering::SeqCst) as *mut c_void;
    let a_raw = RB_FAST_ALLOC.load(Ordering::SeqCst) as *mut c_void;
    let l_raw = RB_FAST_LIST.load(Ordering::SeqCst) as *mut c_void;
    let f_raw = RB_FAST_FENCE.load(Ordering::SeqCst) as *mut c_void;
    let b_raw = RB_FAST_BUFFER.load(Ordering::SeqCst) as *mut c_void;
    let (Some(queue), Some(allocator), Some(list), Some(fence), Some(readback)) = (unsafe {
        (
            ID3D12CommandQueue::from_raw_borrowed(&q_raw),
            ID3D12CommandAllocator::from_raw_borrowed(&a_raw),
            ID3D12GraphicsCommandList::from_raw_borrowed(&l_raw),
            ID3D12Fence::from_raw_borrowed(&f_raw),
            ID3D12Resource::from_raw_borrowed(&b_raw),
        )
    }) else {
        return None;
    };
    // The previous frame's fence wait guarantees the GPU is done, so resetting the allocator is safe.
    if unsafe { allocator.Reset() }.is_err() {
        return None;
    }
    if unsafe { list.Reset(allocator, None) }.is_err() {
        return None;
    }
    unsafe {
        record_transition(
            list,
            &resource,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )
    };
    let mut src_location = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let mut dst_location = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(readback.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    };
    unsafe { list.CopyTextureRegion(&dst_location, 0, 0, 0, &src_location, None) };
    unsafe { ManuallyDrop::drop(&mut src_location.pResource) };
    unsafe { ManuallyDrop::drop(&mut dst_location.pResource) };
    unsafe {
        record_transition(
            list,
            &resource,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        )
    };
    if unsafe { list.Close() }.is_err() {
        return None;
    }
    let base_list: ID3D12CommandList = list.cast().ok()?;
    unsafe { queue.ExecuteCommandLists(&[Some(base_list)]) };
    let val = RB_FAST_FENCEVAL.fetch_add(1, Ordering::SeqCst) + 1;
    unsafe { queue.Signal(fence, val) }.ok()?;
    if unsafe { fence.GetCompletedValue() } < val {
        let event: HANDLE = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        unsafe { fence.SetEventOnCompletion(val, event) }.ok()?;
        let wait = unsafe { WaitForSingleObject(event, READBACK_FENCE_WAIT_MS) };
        let _ = unsafe { CloseHandle(event) };
        if wait != WAIT_OBJECT_0 {
            return None;
        }
    }
    let read_range = D3D12_RANGE {
        Begin: 0,
        End: total_bytes as usize,
    };
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { readback.Map(0, Some(&read_range), Some(&mut mapped)) }.ok()?;
    if mapped.is_null() {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let row_pitch = footprint.Footprint.RowPitch as usize;
    let out_row = w * RGBA8_BPP;
    let mut out = vec![0u8; w * h * RGBA8_BPP];
    let total = total_bytes as usize;
    let src = mapped as *const u8;
    let swap_rb = matches!(
        format,
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
    );
    for y in 0..h {
        let row_off = y * row_pitch;
        if row_off >= total {
            break;
        }
        let avail = total - row_off;
        let copy_bytes = out_row.min(row_pitch).min(avail);
        let src_row = unsafe { src.add(row_off) };
        let dst_row = &mut out[y * out_row..y * out_row + copy_bytes];
        unsafe { std::ptr::copy_nonoverlapping(src_row, dst_row.as_mut_ptr(), copy_bytes) };
        if swap_rb {
            let texels = copy_bytes / RGBA8_BPP;
            for t in 0..texels {
                dst_row.swap(t * RGBA8_BPP, t * RGBA8_BPP + 2);
            }
        }
    }
    let write_range = D3D12_RANGE { Begin: 0, End: 0 };
    unsafe { readback.Unmap(0, Some(&write_range)) };
    Some((width, height, out))
}

/// Standalone readback of the offscreen depth sibling (uncalled: the coherent readback captures
/// depth with color on one fence). Returns `(width, height, plane-0 R32 depth, candidate)`.
///
/// # Safety
///
/// Same contract as [`find_d3d12_resource`]; the `RB_DEPTH_*` objects are unlocked too.
#[allow(dead_code)]
pub unsafe fn readback_depth_fast(gpu_child: usize) -> Option<(u32, u32, Vec<f32>, usize)> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let (resource, cand) = find_depth_resource(gpu_child)?;
        readback_depth_resource_cached(resource).map(|(w, h, d)| (w, h, d, cand))
    }))
    .ok()
    .flatten()
}

/// Depth twin of `readback_resource_cached_fast` on the `RB_DEPTH_*` objects: copies plane 0 (the
/// R32 depth of `R32G8X24_TYPELESS`, whose footprint `GetCopyableFootprints(&desc, 0, 1, ..)` gives
/// directly) and reads each texel as `f32`.
unsafe fn readback_depth_resource_cached(resource: ID3D12Resource) -> Option<(u32, u32, Vec<f32>)> {
    let mut device_opt: Option<ID3D12Device> = None;
    unsafe { resource.GetDevice(&mut device_opt) }.ok()?;
    let device = device_opt?;
    let desc: D3D12_RESOURCE_DESC = unsafe { resource.GetDesc() };
    let width = desc.Width as u32;
    let height = desc.Height;
    if width == 0 || height == 0 || width > MAX_RT_DIM || height > MAX_RT_DIM {
        return None;
    }
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total_bytes: u64 = 0;
    unsafe {
        device.GetCopyableFootprints(
            &desc,
            0,
            1,
            0,
            Some(&mut footprint),
            None,
            None,
            Some(&mut total_bytes),
        )
    };
    if total_bytes == 0 || footprint.Footprint.RowPitch == 0 {
        return None;
    }
    if RB_DEPTH_QUEUE.load(Ordering::SeqCst) == 0 {
        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            Priority: 0,
            Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
            NodeMask: 0,
        };
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&queue_desc) }.ok()?;
        let allocator: ID3D12CommandAllocator =
            unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.ok()?;
        let list: ID3D12GraphicsCommandList = unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        }
        .ok()?;
        unsafe { list.Close() }.ok()?;
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        RB_DEPTH_QUEUE.store(queue.into_raw() as usize, Ordering::SeqCst);
        RB_DEPTH_ALLOC.store(allocator.into_raw() as usize, Ordering::SeqCst);
        RB_DEPTH_LIST.store(list.into_raw() as usize, Ordering::SeqCst);
        RB_DEPTH_FENCE.store(fence.into_raw() as usize, Ordering::SeqCst);
    }
    if RB_DEPTH_BUFSIZE.load(Ordering::SeqCst) != total_bytes {
        let heap_props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
            MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
        };
        let buffer_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: total_bytes,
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
        let mut readback_opt: Option<ID3D12Resource> = None;
        unsafe {
            device.CreateCommittedResource(
                &heap_props,
                D3D12_HEAP_FLAG_NONE,
                &buffer_desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut readback_opt,
            )
        }
        .ok()?;
        let buf = readback_opt?;
        let old = RB_DEPTH_BUFFER.swap(buf.into_raw() as usize, Ordering::SeqCst);
        if old != 0 {
            drop(unsafe { ID3D12Resource::from_raw(old as *mut c_void) });
        }
        RB_DEPTH_BUFSIZE.store(total_bytes, Ordering::SeqCst);
    }
    let q_raw = RB_DEPTH_QUEUE.load(Ordering::SeqCst) as *mut c_void;
    let a_raw = RB_DEPTH_ALLOC.load(Ordering::SeqCst) as *mut c_void;
    let l_raw = RB_DEPTH_LIST.load(Ordering::SeqCst) as *mut c_void;
    let f_raw = RB_DEPTH_FENCE.load(Ordering::SeqCst) as *mut c_void;
    let b_raw = RB_DEPTH_BUFFER.load(Ordering::SeqCst) as *mut c_void;
    let (Some(queue), Some(allocator), Some(list), Some(fence), Some(readback)) = (unsafe {
        (
            ID3D12CommandQueue::from_raw_borrowed(&q_raw),
            ID3D12CommandAllocator::from_raw_borrowed(&a_raw),
            ID3D12GraphicsCommandList::from_raw_borrowed(&l_raw),
            ID3D12Fence::from_raw_borrowed(&f_raw),
            ID3D12Resource::from_raw_borrowed(&b_raw),
        )
    }) else {
        return None;
    };
    if unsafe { allocator.Reset() }.is_err() {
        return None;
    }
    if unsafe { list.Reset(allocator, None) }.is_err() {
        return None;
    }
    unsafe {
        record_transition(
            list,
            &resource,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )
    };
    let mut src_location = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let mut dst_location = D3D12_TEXTURE_COPY_LOCATION {
        pResource: ManuallyDrop::new(Some(readback.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: footprint,
        },
    };
    unsafe { list.CopyTextureRegion(&dst_location, 0, 0, 0, &src_location, None) };
    unsafe { ManuallyDrop::drop(&mut src_location.pResource) };
    unsafe { ManuallyDrop::drop(&mut dst_location.pResource) };
    unsafe {
        record_transition(
            list,
            &resource,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        )
    };
    if unsafe { list.Close() }.is_err() {
        return None;
    }
    let base_list: ID3D12CommandList = list.cast().ok()?;
    unsafe { queue.ExecuteCommandLists(&[Some(base_list)]) };
    let val = RB_DEPTH_FENCEVAL.fetch_add(1, Ordering::SeqCst) + 1;
    unsafe { queue.Signal(fence, val) }.ok()?;
    if unsafe { fence.GetCompletedValue() } < val {
        let event: HANDLE = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        unsafe { fence.SetEventOnCompletion(val, event) }.ok()?;
        let wait = unsafe { WaitForSingleObject(event, READBACK_FENCE_WAIT_MS) };
        let _ = unsafe { CloseHandle(event) };
        if wait != WAIT_OBJECT_0 {
            return None;
        }
    }
    let read_range = D3D12_RANGE {
        Begin: 0,
        End: total_bytes as usize,
    };
    let mut mapped: *mut c_void = std::ptr::null_mut();
    unsafe { readback.Map(0, Some(&read_range), Some(&mut mapped)) }.ok()?;
    if mapped.is_null() {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    let row_pitch = footprint.Footprint.RowPitch as usize;
    let total = total_bytes as usize;
    let src = mapped as *const u8;
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        let row_off = y * row_pitch;
        if row_off + w * 4 > total {
            break;
        }
        for x in 0..w {
            let b = unsafe { std::slice::from_raw_parts(src.add(row_off + x * 4), 4) };
            out[y * w + x] = f32::from_bits(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        }
    }
    let write_range = D3D12_RANGE { Begin: 0, End: 0 };
    unsafe { readback.Unmap(0, Some(&write_range)) };
    Some((width, height, out))
}
