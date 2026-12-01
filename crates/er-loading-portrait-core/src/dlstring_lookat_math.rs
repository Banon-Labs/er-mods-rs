use crate::prelude::*;

/// # Safety
///
/// `s` is an untrusted `DLString<char>` header address, read only through `safe_read_*`; a bad
/// one yields the sentinel. The result is an address that may already dangle: feed it only to
/// the fault-tolerant readers, never dereference it.
pub unsafe fn read_native_dlstring_ascii_ptr(s: usize) -> usize {
    if s == 0 || s == TITLE_OWNER_SCAN_START_ADDRESS {
        return TITLE_OWNER_SCAN_START_ADDRESS;
    }
    let capacity = unsafe { safe_read_usize(s + 0x20) }.unwrap_or(0);
    if capacity <= 0xf {
        s + 0x8
    } else {
        unsafe { safe_read_usize(s + 0x8) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
    }
}

/// # Safety
///
/// No precondition on the address: every read goes through `safe_read_*`, so 0 or unmapped
/// memory returns the empty result. A successful read is only a sample of bytes that were mapped
/// at that instant. The scan stops at 96 bytes, the first NUL or the first unreadable byte.
pub unsafe fn bounded_ascii_contains(ptr: usize, needle: &[u8]) -> bool {
    if ptr == 0 || ptr == TITLE_OWNER_SCAN_START_ADDRESS || needle.is_empty() {
        return false;
    }
    let mut window = [0u8; 32];
    let mut n = 0usize;
    for i in 0..96usize {
        let Some(b) = (unsafe { safe_read_u8(ptr + i) }) else {
            break;
        };
        if b == 0 {
            break;
        }
        if n < window.len() {
            window[n] = b.to_ascii_lowercase();
            n += 1;
        } else {
            window.rotate_left(1);
            window[window.len() - 1] = b.to_ascii_lowercase();
        }
        let hay = &window[..n.min(window.len())];
        if hay.windows(needle.len()).any(|w| w == needle) {
            return true;
        }
    }
    false
}

/// # Safety
///
/// Same contract as [`bounded_ascii_contains`]. The copy stops at `out.len()`, 80 bytes, the
/// first NUL or the first unreadable byte.
pub unsafe fn copy_ascii_preview(ptr: usize, out: &mut [u8]) -> usize {
    if ptr == 0 || ptr == TITLE_OWNER_SCAN_START_ADDRESS || out.is_empty() {
        return 0;
    }
    let mut n = 0usize;
    while n + 1 < out.len() && n < 80 {
        let Some(b) = (unsafe { safe_read_u8(ptr + n) }) else {
            break;
        };
        if b == 0 {
            break;
        }
        out[n] = if b.is_ascii_graphic() || b == b' ' {
            b
        } else {
            b'?'
        };
        n += 1;
    }
    n
}

/// # Safety
///
/// Writes into the game's heap with an unguarded `write_volatile`. The caller guarantees:
///
/// * `s` is a live `DLString<char>` (layout `+0x8` data, `+0x18` length, `+0x20` capacity; only
///   the capacity read is guarded);
/// * the game does not read or write the string during the call: there is no lock, and the
///   length at `+0x18` is written after the bytes, so a racing reader can see a torn value.
///
/// Capacity and ASCII are checked here. A non-`DLString` address is memory corruption.
pub unsafe fn rewrite_native_dlstring_ascii(s: usize, value: &str) -> Option<usize> {
    if s == 0 || s == TITLE_OWNER_SCAN_START_ADDRESS || !value.is_ascii() {
        return None;
    }
    let len = value.len();
    let capacity = unsafe { safe_read_usize(s + 0x20) }?;
    if capacity < len {
        return None;
    }
    let dst = if capacity <= 0xf {
        s + 0x8
    } else {
        unsafe { safe_read_usize(s + 0x8) }?
    };
    if dst == 0 || dst == TITLE_OWNER_SCAN_START_ADDRESS {
        return None;
    }
    for (idx, byte) in value.as_bytes().iter().copied().enumerate() {
        unsafe { ((dst + idx) as *mut u8).write_volatile(byte) };
    }
    unsafe { ((dst + len) as *mut u8).write_volatile(0) };
    unsafe { ((s + 0x18) as *mut usize).write_volatile(len) };
    Some(dst)
}

unsafe fn sample_now_loading_helper(this: usize) {
    if this == 0 || this == TITLE_OWNER_SCAN_START_ADDRESS {
        return;
    }
    NOW_LOADING_HELPER_LAST_THIS.store(this, Ordering::SeqCst);
    NOW_LOADING_HELPER_LAST_MENU_INDEX.store(
        unsafe { safe_read_usize(this + 0xd0) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS),
        Ordering::SeqCst,
    );
    NOW_LOADING_HELPER_LAST_REPLACE_TEX_INFO.store(
        unsafe { safe_read_usize(this + 0xd8) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS),
        Ordering::SeqCst,
    );
    NOW_LOADING_HELPER_LAST_REQUESTED_REPLACE_TEX_INFO.store(
        unsafe { safe_read_usize(this + 0xe0) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS),
        Ordering::SeqCst,
    );
    let request_done = unsafe { safe_read_u8(this + 0xec) }.unwrap_or(0) as usize;
    let load_done = unsafe { safe_read_u8(this + 0xed) }.unwrap_or(0) as usize;
    NOW_LOADING_HELPER_LAST_FLAGS.store(request_done | (load_done << 8), Ordering::SeqCst);
}

/// # Safety
///
/// MinHook detour over the `CSNowLoadingHelperImp` constructor; only the patched call site may
/// enter it. `NOW_LOADING_HELPER_CTOR_ORIG` must hold this detour's trampoline.
pub unsafe extern "system" fn now_loading_helper_ctor_hook(this: usize) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = NOW_LOADING_HELPER_CTOR_ORIG.load(Ordering::SeqCst);
    let ret = if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let original: unsafe extern "system" fn(usize) -> usize =
            unsafe { std::mem::transmute(orig) };
        unsafe { original(this) }
    } else {
        this
    };
    let hits = NOW_LOADING_HELPER_CTOR_HITS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        + OWN_STEPPER_CALL_INC;
    unsafe { sample_now_loading_helper(ret) };
    if hits <= 4 {
        append_autoload_debug(format_args!(
            "title-cover-part-b: observed CSNowLoadingHelperImp ctor this=0x{ret:x} hits={hits}; now-loading surface candidate for custom masquerade"
        ));
    }
    ret
}

