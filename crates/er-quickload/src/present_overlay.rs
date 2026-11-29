//! D3D12 Present overlay: find the game's swapchain, redirect its `Present`/`Present1` vtable
//! slots, and composite the boot cover, loading bar, save picker and portrait onto the backbuffer,
//! bypassing Scaleform. In-pipeline routes cannot drive the displayed image: Scaleform samples its
//! own decoded copy of the texture (bd `postcontinue-portrait-EXHAUSTIVE-2026-06-30`).

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Graphics::Dxgi::{IDXGISwapChain, IDXGISwapChain1};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::core::{IUnknown, Interface};

use crate::mh::{MH_Initialize, MH_STATUS};

use super::*;

/// Per-frame Present hit counter (RAM semaphore that the overlay hook is live + firing).
pub(crate) use er_telemetry_core::counters::PRESENT_HOOK_HITS;
pub(crate) use er_telemetry_core::counters::PRESENT_HOOK_INSTALLED;
/// Original `IDXGISwapChain::Present` / `Present1` trampolines; 0 until installed.
pub(crate) use er_telemetry_core::counters::PRESENT_ORIG;
pub(crate) use er_telemetry_core::counters::PRESENT1_ORIG;

/// `IDXGISwapChain::Present` vtable index: IUnknown(3) + IDXGIObject(4) + IDXGIDeviceSubObject(1) = slot 8.
const PRESENT_VTABLE_INDEX: usize = 8;
/// `IDXGISwapChain1::Present1` vtable index (Present(8)..GetLastPresentCount(17), GetDesc1(18)..Present1(22)).
const PRESENT1_VTABLE_INDEX: usize = 22;

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> i32;
type Present1Fn = unsafe extern "system" fn(*mut c_void, u32, u32, *const c_void) -> i32;

/// `g_GxDrawContext` (GXSR::GxDrawContext singleton) RVA (2.7.2.0 0x1447f6400), the root of the
/// live swapchain. 1.16.2 deobf stores the singleton at 0x1419e637c (`mov [rip]=0x1447ef360`)
/// before the `GxDrawContext::Initilize` fall-through. The 0x1010-byte GxDrawContext holds the
/// per-window render-output vector at +0x120 (begin ptr +0x128); each 0x170-byte entry's first
/// qword is the output object, whose first qword is the live `IDXGISwapChain3*`.
/// Chain: `*(base+RVA)` -> `+0x128` -> `*entry[0]` -> `*output`. (`GLOBAL_CSGraphics` never held it.)
const G_GX_DRAW_CONTEXT_RVA: usize = er_loading_portrait_core::GX_DRAW_CONTEXT_RVA;
/// `GxDrawContext+0x128` = begin pointer of the per-window render-output vector (vector object at +0x120).
const GXDC_OUTPUT_VEC_BEGIN_OFFSET: usize = 0x128;
pub(crate) use er_telemetry_core::counters::GAME_BASE;
/// Set once the game's swapchain is found and its Present/Present1 slots redirected.
pub(crate) use er_telemetry_core::counters::GAME_PRESENT_HOOKED;
/// The game swapchain. The detours composite only when `this` matches it: the shared dxgi vtable
/// also routes our dummy swapchain through them.
pub(crate) use er_telemetry_core::counters::GAME_SWAPCHAIN;
pub(crate) use er_telemetry_core::counters::GAME_SWAPCHAIN_FIND_TRIES;
/// The dummy swapchain's `Present(8)`/`Present1(22)`. Under vkd3d-proton every dxgi swapchain shares
/// one DXVK `CDXGISwapChain` vtable, so the game's slots equal these (runtime-proven), letting
/// `swapchain_vtable_matches` confirm a candidate by reads alone. A `QueryInterface` dispatch on a
/// half-constructed early-boot object faults past `catch_unwind` (killed the pump at +726ms).
pub(crate) use er_telemetry_core::counters::PRESENT_RESOLVED_ADDR;
pub(crate) use er_telemetry_core::counters::PRESENT1_RESOLVED_ADDR;

