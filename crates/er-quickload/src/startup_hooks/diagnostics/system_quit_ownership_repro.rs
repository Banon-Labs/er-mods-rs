use super::*;

/// Read CSDelayDeleteMan's pending count (+0x40) and high-water (+0x44) via the singleton pointer
/// at DELAY_DELETE_MAN_SINGLETON_PTR_RVA. Returns `(pending, highwater)` or None if the singleton is
/// null/unresolved or the read is implausible (a wrong RVA/layout -> the count fails the sane bound).
/// This is the repeated-switch overflow oracle: pending climbing ~+10/switch means the delay-delete
/// pump is not draining the torn-down profile renderers, whose still-registered draw tasks then keep
/// filling the GX command queue.
pub(crate) unsafe fn delay_delete_pending() -> Option<(usize, usize)> {
    // `game_module_base()`, not `game_rva(0)`: RVA 0 is the PE header, never a code or data
    // address, and on this 4 Hz telemetry path each refusal is a log line.
    let base = er_game_base::mem::game_module_base().ok()?;
    let man = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            DELAY_DELETE_MAN_SINGLETON_PTR_RVA,
            "DELAY_DELETE_MAN_SINGLETON_PTR_RVA",
        ))
    }?;
    if man < 0x10000 {
        return None;
    }
    let pending = unsafe { safe_read_i32(man + DELAY_DELETE_MAN_PENDING_COUNT_OFFSET) }?;
    let highwater = unsafe { safe_read_i32(man + DELAY_DELETE_MAN_PENDING_HIGHWATER_OFFSET) }?;
    if !(0..=DELAY_DELETE_MAN_PENDING_SANE_MAX as i32).contains(&pending) {
        return None;
    }
    Some((pending as usize, highwater.max(0) as usize))
}

/// Ownership ledger -- record that we took manual ownership of a native object (we are now
/// responsible for releasing it). Pair every `ownership_take` with exactly one `ownership_release`
/// on the discharge path; a bare `store(0)`/overwrite that drops the pointer without a release is
/// the leak this ledger exists to catch.
pub(crate) fn ownership_take(class: OwnedClass) {
    let i = class as usize;
    let taken = OWNED_TAKEN[i].fetch_add(1, Ordering::SeqCst) + 1;
    let released = OWNED_RELEASED[i].load(Ordering::SeqCst);
    OWNED_MAX_OUTSTANDING[i].fetch_max(taken.saturating_sub(released), Ordering::SeqCst);
}

/// Ownership ledger -- record that we handed a native-owned object back to its native lifecycle
/// (e.g. delete-enqueued it). Only call on the real discharge path, never on an incidental pointer
/// clear, so the ledger stays an honest leak detector.
pub(crate) fn ownership_release(class: OwnedClass) {
    OWNED_RELEASED[class as usize].fetch_add(1, Ordering::SeqCst);
}

/// Current taken-but-not-released count for a class.
pub(crate) fn ownership_outstanding(class: OwnedClass) -> usize {
    let i = class as usize;
    OWNED_TAKEN[i]
        .load(Ordering::SeqCst)
        .saturating_sub(OWNED_RELEASED[i].load(Ordering::SeqCst))
}

/// Destroy a previously-spared portrait renderer via CSDelayDeleteMan -- the exact native path the
/// profile-renderer teardown (2.7.2.0 0x1409b44b0) uses for the other 9 renderers each teardown (marks
/// the object's +0x756 byte, enqueues it, freed on the delete pump when the GPU is done). Vtable-
/// guarded so a stale/freed/garbage pointer is never enqueued. Must run on the game/menu thread (the
/// same thread the native teardown runs on -- the manager's list is mutated without locks). Returns
/// true if the object was enqueued for deletion.
pub(crate) unsafe fn delay_delete_enqueue_renderer(renderer: usize) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if renderer == 0 || renderer == null {
        return false;
    }
    let Ok(base) = game_module_base() else {
        return false;
    };
    // Only a live profile renderer (correct vtable) -- never a freed/garbage pointer.
    if unsafe { safe_read_usize(renderer) }.unwrap_or(0)
        != er_game_base::mem::game_data_addr(
            base,
            TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA,
            "TITLE_CUSTOM_COVER_PROFILE_RENDERER_VTABLE_RVA",
        )
    {
        return false;
    }
    let man = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            DELAY_DELETE_MAN_SINGLETON_PTR_RVA,
            "DELAY_DELETE_MAN_SINGLETON_PTR_RVA",
        ))
    }
    .unwrap_or(0);
    if man < 0x10000 {
        return false;
    }
    let Ok(enqueue) = game_rva(DELAY_DELETE_ENQUEUE_RVA as u32) else {
        return false;
    };
    let f: unsafe extern "system" fn(usize, usize) -> u8 = unsafe { std::mem::transmute(enqueue) };
    unsafe { f(man, renderer) };
    PROFILE_SPARE_ORPHANS_DELETED.fetch_add(1, Ordering::SeqCst);
    true
}

/// Bump the GX command-queue producer histogram for `key` (lock-free open addressing; a full table
/// counts drops instead of evicting so the hot producers stay attributed).
pub(crate) fn gx_cmd_queue_hist_bump(key: usize) {
    if key == 0 {
        return;
    }
    let mut idx = (key >> 4) % GX_CMD_QUEUE_HIST_SLOTS;
    for _ in 0..GX_CMD_QUEUE_HIST_SLOTS {
        let cur = GX_CMD_QUEUE_HIST_KEYS[idx].load(Ordering::Relaxed);
        if cur == key {
            GX_CMD_QUEUE_HIST_COUNTS[idx].fetch_add(1, Ordering::Relaxed);
            return;
        }
        if cur == 0 {
            match GX_CMD_QUEUE_HIST_KEYS[idx].compare_exchange(
                0,
                key,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    GX_CMD_QUEUE_HIST_COUNTS[idx].fetch_add(1, Ordering::Relaxed);
                    return;
                }
                Err(actual) if actual == key => {
                    GX_CMD_QUEUE_HIST_COUNTS[idx].fetch_add(1, Ordering::Relaxed);
                    return;
                }
                Err(_) => {}
            }
        }
        idx = (idx + 1) % GX_CMD_QUEUE_HIST_SLOTS;
    }
    GX_CMD_QUEUE_HIST_DROPPED.fetch_add(1, Ordering::Relaxed);
}