/// # Safety
///
/// MinHook detour over `CSNowLoadingHelperImp::Update`; only the patched call site may enter it.
/// `NOW_LOADING_HELPER_UPDATE_ORIG` must hold this detour's trampoline.
pub unsafe extern "system" fn now_loading_helper_update_hook(this: usize, time: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = NOW_LOADING_HELPER_UPDATE_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let original: unsafe extern "system" fn(usize, usize) =
            unsafe { std::mem::transmute(orig) };
        unsafe { original(this, time) };
    }
    let hits = NOW_LOADING_HELPER_UPDATE_HITS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        + OWN_STEPPER_CALL_INC;
    unsafe { sample_now_loading_helper(this) };
    if hits <= 8 || hits.is_power_of_two() {
        append_autoload_debug(format_args!(
            "title-cover-part-b: observed CSNowLoadingHelperImp update this=0x{this:x} hits={hits} menu_index=0x{:x} replace=0x{:x} requested=0x{:x} flags=0x{:x}",
            NOW_LOADING_HELPER_LAST_MENU_INDEX.load(Ordering::SeqCst),
            NOW_LOADING_HELPER_LAST_REPLACE_TEX_INFO.load(Ordering::SeqCst),
            NOW_LOADING_HELPER_LAST_REQUESTED_REPLACE_TEX_INFO.load(Ordering::SeqCst),
            NOW_LOADING_HELPER_LAST_FLAGS.load(Ordering::SeqCst),
        ));
    }
}

unsafe fn loading_screen_progress_permille(data: usize) -> usize {
    if data == 0 || data == TITLE_OWNER_SCAN_START_ADDRESS {
        return 0;
    }
    let active_idx =
        unsafe { safe_read_i32(data + LOADING_SCREEN_DATA_ACTIVE_INDEX_OFFSET) }.unwrap_or(-1);
    if active_idx < 0 {
        return 0;
    }
    let start =
        unsafe { safe_read_f32(data + LOADING_SCREEN_DATA_START_PROGRESS_OFFSET) }.unwrap_or(0.0);
    let target =
        unsafe { safe_read_f32(data + LOADING_SCREEN_DATA_TARGET_PROGRESS_OFFSET) }.unwrap_or(0.0);
    let duration =
        unsafe { safe_read_f32(data + LOADING_SCREEN_DATA_INTERP_DURATION_OFFSET) }.unwrap_or(0.0);
    let elapsed =
        unsafe { safe_read_f32(data + LOADING_SCREEN_DATA_INTERP_ELAPSED_OFFSET) }.unwrap_or(0.0);
    let progress = if duration <= 0.0 {
        start
    } else if duration < elapsed {
        target
    } else {
        (target - start) * (elapsed / duration) + start
    };
    (progress.clamp(0.0, 1.0) * 1000.0).round() as usize
}

unsafe fn sample_loading_screen_bar(this: usize) {
    if this == 0 || this == TITLE_OWNER_SCAN_START_ADDRESS {
        return;
    }
    LOADING_SCREEN_LAST_THIS.store(this, Ordering::SeqCst);
    let data = unsafe { safe_read_usize(this + LOADING_SCREEN_DATA_OFFSET) }
        .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    LOADING_SCREEN_LAST_DATA.store(data, Ordering::SeqCst);
    let enabled =
        unsafe { safe_read_u8(this + LOADING_SCREEN_GAUGE_ENABLED_OFFSET) }.unwrap_or(0) as usize;
    LOADING_SCREEN_BAR_ENABLED.store(enabled, Ordering::SeqCst);
    let component = this + LOADING_SCREEN_GAUGE_COMPONENT_OFFSET;
    let current = unsafe { safe_read_i32(component + MENU_FRAME_COMPONENT_CURRENT_FRAME_OFFSET) }
        .unwrap_or(0)
        .max(0) as usize;
    let max = unsafe { safe_read_i32(component + MENU_FRAME_COMPONENT_MAX_FRAME_OFFSET) }
        .unwrap_or(0)
        .max(0) as usize;
    LOADING_SCREEN_BAR_CURRENT_FRAME.store(current, Ordering::SeqCst);
    LOADING_SCREEN_BAR_MAX_FRAME.store(max, Ordering::SeqCst);
    let progress_pm = unsafe { loading_screen_progress_permille(data) };
    LOADING_SCREEN_BAR_PROGRESS_PERMILLE.store(progress_pm, Ordering::SeqCst);
    let finish_sent =
        unsafe { safe_read_u8(this + LOADING_SCREEN_FINISH_SENT_OFFSET) }.unwrap_or(0) as usize;
    let prev_finish_sent = LOADING_SCREEN_CLOSE_SENT.swap(finish_sent, Ordering::SeqCst);
    if enabled != 0 && max != 0 && current >= max {
        let hits = LOADING_SCREEN_BAR_FINAL_HITS.fetch_add(1, Ordering::SeqCst) + 1;
        if hits <= 4 || hits.is_power_of_two() {
            append_autoload_debug(format_args!(
                "loading-bar: native Gauge_3 reached terminal frame {current}/{max} (progress={} permille, this=0x{this:x})",
                progress_pm
            ));
        }
    }
    if finish_sent != 0 && prev_finish_sent == 0 {
        let now_ms = crate::boot_view_epoch_ms().max(1) as usize;
        let hits = LOADING_SCREEN_CLOSE_SENT_HITS.fetch_add(1, Ordering::SeqCst) + 1;
        // Completed vs merely closed: a plate finishing at frame 1/500 is a screen going away
        // (return-to-title teardown), at 500/500 a loaded world. Counted now because the next
        // screen's Update overwrites LOADING_SCREEN_BAR_CURRENT_FRAME a frame later.
        let completed = if crate::native_loading_progress::count_completed_close(0, current, max)
            != 0
        {
            er_telemetry_core::counters::LOADING_SCREEN_COMPLETED_CLOSE_HITS
                .fetch_add(1, Ordering::SeqCst)
                + 1
        } else {
            er_telemetry_core::counters::LOADING_SCREEN_COMPLETED_CLOSE_HITS.load(Ordering::SeqCst)
        };
        let _ = LOADING_SCREEN_CLOSE_SENT_FIRST_MS.compare_exchange(
            0,
            now_ms,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        append_autoload_debug(format_args!(
            "loading-bar: native LoadingScreen finish/result sent (hits={hits}, completed={completed}, frame={current}/{max}, progress={progress_pm}permille, this=0x{this:x}, now_ms={now_ms})"
        ));
    }
}

/// # Safety
///
/// MinHook detour over `CS::LoadingScreen::Update`; only the patched call site may enter it.
/// `LOADING_SCREEN_UPDATE_ORIG` must hold this detour's trampoline.
pub unsafe extern "system" fn loading_screen_update_hook(this: usize, dt: f32, param3: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = LOADING_SCREEN_UPDATE_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let original: unsafe extern "system" fn(usize, f32, usize) =
            unsafe { std::mem::transmute(orig) };
        unsafe { original(this, dt, param3) };
    }
    let now_ms = crate::boot_view_epoch_ms().max(1) as usize;
    LOADING_SCREEN_UPDATE_LAST_MS.store(now_ms, Ordering::SeqCst);
    let hits = LOADING_SCREEN_UPDATE_HITS.fetch_add(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        + OWN_STEPPER_CALL_INC;
    unsafe { sample_loading_screen_bar(this) };
    if hits <= 8 || hits.is_power_of_two() {
        append_autoload_debug(format_args!(
            "loading-bar: observed CS::LoadingScreen update this=0x{this:x} hits={hits} enabled={} frame={}/{} progress={}permille",
            LOADING_SCREEN_BAR_ENABLED.load(Ordering::SeqCst),
            LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst),
            LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst),
            LOADING_SCREEN_BAR_PROGRESS_PERMILLE.load(Ordering::SeqCst),
        ));
    }
}