// === Swapchain-find attribution (RAM oracles, oracle_present_find_*) ==============================
// Each find attempt stores its terminal stage and candidate facts, so telemetry names the failing
// link or predicate.
/// How the game swapchain was accepted: 0=not yet, 1=exact vtable match (vkd3d shared vtable),
/// 2=module-backed + stable + QI (native Windows / wrapped swapchain).
pub(crate) use er_telemetry_core::counters::PRESENT_ACCEPT_PATH;
/// Backbuffer DXGI_FORMAT.0 from the first Present's GetDesc1 (e.g. R10G10B10A2_UNORM=24 for HDR).
/// 0 until the first present.
pub(crate) use er_telemetry_core::counters::PRESENT_BACKBUFFER_FORMAT;
/// Last non-null chain candidate (`*output`), its vtable pointer, and its Present(8)/Present1(22).
pub(crate) use er_telemetry_core::counters::PRESENT_FIND_CANDIDATE;
pub(crate) use er_telemetry_core::counters::PRESENT_FIND_CANDIDATE_VT;
pub(crate) use er_telemetry_core::counters::PRESENT_FIND_GOT8;
pub(crate) use er_telemetry_core::counters::PRESENT_FIND_GOT22;
pub(crate) use er_telemetry_core::counters::PRESENT_FIND_LAST_CANDIDATE;
/// Last find stage (see `FIND_STAGE_*`): which link/predicate the most recent attempt ended on.
pub(crate) use er_telemetry_core::counters::PRESENT_FIND_STAGE;
/// Consecutive tries that yielded the same candidate pointer (the QI-fallback stability gate).
pub(crate) use er_telemetry_core::counters::PRESENT_FIND_STREAK;
/// Owning module of the candidate's vtable: 0=unknown/not-module-backed, 1=dxgi.dll, 2=the game exe
/// (mis-layout red flag), 3=another module (overlay/wrapper DLL -- name in the debug log).
pub(crate) use er_telemetry_core::counters::PRESENT_FIND_VT_MODULE_KIND;
/// Consecutive same-candidate observations before the QI fallback may dispatch through the vtable;
/// a half-constructed transient does not survive consecutive frames in the output slot.
const PRESENT_QI_STABILITY_TRIES: usize = 3;
/// `PRESENT_FIND_STAGE` values, in chain-walk order.
const FIND_STAGE_CTX_NULL: usize = 1;
const FIND_STAGE_VEC_NULL: usize = 2;
const FIND_STAGE_ENTRY_NULL: usize = 3;
const FIND_STAGE_CANDIDATE_NULL: usize = 4;
const FIND_STAGE_VT_UNREADABLE: usize = 5;
const FIND_STAGE_VT_NOT_MODULE: usize = 6;
const FIND_STAGE_VT_IN_GAME_EXE: usize = 7;
const FIND_STAGE_STABILITY_WAIT: usize = 8;
const FIND_STAGE_QI_REJECTED: usize = 9;
const FIND_STAGE_ACCEPTED_VTABLE: usize = 10;
const FIND_STAGE_ACCEPTED_QI: usize = 11;

/// Cached QueryPerformanceCounter frequency (ticks/sec).
fn qpc_frequency() -> u64 {
    static FREQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let f = FREQ.load(Ordering::Relaxed);
    if f != 0 {
        return f;
    }
    let mut v = 0i64;
    let _ = unsafe { windows::Win32::System::Performance::QueryPerformanceFrequency(&mut v) };
    let v = v.max(0) as u64;
    FREQ.store(v, Ordering::Relaxed);
    v
}

/// Record present cadence for the game swapchain: requested `SyncInterval`, and from
/// GetFrameStatistics refreshes-per-present x100 and present-to-present QPC spacing. Tells a
/// deliberate throttle (SyncInterval=3) from a GPU that cannot keep up (SyncInterval=1, 3 vblanks).
unsafe fn record_present_frame_stats(this: *mut c_void, sync: u32) {
    if this as usize != GAME_SWAPCHAIN.load(Ordering::SeqCst) {
        return;
    }
    er_telemetry_core::counters::PRESENT_SYNC_INTERVAL_LAST.store(sync as usize, Ordering::SeqCst);
    let Some(sc) = (unsafe { IDXGISwapChain::from_raw_borrowed(&this) }) else {
        return;
    };
    // DXGI_ERROR_FRAME_STATISTICS_DISJOINT until a stable present series exists: no sample.
    let mut stats = windows::Win32::Graphics::Dxgi::DXGI_FRAME_STATISTICS::default();
    if unsafe { sc.GetFrameStatistics(&mut stats) }.is_err() {
        return;
    }
    let pc = stats.PresentCount as usize;
    let sr = stats.SyncRefreshCount as usize;
    let qpc = stats.SyncQPCTime.max(0) as u64;
    let prev_pc =
        er_telemetry_core::counters::PRESENT_STATS_PREV_PRESENT_COUNT.swap(pc, Ordering::SeqCst);
    let prev_sr =
        er_telemetry_core::counters::PRESENT_STATS_PREV_SYNC_REFRESH.swap(sr, Ordering::SeqCst);
    let prev_qpc = er_telemetry_core::counters::PRESENT_STATS_PREV_QPC.swap(qpc, Ordering::SeqCst);
    let dpc = pc.wrapping_sub(prev_pc);
    let dsr = sr.wrapping_sub(prev_sr);
    if dpc > 0 && dpc < 1000 {
        er_telemetry_core::counters::PRESENT_REFRESH_PER_PRESENT_X100
            .store(dsr.wrapping_mul(100) / dpc, Ordering::SeqCst);
    }
    if prev_qpc != 0 && qpc > prev_qpc {
        let freq = qpc_frequency();
        if freq > 0 {
            let us = ((qpc - prev_qpc) as u128 * 1_000_000 / freq as u128) as usize;
            er_telemetry_core::counters::PRESENT_QPC_DELTA_US.store(us, Ordering::SeqCst);
        }
    }
}

/// Detour for `IDXGISwapChain::Present(this, SyncInterval, Flags)`. Runs on the game's render
/// thread every frame; must never panic.
unsafe extern "system" fn present_hook(this: *mut c_void, sync: u32, flags: u32) -> i32 {
    let hits = PRESENT_HOOK_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    if hits == 1 {
        append_autoload_debug(format_args!(
            "present-overlay: PRESENT(8) hook FIRED first-hit this=0x{:x}",
            this as usize
        ));
        unsafe { log_backbuffer_desc(this) };
    }
    // A present is the GPU-frame boundary: the next ExecuteCommandLists starts the new frame.
    if this as usize == GAME_SWAPCHAIN.load(Ordering::SeqCst) {
        gpu_frame_oracle_on_present();
    }
    let this_u = this as usize;
    if this_u == GAME_SWAPCHAIN.load(Ordering::SeqCst) {
        let base = GAME_BASE.load(Ordering::SeqCst);
        if base != 0 {
            unsafe { composite_and_record_exposure(base, this_u) };
        }
    }
    let orig = PRESENT_ORIG.load(Ordering::SeqCst);
    if orig != 0 {
        let f: PresentFn = unsafe { std::mem::transmute(orig) };
        // Timed to tell a present block (compositor/vsync) from a per-frame work stall.
        let t0 = std::time::Instant::now();
        let r = unsafe { f(this, sync, flags) };
        er_telemetry_core::counters::PRESENT_CALL_LAST_US
            .store(t0.elapsed().as_micros() as usize, Ordering::SeqCst);
        unsafe { record_present_frame_stats(this, sync) };
        r
    } else {
        0
    }
}