/// Top-N GX producer histogram entries as `0x<rva>[+self] x<count>`, count-descending. `+self`
/// marks submissions whose call chain passed through our DLL (our pipeline caused them).
pub(crate) fn gx_cmd_queue_hist_top(n: usize) -> String {
    let mut entries: Vec<(usize, usize)> = (0..GX_CMD_QUEUE_HIST_SLOTS)
        .filter_map(|i| {
            let key = GX_CMD_QUEUE_HIST_KEYS[i].load(Ordering::Relaxed);
            let count = GX_CMD_QUEUE_HIST_COUNTS[i].load(Ordering::Relaxed);
            (key != 0 && count != 0).then_some((key, count))
        })
        .collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.1));
    entries
        .iter()
        .take(n)
        .map(|(key, count)| {
            let rva = key & !GX_CMD_QUEUE_SELF_TAG;
            let self_tag = if key & GX_CMD_QUEUE_SELF_TAG != 0 {
                "+self"
            } else {
                ""
            };
            format!("0x{rva:x}{self_tag} x{count}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Thin entry hook on the GX drain pump (2.7.2.0 0x1b3f300): latch its context
/// (param_1, the object holding the 109-bucket per-frame slot-range table) and forward. The bucket
/// table is what `gx_cmd_queue_bucket_summary` reads; the pump itself is untouched.
pub(crate) unsafe extern "system" fn gx_cmd_pump_hook(
    ctx: usize,
    param2: usize,
    param3: i32,
    param4: u32,
) {
    GX_CMD_PUMP_CTX.store(ctx, Ordering::Relaxed);
    let orig = GX_CMD_PUMP_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET || orig == 0 {
        return;
    }
    let f: unsafe extern "system" fn(usize, usize, i32, u32) = unsafe { std::mem::transmute(orig) };
    unsafe { f(ctx, param2, param3, param4) }
}

/// Nonzero per-bucket widths from the pump context's 109-bucket slot-range table as
/// `idx:width, ...` (begin at ctx+0x30+idx*0x18, end at +0x34). The bucket whose width grows
/// across switches is the retained-producer class behind the 0x1aee465 overflow. Empty string
/// until the pump context has been latched.
pub(crate) fn gx_cmd_queue_bucket_summary() -> String {
    let ctx = GX_CMD_PUMP_CTX.load(Ordering::Relaxed);
    if ctx == 0 {
        return String::new();
    }
    let mut parts = Vec::new();
    for idx in 0..GX_CMD_QUEUE_BUCKET_COUNT {
        let begin = unsafe {
            safe_read_i32(ctx + GX_CMD_QUEUE_BUCKET_BEGIN_OFFSET + idx * GX_CMD_QUEUE_BUCKET_STRIDE)
        }
        .unwrap_or(0);
        let end = unsafe {
            safe_read_i32(ctx + GX_CMD_QUEUE_BUCKET_END_OFFSET + idx * GX_CMD_QUEUE_BUCKET_STRIDE)
        }
        .unwrap_or(0);
        let width = end.saturating_sub(begin);
        // Widths above the slot capacity are torn/stale reads (this walker races the render
        // thread; run 10e's post-crash telemetry read showed multi-million "widths") -- skip them.
        if width > 0 && width <= GX_CMD_QUEUE_BUCKET_WIDTH_SANE_MAX {
            parts.push(format!("{idx}:{width}"));
        }
    }
    parts.join(", ")
}

/// Read one `i32` field off a live object this process is currently operating on.
///
/// Not `safe_read_i32` (`ReadProcessMemory`, a kernel transition per field): `queue` is the first
/// argument of the wrapped function, which dereferences it unconditionally, and the detour ran
/// 1,516,591 times in one autoload session with four reads per call.
///
/// # Safety
///
/// `addr` must lie inside a live object. Callers pass `queue + <field offset>`; a garbage `queue`
/// faults here exactly as it would inside the original.
unsafe fn read_live_i32(addr: usize) -> i32 {
    unsafe { (addr as *const i32).read_volatile() }
}

/// Sample the command-byte arena's remaining space (arena at queue+0x40; remaining =
/// limit@+0x20 - align4(cursor_lo@+0x28), per the 1.16.1 dump FUN_141c48e80 decompile) and fold it
/// into the cumulative and per-switch low-water.
pub(crate) unsafe fn gx_cmd_arena_sample_remaining(queue: usize) -> Option<i64> {
    let arena = queue + GX_CMD_QUEUE_ARENA_OFFSET;
    let limit = unsafe { read_live_i32(arena + GX_CMD_ARENA_LIMIT_OFFSET) };
    let cursor_lo = unsafe { read_live_i32(arena + GX_CMD_ARENA_CURSOR_OFFSET) };
    let aligned = (cursor_lo.wrapping_add(3)) & !3;
    let remaining = i64::from(limit) - i64::from(aligned);
    let clamped = remaining.max(0) as usize;
    GX_CMD_ARENA_MIN_REMAINING.fetch_min(clamped, Ordering::Relaxed);
    GX_CMD_ARENA_SWITCH_MIN_REMAINING.fetch_min(clamped, Ordering::Relaxed);
    Some(remaining)
}

/// Say once, bounded, that producer attribution has no transport band on this build.
///
/// Bounded because this sits on `reserve_command_queue_slot`, which runs thousands of times a frame.
fn gx_cmd_queue_band_unavailable_once() {
    static SAID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    const SAY_AT_MOST: usize = 4;
    if SAID.fetch_add(1, Ordering::SeqCst) >= SAY_AT_MOST {
        return;
    }
    append_autoload_debug(format_args!(
        "callsite-gate: GX cmd-queue producer attribution has no transport band on this build \
         (not 2.7.2.0; GX_RESERVE_CMD_QUEUE_SLOT_RVA 0x{GX_RESERVE_CMD_QUEUE_SLOT_RVA:x} refused) -- \
         producers are recorded as 0 rather than mis-attributed to the transport wrappers"
    ));
}

/// Telemetry-only wrapper for `reserve_command_queue_slot` (2.7.2.0 0x141aee3c0): the fixed 192-slot
/// GX command queue whose full-queue null-slot write is the repeated-switch crash (0x1aee465 on
/// 2.7.2.0, 0x1aeaf05 on 1.16.2; switch #4, run autostep10c-directarm-20260703-145348). Tracks
/// occupancy high-water (cumulative + per-switch), total reserves, and a producer histogram keyed by
/// the first game-.text caller outside the enqueue-wrapper band (self-tagged when our DLL is in the
/// chain), and dumps the top producers near the edge. Always forwards unchanged: dropping on
/// overflow corrupted the render.
pub(crate) unsafe extern "system" fn gx_reserve_cmd_queue_slot_hook(
    queue: usize,
    param2: usize,
    param3: i32,
    param4: u32,
    param5: u32,
) -> usize {
    let count = unsafe { read_live_i32(queue + GX_CMD_QUEUE_COUNT_OFFSET) };
    let cap = unsafe { read_live_i32(queue + GX_CMD_QUEUE_CAP_OFFSET) };
    if count >= 0 {
        GX_CMD_QUEUE_MAX_FILL.fetch_max(count as usize, Ordering::Relaxed);
        GX_CMD_QUEUE_SWITCH_MAX_FILL.fetch_max(count as usize, Ordering::Relaxed);
    }
    if cap > 0 {
        GX_CMD_QUEUE_CAP_SEEN.store(cap as usize, Ordering::Relaxed);
    }
    GX_CMD_QUEUE_SUBMITS.fetch_add(1, Ordering::Relaxed);
    // Producers are attributed only from `GX_CMD_QUEUE_PEAK_LOG_MIN` up, where the peak dump and the
    // near-full line read the histogram: each attribution is a stack walk, and this runs thousands of
    // times a frame. The transport band is an exclusion set, so a build without one attributes
    // nothing rather than naming the transport wrapper.
    if count >= 0 && count as usize >= GX_CMD_QUEUE_PEAK_LOG_MIN {
        let (producer, self_in_stack) = match er_title_flow::gx_cmd_queue_wrapper_rva_band() {
            Some(band) => stack_producer_rva(band),
            None => {
                gx_cmd_queue_band_unavailable_once();
                (0, false)
            }
        };
        let key = if self_in_stack {
            producer | GX_CMD_QUEUE_SELF_TAG
        } else {
            producer
        };
        gx_cmd_queue_hist_bump(key);
    }
    let arena_remaining = unsafe { gx_cmd_arena_sample_remaining(queue) };
    // The growth shows only in teardown/reload frames (run 10e), so buckets are captured as the
    // per-switch high-water climbs, not just near cap.
    if count >= 0 {
        let count_us = count as usize;
        let last = GX_CMD_QUEUE_PEAK_LAST_LOGGED.load(Ordering::Relaxed);
        if count_us >= GX_CMD_QUEUE_PEAK_LOG_MIN
            && count_us >= last + GX_CMD_QUEUE_PEAK_LOG_STEP
            && GX_CMD_QUEUE_PEAK_LAST_LOGGED
                .compare_exchange(last, count_us, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            append_autoload_debug(format_args!(
                "gx-cmdqueue: PEAK count={count}/{cap} arena_remaining={} buckets: {}",
                arena_remaining.unwrap_or(-1),
                gx_cmd_queue_bucket_summary()
            ));
        }
    }
    if cap > 0 && count >= 0 && count as usize >= (cap as usize) - GX_CMD_QUEUE_NEARFULL_MARGIN {
        let hits = GX_CMD_QUEUE_NEARFULL_HITS.fetch_add(1, Ordering::Relaxed);
        if hits.is_multiple_of(GX_CMD_QUEUE_NEARFULL_LOG_EVERY) {
            append_autoload_debug(format_args!(
                "gx-cmdqueue: NEAR-FULL count={count}/{cap} (hit #{hits}) queue=0x{queue:x} top producers: {} | buckets: {}",
                gx_cmd_queue_hist_top(8),
                gx_cmd_queue_bucket_summary()
            ));
        }
    }
    let orig = GX_RESERVE_CMD_QUEUE_SLOT_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET || orig == 0 {
        // Unreachable given the store-before-queue_enable ordering; logged if it ever happens.
        append_autoload_debug(format_args!(
            "gx-cmdqueue: trampoline unset in detour (queue=0x{queue:x}) -- forwarding impossible"
        ));
        return 0;
    }
    let f: unsafe extern "system" fn(usize, usize, i32, u32, u32) -> usize =
        unsafe { std::mem::transmute(orig) };
    unsafe { f(queue, param2, param3, param4, param5) }
}

/// Install the GX command-queue producer telemetry hooks (never alter queue behavior): the
/// reserve-slot occupancy/histogram wrapper plus the thin pump-context latch for the bucket table.
pub(crate) fn install_gx_cmd_queue_telemetry() {
    if GX_RESERVE_CMD_QUEUE_SLOT_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "gx-cmdqueue: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let (Ok(addr), Ok(pump_addr)) = (
        game_rva(GX_RESERVE_CMD_QUEUE_SLOT_RVA as u32),
        game_rva(GX_CMD_PUMP_RVA as u32),
    ) else {
        append_autoload_debug(format_args!(
            "gx-cmdqueue: failed to resolve rvas 0x{GX_RESERVE_CMD_QUEUE_SLOT_RVA:x}/0x{GX_CMD_PUMP_RVA:x}"
        ));
        return;
    };
    let mut ok = true;
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            gx_reserve_cmd_queue_slot_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            GX_RESERVE_CMD_QUEUE_SLOT_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            ok &= unsafe { hook.queue_enable() }.is_ok();
            crate::mh::leak_installed_hook(hook);
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "gx-cmdqueue: MhHook::new(reserve) failed: {status:?}"
            ));
            ok = false;
        }
    }
    match unsafe { MhHook::new(pump_addr as *mut c_void, gx_cmd_pump_hook as *mut c_void) } {
        Ok(hook) => {
            GX_CMD_PUMP_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            ok &= unsafe { hook.queue_enable() }.is_ok();
            crate::mh::leak_installed_hook(hook);
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "gx-cmdqueue: MhHook::new(pump) failed: {status:?}"
            ));
            ok = false;
        }
    }
    if ok && matches!(unsafe { MH_ApplyQueued() }, MH_STATUS::MH_OK) {
        GX_RESERVE_CMD_QUEUE_SLOT_INSTALLED.store(1, Ordering::SeqCst);
        GX_CMD_PUMP_INSTALLED.store(1, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "gx-cmdqueue: producer telemetry hooked reserve_command_queue_slot 0x{addr:x} + pump 0x{pump_addr:x} (occupancy high-water + caller histogram + bucket table; forwards always)"
        ));
    } else {
        append_autoload_debug(format_args!(
            "gx-cmdqueue: queue_enable/MH_ApplyQueued failed (reserve 0x{addr:x}, pump 0x{pump_addr:x})"
        ));
    }
}