/// Is `this` the clip the game's own loading screen plays its authored fade-out on?
///
/// The hooked Scaleform goto wrapper is reached by every menu, so the argument is the only thing
/// that says who called. Both conditions are needed:
///
///   * `LOADING_SCREEN_UPDATE_LAST_MS != 0`: the screen has ticked since the cover was armed.
///     `boot_view_reset_native_loading_semaphores` zeroes it on every rearm, so a freed (and
///     possibly reused) pointer from the previous load never matches.
///   * `this == LOADING_SCREEN_LAST_THIS + LOADING_SCREEN_FADEOUT_CLIP_OFFSET`: see that
///     constant's doc for the derivation from the 23-byte fade-out thunk.
fn loading_screen_owns_fadeout_clip(this: usize) -> bool {
    if LOADING_SCREEN_UPDATE_LAST_MS.load(Ordering::SeqCst) == 0 {
        return false;
    }
    let screen = LOADING_SCREEN_LAST_THIS.load(Ordering::SeqCst);
    if screen == 0 || screen == TITLE_OWNER_SCAN_START_ADDRESS {
        return false;
    }
    this == screen + LOADING_SCREEN_FADEOUT_CLIP_OFFSET
}

/// Count a "fadeout" label that belonged to some other movie, and say so once per power of two.
///
/// Not errors (the pause menu really fades out); logged so a discarded observation is not
/// mistaken for a dead hook.
fn stamp_foreign_gfx_fadeout(this: usize, label: usize) {
    let hits = LOADING_SCREEN_GFX_FADEOUT_FOREIGN_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    if hits <= 4 || hits.is_power_of_two() {
        append_autoload_debug(format_args!(
            "loading-bar: ignored a Scaleform FadeOut label from another movie (foreign_hits={hits}, this=0x{this:x}, label=0x{label:x}, loading_screen_this=0x{:x}, its_fade_clip=0x{:x}, ls_update_last_ms={}); only the loading screen's own clip may hold the cover open",
            LOADING_SCREEN_LAST_THIS.load(Ordering::SeqCst),
            LOADING_SCREEN_LAST_THIS
                .load(Ordering::SeqCst)
                .wrapping_add(LOADING_SCREEN_FADEOUT_CLIP_OFFSET),
            LOADING_SCREEN_UPDATE_LAST_MS.load(Ordering::SeqCst),
        ));
    }
}