/// Detour for `IDXGISwapChain1::Present1(this, SyncInterval, Flags, *DXGI_PRESENT_PARAMETERS)`.
unsafe extern "system" fn present1_hook(
    this: *mut c_void,
    sync: u32,
    flags: u32,
    params: *const c_void,
) -> i32 {
    let hits = PRESENT_HOOK_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    if hits == 1 {
        append_autoload_debug(format_args!(
            "present-overlay: PRESENT1(22) hook FIRED first-hit this=0x{:x}",
            this as usize
        ));
        unsafe { log_backbuffer_desc(this) };
    }
    if this as usize == GAME_SWAPCHAIN.load(Ordering::SeqCst) {
        gpu_frame_oracle_on_present();
    }
    let this_u = this as usize;
    if this_u == GAME_SWAPCHAIN.load(Ordering::SeqCst) {
        let base = GAME_BASE.load(Ordering::SeqCst);
        if base != 0 {
            unsafe { composite_and_record_exposure(base, this_u) };
        }
    }
    let orig = PRESENT1_ORIG.load(Ordering::SeqCst);
    if orig != 0 {
        let f: Present1Fn = unsafe { std::mem::transmute(orig) };
        let t0 = std::time::Instant::now();
        let r = unsafe { f(this, sync, flags, params) };
        er_telemetry_core::counters::PRESENT_CALL_LAST_US
            .store(t0.elapsed().as_micros() as usize, Ordering::SeqCst);
        unsafe { record_present_frame_stats(this, sync) };
        r
    } else {
        0
    }
}

/// Presents skipped because the now-loading display window has not opened yet (RAM oracle).
pub(crate) use er_telemetry_core::counters::PRESENT_COMPOSITE_EARLY_SKIPS;

/// True on native Windows, where compositing is suppressed. 17 native runs (2026-07-15): creating
/// resources and submitting command lists on the game's shared D3D12 device crashed the strict
/// native AMD driver at every phase (early boot: RIP-outside AV; now-loading screen: write AV);
/// composite-off ran 60s clean into gameplay. vkd3d/Proton isolates that work. An overlay on native
/// Windows needs a separate swapchain/window or the game's own render primitives.
fn composite_suppressed_on_native() -> bool {
    !running_under_wine()
}

/// Run the per-frame cover composite (game render thread; never panics) and pass its
/// `NATIVE_LS_GATE_*` code to [`native_ls_exposure_record`], which latches frames where the game's
/// own loading screen was live but our cover did not draw. `base` also feeds that function's
/// post-release cover watch for frames where the native loading screen is stale.
unsafe fn composite_and_record_exposure(base: usize, this_u: usize) {
    use er_telemetry_core::counters::NATIVE_LS_GATE_OVERLAY_DISABLED;
    // Timed; a telemetry-only run records cadence but skips the composite.
    let tc = std::time::Instant::now();
    let gate = if portrait_overlay_enabled() {
        unsafe { composite_on_game_swapchain(base, this_u) }
    } else {
        NATIVE_LS_GATE_OVERLAY_DISABLED
    };
    er_telemetry_core::counters::COMPOSITE_LAST_US
        .store(tc.elapsed().as_micros() as usize, Ordering::SeqCst);
    crate::telemetry::native_ls_exposure_record(base, gate);
}

/// Returns the `NATIVE_LS_GATE_*` code describing whether the cover drew this frame, and if not,
/// which gate blocked it.
unsafe fn composite_on_game_swapchain(base: usize, this_u: usize) -> usize {
    use er_telemetry_core::counters::{
        NATIVE_LS_GATE_COVER_STOPPED, NATIVE_LS_GATE_DREW, NATIVE_LS_GATE_EPOCH_WORLD_LIVE,
        NATIVE_LS_GATE_NATIVE_SUPPRESSED,
    };
    // Pure passthrough once this load epoch's world clock is live: every surface here is a
    // loading/menu surface. Per-epoch, unlike the one-shot IN_WORLD_REACHED latch, which never
    // fires for a second load (bd FPS-delta-confirmed-load2-20fps-load1-45fps).
    {
        let cur =
            crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
        if cur != 0
            && crate::constants::BOOT_VIEW_EPOCH_WORLD_LIVE.load(Ordering::SeqCst) == cur
            && crate::BOOT_VIEW_STOPPED.load(Ordering::SeqCst) != 0
        {
            PRESENT_COMPOSITE_EARLY_SKIPS.fetch_add(1, Ordering::SeqCst);
            return NATIVE_LS_GATE_EPOCH_WORLD_LIVE;
        }
    }
    // The offscreen rasterize runs from profile_lookat_realtime_draw_tick, not here: at Present the
    // frame's GX recording is closed and the subcontext pool pop no-ops (black).
    if composite_suppressed_on_native() {
        PRESENT_COMPOSITE_EARLY_SKIPS.fetch_add(1, Ordering::SeqCst);
        return NATIVE_LS_GATE_NATIVE_SUPPRESSED;
    }
    // Loading bar, save picker, portrait/stats cover. `false` means nothing was drawn over the
    // backbuffer this frame.
    let drew = unsafe { composite_boot_progress_on_swapchain(base, this_u) };
    // Keyboard via a WH_KEYBOARD_LL hook so presses register despite the ~4fps boot Present rate;
    // the render-thread poll handles gamepad and is the keyboard fallback.
    let _ = std::panic::catch_unwind(ensure_save_picker_keyboard_hook);
    let _ = std::panic::catch_unwind(save_picker_overlay_input_tick);
    if drew {
        NATIVE_LS_GATE_DREW
    } else {
        NATIVE_LS_GATE_COVER_STOPPED
    }
}