/// Install the Scaleform handler ctor/dtor lifecycle guard (repeated-switch ProfileSelect UAF).
pub(crate) fn install_scaleform_handler_lifecycle_guard() {
    if SCALEFORM_HANDLER_TRACE_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "scaleform-handler-guard: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let (Ok(ctor_addr), Ok(dtor_addr)) = (
        game_rva(SCALEFORM_HANDLER_CTOR_RVA as u32),
        game_rva(SCALEFORM_HANDLER_DTOR_RVA as u32),
    ) else {
        append_autoload_debug(format_args!(
            "scaleform-handler-guard: failed to resolve ctor/dtor rvas 0x{SCALEFORM_HANDLER_CTOR_RVA:x}/0x{SCALEFORM_HANDLER_DTOR_RVA:x}"
        ));
        return;
    };
    // HOOK-BATCH-ATOMIC: the dtor detour skips the game's real destructor for any object absent
    // from the live-set that only the ctor detour fills, so a dtor installed without its ctor
    // would classify every teardown as a double-free and skip it. Partial installation of this
    // pair is worse than none, which is why the all-or-nothing abort below is correct here and
    // is a defect everywhere else (`scripts/check-hook-batch-abort.py`).
    let mut ok = true;
    match unsafe {
        MhHook::new(
            ctor_addr as *mut c_void,
            scaleform_handler_ctor_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            SCALEFORM_HANDLER_CTOR_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            ok &= unsafe { hook.queue_enable() }.is_ok();
            crate::mh::leak_installed_hook(hook);
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "scaleform-handler-guard: MhHook::new(ctor) failed: {status:?}"
            ));
            ok = false;
        }
    }
    match unsafe {
        MhHook::new(
            dtor_addr as *mut c_void,
            scaleform_handler_dtor_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            SCALEFORM_HANDLER_DTOR_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            ok &= unsafe { hook.queue_enable() }.is_ok();
            crate::mh::leak_installed_hook(hook);
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "scaleform-handler-guard: MhHook::new(dtor) failed: {status:?}"
            ));
            ok = false;
        }
    }
    if !ok {
        return;
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {
            SCALEFORM_HANDLER_TRACE_INSTALLED.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "scaleform-handler-guard: hooked ctor 0x{ctor_addr:x} + inner dtor 0x{dtor_addr:x}; live-set double-free guard armed (skips freed-object destructs)"
            ));
        }
        status => append_autoload_debug(format_args!(
            "scaleform-handler-guard: MH_ApplyQueued failed: {status:?}"
        )),
    }
}