/// Stamp one Scaleform fade-out observation. `source` names which hook saw it -- `label-goto` (the
/// timeline label detour) or `knowledge-method` (the loading screen's own GFx fade-out method) --
/// and `this` is the movie instance the stamp came from.
///
/// Only the loading screen's own clip reaches here: 98 of the 106 vanilla menu `.gfx` files carry
/// a "fadeout" label, and on run br-20260905-221201-969c all 129 unfiltered stamps were foreign
/// and held the cover ~15s past a playable world.
///
/// Stamps after `BOOT_VIEW_STOPPED` are logged without the rate limit: they are rare once the
/// cover has released, and the power-of-two limit had hidden all 12 of them in run
/// br-20260822-184123-fa3d.
fn stamp_loading_gfx_fadeout(source: &str, this: usize, label: usize) {
    let now_ms = crate::boot_view_epoch_ms().max(1) as usize;
    let hits = LOADING_SCREEN_GFX_FADEOUT_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    LOADING_SCREEN_GFX_FADEOUT_LAST_MS.store(now_ms, Ordering::SeqCst);
    let first = LOADING_SCREEN_GFX_FADEOUT_FIRST_MS.load(Ordering::SeqCst);
    if first == 0 {
        let _ = LOADING_SCREEN_GFX_FADEOUT_FIRST_MS.compare_exchange(
            0,
            now_ms,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
    let after_cover_stop =
        er_telemetry_core::counters::BOOT_VIEW_STOPPED.load(Ordering::SeqCst) != 0;
    if after_cover_stop || hits <= 8 || hits.is_power_of_two() {
        append_autoload_debug(format_args!(
            "loading-bar: observed Scaleform FadeOut label via {source} (hits={hits}, this=0x{this:x}, label=0x{label:x}, now_ms={now_ms}, close_hits={}, after_cover_stop={}, cover_stop_ms={})",
            LOADING_SCREEN_CLOSE_SENT_HITS.load(Ordering::SeqCst),
            after_cover_stop as u8,
            er_telemetry_core::counters::BOOT_VIEW_STOP_MS.load(Ordering::SeqCst),
        ));
    }
}

/// # Safety
///
/// MinHook detour over the Scaleform label-goto; only the patched call site may enter it.
/// `SCALEFORM_LABEL_GOTO_ORIG` must hold this detour's trampoline. `label` is read only through
/// the fault-guarded scan.
pub unsafe extern "system" fn scaleform_label_goto_hook(this: usize, label: usize) {
    if unsafe { bounded_ascii_contains(label, b"fadeout") } {
        if loading_screen_owns_fadeout_clip(this) {
            stamp_loading_gfx_fadeout("label-goto", this, label);
        } else {
            stamp_foreign_gfx_fadeout(this, label);
        }
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = SCALEFORM_LABEL_GOTO_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let original: unsafe extern "system" fn(usize, usize) =
            unsafe { std::mem::transmute(orig) };
        unsafe { original(this, label) };
    }
}

/// # Safety
///
/// MinHook detour over the loading-screen GFx fade-out method; only the patched call site may
/// enter it. `LOADING_SCREEN_GFX_FADEOUT_ORIG` must hold this detour's trampoline.
pub unsafe extern "system" fn loading_screen_gfx_fadeout_hook(this: usize) {
    // The thunk opens with `mov 0x8(%rcx),%rcx`: `this` is the functor that captured the screen,
    // the screen is at +8. Resolving the clip makes `this=` match the label-goto stamp; a failed
    // read falls back to the raw pointer.
    let clip = unsafe { safe_read_usize(this + 0x8) }
        .filter(|screen| *screen != 0 && *screen != TITLE_OWNER_SCAN_START_ADDRESS)
        .map(|screen| screen + LOADING_SCREEN_FADEOUT_CLIP_OFFSET)
        .unwrap_or(this);
    stamp_loading_gfx_fadeout("knowledge-method", clip, 0);
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let orig = LOADING_SCREEN_GFX_FADEOUT_ORIG.load(Ordering::SeqCst);
    if orig != null && orig != HOOK_ORIGINAL_UNSET {
        let original: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(orig) };
        unsafe { original(this) };
    }
}

// The five loading-screen observer detours, each installed and latched on its own.
//
// The loading bar and the cover's release predicate are built from them, so one refused address
// must cost one observer, never the batch:
//
//   * a hook that cannot install logs once and leaves the others alone;
//   * a latched hook is never re-created, so `MH_ERROR_ALREADY_CREATED` against ourselves cannot
//     happen;
//   * a status that is a property of the image (build gate refusal, non-executable bytes, missing
//     target) is terminal on its first pass;
//   * only `MH_ERROR_NOT_INITIALIZED` and `MH_ERROR_MEMORY_ALLOC` are retried, bounded by
//     `OBSERVER_INSTALL_MAX_PASSES`, so the callers' poll loop terminates.
//
// The detours stay bare `MhHook`: `UnionFn` is `extern "system" fn(usize, usize, usize, usize)`
// and `loading_screen_update_hook` takes `dt: f32` in XMM1, which the union dispatcher would drop.

/// How many observer detours the installer manages.
const OBSERVER_HOOK_COUNT: usize = 5;

/// Ceiling on installer re-entries while any hook is still retryable. Callers poll every
/// ~50-80ms, so without it the installer would run for the life of the process.
const OBSERVER_INSTALL_MAX_PASSES: usize = 8;

/// Never attempted, or attempted and left retryable. The aggregate latch stays here while any
/// observer is, which keeps the callers polling.
pub const OBSERVER_HOOK_NOT_ATTEMPTED: usize = 0;
/// Created, enabled and applied: a 0 hit count now means the game never called it.
pub const OBSERVER_HOOK_INSTALLED: usize = 1;
/// Terminal failure; not retried in this process.
pub const OBSERVER_HOOK_PERMANENTLY_REFUSED: usize = 2;
/// Created and queue-enabled, waiting on a successful `MH_ApplyQueued`. MinHook keeps the queue
/// flag across a failed apply, so the retry is another apply, never another create.
pub const OBSERVER_HOOK_QUEUED_PENDING_APPLY: usize = 3;

static NOW_LOADING_OBSERVER_PASSES: AtomicUsize = AtomicUsize::new(0);

struct ObserverHook {
    /// Names this hook in every log line and in the `game_rva_named` refusal.
    what: &'static str,
    /// The 2.7.2.0 RVA, unresolved: `MhHook::new` owns the build and detour-allowlist check.
    rva: u32,
    detour: *mut c_void,
    orig: &'static AtomicUsize,
    /// One of the `OBSERVER_HOOK_*` values.
    state: &'static AtomicUsize,
}

/// The five observers, in install order. Each has its own latch, so
/// `LOADING_SCREEN_GFX_FADEOUT_HOOK_INSTALLED` describes only the GFx fade-out hook.
fn observer_hooks() -> [ObserverHook; OBSERVER_HOOK_COUNT] {
    [
        ObserverHook {
            what: "now-loading ctor",
            rva: NOW_LOADING_HELPER_CTOR_RVA as u32,
            detour: now_loading_helper_ctor_hook as *mut c_void,
            orig: &NOW_LOADING_HELPER_CTOR_ORIG,
            state: &NOW_LOADING_HELPER_CTOR_HOOK_INSTALLED,
        },
        ObserverHook {
            what: "now-loading update",
            rva: NOW_LOADING_HELPER_UPDATE_RVA as u32,
            detour: now_loading_helper_update_hook as *mut c_void,
            orig: &NOW_LOADING_HELPER_UPDATE_ORIG,
            state: &NOW_LOADING_HELPER_UPDATE_HOOK_INSTALLED,
        },
        ObserverHook {
            what: "CS::LoadingScreen update",
            rva: LOADING_SCREEN_UPDATE_RVA as u32,
            detour: loading_screen_update_hook as *mut c_void,
            orig: &LOADING_SCREEN_UPDATE_ORIG,
            state: &LOADING_SCREEN_UPDATE_HOOK_INSTALLED,
        },
        ObserverHook {
            what: "Scaleform label goto",
            rva: SCALEFORM_LABEL_GOTO_RVA as u32,
            detour: scaleform_label_goto_hook as *mut c_void,
            orig: &SCALEFORM_LABEL_GOTO_ORIG,
            state: &SCALEFORM_LABEL_GOTO_HOOK_INSTALLED,
        },
        ObserverHook {
            what: "KnowledgeLoadingScreen GFx FadeOut",
            rva: LOADING_SCREEN_GFX_FADEOUT_RVA as u32,
            detour: loading_screen_gfx_fadeout_hook as *mut c_void,
            orig: &LOADING_SCREEN_GFX_FADEOUT_ORIG,
            state: &LOADING_SCREEN_GFX_FADEOUT_HOOK_INSTALLED,
        },
    ]
}

/// Whether `status` could answer differently on a later pass: only MinHook's own transient states
/// can. Every other status is a statement about the address.
fn observer_status_is_retryable(status: MH_STATUS) -> bool {
    matches!(
        status,
        MH_STATUS::MH_ERROR_NOT_INITIALIZED | MH_STATUS::MH_ERROR_MEMORY_ALLOC
    )
}

fn observer_state_word(state: usize) -> &'static str {
    match state {
        OBSERVER_HOOK_INSTALLED => "installed",
        OBSERVER_HOOK_PERMANENTLY_REFUSED => "REFUSED",
        OBSERVER_HOOK_QUEUED_PENDING_APPLY => "queued",
        _ => "not-attempted",
    }
}

/// Retire every still-retryable observer once the budget is spent, so the aggregate latch leaves
/// `OBSERVER_HOOK_NOT_ATTEMPTED` and the callers stop polling.
fn retire_remaining_observer_hooks(hooks: &[ObserverHook], reason: &str) {
    for hook in hooks {
        let state = hook.state.load(Ordering::SeqCst);
        if state == OBSERVER_HOOK_INSTALLED || state == OBSERVER_HOOK_PERMANENTLY_REFUSED {
            continue;
        }
        hook.state
            .store(OBSERVER_HOOK_PERMANENTLY_REFUSED, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "loading-bar: GIVING UP on the {} observer after {OBSERVER_INSTALL_MAX_PASSES} passes -- {reason}; it will not be retried again in this process",
            hook.what
        ));
    }
}

/// Latch the aggregate once every observer is terminal, and log each one's state once.
fn latch_observer_terminal_state(hooks: &[ObserverHook], pass: usize) {
    let mut installed = 0usize;
    let mut terminal = 0usize;
    let mut summary = String::new();
    for hook in hooks {
        let state = hook.state.load(Ordering::SeqCst);
        match state {
            OBSERVER_HOOK_INSTALLED => {
                installed += 1;
                terminal += 1;
            }
            OBSERVER_HOOK_PERMANENTLY_REFUSED => terminal += 1,
            _ => {}
        }
        let _ = write!(summary, "{}={} ", hook.what, observer_state_word(state));
    }
    if terminal != hooks.len() {
        return;
    }
    NOW_LOADING_HELPER_HOOKS_INSTALLED.store(
        if installed > 0 {
            OBSERVER_HOOK_INSTALLED
        } else {
            OBSERVER_HOOK_PERMANENTLY_REFUSED
        },
        Ordering::SeqCst,
    );
    append_autoload_debug(format_args!(
        "title-cover-part-b: loading-screen observers settled after {pass} pass(es), {installed}/{} live :: {summary}(REFUSED = no verified detour target on this build; the live observers are unaffected); observe-only",
        hooks.len()
    ));
}