/// Prep the Present overlay once, early: init MinHook and have `er-d3d12-compositor` build a dummy
/// swapchain to learn its Present addresses (the module hint for the find). The real hook is
/// installed later by `try_install_game_present_hook` once the GX device is up.
pub(crate) fn install_present_overlay_hook() {
    // Under RenderDoc the dummy swapchain trips its `ref>=0` resource-tracker assertion.
    if crate::renderdoc_active() {
        append_autoload_debug(format_args!(
            "present-overlay: SKIPPED -- renderdoc.dll loaded (dummy swapchain would trip RenderDoc resource assert)"
        ));
        return;
    }
    if PRESENT_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "present-overlay: MH_Initialize failed: {status:?}"
            ));
            PRESENT_HOOK_INSTALLED.store(0, Ordering::SeqCst);
            return;
        }
    }
    if let Some((present_addr, present1_addr)) = er_d3d12_compositor::resolve_present_addrs() {
        PRESENT_RESOLVED_ADDR.store(present_addr, Ordering::SeqCst);
        PRESENT1_RESOLVED_ADDR.store(present1_addr, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "present-overlay: prepared (module hint Present=0x{present_addr:x}); scanning for game swapchain per-frame"
        ));
    } else {
        append_autoload_debug(format_args!(
            "present-overlay: prepared (no module hint; will filter by Wine-module window)"
        ));
    }
    // Early-boot self-present pump: the swapchain exists long before the game's first present
    // (~+3.7s). This thread finds it (~+0.4s), redirects it, and presents our own frames until
    // the game's first present, then stops for good.
    std::thread::Builder::new()
        .name("er-quickload-boot-present-pump".to_owned())
        .spawn(boot_present_pump)
        .ok();
}

/// True under Wine/Proton, detected by Wine's `ntdll!wine_get_version` export. Cached.
pub(crate) fn running_under_wine() -> bool {
    static CACHED: AtomicUsize = AtomicUsize::new(0); // 0=unknown, 1=native, 2=wine
    match CACHED.load(Ordering::SeqCst) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    let is_wine = unsafe { GetModuleHandleW(windows::core::w!("ntdll.dll")) }
        .ok()
        .map(|h| {
            unsafe {
                windows::Win32::System::LibraryLoader::GetProcAddress(
                    h,
                    windows::core::s!("wine_get_version"),
                )
            }
            .is_some()
        })
        .unwrap_or(false);
    CACHED.store(if is_wine { 2 } else { 1 }, Ordering::SeqCst);
    is_wine
}

/// Self-present budget (the game's first present lands ~+3.7s); past it the detour path alone
/// carries the view.
const BOOT_PUMP_MAX_MS: u128 = 20_000;
/// Poll cadence while waiting for the swapchain to exist.
const BOOT_PUMP_POLL_SLEEP_MS: u64 = 10;
/// Longest the first self-present waits for the winreconfig early geometry apply to report. Its
/// MoveWindow/SetWindowPos block until the game's window thread pumps messages (run 200757: issued
/// +795ms, flushed +4010ms); presenting earlier lets the XWayland remap flash 2 black frames.
const BOOT_PUMP_EARLY_APPLY_WAIT_MAX_MS: u128 = 8_000;
/// Self-present cadence (~30 fps -- Present(sync=1) additionally paces on vsync).
const BOOT_PUMP_FRAME_SLEEP_MS: u64 = 16;

fn set_boot_view_pump_stop_reason(reason: usize) {
    if BOOT_VIEW_PUMP_STOP_REASON
        .compare_exchange(0, reason, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        BOOT_VIEW_PUMP_STOP_MS.store(crate::boot_view_epoch_ms(), Ordering::SeqCst);
    }
}