/// `CS::MenuWindowJob::~MenuWindowJob` destructor hook (2.7.2.0 0x1407ada50). Prevents both observed
/// return-to-title crashes (rva 0x7ada87 and 0x7adb28 on 1.16.2; 0x7aedb7 and 0x7aee58 on 2.7.2.0)
/// at their common root: the finalize's whole `if (owningMenuWindow != 0)` block runs on a doomed
/// title window during return-to-title. See `MENU_WINDOW_JOB_DTOR_RVA` for the full analysis.
/// rcx = the job; the native dtor passes rdx/r8/r9 to the finalize untouched, so all four are
/// forwarded.
///
/// Reproduces the finalize's `owningMenuWindow->vfptr[3](window, &scratch)` and inspects the
/// descriptor's first i32 (the event-table index). If the vtable is not in the game module
/// (freed+reused) or the index is out of range, `owningMenuWindow` is nulled so the finalize skips
/// the block. Gated to `menu_id == 0xffff` (the unmapped state of every crash), so healthy mapped
/// windows see no extra call.
pub(crate) unsafe extern "system" fn menu_window_job_dtor_hook(
    job: usize,
    rdx: usize,
    r8: usize,
    r9: usize,
) {
    if job != 0 {
        // Taken out of the preserved set unconditionally: this destructor is the job's end.
        let preserved_stale = masquerade_preserved_job_take(job);
        if let Some(base) = game_module_base().ok().filter(|&b| b != 0) {
            let owning_addr = job + MENU_WINDOW_JOB_OWNING_WINDOW_OFFSET;
            if let Some(window) = unsafe { safe_read_usize(owning_addr) }
                && window != 0
                && let Some((doomed, index)) =
                    unsafe { menu_window_doomed_event_index(window, base, preserved_stale) }
                && doomed
            {
                // The finalize would remove the window from its push-target vector but crashes at
                // the getter first, leaving it in the vector STEP_MenuJobWait walks (crash rva
                // 0x735280); removed here instead.
                let removed = unsafe { menu_window_remove_from_push_target(job, window, base) };
                unsafe { (owning_addr as *mut usize).write_volatile(0) };
                let n = MENU_WINDOW_JOB_DTOR_DOOMED_GUARDS.fetch_add(1, Ordering::SeqCst) + 1;
                MENU_WINDOW_JOB_DTOR_LAST_GUARDED_WINDOW.store(window, Ordering::SeqCst);
                MENU_WINDOW_JOB_DTOR_LAST_GUARDED_INDEX.store(
                    index.map(|i| i as usize).unwrap_or(usize::MAX),
                    Ordering::SeqCst,
                );
                if preserved_stale {
                    MENU_WINDOW_JOB_DTOR_PRESERVED_STALE_DETACHES.fetch_add(1, Ordering::SeqCst);
                }
                if n <= 32 {
                    append_crash_log(format_args!(
                        "menu-window-job-guard: DOOMED owningMenuWindow #{n} on ~MenuWindowJob job=0x{job:x} window=0x{window:x} event_index={index:?} list_removed={removed} preserved_stale={preserved_stale} -- removed from push-target vector + nulled job+0x130 so the finalize skips its window block (prevents the return-to-title AV at rva 0x7aedac/0x7aedb7/0x7aee58/0x735280)"
                    ));
                }
            }
        }
    }
    let orig = MENU_WINDOW_JOB_DTOR_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET || orig == 0 {
        return;
    }
    let f: unsafe extern "system" fn(usize, usize, usize, usize) =
        unsafe { std::mem::transmute(orig) };
    unsafe { f(job, rdx, r8, r9) };
}

/// Reproduce the finalize's `owningMenuWindow->vfptr[3](window, &scratch)` and return
/// `(doomed, event_index)`, or `None` when the window must be left untouched (the native finalize's
/// lifetime contract verifiably holds). `doomed` is true when the window is freed/reused (vtable or
/// vfptr[3] not in the game module) or the descriptor's event index is out of range: the states that
/// make the finalize dereference wild memory. Calls only the game's own getter (which returned in
/// every observed run; the crash was the caller's later deref), and only for unmapped (0xffff)
/// windows.
///
/// `preserved_stale` selects the predicate for `menu_id != 0xffff`:
/// * `false` (native-owned job): any non-0xffff or unreadable menu_id forwards untouched.
/// * `true` (a job our masquerade preserved past its window's lifetime): only a mapped window
///   (`menu_id < MENU_WINDOW_MAPPED_MENU_ID_MAX`, the game's own bound) forwards; an unreadable or
///   garbage menu_id is freed/reused memory (2026-07-23 crash at rva 0x7aedac on 2.7.2.0, 0x7ada7c on
///   1.16.2: in-module vtable, garbage menu_id).
pub(crate) unsafe fn menu_window_doomed_event_index(
    window: usize,
    base: usize,
    preserved_stale: bool,
) -> Option<(bool, Option<i32>)> {
    let in_module = |p: usize| p >= base && p.wrapping_sub(base) < GAME_MODULE_VTABLE_SPAN;
    // A freed+reused window's vtable is heap garbage; never call through a non-module vtable.
    let Some(vtable) = (unsafe { safe_read_usize(window) }) else {
        return Some((true, None));
    };
    if !in_module(vtable) {
        return Some((true, None));
    }
    let menu_id = unsafe { safe_read_u16(window + MENU_WINDOW_MENU_ID_OFFSET) };
    match menu_id {
        // Never/de-registered window: probe vfptr[3] below.
        Some(MENU_WINDOW_MENU_ID_UNMAPPED_SENTINEL) => {}
        _ if !preserved_stale => return None,
        // Mapped (the game's own `< 0x47` bound): the native deregistration is valid.
        Some(id) if id < MENU_WINDOW_MAPPED_MENU_ID_MAX => return None,
        _ => return Some((true, None)),
    }
    let Some(vf3) = (unsafe { safe_read_usize(vtable + MENU_WINDOW_INPUT_DESC_VTABLE_SLOT) })
    else {
        return Some((true, None));
    };
    if !in_module(vf3) {
        return Some((true, None));
    }
    // fn(window, &scratch) -> descriptor; its first i32 is the event-table index.
    let mut scratch = [0u8; MENU_WINDOW_INPUT_DESC_SCRATCH_LEN];
    let get_desc: unsafe extern "system" fn(usize, usize) -> usize =
        unsafe { std::mem::transmute(vf3) };
    let descriptor = unsafe { get_desc(window, scratch.as_mut_ptr() as usize) };
    let index = unsafe { safe_read_i32(descriptor) };
    let doomed = !matches!(index, Some(i) if (0..MENU_WINDOW_EVENT_INDEX_SANE_MAX).contains(&i));
    Some((doomed, index))
}