/// Install the five loading-screen observer detours, each independently and at most once. The
/// latch lives here, so any caller may call it repeatedly.
pub fn install_now_loading_helper_observer_hooks() {
    if NOW_LOADING_HELPER_HOOKS_INSTALLED.load(Ordering::SeqCst) != OBSERVER_HOOK_NOT_ATTEMPTED {
        return;
    }
    let hooks = observer_hooks();
    let pass = NOW_LOADING_OBSERVER_PASSES.fetch_add(1, Ordering::SeqCst) + 1;
    let final_pass = pass >= OBSERVER_INSTALL_MAX_PASSES;
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "title-cover-part-b: now-loading observer MH_Initialize failed: {status:?} (pass {pass}/{OBSERVER_INSTALL_MAX_PASSES})"
            ));
            if final_pass {
                retire_remaining_observer_hooks(&hooks, "MH_Initialize never succeeded");
                latch_observer_terminal_state(&hooks, pass);
            }
            return;
        }
    }
    let mut queued = 0usize;
    for hook in &hooks {
        match hook.state.load(Ordering::SeqCst) {
            OBSERVER_HOOK_INSTALLED | OBSERVER_HOOK_PERMANENTLY_REFUSED => continue,
            // An earlier pass's apply failed; the retry is the apply below.
            OBSERVER_HOOK_QUEUED_PENDING_APPLY => {
                queued += 1;
                continue;
            }
            _ => {}
        }
        let rva = hook.rva;
        // `MhHook::new` owns the build and detour-allowlist check; its `Err(status)` arm below
        // latches the refusal. This lookup only adds the module base.
        let address = match game_rva_for_hook(rva) {
            Ok(address) => address,
            Err(reason) => {
                hook.state
                    .store(OBSERVER_HOOK_PERMANENTLY_REFUSED, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "loading-bar: REFUSED the {} observer -- rva 0x{rva:x}: {reason}; the other observers are unaffected and this one will not be retried",
                    hook.what
                ));
                continue;
            }
        };
        match unsafe { MhHook::new(address as *mut c_void, hook.detour) } {
            Ok(handle) => {
                hook.orig
                    .store(handle.trampoline() as usize, Ordering::SeqCst);
                match unsafe { handle.queue_enable() } {
                    Ok(()) => {
                        hook.state
                            .store(OBSERVER_HOOK_QUEUED_PENDING_APPLY, Ordering::SeqCst);
                        queued += 1;
                    }
                    Err(status) => {
                        // Failing on a hook MinHook just created is not transient.
                        hook.state
                            .store(OBSERVER_HOOK_PERMANENTLY_REFUSED, Ordering::SeqCst);
                        append_autoload_debug(format_args!(
                            "loading-bar: {} observer queue_enable failed: {status:?}; the detour was created but is not armed and will not be retried",
                            hook.what
                        ));
                    }
                }
                // Dropping the handle does not uninstall: `MhHook` has no `Drop`, and nothing in
                // the workspace calls `MH_RemoveHook`, so idempotency comes from the latch.
            }
            Err(MH_STATUS::MH_ERROR_ALREADY_CREATED) => {
                // With our trampoline recorded the detour is ours and live. With it unset another
                // owner holds MinHook's one detour for this address, and ours can never fire.
                let owned = hook.orig.load(Ordering::SeqCst) != HOOK_ORIGINAL_UNSET;
                hook.state.store(
                    if owned {
                        OBSERVER_HOOK_INSTALLED
                    } else {
                        OBSERVER_HOOK_PERMANENTLY_REFUSED
                    },
                    Ordering::SeqCst,
                );
                append_autoload_debug(format_args!(
                    "loading-bar: {} observer address 0x{address:x} was already hooked; owned_by_us={owned} -- {}",
                    hook.what,
                    if owned {
                        "latched as installed, not re-created"
                    } else {
                        "another owner holds the single MinHook slot, so this observer can never fire; not retried"
                    }
                ));
            }
            Err(status) => {
                let retryable = observer_status_is_retryable(status) && !final_pass;
                if !retryable {
                    hook.state
                        .store(OBSERVER_HOOK_PERMANENTLY_REFUSED, Ordering::SeqCst);
                }
                append_autoload_debug(format_args!(
                    "loading-bar: {} observer hook failed: {status:?} (pass {pass}/{OBSERVER_INSTALL_MAX_PASSES}); {}",
                    hook.what,
                    if retryable {
                        "transient MinHook state, will retry"
                    } else {
                        "terminal for this observer; the others are unaffected"
                    }
                ));
            }
        }
    }
    if queued > 0 {
        match unsafe { MH_ApplyQueued() } {
            MH_STATUS::MH_OK => {
                for hook in &hooks {
                    if hook.state.load(Ordering::SeqCst) == OBSERVER_HOOK_QUEUED_PENDING_APPLY {
                        hook.state.store(OBSERVER_HOOK_INSTALLED, Ordering::SeqCst);
                    }
                }
            }
            status => append_autoload_debug(format_args!(
                "title-cover-part-b: now-loading observer MH_ApplyQueued failed: {status:?} ({queued} queued, pass {pass}/{OBSERVER_INSTALL_MAX_PASSES})"
            )),
        }
    }
    if final_pass {
        retire_remaining_observer_hooks(
            &hooks,
            "its install never completed inside the retry budget",
        );
    }
    latch_observer_terminal_state(&hooks, pass);
}

/// # Safety
///
/// Same contract as [`bounded_ascii_contains`]. The UTF-16 scan stops at 128 units, the first
/// NUL or the first unreadable unit.
pub unsafe fn wide_ascii_contains_ci(ptr: usize, needle: &[u8]) -> bool {
    if ptr == 0 || ptr == TITLE_OWNER_SCAN_START_ADDRESS || needle.is_empty() {
        return false;
    }
    let mut hay = [0u8; 128];
    let mut n = 0usize;
    while n < hay.len() {
        let Some(ch) = (unsafe { safe_read_u16(ptr + n * core::mem::size_of::<u16>()) }) else {
            break;
        };
        if ch == 0 {
            break;
        }
        hay[n] = if ch <= 0x7f {
            (ch as u8).to_ascii_lowercase()
        } else {
            b'?'
        };
        n += 1;
    }
    hay[..n].windows(needle.len()).any(|w| w == needle)
}

/// # Safety
///
/// Same contract as [`bounded_ascii_contains`]. The copy stops at `out.len()` or 96 units.
pub unsafe fn copy_wide_ascii_preview(ptr: usize, out: &mut [u8]) -> usize {
    if ptr == 0 || ptr == TITLE_OWNER_SCAN_START_ADDRESS || out.is_empty() {
        return 0;
    }
    let mut n = 0usize;
    while n + 1 < out.len() && n < 96 {
        let Some(ch) = (unsafe { safe_read_u16(ptr + n * core::mem::size_of::<u16>()) }) else {
            break;
        };
        if ch == 0 {
            break;
        }
        out[n] = if (0x20..=0x7e).contains(&ch) {
            ch as u8
        } else {
            b'?'
        };
        n += 1;
    }
    n
}