/// Body of the `er-quickload-boot-present-pump` thread. See the spawn comment for the contract.
fn boot_present_pump() {
    // Telemetry-only runs also need the detour installed, for cadence measurement.
    if !portrait_overlay_enabled()
        && !crate::save_override_telemetry_only()
        && !crate::measure_no_composite()
    {
        return;
    }
    let start = std::time::Instant::now();
    // Pacing via `recv_timeout` on a never-sent channel (check-no-timeouts bans `thread::sleep`).
    let (_tick_tx, tick_rx) = std::sync::mpsc::channel::<()>();
    let poll = std::time::Duration::from_millis(BOOT_PUMP_POLL_SLEEP_MS);
    let frame = std::time::Duration::from_millis(BOOT_PUMP_FRAME_SLEEP_MS);
    loop {
        if PRESENT_HOOK_HITS.load(Ordering::SeqCst) > 0 {
            set_boot_view_pump_stop_reason(1);
            append_autoload_debug(format_args!(
                "boot-pump: game presenting -- handed over after {} self-presents",
                BOOT_VIEW_SELF_PRESENTS.load(Ordering::SeqCst)
            ));
            return;
        }
        if start.elapsed().as_millis() > BOOT_PUMP_MAX_MS {
            set_boot_view_pump_stop_reason(2);
            append_autoload_debug(format_args!(
                "boot-pump: budget exhausted with no game present -- stopping (self_presents={})",
                BOOT_VIEW_SELF_PRESENTS.load(Ordering::SeqCst)
            ));
            return;
        }
        if GAME_PRESENT_HOOKED.load(Ordering::SeqCst) == 0 {
            if let Ok(base) = game_module_base() {
                unsafe { try_install_game_present_hook(base) };
            }
            if GAME_PRESENT_HOOKED.load(Ordering::SeqCst) == 0 {
                let _ = tick_rx.recv_timeout(poll);
                continue;
            }
            let found_ms = start.elapsed().as_millis().min(usize::MAX as u128) as usize;
            BOOT_VIEW_SWAPCHAIN_FOUND_MS.store(found_ms, Ordering::SeqCst);
            // Self-presenting issues present<->COPY_DEST barriers from our thread, unsynchronized
            // with the game's frame. On a real D3D12 driver the wrong-state transition removes the
            // device (Present hr=0x887a0005; crash in the device-removed handler, 1.16.2
            // rva=0x1e8ad57). vkd3d tolerates it, so self-present only under Wine; elsewhere the
            // Present detour, which draws when the backbuffer is in present state, carries the view.
            let self_present_safe =
                running_under_wine() && PRESENT_ACCEPT_PATH.load(Ordering::SeqCst) != 2;
            if !self_present_safe {
                set_boot_view_pump_stop_reason(4);
                append_autoload_debug(format_args!(
                    "boot-pump: swapchain hooked at pump+{found_ms}ms -- native/wrapped (wine={}, accept_path={}); handing off to the Present detour without self-presenting",
                    running_under_wine(),
                    PRESENT_ACCEPT_PATH.load(Ordering::SeqCst)
                ));
                return;
            }
            append_autoload_debug(format_args!(
                "boot-pump: swapchain hooked at pump+{found_ms}ms -- self-presenting until the game's first frame"
            ));
        }
        let sc = GAME_SWAPCHAIN.load(Ordering::SeqCst);
        let orig = PRESENT_ORIG.load(Ordering::SeqCst);
        if sc == 0 || orig == 0 {
            let _ = tick_rx.recv_timeout(poll);
            continue;
        }
        // Hold the first present until the window geometry is final; see
        // BOOT_PUMP_EARLY_APPLY_WAIT_MAX_MS.
        if BOOT_VIEW_SELF_PRESENTS.load(Ordering::SeqCst) == 0
            && WINRECONFIG_EARLY_APPLY_RESULT.load(Ordering::SeqCst) == 0
            && start.elapsed().as_millis() <= BOOT_PUMP_EARLY_APPLY_WAIT_MAX_MS
        {
            let _ = tick_rx.recv_timeout(poll);
            continue;
        }
        // Draw, then re-check the game has not presented before our own Present (narrows the
        // two-thread Present race; the composite's busy-latch serializes the draw objects).
        let drew = unsafe { composite_boot_progress_self_frame(sc) };
        if drew && PRESENT_HOOK_HITS.load(Ordering::SeqCst) == 0 {
            let f: PresentFn = unsafe { std::mem::transmute(orig) };
            let hr = unsafe { f(sc as *mut c_void, 1, 0) };
            if hr < 0 {
                set_boot_view_pump_stop_reason(3);
                append_autoload_debug(format_args!(
                    "boot-pump: Present failed hr=0x{hr:x} -- stopping (self_presents={})",
                    BOOT_VIEW_SELF_PRESENTS.load(Ordering::SeqCst)
                ));
                return;
            }
            let n = BOOT_VIEW_SELF_PRESENTS.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                append_autoload_debug(format_args!(
                    "boot-pump: FIRST self-present on game swapchain 0x{sc:x} (pump+{}ms)",
                    start.elapsed().as_millis()
                ));
            }
        }
        let _ = tick_rx.recv_timeout(frame);
    }
}

/// Best-effort log of the swapchain's backbuffer dims/format.
unsafe fn log_backbuffer_desc(this: *mut c_void) {
    if this as usize <= 0x10000 {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(sc) = unsafe { IDXGISwapChain1::from_raw_borrowed(&this) }
            && let Ok(desc) = unsafe { sc.GetDesc1() }
        {
            PRESENT_BACKBUFFER_FORMAT.store(desc.Format.0 as usize, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "present-overlay: backbuffer {}x{} format={} buffers={}",
                desc.Width, desc.Height, desc.Format.0, desc.BufferCount
            ));
        }
    }));
}

/// True if `v` is a plausible dxgi.dll vtable address: inside the dxgi.dll range if resolvable,
/// else in the same high Wine-module window as the resolved Present (0x6fff_xxxx_xxxx).
fn dxgi_vtable_ok(v: usize) -> bool {
    if let Some((lo, hi)) = unsafe { module_range(b"dxgi.dll\0") } {
        lo <= v && v < hi
    } else {
        let hint = PRESENT_RESOLVED_ADDR.load(Ordering::SeqCst);
        hint != 0 && (v >> 24) == (hint >> 24)
    }
}