/// Record a `MenuWindowJob*` our title-cover masquerade preserved past its native replacement point
/// (see `MENU_WINDOW_JOB_DTOR_RVA`). Idempotent per pointer; on a full set the job falls back to the
/// state heuristic at `~MenuWindowJob`, and that is logged.
pub(crate) fn masquerade_preserved_job_note(job: usize) {
    if job == 0 {
        return;
    }
    for slot in MASQUERADE_PRESERVED_JOBS.iter() {
        if slot.load(Ordering::SeqCst) == job {
            return;
        }
    }
    for slot in MASQUERADE_PRESERVED_JOBS.iter() {
        if slot
            .compare_exchange(0, job, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return;
        }
    }
    append_autoload_debug(format_args!(
        "menu-window-job-guard: preserved-job identity set FULL ({MASQUERADE_PRESERVED_JOB_SLOTS} slots); job=0x{job:x} falls back to the state heuristic at ~MenuWindowJob"
    ));
}

/// Non-consuming membership test for the masquerade-preserved identity set, for the finalize hook:
/// the finalize runs repeatedly over a job's life (three call sites in `MenuWindowJob::Run` alone),
/// so consuming the entry there would disarm the strict predicate for later calls.
pub(crate) fn masquerade_preserved_job_contains(job: usize) -> bool {
    if job == 0 {
        return false;
    }
    MASQUERADE_PRESERVED_JOBS
        .iter()
        .any(|slot| slot.load(Ordering::SeqCst) == job)
}

/// Remove `job` from the masquerade-preserved identity set, returning whether it was present. Called
/// once per destructor entry so the set self-cleans across title rebuilds.
pub(crate) fn masquerade_preserved_job_take(job: usize) -> bool {
    if job == 0 {
        return false;
    }
    for slot in MASQUERADE_PRESERVED_JOBS.iter() {
        if slot
            .compare_exchange(job, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return true;
        }
    }
    false
}

/// Remove `window` from the job's push-target `DLFixedVector` (`*(job+0x50)`) via the game's own
/// list remove (2.7.2.0 0x140735070), replicating the cleanup the finalize can no longer reach.
/// Returns true iff the removal ran. The push-target pointer must be readable and its count
/// (`vector+0x48`) sane, because the native search loop is not SEH-guarded. The removal touches only
/// vector slots, never the window's vtable, so it is safe on a doomed window.
pub(crate) unsafe fn menu_window_remove_from_push_target(
    job: usize,
    window: usize,
    base: usize,
) -> bool {
    let Some(vector) = (unsafe { safe_read_usize(job + MENU_WINDOW_JOB_PUSH_TARGET_50_OFFSET) })
    else {
        return false;
    };
    if vector == 0 {
        return false;
    }
    let count = unsafe { safe_read_i32(vector + MENU_WINDOW_LIST_COUNT_48_OFFSET) };
    if !matches!(count, Some(c) if (1..=MENU_WINDOW_LIST_SANE_MAX_COUNT).contains(&c)) {
        return false;
    }
    let Ok(remove_addr) = game_rva(MENU_WINDOW_LIST_REMOVE_RVA as u32) else {
        return false;
    };
    let _ = base;
    let remove: unsafe extern "system" fn(usize, usize) =
        unsafe { std::mem::transmute(remove_addr) };
    unsafe { remove(vector, window) };
    MENU_WINDOW_JOB_DTOR_LIST_REMOVALS.fetch_add(1, Ordering::SeqCst);
    true
}

/// `MenuWindowJob` finalize hook (2.7.2.0 0x1407aed70), covering all five of the finalize's callers.
/// The destructor guard covers only the one at 0x7ada50; the profile-switch crash (2026-07-30,
/// `access-violation rva=0x7ada7c` on 1.16.2, 0x7aedac on 2.7.2.0) arrives via `MenuWindowJob::Run`.
/// Same neutralization as the destructor guard: a doomed window's `owningMenuWindow` is nulled so the
/// native `if (owningMenuWindow != 0)` skips the block. A healthy window is untouched.
pub(crate) unsafe extern "system" fn menu_window_job_finalize_hook(
    job: usize,
    rdx: usize,
    r8: usize,
    r9: usize,
) {
    // The active ProfileSelect window, read before the finalize clears job+0x130 so the note below
    // can name it. Never dereferenced later.
    #[cfg(feature = "quit-rows")]
    let finalized_profile_window = if job != 0 {
        let window =
            unsafe { safe_read_usize(job + MENU_WINDOW_JOB_OWNING_WINDOW_OFFSET) }.unwrap_or(0);
        (window != 0 && window == SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst))
            .then_some(window)
    } else {
        None
    };
    if job != 0
        && let Some(base) = game_module_base().ok().filter(|&b| b != 0)
    {
        // Peek, never take: this is not the job's end.
        let preserved_stale = masquerade_preserved_job_contains(job);
        let owning_addr = job + MENU_WINDOW_JOB_OWNING_WINDOW_OFFSET;
        if let Some(window) = unsafe { safe_read_usize(owning_addr) }
            && window != 0
            && let Some((doomed, index)) =
                unsafe { menu_window_doomed_event_index(window, base, preserved_stale) }
            && doomed
        {
            let removed = unsafe { menu_window_remove_from_push_target(job, window, base) };
            unsafe { (owning_addr as *mut usize).write_volatile(0) };
            let n = MENU_WINDOW_JOB_FINALIZE_GUARDS.fetch_add(1, Ordering::SeqCst) + 1;
            MENU_WINDOW_JOB_FINALIZE_LAST_WINDOW.store(window, Ordering::SeqCst);
            if n <= 32 {
                append_crash_log(format_args!(
                    "menu-window-finalize-guard: DOOMED owningMenuWindow #{n} on FINALIZE job=0x{job:x} window=0x{window:x} event_index={index:?} list_removed={removed} preserved_stale={preserved_stale} -- nulled job+0x130 so the native block skips it (prevents the AV at rva 0x7aedac reached via MenuWindowJob::Run, which the ~MenuWindowJob guard cannot see)"
                ));
            }
        }
    }
    let orig = MENU_WINDOW_JOB_FINALIZE_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET || orig == 0 {
        return;
    }
    let f: unsafe extern "system" fn(usize, usize, usize, usize) =
        unsafe { std::mem::transmute(orig) };
    unsafe { f(job, rdx, r8, r9) };
    #[cfg(feature = "quit-rows")]
    if let Some(window) = finalized_profile_window {
        system_quit_note_profile_select_finalized(window);
    }
}