/// Read an incoming `DLString<wchar_t>` (the producer's symbol arg) into a `Vec<u16>` (no trailing
/// NUL) plus its encodingType byte. SSO-aware: the data is a heap pointer at `+0x8` when capacity
/// `> 7`, otherwise inline at `+0x8`.
#[expect(
    dead_code,
    reason = "Reverse-engineered DLString<wchar_t> SSO layout reader. Its caller (the now-loading \
              symbol producer hook) was retired when the loading text moved to `stats_loading_text`; \
              the decoded offsets are the record of that layout and are still the reference for any \
              future wide-DLString read."
)]
unsafe fn read_dlstring_u16(s: usize) -> Option<(Vec<u16>, u8)> {
    if s == 0 || s == TITLE_OWNER_SCAN_START_ADDRESS {
        return None;
    }
    let capacity = unsafe { safe_read_usize(s + DLSTRING_U16_CAPACITY_OFFSET) }?;
    let length = unsafe { safe_read_usize(s + DLSTRING_U16_LENGTH_OFFSET) }?;
    if length > 4096 {
        return None; // implausible symbol length
    }
    let data_ptr = if capacity > DLSTRING_U16_SSO_THRESHOLD {
        unsafe { safe_read_usize(s + DLSTRING_U16_INLINE_OFFSET) }?
    } else {
        s + DLSTRING_U16_INLINE_OFFSET
    };
    if data_ptr == 0 || data_ptr == TITLE_OWNER_SCAN_START_ADDRESS {
        return None;
    }
    let mut out = Vec::with_capacity(length);
    for i in 0..length {
        out.push(unsafe { safe_read_u16(data_ptr + i * core::mem::size_of::<u16>()) }?);
    }
    let encoding = unsafe { safe_read_u8(s + DLSTRING_U16_ENCODING_OFFSET) }.unwrap_or(1);
    Some((out, encoding))
}

/// Absolute address of the profile renderer table entry for `slot` (`DAT_143d74960[slot]`, the
/// `CSMenuProfModelRend*` for that absolute save slot; offscreen tex index `slot*2`). Out-of-range
/// slots fall back to entry 0.
pub fn portrait_renderer_table_entry(base: usize, slot: i32) -> usize {
    let idx = if (0..TITLE_PROFILE_SLOT_COUNT as i32).contains(&slot) {
        slot as usize
    } else {
        0
    };
    // `_offset`, not `+`: a refusal answers 0, and `0 + idx * 8` would be a non-zero address
    // every caller's `!= 0` guard (and the teardown's null write) would accept.
    er_game_base::mem::game_data_addr_offset(
        base,
        TITLE_CUSTOM_COVER_PROFILE_RENDERER_TABLE_RVA,
        "TITLE_CUSTOM_COVER_PROFILE_RENDERER_TABLE_RVA",
        idx * core::mem::size_of::<usize>(),
    )
}

/// Walk the CSMenuProfModelRend chain for `slot` to its live portrait `CSGxTexture`, or 0 if the
/// renderer/offscreen/tex-rescap chain is not present (e.g. already torn down). Read-only.
#[expect(
    dead_code,
    reason = "Records the renderer -> offscreen -> tex-rescap -> CSGxTexture wrapper chain for a \
              profile slot. The capture path now resolves the D3D12 resource deterministically in \
              `cached_depth_readback`, so nothing calls this walk, but it is the readable statement of \
              the chain those offsets came from."
)]
unsafe fn sample_portrait_gxtexture(base: usize, slot: i32) -> usize {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let renderer =
        unsafe { safe_read_usize(portrait_renderer_table_entry(base, slot)) }.unwrap_or(0);
    if renderer == 0 || renderer == null {
        return 0;
    }
    let vt = unsafe { safe_read_usize(renderer) }.unwrap_or(0);
    if vt
        != er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
        )
    {
        return 0;
    }
    let offscreen = unsafe {
        safe_read_usize(renderer + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
    }
    .unwrap_or(0);
    if offscreen == 0 || offscreen == null {
        return 0;
    }
    let tex_rescap = unsafe {
        safe_read_usize(offscreen + TITLE_CUSTOM_COVER_PROFILE_OFFSCREEN_TEX_RESCAP_OFFSET)
    }
    .unwrap_or(0);
    if tex_rescap == 0 || tex_rescap == null {
        return 0;
    }
    unsafe { safe_read_usize(tex_rescap + TITLE_CUSTOM_COVER_TEX_RESCAP_GX_TEXTURE_OFFSET) }
        .unwrap_or(0)
}

/// Marker file in the game directory that turns the portrait capture dumps on.
const PORTRAIT_DUMP_MARKER_FILE_NAME: &str = "er-quickload-portrait-dump.txt";

/// Whether the raw portrait captures were asked for, probed once and cached.
///
/// The dumps are whole render targets: one autoload wrote 33.5 MB (slots 102 and 103 16.5 MB
/// each, `/proc/<pid>/io`), the largest thing this DLL writes by two orders of magnitude. The
/// telemetry (`cap_max_side`, `pub_max_side`, the `portrait-dump` line) already gives the
/// dimensions, so the pixels are only for a deliberate `erpx2png` conversion.
fn portrait_dump_enabled(dir: &std::path::Path) -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| dir.join(PORTRAIT_DUMP_MARKER_FILE_NAME).exists())
}