/// Crash-proof swapchain check: `obj`'s `vtable[8]`/`vtable[22]` equal the resolved DXVK addresses.
/// Reads only, never a virtual call. False when the resolved addresses are unknown.
fn swapchain_vtable_matches(obj: usize) -> bool {
    if obj < 0x10000 {
        return false;
    }
    let want8 = PRESENT_RESOLVED_ADDR.load(Ordering::SeqCst);
    let want22 = PRESENT1_RESOLVED_ADDR.load(Ordering::SeqCst);
    if want8 == 0 || want22 == 0 {
        return false;
    }
    let Some(vt) = (unsafe { safe_read_usize(obj) }) else {
        return false;
    };
    if !dxgi_vtable_ok(vt) {
        return false;
    }
    let got8 = unsafe { safe_read_usize(vt + PRESENT_VTABLE_INDEX * 8) };
    let got22 = unsafe { safe_read_usize(vt + PRESENT1_VTABLE_INDEX * 8) };
    got8 == Some(want8) && got22 == Some(want22)
}

/// The module image containing `addr` (VirtualQuery `AllocationBase` of a `MEM_IMAGE` region), or
/// `None` for heap/unmapped memory. A module-backed vtable belongs to a real class, so the QI
/// fallback's virtual dispatch runs real code rather than faulting.
fn image_module_base(addr: usize) -> Option<usize> {
    use windows::Win32::System::Memory::{MEM_IMAGE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    if addr < 0x10000 {
        return None;
    }
    let mut mbi = MEMORY_BASIC_INFORMATION::default();
    let got = unsafe {
        VirtualQuery(
            Some(addr as *const c_void),
            &mut mbi,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if got == 0 || mbi.Type != MEM_IMAGE {
        return None;
    }
    Some(mbi.AllocationBase as usize)
}

/// Best-effort module path for a module base (diagnostic log only).
fn module_name_of_base(module_base: usize) -> String {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::GetModuleFileNameA;
    let mut buf = [0u8; 260];
    let len =
        unsafe { GetModuleFileNameA(Some(HMODULE(module_base as *mut c_void)), &mut buf) } as usize;
    if len == 0 || len > buf.len() {
        return format!("module@0x{module_base:x}");
    }
    // UTF-8 Lossy: diagnostic-only module path; replacement chars still identify the module.
    String::from_utf8_lossy(&buf[..len]).into_owned()
}

/// Classify the candidate vtable's owning module for `PRESENT_FIND_VT_MODULE_KIND`.
fn vt_module_kind(vt_module: usize, game_base: usize) -> usize {
    if vt_module == game_base {
        return 2;
    }
    if let Some((lo, hi)) = unsafe { module_range(b"dxgi.dll\0") }
        && lo <= vt_module
        && vt_module < hi
    {
        return 1;
    }
    3
}

/// QI `obj` as `IDXGISwapChain` (borrowed, net refcount 0). Callers must first establish that the
/// vtable is module-backed and not the game exe's, and that the candidate was stable for
/// `PRESENT_QI_STABILITY_TRIES` frames; a garbage vtable's QI faults past `catch_unwind`. Needed
/// because on native Windows overlays (Special K, Steam overlay, RTSS) wrap the swapchain in
/// objects whose vtables live outside dxgi.dll.
unsafe fn qi_confirms_swapchain(obj: usize) -> bool {
    let raw = obj as *mut c_void;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        match unsafe { IUnknown::from_raw_borrowed(&raw) } {
            Some(unk) => unk.cast::<IDXGISwapChain>().is_ok(),
            None => false,
        }
    }))
    .unwrap_or(false)
}