/// Install the finalize guard. Idempotent. 0x7aed70 carries no other detour (MinHook allows one per
/// address, and the collision that killed a previous hook was at `MenuWindowJob::Run` 0x7ae4f0).
pub(crate) fn install_menu_window_job_finalize_guard() {
    if MENU_WINDOW_JOB_FINALIZE_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    let Ok(addr) = game_rva_for_hook(MENU_WINDOW_JOB_FINALIZE_RVA as u32) else {
        append_crash_log(format_args!(
            "menu-window-finalize-guard: failed to resolve finalize rva 0x{MENU_WINDOW_JOB_FINALIZE_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            menu_window_job_finalize_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            MENU_WINDOW_JOB_FINALIZE_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_crash_log(format_args!(
                    "menu-window-finalize-guard: queue_enable failed: {status:?}"
                ));
                return;
            }
            append_crash_log(format_args!(
                "menu-window-finalize-guard: hooked MenuWindowJob finalize 0x{addr:x} -- covers all five callers incl. MenuWindowJob::Run (the ~MenuWindowJob guard covers only 0x7ada50)"
            ));
        }
        Err(status) => {
            append_crash_log(format_args!(
                "menu-window-finalize-guard: MhHook::new(finalize) failed: {status:?}"
            ));
        }
    }
}

/// Install the ~MenuWindowJob doomed-window guard. Idempotent.
pub(crate) fn install_menu_window_job_dtor_guard() {
    if MENU_WINDOW_JOB_DTOR_TRACE_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "menu-window-job-guard: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(dtor_addr) = game_rva_for_hook(MENU_WINDOW_JOB_DTOR_RVA as u32) else {
        append_autoload_debug(format_args!(
            "menu-window-job-guard: failed to resolve dtor rva 0x{MENU_WINDOW_JOB_DTOR_RVA:x}"
        ));
        return;
    };
    let mut ok = true;
    match unsafe {
        MhHook::new(
            dtor_addr as *mut c_void,
            menu_window_job_dtor_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            MENU_WINDOW_JOB_DTOR_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            ok &= unsafe { hook.queue_enable() }.is_ok();
            crate::mh::leak_installed_hook(hook);
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "menu-window-job-guard: MhHook::new(dtor) failed: {status:?}"
            ));
            ok = false;
        }
    }
    if !ok {
        return;
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {
            MENU_WINDOW_JOB_DTOR_TRACE_INSTALLED.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "menu-window-job-guard: hooked ~MenuWindowJob 0x{dtor_addr:x}; doomed-window guard armed (nulls a doomed owningMenuWindow so the finalize skips its block; prevents the return-to-title AV at rva 0x7aedb7/0x7aee58)"
            ));
        }
        status => append_autoload_debug(format_args!(
            "menu-window-job-guard: MH_ApplyQueued failed: {status:?}"
        )),
    }
}

/// Records the ProfileSelect window's append/list position so a cloned row's Back can restore it.
#[cfg(feature = "quit-rows")]
pub(crate) fn install_system_quit_window_list_push_hook() {
    if SYSTEM_QUIT_WINDOW_LIST_PUSH_INSTALLED.load(Ordering::SeqCst)
        != SYSTEM_QUIT_WINDOW_LIST_PUSH_NOT_INSTALLED
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "system-quit-dup: MH_Initialize for MenuWindow list push hook failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(MENU_WINDOW_LIST_PUSH_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-dup: failed to resolve MenuWindow list push rva 0x{MENU_WINDOW_LIST_PUSH_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            system_quit_menu_window_list_push_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            SYSTEM_QUIT_WINDOW_LIST_PUSH_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "system-quit-dup: queue_enable MenuWindow list push hook failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    SYSTEM_QUIT_WINDOW_LIST_PUSH_INSTALLED
                        .store(SYSTEM_QUIT_WINDOW_LIST_PUSH_INSTALLED_YES, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "system-quit-dup: hooked MenuWindow list push 0x{addr:x}; will record ProfileSelect append/list for Back/removal restore state"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "system-quit-dup: MH_ApplyQueued MenuWindow list push hook failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "system-quit-dup: MhHook::new MenuWindow list push hook failed: {status:?}"
        )),
    }
}

/// Is the `MenuOffscrRendParam` param table absent from SoloParamRepository? True only during a quit
/// teardown (the world unload drops it); it stays resident through loads. Reproduces the game's own
/// check (`GetParamResCap(repo, MenuOffscrRendParam, 0) == NULL`) read-only.
pub(crate) unsafe fn menu_offscr_rend_param_table_absent(base: usize) -> bool {
    let repo = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            SOLO_PARAM_REPOSITORY_PTR_RVA,
            "SOLO_PARAM_REPOSITORY_PTR_RVA",
        ))
    }
    .unwrap_or(0);
    if repo == 0 {
        return false; // repo not up yet: not the quit teardown.
    }
    let Ok(getcap_addr) = game_rva(GET_PARAM_RESCAP_RVA as u32) else {
        return false;
    };
    let get_rescap: unsafe extern "system" fn(usize, u32, u32) -> usize =
        unsafe { std::mem::transmute(getcap_addr) };
    let rescap = unsafe { get_rescap(repo, MENU_OFFSCR_REND_PARAM_TYPE, 0) };
    rescap == 0
}

/// `LookupMenuOffscrRendParam` (inner, 2.7.2.0 0x140d41c40; rcx = out descriptor, edx = row id). See
/// `MENU_OFFSCR_REND_PARAM_LOOKUP_RVA` for the quit-to-desktop clean-kill rationale. When the param
/// table is absent (quit teardown), `ExitProcess(0)` for a fast clean exit instead of the game's
/// imminent DLPanic; otherwise forward unchanged.
pub(crate) unsafe extern "system" fn menu_offscr_rend_param_lookup_hook(out: usize, row: u32) {
    if let Some(base) = game_module_base().ok().filter(|&b| b != 0)
        && unsafe { menu_offscr_rend_param_table_absent(base) }
    {
        let n = QUIT_TO_DESKTOP_CLEAN_KILLS.fetch_add(1, Ordering::SeqCst) + 1;
        append_crash_log(format_args!(
            "quit-to-desktop: MenuOffscrRendParam table absent (quit teardown) #{n} row={row} -- native save already issued; clean ExitProcess(0) instead of the MenuOffscrRendParam DLPanic crash"
        ));
        unsafe { ExitProcess(0) };
    }
    let orig = MENU_OFFSCR_REND_PARAM_LOOKUP_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET || orig == 0 {
        return;
    }
    let f: unsafe extern "system" fn(usize, u32) = unsafe { std::mem::transmute(orig) };
    unsafe { f(out, row) };
}