/// Diagnostic: dump a captured portrait as ERPX (`erpx_rs`) to
/// `<debug-log-dir>/portrait-capture[-slot<N>].bin`, for offline PNG conversion. Gated by
/// [`portrait_dump_enabled`].
pub fn dump_portrait_rgba(slot: i32, width: u32, height: u32, px: &[u8]) {
    let dir = std::env::var("ER_QUICKLOAD_AUTOLOAD_DEBUG_PATH")
        .ok()
        .and_then(|p| PathBuf::from(p).parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    if !portrait_dump_enabled(&dir) {
        return;
    }
    let name = if slot >= 0 {
        format!("portrait-capture-slot{slot}.bin")
    } else {
        "portrait-capture.bin".to_string()
    };
    let path = dir.join(&name);
    if let Ok(mut f) = fs::File::create(&path) {
        let _ = erpx_rs::write_to(&mut f, width, height, px);
        append_autoload_debug(format_args!(
            "portrait-dump: slot={slot} wrote {width}x{height} ({} bytes) -> {name}",
            px.len()
        ));
    }
}

/// Capture the profile renderer's portrait `CSGxTexture` once its model (`renderer+0x778`) has
/// loaded: AddRef it and its GPU child so teardown cannot free them, and cache it for the
/// now-loading forge. One-shot.
pub fn maybe_capture_portrait_gxtexture(base: usize, slot: i32) {
    if LOADING_BG_PORTRAIT_GX_KEPT.load(Ordering::SeqCst) != 0 {
        return;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if base == 0 || base == null {
        return;
    }
    let valid = |p: usize| p != 0 && p != null;
    // Prefer the spared renderer (alive past Continue); before Continue use the live table slot.
    let spared = LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst);
    let renderer = if valid(spared) {
        spared
    } else {
        unsafe { safe_read_usize(portrait_renderer_table_entry(base, slot)) }.unwrap_or(0)
    };
    if !valid(renderer) {
        return;
    }
    let vt = unsafe { safe_read_usize(renderer) }.unwrap_or(0);
    if vt
        != er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
        )
    {
        return;
    }
    // Driving the menu offscreen render (0x140bba880) after Continue crashes during world load
    // (g_GxDrawContext is invalid out of the menu phase), and the model never loads then, so the
    // drive is disabled and only the read-only capture below remains.
    let _ = PROFILE_OFFSCREEN_DRIVE_RVA;
    let marked =
        unsafe { safe_read_u8(renderer + PROFILE_RENDERER_MARKED_DELETE_OFFSET) }.unwrap_or(1);
    let model =
        unsafe { safe_read_usize(renderer + PROFILE_RENDERER_MODEL_INS_OFFSET) }.unwrap_or(0);
    let offscreen = unsafe {
        safe_read_usize(renderer + TITLE_CUSTOM_COVER_PROFILE_RENDERER_OFFSCREEN_REND_OFFSET)
    }
    .unwrap_or(0);
    let tex_rescap = if valid(offscreen) {
        unsafe {
            safe_read_usize(offscreen + TITLE_CUSTOM_COVER_PROFILE_OFFSCREEN_TEX_RESCAP_OFFSET)
        }
        .unwrap_or(0)
    } else {
        0
    };
    let gx = if valid(tex_rescap) {
        unsafe { safe_read_usize(tex_rescap + TITLE_CUSTOM_COVER_TEX_RESCAP_GX_TEXTURE_OFFSET) }
            .unwrap_or(0)
    } else {
        0
    };
    let gpu = if valid(gx) {
        unsafe { safe_read_usize(gx + GX_TEXTURE_GPU_RESOURCE_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    // +0x754/+0x755: the refresh's load-requested flags (1 = async model build kicked for this
    // slot, 0 = never requested, so the portrait will never render).
    let req754 = unsafe { safe_read_u8(renderer + 0x754) }.unwrap_or(0xff);
    let req755 = unsafe { safe_read_u8(renderer + 0x755) }.unwrap_or(0xff);
    let seen = LOADING_BG_PORTRAIT_GX_CAPTURE_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    if seen <= 60 && seen % 4 == 1 {
        append_autoload_debug(format_args!(
            "loading-portrait-capture: spared=0x{spared:x} renderer=0x{renderer:x} marked={marked} req754={req754} req755={req755} model=0x{model:x} gx=0x{gx:x} gpu=0x{gpu:x} seen={seen}"
        ));
    }
    if !(marked == 0 && valid(model) && valid(gx) && valid(gpu)) {
        return;
    }
    let gx_rc =
        unsafe { &*((gx + GX_TEXTURE_REFCOUNT_OFFSET) as *const core::sync::atomic::AtomicI32) };
    gx_rc.fetch_add(0x10000, Ordering::SeqCst);
    let gpu_rc =
        unsafe { &*((gpu + GX_TEXTURE_REFCOUNT_OFFSET) as *const core::sync::atomic::AtomicI32) };
    gpu_rc.fetch_add(0x10000, Ordering::SeqCst);
    LOADING_BG_PORTRAIT_GX_KEPT.store(gx, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "loading-portrait: CAPTURED portrait CSGxTexture gx=0x{gx:x} gpu=0x{gpu:x} renderer=0x{renderer:x} -- kept alive for now-loading forge"
    ));
    // Diagnostic (default off): read the rendered offscreen target back to RGBA8 once.
    if portrait_real_pixels_enabled() {
        // From the offscreen object (renderer+0xa8): the gx sub-nest holds only 1x1 vkd3d dummies.
        if let Some((w, h, px)) = unsafe { readback_offscreen_rgba8(offscreen) } {
            let nonblack = portrait_center_nonblack(w, h, &px);
            let is_checker = portrait_looks_like_checker(w, h, &px);
            LOADING_BG_PORTRAIT_NONBLACK.store(nonblack as usize, Ordering::SeqCst);
            LOADING_BG_PORTRAIT_IS_CHECKER.store(is_checker as usize, Ordering::SeqCst);
            LOADING_BG_PORTRAIT_DIMS.store(((w as usize) << 16) | (h as usize), Ordering::SeqCst);
            let bytes = px.len();
            dump_portrait_rgba(slot, w, h, &px);
            // Mask gate, the same rule as every bridge writer: a color-only readback is never
            // depth-keyed, so publishing it would show the scene background and pin the
            // compositor's crop envelope at full size. Only the depth-keyed worker publishes it.
            let masked = portrait_frame_is_masked(&px);
            if !masked {
                PORTRAIT_BAKE_PUBLISH_REFUSED_UNMASKED.fetch_add(1, Ordering::SeqCst);
            }
            // Readiness gate: hold back neutral/too-small transient captures (Bug A/B).
            if masked && note_ls_portrait_capture(w, h, &px) {
                publish_portrait_rgba(w, h, px);
                // Identity tag; on the game thread, so hash the slot record directly.
                LS_PORTRAIT_PUBLISHED_SLOT.store(
                    if slot >= 0 { (slot + 1) as usize } else { 0 },
                    Ordering::SeqCst,
                );
                LS_PORTRAIT_PUBLISHED_NAME_HASH
                    .store(unsafe { portrait_slot_name_hash(slot) }, Ordering::SeqCst);
            }
            append_autoload_debug(format_args!(
                "portrait-readback: dims={w}x{h} format={} nonblack={} is_checker={} masked={} (real-face proof = nonblack && !is_checker; masked=0 was REFUSED, see the mask gate above) bytes={bytes}",
                LOADING_BG_PORTRAIT_FORMAT.load(Ordering::SeqCst),
                nonblack as usize,
                is_checker as usize,
                masked as usize
            ));
        } else {
            append_autoload_debug(format_args!(
                "portrait-readback: readback_offscreen_rgba8 returned None (offscreen=0x{offscreen:x} gpu=0x{gpu:x})"
            ));
        }
    }
}

// RE note: the profile-render refresh (`0x9abcd0`, argless) equips ChrAsm, copies FaceData and
// kicks the async model build that sets `renderer+0x778`. Its only per-slot gate is
// `MarkProfileIndexAsUsed`, which sets `ProfileSummary->saveSlotsStates[slot]=true` and nothing
// else.

/// Hamilton product `a * b` of two `(x, y, z, w)` quaternions (w = scalar, matching `BoneData.q`).
pub fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// A small look rotation: `yaw` about the local Y axis then `pitch` about the local X axis, as a
/// `(x, y, z, w)` quaternion.
pub fn quat_from_yaw_pitch(yaw: f32, pitch: f32) -> [f32; 4] {
    let (sy, cy) = (yaw * 0.5).sin_cos();
    let (sp, cp) = (pitch * 0.5).sin_cos();
    let q_yaw = [0.0, sy, 0.0, cy];
    let q_pitch = [sp, 0.0, 0.0, cp];
    quat_mul(q_yaw, q_pitch)
}

/// Read a bounded null-terminated ASCII bone name from an `hkStringPtr` (low bit is an ownership flag,
/// masked by the caller). `None` on unmapped memory or non-UTF8 (bone names are ASCII; no lossy decode).
///
/// # Safety
///
/// Same contract as [`bounded_ascii_contains`], bounded to 64 bytes. An unmasked pointer reads a
/// wrong name, not an unsound one.
pub unsafe fn read_bone_name(ptr: usize) -> Option<String> {
    if ptr == 0 || ptr == TITLE_OWNER_SCAN_START_ADDRESS {
        return None;
    }
    let mut bytes = Vec::with_capacity(32);
    for i in 0..64usize {
        let b = unsafe { safe_read_u8(ptr + i) }?;
        if b == 0 {
            break;
        }
        bytes.push(b);
    }
    if bytes.is_empty() {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Reach the live Havok `PoseHolder` from the renderer: `poseHolder = *(*(R+0x948)+0x20) + 0x48`,
/// guarded on the built model (`R+0x778`). `None` until the model + animation location are live.
///
/// # Safety
///
/// Same contract as [`bounded_ascii_contains`]. The engine rebuilds and frees the pose holder on
/// its own schedule, so the result is a sample, never a handle to keep across frames.
pub unsafe fn profile_pose_holder(renderer: usize) -> Option<usize> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let model = unsafe { safe_read_usize(renderer + PROFILE_RENDERER_MODEL_INS_OFFSET) }?;
    if !valid(model) {
        return None;
    }
    let x = unsafe { safe_read_usize(renderer + PROFILE_LOOKAT_ANIM_LOCATION_OFFSET) }?;
    if !valid(x) {
        return None;
    }
    let importer = unsafe { safe_read_usize(x + PROFILE_LOOKAT_IMPORTER_OFFSET) }?;
    if !valid(importer) {
        return None;
    }
    Some(importer + PROFILE_LOOKAT_POSEHOLDER_OFFSET)
}

/// Enumerate the skeleton's bones, dump names+indices once per slot (diagnostic), and resolve the
/// Head/Neck/Spine2 indices by name. Returns `(head, neck, spine2)` indices (`-1` = not found).
unsafe fn dump_and_resolve_lookat_bones(bones: usize, count: usize, slot: i32) -> (i32, i32, i32) {
    let (mut head, mut neck, mut spine2) = (-1i32, -1i32, -1i32);
    let dump = (PROFILE_LOOKAT_BONES_DUMPED_MASK.load(Ordering::SeqCst) & (1usize << slot)) == 0;
    let mut dumped = String::new();
    for i in 0..count.min(LOOKAT_MAX_BONES) {
        let name_ptr =
            unsafe { safe_read_usize(bones + i * HKA_BONE_STRIDE + HKA_BONE_NAME_OFFSET) }
                .unwrap_or(0)
                & !1usize;
        let Some(name) = (unsafe { read_bone_name(name_ptr) }) else {
            continue;
        };
        if name.eq_ignore_ascii_case(LOOKAT_BONE_HEAD) {
            head = i as i32;
        } else if name.eq_ignore_ascii_case(LOOKAT_BONE_NECK) {
            neck = i as i32;
        } else if name.eq_ignore_ascii_case(LOOKAT_BONE_SPINE2) {
            spine2 = i as i32;
        }
        if dump {
            let _ = write!(dumped, "{i}:{name} ");
        }
    }
    if dump {
        PROFILE_LOOKAT_BONES_DUMPED_MASK.fetch_or(1usize << slot, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "lookat-bones: slot={slot} count={count} head={head} neck={neck} spine2={spine2} :: {dumped}"
        ));
    }
    (head, neck, spine2)
}

/// Resolve and cache the loaded character's Head/Neck/Spine2 pose-holder metadata.
#[expect(
    dead_code,
    reason = "Retired look-at internals: the product portrait publishes a neutral pose and takes no \
              cursor input, so nothing drives this. Retained because it documents the renderer -> \
              anim-location -> importer -> PoseHolder -> hkaSkeleton chain and the engine's ~6 Hz \
              pose-holder refresh throttle."
)]
unsafe fn apply_profile_lookat(renderer: usize, slot: i32) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let valid = |p: usize| p != 0 && p != null;
    let idx = slot as usize;
    if idx >= TITLE_PROFILE_SLOT_COUNT {
        return false;
    }
    let holder = match unsafe { profile_pose_holder(renderer) } {
        Some(h) => h,
        None => {
            // The engine refreshes a menu model's anim location-holder at ~6 Hz, so this is None on
            // ~89% of frames for a live model. Keep the last holder registered: the force-rebuild
            // path clears PROFILE_LOOKAT_HOLDERS for a stale one.
            return false;
        }
    };
    let skel = unsafe { safe_read_usize(holder + POSEHOLDER_SKELETON_OFFSET) }.unwrap_or(0);
    if !valid(skel) {
        return false;
    }
    let bones = unsafe { safe_read_usize(skel + HKA_SKELETON_BONES_DATA_OFFSET) }.unwrap_or(0);
    let count = unsafe { safe_read_i32(skel + HKA_SKELETON_BONES_SIZE_OFFSET) }.unwrap_or(0);
    if !valid(bones) || count <= 0 || count as usize > LOOKAT_MAX_BONES {
        return false;
    }
    let count = count as usize;
    PROFILE_LOOKAT_BONE_COUNT.store(count, Ordering::SeqCst);
    // Resolve the indices once per slot; the hook reads the shared PROFILE_LOOKAT_*_IDX globals.
    {
        let mut guard = match PROFILE_LOOKAT_SLOTS.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if guard[idx].is_none() {
            let (head, neck, spine2) = unsafe { dump_and_resolve_lookat_bones(bones, count, slot) };
            if head < 0 {
                return false; // head bone not found yet; retry next tick
            }
            guard[idx] = Some(LookatSlot {
                head,
                neck,
                spine2,
                head_base: [0.0; 4],
                neck_base: [0.0; 4],
                spine2_base: [0.0; 4],
                base_latched: false,
            });
            PROFILE_LOOKAT_HEAD_IDX.store(head as usize, Ordering::SeqCst);
            PROFILE_LOOKAT_NECK_IDX.store(
                if neck >= 0 { neck as usize } else { usize::MAX },
                Ordering::SeqCst,
            );
            PROFILE_LOOKAT_SPINE2_IDX.store(
                if spine2 >= 0 {
                    spine2 as usize
                } else {
                    usize::MAX
                },
                Ordering::SeqCst,
            );
        }
    }
    PROFILE_LOOKAT_HOLDERS[idx].store(holder, Ordering::SeqCst);
    install_lookat_hook();
    install_per_frame_push_hook();
    PROFILE_LOOKAT_APPLY_CALLS.fetch_add(1, Ordering::SeqCst);
    true
}