/// Find the game's live `IDXGISwapChain3*` through the `g_GxDrawContext` chain (see
/// `G_GX_DRAW_CONTEXT_RVA`). `None` until the chain is populated and the candidate is accepted; the
/// caller retries next frame.
///
/// Only this chain is accepted, never a heap scan: a released DXVK swapchain keeps its vtable, and
/// under Seamless Co-op a scan latched such a dead object (`FOUND ... via BFS after 12897 objs`),
/// then DXVK faulted on a null internal `this`.
unsafe fn find_game_swapchain(base: usize) -> Option<usize> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let read_nn = |a: usize| -> Option<usize> {
        let v = unsafe { safe_read_usize(a) }?;
        if v < 0x10000 || v == null || v >= 0x8000_0000_0000 {
            None
        } else {
            Some(v)
        }
    };
    let miss = |stage: usize| -> Option<usize> {
        PRESENT_FIND_STAGE.store(stage, Ordering::SeqCst);
        log_find_miss(stage);
        None
    };
    // Resolved, not added: a 2.7.2.0 data address names another object on other builds (an
    // unresolved read once stuck at `stage=1` for 1200 tries, a black screen).
    let Some(ctx_slot) = er_game_base::game_build::resolve_game_address(
        base + G_GX_DRAW_CONTEXT_RVA,
        "GX_DRAW_CONTEXT_RVA",
    ) else {
        return miss(FIND_STAGE_CTX_NULL);
    };
    let Some(ctx) = read_nn(ctx_slot) else {
        return miss(FIND_STAGE_CTX_NULL);
    };
    let Some(vec_begin) = read_nn(ctx + GXDC_OUTPUT_VEC_BEGIN_OFFSET) else {
        return miss(FIND_STAGE_VEC_NULL);
    };
    let Some(entry0) = read_nn(vec_begin) else {
        return miss(FIND_STAGE_ENTRY_NULL);
    };
    let Some(sc) = read_nn(entry0) else {
        return miss(FIND_STAGE_CANDIDATE_NULL);
    };
    PRESENT_FIND_CANDIDATE.store(sc, Ordering::SeqCst);
    let streak = if PRESENT_FIND_LAST_CANDIDATE.swap(sc, Ordering::SeqCst) == sc {
        PRESENT_FIND_STREAK.fetch_add(1, Ordering::SeqCst) + 1
    } else {
        PRESENT_FIND_STREAK.store(1, Ordering::SeqCst);
        1
    };
    let Some(vt) = (unsafe { safe_read_usize(sc) }) else {
        return miss(FIND_STAGE_VT_UNREADABLE);
    };
    PRESENT_FIND_CANDIDATE_VT.store(vt, Ordering::SeqCst);
    PRESENT_FIND_GOT8.store(
        unsafe { safe_read_usize(vt + PRESENT_VTABLE_INDEX * 8) }.unwrap_or(0),
        Ordering::SeqCst,
    );
    PRESENT_FIND_GOT22.store(
        unsafe { safe_read_usize(vt + PRESENT1_VTABLE_INDEX * 8) }.unwrap_or(0),
        Ordering::SeqCst,
    );
    if swapchain_vtable_matches(sc) {
        PRESENT_FIND_STAGE.store(FIND_STAGE_ACCEPTED_VTABLE, Ordering::SeqCst);
        if PRESENT_ACCEPT_PATH.swap(1, Ordering::SeqCst) == 0 {
            append_autoload_debug(format_args!(
                "present-overlay: FOUND game swapchain 0x{sc:x} via g_GxDrawContext chain (ctx=0x{ctx:x}, exact vtable match)"
            ));
        }
        return Some(sc);
    }
    // Native fallback (wrapped swapchain, or distinct native vtables): module-backed vtable, not the
    // game exe's (that would mean the chain layout is wrong), stable, and QI confirms.
    let Some(vt_module) = image_module_base(vt) else {
        PRESENT_FIND_VT_MODULE_KIND.store(0, Ordering::SeqCst);
        return miss(FIND_STAGE_VT_NOT_MODULE);
    };
    let kind = vt_module_kind(vt_module, base);
    PRESENT_FIND_VT_MODULE_KIND.store(kind, Ordering::SeqCst);
    if kind == 2 {
        return miss(FIND_STAGE_VT_IN_GAME_EXE);
    }
    if streak < PRESENT_QI_STABILITY_TRIES {
        return miss(FIND_STAGE_STABILITY_WAIT);
    }
    if unsafe { qi_confirms_swapchain(sc) } {
        PRESENT_FIND_STAGE.store(FIND_STAGE_ACCEPTED_QI, Ordering::SeqCst);
        if PRESENT_ACCEPT_PATH.swap(2, Ordering::SeqCst) == 0 {
            append_autoload_debug(format_args!(
                "present-overlay: FOUND game swapchain 0x{sc:x} via g_GxDrawContext chain + QI fallback (vt=0x{vt:x} in {}, streak={streak})",
                module_name_of_base(vt_module)
            ));
        }
        return Some(sc);
    }
    miss(FIND_STAGE_QI_REJECTED)
}

/// Throttled, stage-attributed miss line: early tries (1/300/1200), then once every 3600 (~once a
/// minute at frame cadence) so a session-length retry stays visible without flooding the log.
fn log_find_miss(stage: usize) {
    let t = GAME_SWAPCHAIN_FIND_TRIES.load(Ordering::SeqCst);
    if !(t == 1 || t == 300 || t == 1200 || (t > 0 && t.is_multiple_of(3600))) {
        return;
    }
    let candidate = PRESENT_FIND_CANDIDATE.load(Ordering::SeqCst);
    let vt = PRESENT_FIND_CANDIDATE_VT.load(Ordering::SeqCst);
    let got8 = PRESENT_FIND_GOT8.load(Ordering::SeqCst);
    let got22 = PRESENT_FIND_GOT22.load(Ordering::SeqCst);
    let want8 = PRESENT_RESOLVED_ADDR.load(Ordering::SeqCst);
    let want22 = PRESENT1_RESOLVED_ADDR.load(Ordering::SeqCst);
    let streak = PRESENT_FIND_STREAK.load(Ordering::SeqCst);
    let vt_module = image_module_base(vt);
    let module = vt_module.map_or_else(|| "<none>".to_owned(), module_name_of_base);
    append_autoload_debug(format_args!(
        "present-overlay: find miss try={t} stage={stage} candidate=0x{candidate:x} vt=0x{vt:x} vt_module={module} got8=0x{got8:x}/want8=0x{want8:x} got22=0x{got22:x}/want22=0x{want22:x} streak={streak}"
    ));
}

/// A 12-byte `mov rax, imm64; jmp rax` stub that jumps to `target`, in freshly allocated RWX memory.
///
/// The swapped vtable slot is shared by every swapchain under vkd3d-proton, so other overlays
/// (hudhook, used by `er-net-effects` and `er-build-watermark`) resolve `Present` through it and
/// MinHook-patch whatever it points at. Pointed straight at `present_hook`, that patches a Rust
/// prologue: measured 2026-08-29, er-quickload + er-net-effects together died ~300ms after
/// `boot-view: first draw` with `hudhook_render_count=0`, while each alone was fine. The stub's
/// first instruction is position-independent and longer than MinHook's 5 bytes, so the chain
/// relocates cleanly: hudhook detour -> its trampoline -> stub -> `present_hook` -> real Present.
unsafe fn hookable_thunk(target: usize) -> Option<usize> {
    use windows::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc,
    };
    // Never freed: the vtable slot and third-party trampolines point into it for the process life.
    let page = unsafe {
        VirtualAlloc(
            None,
            THUNK_PAGE_BYTES,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_EXECUTE_READWRITE,
        )
    };
    if page.is_null() {
        return None;
    }
    let mut code = [0u8; THUNK_CODE_BYTES];
    code[0] = 0x48; // REX.W
    code[1] = 0xB8; // mov rax, imm64
    code[2..10].copy_from_slice(&(target as u64).to_le_bytes());
    code[10] = 0xFF; // jmp rax
    code[11] = 0xE0;
    // int3 padding: zero bytes decode as `add [rax], al` and would fault somewhere confusing.
    unsafe {
        core::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len());
        core::ptr::write_bytes(
            (page as *mut u8).add(code.len()),
            0xCC,
            THUNK_PAGE_BYTES - code.len(),
        );
    }
    Some(page as usize)
}