/// Install the quit-to-desktop clean-kill guard. Idempotent.
pub(crate) fn install_quit_to_desktop_clean_kill_hook() {
    if MENU_OFFSCR_REND_PARAM_LOOKUP_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "quit-to-desktop: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(lookup_addr) = game_rva_for_hook(MENU_OFFSCR_REND_PARAM_LOOKUP_RVA as u32) else {
        append_autoload_debug(format_args!(
            "quit-to-desktop: failed to resolve MenuOffscrRendParam lookup rva 0x{MENU_OFFSCR_REND_PARAM_LOOKUP_RVA:x}"
        ));
        return;
    };
    let mut ok = true;
    match unsafe {
        MhHook::new(
            lookup_addr as *mut c_void,
            menu_offscr_rend_param_lookup_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            MENU_OFFSCR_REND_PARAM_LOOKUP_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            ok &= unsafe { hook.queue_enable() }.is_ok();
            crate::mh::leak_installed_hook(hook);
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "quit-to-desktop: MhHook::new(lookup) failed: {status:?}"
            ));
            ok = false;
        }
    }
    if !ok {
        return;
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => {
            MENU_OFFSCR_REND_PARAM_LOOKUP_INSTALLED.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "quit-to-desktop: hooked MenuOffscrRendParam lookup 0x{lookup_addr:x}; on quit the world teardown's absent param table triggers a clean ExitProcess(0) (save-then-kill) instead of the DLPanic crash"
            ));
        }
        status => append_autoload_debug(format_args!(
            "quit-to-desktop: MH_ApplyQueued failed: {status:?}"
        )),
    }
}

#[cfg(feature = "save-game-row")]
pub(crate) fn install_system_quit_save_game_text_hook() {
    if SYSTEM_QUIT_SAVE_GAME_TEXT_INSTALLED.load(Ordering::SeqCst)
        != SYSTEM_QUIT_SAVE_GAME_TEXT_NOT_INSTALLED
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "system-quit-save: MH_Initialize for text hook failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(MSG_REPOSITORY_GET_AND_FORMAT_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-save: failed to resolve MsgRepository::GetAndFormat rva 0x{MSG_REPOSITORY_GET_AND_FORMAT_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            crate::system_quit_save_game_get_and_format_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            SYSTEM_QUIT_SAVE_GAME_GET_AND_FORMAT_ORIG
                .store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "system-quit-save: queue_enable text hook failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    SYSTEM_QUIT_SAVE_GAME_TEXT_INSTALLED
                        .store(SYSTEM_QUIT_SAVE_GAME_TEXT_INSTALLED_YES, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "system-quit-save: hooked MsgRepository::GetAndFormat 0x{addr:x}; replacing native Quit rows GRMT/GRHK {SYSTEM_QUIT_FIRST_ROW_MENU_TEXT_ID}/{SYSTEM_QUIT_FIRST_ROW_LINEHELP_ID} and {SYSTEM_QUIT_SECOND_ROW_MENU_TEXT_ID}/{SYSTEM_QUIT_SECOND_ROW_LINEHELP_ID}; GRD:{SYSTEM_QUIT_SAVE_GAME_DIALOG_ID}"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "system-quit-save: MH_ApplyQueued text hook failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "system-quit-save: MhHook::new text hook failed: {status:?}"
        )),
    }
}

pub(crate) fn install_system_quit_save_game_confirm_hook() {
    if SYSTEM_QUIT_SAVE_GAME_CONFIRM_INSTALLED.load(Ordering::SeqCst)
        != SYSTEM_QUIT_SAVE_GAME_CONFIRM_NOT_INSTALLED
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "system-quit-save: MH_Initialize for confirm hook failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(SYSTEM_QUIT_RETURN_TITLE_REQUEST_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-save: failed to resolve return-title request rva 0x{SYSTEM_QUIT_RETURN_TITLE_REQUEST_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            crate::system_quit_save_game_return_title_request_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            SYSTEM_QUIT_SAVE_GAME_RETURN_TITLE_REQUEST_ORIG
                .store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "system-quit-save: queue_enable confirm hook failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    SYSTEM_QUIT_SAVE_GAME_CONFIRM_INSTALLED.store(
                        SYSTEM_QUIT_SAVE_GAME_CONFIRM_INSTALLED_YES,
                        Ordering::SeqCst,
                    );
                    append_autoload_debug(format_args!(
                        "system-quit-save: hooked native return-title request 0x{addr:x}; armed System Save Game confirmations become save-only + menu close"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "system-quit-save: MH_ApplyQueued confirm hook failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "system-quit-save: MhHook::new confirm hook failed: {status:?}"
        )),
    }
}