/// One page per stub; see [`hookable_thunk`].
const THUNK_PAGE_BYTES: usize = 0x1000;
/// `mov rax, imm64` (10) + `jmp rax` (2).
const THUNK_CODE_BYTES: usize = 12;

/// Point the vtable slot at `slot_addr` to `new_fn`, returning the previous pointer, or `None` if
/// the page could not be made writable. A data-pointer swap, because MinHook's code patch on Wine's
/// dxgi.dll reports MH_OK and never fires.
pub(crate) unsafe fn vtable_swap_slot(slot_addr: usize, new_fn: usize) -> Option<usize> {
    use windows::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
    let slot = slot_addr as *mut usize;
    let mut old_prot = PAGE_PROTECTION_FLAGS(0);
    if unsafe {
        VirtualProtect(
            slot_addr as *const c_void,
            std::mem::size_of::<usize>(),
            PAGE_READWRITE,
            &mut old_prot,
        )
    }
    .is_err()
    {
        return None;
    }
    let old = unsafe { core::ptr::read_volatile(slot) };
    unsafe { core::ptr::write_volatile(slot, new_fn) };
    let mut restored = PAGE_PROTECTION_FLAGS(0);
    let _ = unsafe {
        VirtualProtect(
            slot_addr as *const c_void,
            std::mem::size_of::<usize>(),
            old_prot,
            &mut restored,
        )
    };
    Some(old)
}

/// Per frame: find the game's swapchain and redirect its Present(8)/Present1(22) slots. Latched on
/// success. Also installed for telemetry-only runs, which measure cadence without compositing.
pub(crate) unsafe fn try_install_game_present_hook(base: usize) {
    if (!portrait_overlay_enabled()
        && !crate::save_override_telemetry_only()
        && !crate::measure_no_composite())
        || crate::renderdoc_active()
        || PRESENT_HOOK_INSTALLED.load(Ordering::SeqCst) == 0
        || GAME_PRESENT_HOOKED.load(Ordering::SeqCst) != 0
    {
        return;
    }
    // No retry cap: the find is four safe reads, and the chain can populate late.
    let tries = GAME_SWAPCHAIN_FIND_TRIES.fetch_add(1, Ordering::SeqCst) + 1;
    let sc = match unsafe { find_game_swapchain(base) } {
        Some(s) => s,
        None => return,
    };
    let vt = match unsafe { safe_read_usize(sc) } {
        Some(v) => v,
        None => return,
    };
    let present8 = unsafe { safe_read_usize(vt + PRESENT_VTABLE_INDEX * 8) }.unwrap_or(0);
    let present22 = unsafe { safe_read_usize(vt + PRESENT1_VTABLE_INDEX * 8) }.unwrap_or(0);
    if present8 <= 0x10000 || present22 <= 0x10000 {
        return;
    }
    if GAME_PRESENT_HOOKED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    GAME_SWAPCHAIN.store(sc, Ordering::SeqCst);
    GAME_BASE.store(base, Ordering::SeqCst);
    // Originals before the swap (the detours tail-call them). The slots are 8-byte aligned, so a
    // concurrent render-thread read sees old or new, never torn.
    PRESENT_ORIG.store(present8, Ordering::SeqCst);
    PRESENT1_ORIG.store(present22, Ordering::SeqCst);
    let slot8 = vt + PRESENT_VTABLE_INDEX * 8;
    let slot22 = vt + PRESENT1_VTABLE_INDEX * 8;
    // Thunks, never Rust bodies (see `hookable_thunk`); without a thunk, publish nothing.
    let (Some(thunk8), Some(thunk22)) = (
        unsafe { hookable_thunk(present_hook as *const () as usize) },
        unsafe { hookable_thunk(present1_hook as *const () as usize) },
    ) else {
        append_autoload_debug(format_args!(
            "present-overlay: SKIPPED VMT-swap -- could not allocate a hookable thunk; refusing to put a \
             Rust function body in the DXVK-shared vtable where another overlay's MinHook would patch it"
        ));
        return;
    };
    let swap8 = unsafe { vtable_swap_slot(slot8, thunk8) }.is_some();
    let swap22 = unsafe { vtable_swap_slot(slot22, thunk22) }.is_some();
    // Read back: readback=true with no later "FIRED" line means the game presents elsewhere.
    let now8 = unsafe { safe_read_usize(slot8) }.unwrap_or(0);
    let now22 = unsafe { safe_read_usize(slot22) }.unwrap_or(0);
    append_autoload_debug(format_args!(
        "present-overlay: VMT-swap game swapchain 0x{sc:x} (tries={tries}) Present8=0x{present8:x} Present1_22=0x{present22:x} slot8@0x{slot8:x} swap={swap8} readback={} slot22@0x{slot22:x} swap={swap22} readback={}",
        now8 == thunk8,
        now22 == thunk22,
    ));
}