#[cfg(feature = "quit-rows")]
pub(crate) unsafe extern "system" fn system_quit_profile_load_activate_hook(
    dialog: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let orig = SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        append_autoload_debug(format_args!(
            "system-quit-dup: ProfileLoadDialog activation trampoline unset for dialog=0x{dialog:x} -- fail-closed return 0"
        ));
        return 0;
    }
    let original: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    let base = game_module_base().unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    let vt = unsafe { safe_read_usize(dialog) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    // `CS::ProfileLoadDialog`'s vtable (2.7.2.0 0x142b27b68) moves between builds, so it is
    // resolved; a refusal resolves to 0, which `vt_matches` screens out.
    let expected_vt = if base != TITLE_OWNER_SCAN_START_ADDRESS {
        er_game_base::mem::game_data_addr(
            base,
            PROFILE_LOAD_DIALOG_VTABLE_RVA,
            "PROFILE_LOAD_DIALOG_VTABLE_RVA",
        )
    } else {
        TITLE_OWNER_SCAN_START_ADDRESS
    };
    let vt_matches = expected_vt != TITLE_OWNER_SCAN_START_ADDRESS && vt == expected_vt;
    let hidden = SYSTEM_QUIT_REAL_WINDOWS_HIDDEN.load(Ordering::SeqCst) != 0;
    let profile_window = SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst);

    // Every activation logs its gate inputs, so one click names a failing condition.
    let flow_active_diag = SYSTEM_QUIT_PROFILE_LOAD_FLOW_ACTIVE.load(Ordering::SeqCst) != 0;
    append_autoload_debug(format_args!(
        "sqdiag: ProfileLoadDialog ACTIVATE dialog=0x{dialog:x} vt_match={} flow_active={flow_active_diag} (old-async: hidden={hidden} profile_window=0x{profile_window:x}) save_picker={} -> {}",
        vt_matches,
        SAVE_PICKER_MODE_ACTIVE.load(Ordering::SeqCst),
        if flow_active_diag && vt_matches {
            "ARM-load"
        } else {
            "forward-original(no-op)"
        }
    ));

    // Save-file picker: while the live 05_010 window is our directory browser, every slot
    // activation is a browse action (up / switch drive / enter dir / page / pick file), never a
    // load, and is never forwarded. This hook is the only picker input from this window, which is
    // why drive switching is a row. Routed first: at the title nothing is hidden.
    if SAVE_PICKER_MODE_ACTIVE.load(Ordering::SeqCst) != 0 && vt_matches {
        let cursor = unsafe { safe_read_i32(dialog + DIALOG_SLOT_CURSOR_B0C_OFFSET) }.unwrap_or(-1);
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_LAST_DIALOG.store(dialog, Ordering::SeqCst);
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_LAST_CURSOR.store(cursor as usize, Ordering::SeqCst);
        // Counted apart from slot arms so the total is not read as a load count
        // (er_telemetry_core::load_count).
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_PICKER_COUNT.fetch_add(1, Ordering::SeqCst);
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_COUNT.fetch_add(1, Ordering::SeqCst);
        return unsafe { save_picker_handle_activation(dialog, cursor) };
    }

    // Both inputs are known at click time: SYSTEM_QUIT_PROFILE_LOAD_FLOW_ACTIVE is set synchronously
    // when "Load Profile" is clicked, and the vtable is read here. `hidden` and `profile_window` are
    // set by run_post on a later frame, which a fast click raced on native Windows.
    let flow_active = SYSTEM_QUIT_PROFILE_LOAD_FLOW_ACTIVE.load(Ordering::SeqCst) != 0;
    let system_quit_profile_active = flow_active && vt_matches;
    if !system_quit_profile_active {
        return unsafe { original(dialog, b, c, d) };
    }

    let cursor = unsafe { safe_read_i32(dialog + DIALOG_SLOT_CURSOR_B0C_OFFSET) }.unwrap_or(-1);
    let bound = unsafe { safe_read_i32(dialog + DIALOG_SLOT_BOUND_B08_OFFSET) }.unwrap_or(-1);
    SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_LAST_DIALOG.store(dialog, Ordering::SeqCst);
    SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_LAST_CURSOR.store(cursor as usize, Ordering::SeqCst);
    SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_LAST_BOUND.store(bound as usize, Ordering::SeqCst);

    // The cursor is a row index, not a ProfileSummary slot: `05_010_ProfileSelect` lists only the
    // slots that exist (a one-character container with the character in slot 3 shows one row). The
    // resolution is the clamp -> row-list -> row -> `save_slot` chain `load_activate` walks; an
    // unresolvable row is `None` and forwards the native activation.
    let row_slot = er_quit_menu_core::profile_rows::profile_select_row_for_cursor(cursor, bound)
        .and_then(|row| unsafe { er_title_flow::profile_dialog_row_slot(dialog, row) });

    // A slot arm -- the activation that actually confirms a character load, one per user pick.
    SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_SLOT_COUNT.fetch_add(1, Ordering::SeqCst);
    SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_COUNT.fetch_add(1, Ordering::SeqCst);

    // The slot activation is the load confirmation: the product msgbox path suppresses the native
    // "load this profile?" MessageBox before it renders, so forwarding into the confirm chain
    // stalls every pick (observed 2026-07-02: 24 activations, zero loads). Arm the switch here and
    // cancel-close ProfileSelect natively. Not while a switch is in flight, and not for an
    // unresolved row or an empty slot (which would tear down to a clean title, then fail the
    // deserialize).
    let phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    // Without the rows the native activation is forwarded unchanged.
    #[cfg(feature = "quit-rows")]
    if phase == SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE
        && let Some(slot) = row_slot
    {
        if !unsafe { profile_slot_has_character(slot) } {
            append_autoload_debug(format_args!(
                "system-quit-dup: ProfileSelect slot activation IGNORED dialog=0x{dialog:x} cursor={cursor} bound={bound} row->slot={slot} -- slot holds no character; not arming a switch (would strand the game at a blank title)"
            ));
            return unsafe { original(dialog, b, c, d) };
        }
        let foreign_save_committed =
            match unsafe { system_quit_save_swap_prepare_selected_slot(slot) } {
                Ok(committed) => committed,
                Err(()) => return 0,
            };
        unsafe { system_quit_arm_quickload_autoload(slot, "ProfileSelectSlotActivate") };
        // The arm takes (phase leaves idle) only with the preserved System dialog present; if it
        // did not, the native activation is forwarded so the pick is not dropped.
        if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst) != SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE {
            // Baseline for `oracle_msgbox_builds_since_switch_arm`.
            let msgbox_baseline = er_title_flow::MSGBOX_BUILDER_LOG.load(Ordering::SeqCst);
            MSGBOX_BUILDS_AT_SWITCH_ARM.store(msgbox_baseline, Ordering::SeqCst);
            if let Ok(close_addr) = game_rva(SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_RVA) {
                let close_fn: unsafe extern "system" fn(usize) =
                    unsafe { std::mem::transmute(close_addr) };
                unsafe { close_fn(dialog) };
                SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_FIRED.store(1, Ordering::SeqCst);
                SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_COUNT.fetch_add(1, Ordering::SeqCst);
            }
            append_autoload_debug(format_args!(
                "system-quit-dup: ProfileSelect slot activation ARMED save-safe switch dialog=0x{dialog:x} cursor={cursor} bound={bound} row->slot={slot} foreign_save_committed={foreign_save_committed}; cancel-closed ProfileSelect -> return-title + clean-title fresh-deserialize of slot {slot}. NO OUTCOME IS CLAIMED HERE: this line is emitted BEFORE the return-title chain runs, so it can only say that THIS path builds no ProfileSelect load-confirm MessageBox. Whether the whole switch stayed at zero is oracle_msgbox_builds_since_switch_arm, baselined now at {msgbox_baseline} builds (run br-20260831-160354-2513 printed a flat \"zero MessageBox\" here 0.67s before one was built)"
            ));
            return 0;
        }
        append_autoload_debug(format_args!(
            "system-quit-dup: ProfileSelect slot activation direct-arm did NOT take (no preserved System dialog) dialog=0x{dialog:x} cursor={cursor} row->slot={slot}; forwarding native activation"
        ));
    }

    append_autoload_debug(format_args!(
        "system-quit-dup: ProfileSelect slot activation dialog ALLOWED dialog=0x{dialog:x} cursor={cursor} bound={bound} row->slot={row_slot:?} profile_window=0x{profile_window:x} phase={phase}; forwarding native (load-job Run remains guarded)"
    ));
    unsafe { original(dialog, b, c, d) }
}
