use super::*;

/// Save-safe verify-only own-load buffer-feed drive (one-shot, phased). Reads the .sl2 from disk,
/// slices slot `want_slot`'s plaintext body, installs+arms the gated 0x67c400 hook, calls the native
/// parser 0x67c590(slot) in-process so it parses our body, then reads back GameMan+0xc30 + the
/// PlayerGameData fingerprint. No SetState5, no autosave, no continue_confirm. Records presses==0.
pub(crate) unsafe fn own_load_drive(base: usize, gm: usize, owner: usize, want_slot: i32, n: u64) {
    const PHASE_INIT: usize = 0;
    const PHASE_DONE: usize = 1;
    const C30_ZERO: i32 = 0;
    static OWN_LOAD_PHASE: AtomicUsize = AtomicUsize::new(PHASE_INIT);
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let phase = OWN_LOAD_PHASE.load(Ordering::SeqCst);
    // Publish phase+1 so the readiness watcher tears down on terminal completion (PHASE_DONE -> 2).
    OWN_LOAD_PHASE_PUB.store(phase + 1, Ordering::SeqCst);
    if phase != PHASE_INIT {
        return;
    }
    if gm == null {
        return;
    }
    if want_slot < OWN_STEPPER_SLOT_ZERO {
        append_autoload_debug(format_args!(
            "own-load: needs an EXPLICIT slot (slot={want_slot}); set slot=N in er-quickload-autoload.txt -- ABORT (no-write)"
        ));
        OWN_LOAD_PHASE.store(PHASE_DONE, Ordering::SeqCst);
        return;
    }
    // (1) Read + slice the plaintext slot body: the engine's read path is FSM-gated, so own-load hands
    // it the buffer. A prior staged-source rejection is terminal; finish the phase without retrying.
    if own_load_save_rejection_terminal() {
        append_autoload_debug(format_args!(
            "own-load: terminal save rejection already published (fingerprint=0x{:016x}) -- probe transitions to PHASE_DONE without a resolver retry",
            own_load_save_rejection_fingerprint()
        ));
        OWN_LOAD_PHASE.store(PHASE_DONE, Ordering::SeqCst);
        OWN_LOAD_PHASE_PUB.store(PHASE_DONE + 1, Ordering::SeqCst);
        return;
    }
    let Some(sl2_bytes) = (unsafe { own_load_read_sl2_bytes(base) }) else {
        OWN_LOAD_PHASE.store(PHASE_DONE, Ordering::SeqCst);
        return;
    };
    let body: &[u8] = match er_save_loader::bnd4::slot_body(&sl2_bytes, want_slot as usize) {
        Ok(b) => b,
        Err(e) => {
            append_autoload_debug(format_args!(
                "own-load: slot_body(slot={want_slot}) failed: {e:?} -- ABORT (no-write)"
            ));
            OWN_LOAD_PHASE.store(PHASE_DONE, Ordering::SeqCst);
            return;
        }
    };
    // Leaked so it stays valid for the detour's memcpy; one slot body per session.
    let leaked: &'static [u8] = Box::leak(body.to_vec().into_boxed_slice());
    OWN_LOAD_BODY_PTR.store(leaked.as_ptr() as usize, Ordering::SeqCst);
    OWN_LOAD_BODY_LEN.store(leaked.len(), Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "own-load: sliced slot {want_slot} body len=0x{:x} (expected 0x{:x}) -> install+arm gate, call native parser 0x{:x}",
        leaked.len(),
        er_save_loader::bnd4::SLOT_BODY_LEN,
        er_game_base::mem::game_data_addr(base, DESERIALIZE_SLOT_RVA, "DESERIALIZE_SLOT_RVA")
    ));
    // (2) Install the gated 0x67c400 detour (harmless pass-through until armed).
    if !install_own_load_hook() {
        append_autoload_debug(format_args!(
            "own-load: hook install failed -- ABORT (no-write)"
        ));
        OWN_LOAD_PHASE.store(PHASE_DONE, Ordering::SeqCst);
        return;
    }
    let c30_before = unsafe { *((gm + GAME_MAN_SAVED_MAP_C30_OFFSET) as *const i32) };
    // (3) Set the gate, call native 0x67c590(slot) in-process, clear the gate. 0x67c590 does not
    // re-check b80 after the read (static-confirmed), so our al=1 + body flow into the native parse.
    OWN_LOAD_GATE.store(true, Ordering::SeqCst);
    let parser: unsafe extern "system" fn(i32) -> i32 = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(DESERIALIZE_SLOT_RVA, "DESERIALIZE_SLOT_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let pret = unsafe { parser(want_slot) };
    OWN_LOAD_GATE.store(false, Ordering::SeqCst);
    let fed = OWN_LOAD_FED_BYTES.load(Ordering::SeqCst);
    // (4) verify (read-back only): GameMan+0xc30 (map id) + the PlayerGameData char fingerprint.
    let c30 = unsafe { *((gm + GAME_MAN_SAVED_MAP_C30_OFFSET) as *const i32) };
    let ac0 = unsafe { *((gm + FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET) as *const i32) };
    let (fp_real, fp_level, fp_name_len) = unsafe { char_fingerprint(base) };
    let c30_real = c30 != GAME_MAN_C30_UNSET && c30 != C30_ZERO && c30 != FULLREAD_C30_M10_DEFAULT;
    if c30_real && fp_real {
        OWN_STEPPER_MOUNT_C30.store(c30, Ordering::SeqCst);
        OWN_STEPPER_DESER_FIRED.store(OWN_STEPPER_DESER_FIRED_OK, Ordering::SeqCst);
    }
    append_autoload_debug(format_args!(
        "own-load: VERIFY parser 0x{:x}(slot={want_slot}) ret={pret} fed_bytes=0x{fed:x} c30 0x{c30_before:x}->0x{c30:x} c30_real={c30_real} ac0={ac0} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) presses=0 (NO SetState5/NO save write)",
        er_game_base::mem::game_data_addr(base, DESERIALIZE_SLOT_RVA, "DESERIALIZE_SLOT_RVA")
    ));
    unsafe { dump_load_correctness(base, n) };
    // Owner diagnostic (pure reads): every continue_confirm owner candidate and its +0x284 (new-game
    // flag). *(GameDataMan+0x8) as owner crashed continue_confirm.
    //   title  = the threaded SetState-able title owner the caller validated (own_stepper_idx10),
    //   recipe = *(base + CONTINUE_MANAGER_GLOBAL_RVA + 8)  (the native-fullread commit recipe's literal),
    //   mgr_vt = *(base + CONTINUE_MANAGER_GLOBAL_RVA)      (the manager object's vtable ptr),
    //   gdm8   = *(GameDataMan + 0x8)                       (the prior crash owner).
    let read284 = |obj: usize| -> u8 {
        if obj == null {
            0
        } else {
            unsafe { safe_read_usize(obj + TITLE_OWNER_NEW_GAME_FLAG_284_OFFSET) }
                .map(|v| v as u8)
                .unwrap_or(0)
        }
    };
    // `game_data_addr_offset`, not `+ FULLREAD_OWNER_GDM_08`, so a refused (0) address stays 0.
    let recipe_owner = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr_offset(
            base,
            CONTINUE_MANAGER_GLOBAL_RVA,
            "CONTINUE_MANAGER_GLOBAL_RVA",
            FULLREAD_OWNER_GDM_08_OFFSET,
        ))
    }
    .unwrap_or(null);
    let manager_vtable = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            CONTINUE_MANAGER_GLOBAL_RVA,
            "CONTINUE_MANAGER_GLOBAL_RVA",
        ))
    }
    .unwrap_or(null);
    let game_data_man = game_data_man_ptr_or_null();
    let gdm8 = if game_data_man == null {
        null
    } else {
        unsafe { safe_read_usize(game_data_man + FULLREAD_OWNER_GDM_08_OFFSET) }.unwrap_or(null)
    };
    append_autoload_debug(format_args!(
        "own-load-OWNER-DIAG: title=0x{owner:x} (+284={}) recipe=0x{recipe_owner:x} (+284={}) mgr_vt=0x{manager_vtable:x} gdm8=0x{gdm8:x} (+284={})",
        read284(owner),
        read284(recipe_owner),
        read284(gdm8)
    ));
    // (5) Final step: armed levers in precedence order (verify-only is the default).
    //   * own_load_pump: build the LoadGame job with mss-derived ctx and pump its Run each frame from
    //     the recurring game task (deser -> m28 stream), transitioning on Success. Only the final
    //     SetState5 writes a save.
    //   * own_load_install_job: install the LoadGame MenuJob into owner+0x130 for STEP_MenuJobWait to
    //     tick; no SetState5, no save write.
    //   * own_load_continue: guarded continue_confirm/SetState5 (SetState5 autosaves).
    if own_load_pump_enabled() {
        unsafe { own_load_pump_fire(base, owner, c30, c30_real, fp_real, fp_level, n) };
    } else if own_load_install_job_enabled() {
        unsafe { own_load_install_job_fire(base, owner, c30, c30_real, fp_real, fp_level, n) };
    } else if own_load_continue_enabled() {
        unsafe { own_load_continue_fire(base, owner, c30, c30_real, fp_real, fp_level, n) };
    }
    OWN_LOAD_PHASE.store(PHASE_DONE, Ordering::SeqCst);
    OWN_LOAD_PHASE_PUB.store(PHASE_DONE + 1, Ordering::SeqCst);
}

/// Publish the arguments a deferred `own_load_continue_fire` needs so the game task can call back.
///
/// `c30_real` and `fp_real` are not stored: both are recomputed by the retry from the values it
/// passes, and `own_load_continue_fire` re-checks them itself before it writes anything.
fn defer_own_load_continue(base: usize, title_owner: usize, c30: i32, fp_level: u32) {
    OWN_LOAD_CONTINUE_DEFER_BASE.store(base, Ordering::SeqCst);
    OWN_LOAD_CONTINUE_DEFER_OWNER.store(title_owner, Ordering::SeqCst);
    OWN_LOAD_CONTINUE_DEFER_C30.store(c30 as usize, Ordering::SeqCst);
    OWN_LOAD_CONTINUE_DEFER_LEVEL.store(fp_level as usize, Ordering::SeqCst);
    OWN_LOAD_CONTINUE_DEFERRED.store(true, Ordering::SeqCst);
}

/// Call `own_load_continue_fire` again for a commit that was held back waiting on the title
/// teardown. Does nothing unless a commit is actually deferred.
///
/// The flag is taken, not read: only another hold re-arms it, so a commit that became ungrantable
/// stops after one retry.
///
/// # Safety
///
/// Game-task context. The callee re-checks every save-safety condition and aborts without a write
/// on any failure, so a stale owner cannot turn into a save.
pub(crate) unsafe fn own_load_continue_retry_deferred(n: u64) {
    if !OWN_LOAD_CONTINUE_DEFERRED.swap(false, Ordering::SeqCst) {
        return;
    }
    let base = OWN_LOAD_CONTINUE_DEFER_BASE.load(Ordering::SeqCst);
    let owner = OWN_LOAD_CONTINUE_DEFER_OWNER.load(Ordering::SeqCst);
    let deferred_c30 = OWN_LOAD_CONTINUE_DEFER_C30.load(Ordering::SeqCst) as i32;
    // Judge the live map: `continue_confirm` copies the live `GameMan+0xc30` into the title owner,
    // and a title that restarted during the hold resets it to the m10 default.
    let gm = crate::constants::game_man_ptr_or_null();
    let c30 = if gm > TITLE_OWNER_SCAN_START_ADDRESS {
        unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }.unwrap_or(GAME_MAN_C30_UNSET)
    } else {
        GAME_MAN_C30_UNSET
    };
    if c30 != deferred_c30 {
        append_autoload_debug(format_args!(
            "own-load-continue: deferred commit retry sees c30=0x{c30:x}, held at 0x{deferred_c30:x} -- judging the live value (#{n})"
        ));
    }
    let fp_level = OWN_LOAD_CONTINUE_DEFER_LEVEL.load(Ordering::SeqCst) as u32;
    let c30_real = c30 != GAME_MAN_C30_UNSET && c30 != 0 && c30 != FULLREAD_C30_M10_DEFAULT;
    let (fp_real, _live_level, _name_len) = unsafe { char_fingerprint(base) };
    unsafe { own_load_continue_fire(base, owner, c30, c30_real, fp_real, fp_level, n) };
}

static OWN_LOAD_CONTINUE_DEFERRED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static OWN_LOAD_CONTINUE_DEFER_BASE: AtomicUsize = AtomicUsize::new(0);
static OWN_LOAD_CONTINUE_DEFER_OWNER: AtomicUsize = AtomicUsize::new(0);
static OWN_LOAD_CONTINUE_DEFER_C30: AtomicUsize = AtomicUsize::new(0);
static OWN_LOAD_CONTINUE_DEFER_LEVEL: AtomicUsize = AtomicUsize::new(0);

/// Ask the title to close the menu the switch made it rebuild, and answer whether it is gone.
///
/// Which window may be asked is `crate::orphan_title_window`'s judgement, plus a vtable check:
/// `MENU_WINDOW_CLOSE_WITH_FAILED_RVA` closes any `MenuWindow`, including a `CS::MessageBoxDialog`.
/// A slot holding something this crate cannot name is left alone and the commit runs.
///
/// Returns `true` when the commit may proceed: the owner's `DLFixedVector<MenuWindow*>` at
/// `owner+0xe0` has drained to zero, or `TITLE_MENU_DRAIN_BUDGET_TICKS` is spent (a load is never
/// held hostage to a teardown). `false` while the engine is still working.
///
/// # Safety
///
/// Game-task context, and every read is a fault-tolerant `safe_read_usize`. The one call it makes
/// is the engine's own `CloseAsFailed(MenuWindow*)`, resolved through the build-checked resolver.
unsafe fn title_menu_drained_for_commit(base: usize, owner: usize, n: u64) -> bool {
    /// Ticks the commit will wait for the engine to finish its own teardown before giving up.
    ///
    /// Measured: at 240 the hold outlived the teardown (2026-09-11 20:21 run: close asked at
    /// `+36960ms`, a second world-loss line at `+37488ms`, then a real title screen). 12 stays well
    /// inside that 528 ms window.
    const TITLE_MENU_DRAIN_BUDGET_TICKS: usize = 12;
    static DRAIN_WAITED_TICKS: AtomicUsize = AtomicUsize::new(0);
    static CLOSE_REQUESTED_FOR_WINDOW: AtomicUsize = AtomicUsize::new(0);
    static CLOSE_REQUESTS_SPENT: AtomicUsize = AtomicUsize::new(0);
    /// One log line per run for an unrecognised holder slot.
    static DRAIN_WRONG_VTABLE_LOGGED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if owner == null {
        return true;
    }
    let Some(count) =
        (unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_WINDOW_COUNT_128_OFFSET) })
    else {
        return true;
    };
    if count == 0 {
        let waited = DRAIN_WAITED_TICKS.load(Ordering::SeqCst);
        if waited != 0 {
            append_autoload_debug(format_args!(
                "title-menu-drain: owner=0x{owner:x} window count reached 0 after {waited} tick(s) -- the engine reaped the title menu the switch rebuilt; commit may proceed (#{n})"
            ));
            DRAIN_WAITED_TICKS.store(0, Ordering::SeqCst);
            CLOSE_REQUESTED_FOR_WINDOW.store(0, Ordering::SeqCst);
            CLOSE_REQUESTS_SPENT.store(0, Ordering::SeqCst);
        }
        return true;
    }
    let window =
        unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }.unwrap_or(null);
    let spent = CLOSE_REQUESTS_SPENT.load(Ordering::SeqCst);
    let switch_committed =
        SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 1;
    if !crate::orphan_title_window::switch_title_menu_close_required(count, switch_committed, spent)
    {
        return true;
    }
    // `owner+0xe0` is element 0 of the title's `DLFixedVector<MenuWindow*>` (the base is 8-aligned,
    // so the vector's `-(int)base & 7` index fixup is 0); on every switch measured it holds the
    // rebuilt `CS::TitleTopDialog`. Anything else is refused here; the pump-side gate in
    // `system_quit_close_orphaned_title_window` judges by resource name.
    let window_vtable = if window == null {
        null
    } else {
        unsafe { safe_read_usize(window) }.unwrap_or(null)
    };
    let title_dialog_vtable = er_game_base::mem::game_data_addr(
        base,
        TITLE_TOP_DIALOG_VTABLE_RVA,
        "TITLE_TOP_DIALOG_VTABLE_RVA",
    );
    if window != null && window_vtable != title_dialog_vtable {
        if !DRAIN_WRONG_VTABLE_LOGGED.swap(true, Ordering::SeqCst) {
            append_autoload_debug(format_args!(
                "title-menu-drain: refused -- owner=0x{owner:x} holder+0xe0=0x{window:x} has vtable 0x{window_vtable:x}, not the TitleTopDialog 0x{title_dialog_vtable:x}; this crate does not close a window it cannot name (#{n})"
            ));
        }
        return true;
    }
    // Re-armed per window pointer: each switch rebuilds the title with a new `MenuWindow*`.
    if window != null && CLOSE_REQUESTED_FOR_WINDOW.swap(window, Ordering::SeqCst) != window {
        CLOSE_REQUESTS_SPENT.fetch_add(1, Ordering::SeqCst);
        er_telemetry_core::counters::ORPHAN_TITLE_WINDOW_CLOSE_REQUESTS
            .fetch_add(1, Ordering::SeqCst);
        match crate::gated_game_fn(
            MENU_WINDOW_CLOSE_WITH_FAILED_RVA,
            "MENU_WINDOW_CLOSE_WITH_FAILED_RVA",
        ) {
            Some(close_addr) => {
                // Build-checked address; signature from the 1.16.2 decompile of `FUN_1407ac890`
                // (one `MenuWindow*` in rcx, no return).
                let close: unsafe extern "system" fn(usize) =
                    unsafe { std::mem::transmute(close_addr) };
                unsafe { close(window) };
                append_autoload_debug(format_args!(
                    "title-menu-drain: asked CloseAsFailed 0x{close_addr:x} for the title window the switch rebuilt (owner=0x{owner:x} window=0x{window:x} count={count}) -- holding the commit so STEP_MenuJobWait can run the finalize 0x1407aed70 itself (#{n})"
                ));
            }
            None => {
                append_autoload_debug(format_args!(
                    "title-menu-drain: MENU_WINDOW_CLOSE_WITH_FAILED_RVA 0x{MENU_WINDOW_CLOSE_WITH_FAILED_RVA:x} did not resolve on this build -- committing without a drain, so the title menu will stay over the world (#{n})"
                ));
                return true;
            }
        }
    }
    let waited = DRAIN_WAITED_TICKS.fetch_add(1, Ordering::SeqCst) + 1;
    if waited >= TITLE_MENU_DRAIN_BUDGET_TICKS {
        append_autoload_debug(format_args!(
            "title-menu-drain: giving up after {waited} tick(s) with owner=0x{owner:x} count={count} window=0x{window:x} -- committing anyway; a character that loads under a stale title beats one that never loads (#{n})"
        ));
        DRAIN_WAITED_TICKS.store(0, Ordering::SeqCst);
        CLOSE_REQUESTED_FOR_WINDOW.store(0, Ordering::SeqCst);
        CLOSE_REQUESTS_SPENT.store(0, Ordering::SeqCst);
        return true;
    }
    false
}

/// Own-load final step: after the verify-only parse mounted a real c30 and character, fire the
/// guarded native `continue_confirm` 0x140b0fd50 -> `SetState5` 0x140b0f530. `continue_confirm` reads
/// owner = [rcx+8] off the shim, copies GameMan+0xc30 into owner+0xbc, then SetState(owner, 5).
///
/// The owner is the SetState-able title owner threaded in from `own_stepper_idx10`, not
/// *(GameDataMan+0x8), which crashed inside SetState5.
///
/// SetState5 autosaves, so any failed guard aborts with a logged no-write:
///   * `c30_real` (c30 != 0xa010000 m10-default, != 0xffffffff unset, != 0);
///   * `fp_real`: the PlayerGameData fingerprint is real;
///   * `title_owner` non-null and title_owner+0x284 (new-game flag) == 0 (the load branch).
///
/// A pure in-process native call: `simulated_button_presses_total` stays 0.
pub(crate) unsafe fn own_load_continue_fire(
    base: usize,
    title_owner: usize,
    c30: i32,
    c30_real: bool,
    fp_real: bool,
    fp_level: u32,
    n: u64,
) {
    // Log the runtime caller chain on every fire (static tracing of the arming path was wrong before).
    append_autoload_debug(format_args!(
        "OWN_LOAD_CONTINUE_FIRE ENTRY c30_real={c30_real} fp_real={fp_real} own_load_continue_enabled={} CALLERS: {}",
        own_load_continue_enabled(),
        crate::crashlog::trace_callers_summary(),
    ));
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // c30 + fingerprint guard. No level>=10 floor (the native-fullread path needs one against the
    // level-9 new-game preview): `c30_real` proves the slot's real map, and `fp_real` requires
    // level>=1 and a name, so low-level real characters pass.
    if !(c30_real && fp_real) {
        append_autoload_debug(format_args!(
            "own-load-continue: GUARD FAIL (c30=0x{c30:x} c30_real={c30_real} fp_real={fp_real} level={fp_level}) -- NO continue_confirm, NO SetState5, NO save write -> ABORT (save-safe)"
        ));
        return;
    }
    if title_owner == null {
        append_autoload_debug(format_args!(
            "own-load-continue: ABORT -- threaded title_owner is null -> no write"
        ));
        return;
    }
    let new_game_flag = match unsafe {
        safe_read_usize(title_owner + TITLE_OWNER_NEW_GAME_FLAG_284_OFFSET)
    } {
        Some(v) => v as u8,
        None => {
            append_autoload_debug(format_args!(
                "own-load-continue: ABORT -- title_owner+0x284 (new-game flag) unreadable (title_owner=0x{title_owner:x}) -> no write"
            ));
            return;
        }
    };
    if new_game_flag != FULLREAD_OWNER_NEW_GAME_OK {
        append_autoload_debug(format_args!(
            "own-load-continue: ABORT -- title_owner+0x284={new_game_flag} != 0 (continue_confirm LOAD branch requires the new-game flag clear) -> no write"
        ));
        return;
    }
    // Hold the commit until the engine takes down the title menu the switch rebuilt. The game
    // acquires `05_000_Title`/`05_001_Title_Logo` after the teardown, and `continue_confirm` then
    // takes `CS::TitleStep` to `STEP_PlayGame` mid job chain, so `STEP_MenuJobWait` never runs the
    // finalize (0x1407aed70; 1.16.2 `FUN_1407ada40`) that deregisters the window from
    // `CSMenuMan+0x90` (`br-20260913-162421-3421`: `owner_window_count=1` at `T_controllable`).
    //
    // Checked here because every path reaches this function, including `own-load-switch-reload`.
    // The recurring game task retries via `own_load_continue_retry_deferred`; the close is the
    // engine's own `CloseAsFailed`.
    if !unsafe { title_menu_drained_for_commit(base, title_owner, n) } {
        defer_own_load_continue(base, title_owner, c30, fp_level);
        return;
    }
    OWN_LOAD_CONTINUE_DEFERRED.store(false, Ordering::SeqCst);
    // Build the {[OWNER_IDX]=title_owner} shim and fire the native continue_confirm.
    let shim = &raw mut OWN_STEPPER_SHIM;
    unsafe { (*shim)[OWN_STEPPER_SHIM_OWNER_IDX] = title_owner };
    let shim_ptr = shim as usize;
    let confirm: unsafe extern "system" fn(usize) = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(CONTINUE_CONFIRM_RVA, "CONTINUE_CONFIRM_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    append_autoload_debug(format_args!(
        "own-load-continue: *** GUARD PASS -- COMMIT continue_confirm 0x{:x}(shim=0x{shim_ptr:x} title_owner=0x{title_owner:x}) c30=0x{c30:x} level={fp_level} title_owner+0x284=0 -- continue_confirm fires SetState5 internally (AUTOSAVES) presses=0 ***",
        er_game_base::mem::game_data_addr(base, CONTINUE_CONFIRM_RVA, "CONTINUE_CONFIRM_RVA")
    ));
    timeline_event(
        "T_own_load_continue",
        n,
        format_args!("c30=0x{c30:x} level={fp_level}"),
    );
    unsafe { confirm(shim_ptr) };
    // own_stepper_idx10 stops ticking once SetState5 starts, so snapshot the owner and its InGameStep
    // (owner+0x2e8, non-null at frame 0) for the recurring world-stream observer.
    OWN_LOAD_OWNER_CACHED.store(title_owner, Ordering::SeqCst);
    let ingame_cached = unsafe { safe_read_usize(title_owner + TITLE_OWNER_JOB_OFFSET) }
        .filter(|&v| v != null)
        .unwrap_or(0);
    OWN_LOAD_INGAMESTEP_CACHED.store(ingame_cached, Ordering::SeqCst);
    mark_own_load_forced_continue_handoff();
    append_autoload_debug(format_args!(
        "own-load-continue: continue_confirm returned -- native pump now streams the real world (#{n}); recurring world-stream observer ARMED (owner=0x{title_owner:x} ingame=0x{ingame_cached:x}) -> DONE"
    ));
}

/// Snapshot of the `owner+0x130` MenuJob slot (job, vtable, +0x70 seq, +0x68 built, +0x10 index).
/// Pure fault-tolerant reads.
fn own_load_install_job_slot_snapshot(slot_addr: usize) -> (usize, usize, usize, u8, usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let job = unsafe { safe_read_usize(slot_addr) }.unwrap_or(null);
    if job == null {
        return (null, null, null, 0, null);
    }
    let vtable = unsafe { safe_read_usize(job) }.unwrap_or(null);
    let inner_seq = unsafe { safe_read_usize(job + MENUJOB_INNER_SEQ_70_OFFSET) }.unwrap_or(null);
    let built_flag = unsafe { safe_read_usize(job + MENUJOB_BUILT_FLAG_68_OFFSET) }
        .map(|v| v as u8)
        .unwrap_or(0);
    let current_job_index =
        unsafe { safe_read_usize(job + MENUJOB_CURRENT_JOB_INDEX_10_OFFSET) }.unwrap_or(null);
    (job, vtable, inner_seq, built_flag, current_job_index)
}

/// LoadGame-job install lever (`own_load_install_job`): build the native LoadGame
/// `CS::MenuJobWithContext<LoadJobContext>` and push it into the title owner's `+0x130` MenuJob
/// queue. `CS::TitleStep::STEP_MenuJobWait` ticks `ExecuteMenuJob(&owner->+0x130)` every frame, so
/// the job self-builds (its `Run` builds the inner FixOrderJobSequence on the first tick: `+0x68`/
/// `+0x70` flip), deserializes the save and streams the world, without `SetState5`.
///
/// No save write: the factory allocates and copies a template, and the first-tick deser step
/// (`FUN_14082c330`) only reads the save (`AllocateAligned` -> read -> `SetSaveSlot` -> decrypt ->
/// `ReadBytes` -> dealloc). Static-verified against the runtime dump.
///
/// Static RE (2026-06-22): the factory `FUN_140826510(out, ctx_parent, slot, owner_ctx)` needs only
/// `out` and `slot` for the self-build; `ctx_parent`/`owner_ctx` are the outer profile-selection
/// context, captured by lambdas whose build-path derefs are null-guarded, so 0 is passed. If
/// `EnableProfileSelection` is set and the outer sequence ticks that sub-job, a captured-null deref
/// could fault. `catch_unwind` does not catch a hardware AV.
unsafe fn own_load_install_job_fire(
    base: usize,
    title_owner: usize,
    c30: i32,
    c30_real: bool,
    fp_real: bool,
    fp_level: u32,
    n: u64,
) {
    const NO_CTX: usize = 0;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // Never act on an unverified parse.
    if !(c30_real && fp_real) {
        append_autoload_debug(format_args!(
            "own-load-install-job: GUARD FAIL (c30=0x{c30:x} c30_real={c30_real} fp_real={fp_real} level={fp_level}) -- NO build/install -> ABORT (save-safe)"
        ));
        return;
    }
    if title_owner == null {
        append_autoload_debug(format_args!(
            "own-load-install-job: ABORT -- threaded title_owner is null -> no install (save-safe)"
        ));
        return;
    }
    let want_slot = OWN_STEPPER_SLOT.load(Ordering::SeqCst);
    let slot_addr = title_owner + TITLE_OWNER_MENUJOB_SLOT_130_OFFSET;
    let (b_job, b_vt, b_seq, b_built, b_idx) = own_load_install_job_slot_snapshot(slot_addr);
    append_autoload_debug(format_args!(
        "own-load-install-job: BEFORE slot=owner+0x130=0x{slot_addr:x} job=0x{b_job:x} vt=0x{b_vt:x} (expect IfElseJob 0x{:x}) +0x68_built={b_built} +0x70_seq=0x{b_seq:x} +0x10_idx=0x{b_idx:x} -- BUILD 0x{:x}(out,ctx=0,slot={want_slot},owner_ctx=0) presses=0",
        er_game_base::mem::game_data_addr(
            base,
            MENUJOB_IFELSE_VTABLE_RVA,
            "MENUJOB_IFELSE_VTABLE_RVA"
        ),
        er_game_base::mem::game_data_addr(base, LOADGAME_JOB_BUILD_RVA, "LOADGAME_JOB_BUILD_RVA"),
    ));
    // (a) Build into a local DLRefCountPtr (the factory writes the job ptr into *out, refcount 1).
    // LOADGAME_JOB_BUILD_RVA is the prologue-grounded entry of the menu-heap LoadGame-job factory;
    // signature from the 1.16.2 FUN_140826510 decompile (out, ctx_parent, save_slot, owner_ctx).
    let build: unsafe extern "system" fn(*mut usize, usize, i32, usize) -> *mut usize = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(LOADGAME_JOB_BUILD_RVA, "LOADGAME_JOB_BUILD_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let mut built_job: usize = 0;
    let build_ret = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        build(&raw mut built_job, NO_CTX, want_slot, NO_CTX)
    }));
    match build_ret {
        Ok(_) => {}
        Err(_) => {
            append_autoload_debug(format_args!(
                "own-load-install-job: BUILD PANICKED (caught) -- NO install -> ABORT (save-safe)"
            ));
            return;
        }
    }
    if built_job == null || built_job == 0 {
        append_autoload_debug(format_args!(
            "own-load-install-job: BUILD returned a NULL job (built_job=0x{built_job:x}) -- NO install -> ABORT (save-safe)"
        ));
        return;
    }
    let built_vt = unsafe { safe_read_usize(built_job) }.unwrap_or(null);
    append_autoload_debug(format_args!(
        "own-load-install-job: BUILD OK job=0x{built_job:x} vt=0x{built_vt:x} (expect LoadGame 0x{:x}) -- INSTALL via assign 0x{:x}(slot=0x{slot_addr:x}, src=&job)",
        er_game_base::mem::game_data_addr(
            base,
            MENUJOB_LOADGAME_VTABLE_RVA,
            "MENUJOB_LOADGAME_VTABLE_RVA"
        ),
        er_game_base::mem::game_data_addr(base, MENUJOB_ASSIGN_RVA, "MENUJOB_ASSIGN_RVA"),
    ));
    // (b) Append via PushBackJob, not a slot overwrite. owner+0x130 is a CS::MenuJobQueue (active
    // job +0x130, ring +0x138, count +0x178); a move-assign overwrite orphaned the IfElseJob's sibling
    // CS::MenuWindowJobs -> AV at CS::DLFixedVector::push_back (1.16.2 0x140733fea).
    // PushBackJob(queue_base=&owner+0x130, src=&built_job) appends behind the active IfElseJob
    // (AtomicIncrements the job, does not zero src). MENUJOB_PUSHBACK_RVA is the prologue-grounded
    // entry of CS::MenuJobQueue::PushBackJob (0x1407aa580; 1.16.2 0x1407a9250).
    let queue_count_before =
        unsafe { safe_read_i32(slot_addr + MENUJOB_QUEUE_COUNT_178_OFFSET) }.unwrap_or(-1);
    let pushback: unsafe extern "system" fn(*mut usize, *mut usize) -> *mut usize = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(MENUJOB_PUSHBACK_RVA, "MENUJOB_PUSHBACK_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let install_ret = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        pushback(slot_addr as *mut usize, &raw mut built_job)
    }));
    if install_ret.is_err() {
        append_autoload_debug(format_args!(
            "own-load-install-job: PUSHBACK PANICKED (caught) after build (job=0x{built_job:x}) -> ABORT"
        ));
        return;
    }
    // Expected after: active job unchanged (IfElseJob), queue count +0x178 grown by 1.
    let (a_job, a_vt, a_seq, a_built, a_idx) = own_load_install_job_slot_snapshot(slot_addr);
    let queue_count_after =
        unsafe { safe_read_i32(slot_addr + MENUJOB_QUEUE_COUNT_178_OFFSET) }.unwrap_or(-1);
    OWN_LOAD_INSTALL_JOB_FIRED.fetch_add(1, Ordering::SeqCst);
    // Cached for the recurring world-stream observer, as in own_load_continue_fire.
    OWN_LOAD_OWNER_CACHED.store(title_owner, Ordering::SeqCst);
    let ingame_cached = unsafe { safe_read_usize(title_owner + TITLE_OWNER_JOB_OFFSET) }
        .filter(|&v| v != null)
        .unwrap_or(0);
    OWN_LOAD_INGAMESTEP_CACHED.store(ingame_cached, Ordering::SeqCst);
    mark_own_load_forced_continue_handoff();
    timeline_event(
        "T_own_load_install_job",
        n,
        format_args!("c30=0x{c30:x} level={fp_level}"),
    );
    append_autoload_debug(format_args!(
        "own-load-install-job: *** APPENDED -- AFTER queue=owner+0x130=0x{slot_addr:x} active_job=0x{a_job:x} vt=0x{a_vt:x} (active stays IfElseJob 0x{:x}, NOT torn) active+0x68={a_built} +0x70=0x{a_seq:x} +0x10_idx=0x{a_idx:x} | queue_count {queue_count_before}->{queue_count_after} (expect +1) | our_job=0x{built_job:x} (LoadGame 0x{:x}) ingame=0x{ingame_cached:x} -- STEP_MenuJobWait pops+ticks queued job -> self-build -> deser -> world stream (NO SetState5/NO save write) presses=0 (#{n}) -> DONE ***",
        er_game_base::mem::game_data_addr(
            base,
            MENUJOB_IFELSE_VTABLE_RVA,
            "MENUJOB_IFELSE_VTABLE_RVA"
        ),
        er_game_base::mem::game_data_addr(
            base,
            MENUJOB_LOADGAME_VTABLE_RVA,
            "MENUJOB_LOADGAME_VTABLE_RVA"
        ),
    ));
    let _ = (b_seq, b_idx, b_built, b_vt, b_job);
}

/// Path B: build the LoadGame job with dialog-derived ctx and store it for the recurring per-frame
/// private pump (`own_load_pump_tick`), which ticks its `Run` until it self-builds, deserializes,
/// map-streams (m28 mount) and reaches `state==Success`, then drives the title->ingame transition
/// once. Nothing is installed (no owner+0x130, no MenuJobQueue, no CSMenuMan dialog).
///
/// Build via `LOADGAME_JOB_BUILD_RVA(out, ctx_parent, save_slot, owner_ctx)` (0x1408279b0; 1.16.2
/// `FUN_140826510`) with the non-null ctx of the golden Continue trace: a ctx=0 build AV'd when the
/// outer profile-selection sub-job dereferenced the captured null.
///
/// No save write here: the build copies a template and the first-tick deser step (1.16.1 dump
/// `FUN_14082c330`) only reads the save. The transition is separately gated in `own_load_pump_tick`.
unsafe fn own_load_pump_fire(
    base: usize,
    title_owner: usize,
    c30: i32,
    c30_real: bool,
    fp_real: bool,
    fp_level: u32,
    n: u64,
) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // Never act on an unverified parse.
    if !(c30_real && fp_real) {
        append_autoload_debug(format_args!(
            "own-load-pump: GUARD FAIL (c30=0x{c30:x} c30_real={c30_real} fp_real={fp_real} level={fp_level}) -- NO build -> ABORT (save-safe)"
        ));
        return;
    }
    if title_owner == null {
        append_autoload_debug(format_args!(
            "own-load-pump: ABORT -- threaded title_owner is null -> no build (save-safe)"
        ));
        return;
    }
    if OWN_LOAD_PUMP_JOB.load(Ordering::SeqCst) != 0 {
        // Already built and armed.
        return;
    }
    // The factory's owner_ctx (r9) and ctx_parent (rdx) come from the live CS::TitleTopDialog, not
    // CSMenuSystemSaveLoad: the golden factory site reads `mov 0xa38(%r13),%r9` with r13 = the dialog.
    // The dialog is at owner+0xe0 (vtable-gated, as in locate_live_loadgame_node).
    let dialog = unsafe { safe_read_usize(title_owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }
        .filter(|&v| v != null && v != 0)
        .unwrap_or(0);
    let dialog_vt = if dialog != 0 {
        unsafe { safe_read_usize(dialog) }.unwrap_or(0)
    } else {
        0
    };
    if dialog == 0
        || dialog_vt
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_TOP_DIALOG_VTABLE_RVA,
                "TITLE_TOP_DIALOG_VTABLE_RVA",
            )
    {
        append_autoload_debug(format_args!(
            "own-load-pump: ABORT -- live TitleTopDialog not up (owner+0x{:x}=0x{dialog:x} vt=0x{dialog_vt:x} want 0x{:x}) -> no build (save-safe)",
            TITLE_OWNER_MENU_HOLDER_E0_OFFSET,
            er_game_base::mem::game_data_addr(
                base,
                TITLE_TOP_DIALOG_VTABLE_RVA,
                "TITLE_TOP_DIALOG_VTABLE_RVA"
            )
        ));
        return;
    }
    let ctx_parent = dialog + DIALOG_CTX_PARENT_50_OFFSET;
    // owner_ctx = *(dialog+0xa38) = CS::TitleFlowContext, written unconditionally by the dialog ctor
    // (1.16.1 dump 0x1409a82d0). Fail closed if it is not a plausible heap pointer (NULL AV'd).
    let raw_owner_ctx =
        unsafe { safe_read_usize(dialog + DIALOG_OWNER_CTX_A38_OFFSET) }.unwrap_or(0);
    if !(raw_owner_ctx > OWNER_CTX_MIN_PLAUSIBLE_PTR && raw_owner_ctx < OWNER_CTX_MAX_PLAUSIBLE_PTR)
    {
        append_autoload_debug(format_args!(
            "own-load-pump: ABORT -- owner_ctx *(dialog+0x{:x})=0x{raw_owner_ctx:x} is not a plausible TitleFlowContext (dialog=0x{dialog:x}) -> no build (save-safe)",
            DIALOG_OWNER_CTX_A38_OFFSET
        ));
        return;
    }
    let owner_ctx = raw_owner_ctx;
    let want_slot = OWN_STEPPER_SLOT.load(Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "own-load-pump: BUILD 0x{:x}(out, ctx_parent=dialog+0x{:x}=0x{ctx_parent:x}, slot={want_slot}, owner_ctx=*(dialog+0x{:x})=0x{owner_ctx:x}) dialog=0x{dialog:x} -- CORRECTED dialog-derived ctx (golden Continue args) presses=0",
        er_game_base::mem::game_data_addr(base, LOADGAME_JOB_BUILD_RVA, "LOADGAME_JOB_BUILD_RVA"),
        DIALOG_CTX_PARENT_50_OFFSET,
        DIALOG_OWNER_CTX_A38_OFFSET,
    ));
    // Same factory and signature as in `own_load_install_job_fire`.
    let build: unsafe extern "system" fn(*mut usize, usize, i32, usize) -> *mut usize = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(LOADGAME_JOB_BUILD_RVA, "LOADGAME_JOB_BUILD_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let mut built_job: usize = 0;
    let build_ret = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        build(&raw mut built_job, ctx_parent, want_slot, owner_ctx)
    }));
    if build_ret.is_err() {
        append_autoload_debug(format_args!(
            "own-load-pump: BUILD PANICKED (caught) -- NO pump -> ABORT (save-safe)"
        ));
        return;
    }
    if built_job == null || built_job == 0 {
        append_autoload_debug(format_args!(
            "own-load-pump: BUILD returned a NULL job (built_job=0x{built_job:x}) -- NO pump -> ABORT (save-safe)"
        ));
        return;
    }
    let built_vt = unsafe { safe_read_usize(built_job) }.unwrap_or(null);
    let built_flag = unsafe { safe_read_usize(built_job + MENUJOB_BUILT_FLAG_68_OFFSET) }
        .map(|v| v as u8)
        .unwrap_or(0);
    // Arm the private pump and cache owner/InGameStep for the recurring observer.
    OWN_LOAD_PUMP_JOB.store(built_job, Ordering::SeqCst);
    OWN_LOAD_OWNER_CACHED.store(title_owner, Ordering::SeqCst);
    let ingame_cached = unsafe { safe_read_usize(title_owner + TITLE_OWNER_JOB_OFFSET) }
        .filter(|&v| v != null)
        .unwrap_or(0);
    OWN_LOAD_INGAMESTEP_CACHED.store(ingame_cached, Ordering::SeqCst);
    mark_own_load_forced_continue_handoff();
    timeline_event(
        "T_own_load_pump_build",
        n,
        format_args!("c30=0x{c30:x} level={fp_level}"),
    );
    append_autoload_debug(format_args!(
        "own-load-pump: *** BUILT job=0x{built_job:x} vt=0x{built_vt:x} (expect LoadGame 0x{:x}) +0x68_built={built_flag} -- ARMED private per-frame pump (NO owner+0x130 install, NO queue, NO dialog) ingame=0x{ingame_cached:x} -- recurring task will tick Run each frame -> self-build -> deser -> m28 stream -> SetState5 transition on Success presses=0 (#{n}) ***",
        er_game_base::mem::game_data_addr(
            base,
            MENUJOB_LOADGAME_VTABLE_RVA,
            "MENUJOB_LOADGAME_VTABLE_RVA"
        ),
    ));
}

/// Path B per-frame private pump (recurring game task). Ticks the armed LoadGame job's `Run` as
/// native `ExecuteMenuJob` does (zero-init `MenuJobResult`, `FD4Time` carrying the frame delta).
/// On `state==Success` (deser + map done, m28 mounted) it drives the transition once through
/// `own_load_continue_fire`, re-checking `c30_real && fp_real` from live state, then latches
/// `OWN_LOAD_PUMP_DONE`. The pump itself writes no save.
pub(crate) unsafe fn own_load_pump_tick(base: usize, gm: usize, frame_delta: f32) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let job = OWN_LOAD_PUMP_JOB.load(Ordering::SeqCst);
    if job == 0 || job == null {
        return;
    }
    if OWN_LOAD_PUMP_DONE.load(Ordering::SeqCst) {
        return;
    }
    // As native ExecuteMenuJob/STEP_MenuJobWait: a zero-init MenuJobResult (8 bytes) and an FD4Time
    // (16 bytes) whose +0x8 f32 is the frame delta (Run reads time+8 and writes the FD4Time vtable
    // into time+0 itself). Both buffers are FD4_TIME_SIZE.
    let mut result: [u8; FD4_TIME_SIZE] = [0u8; FD4_TIME_SIZE]; // >= MENUJOB_RESULT_SIZE; zero state.
    let mut time: [u8; FD4_TIME_SIZE] = [0u8; FD4_TIME_SIZE];
    time[FD4_TIME_DELTA_8_OFFSET..FD4_TIME_DELTA_8_OFFSET + core::mem::size_of::<f32>()]
        .copy_from_slice(&frame_delta.to_le_bytes());
    let result_ptr = result.as_mut_ptr() as usize;
    let time_ptr = time.as_mut_ptr() as usize;
    // Run(this /*rcx*/, result /*rdx*/, time /*r8*/, param4 /*r9*/) -> *MenuJobResult.
    // LOADGAME_JOB_RUN_RVA is the prologue-grounded entry of the LoadGame MenuJobWithContext::Run
    // (vtable+0x10); signature from the decompile of FUN_140826e40.
    let run: unsafe extern "system" fn(usize, usize, usize, usize) -> usize = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(LOADGAME_JOB_RUN_RVA, "LOADGAME_JOB_RUN_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let run_ret = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        run(job, result_ptr, time_ptr, 0)
    }));
    let fired = OWN_LOAD_PUMP_FIRED.fetch_add(1, Ordering::SeqCst) + 1;
    if run_ret.is_err() {
        OWN_LOAD_PUMP_DONE.store(true, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "own-load-pump: Run PANICKED (caught) at pump #{fired} (job=0x{job:x}) -> latch DONE, no transition (save-safe)"
        ));
        return;
    }
    // Result state (+0x0) and inner deser sub-code (+0x4).
    let state = i32::from_le_bytes([
        result[MENUJOB_RESULT_STATE_0_OFFSET],
        result[MENUJOB_RESULT_STATE_0_OFFSET + 1],
        result[MENUJOB_RESULT_STATE_0_OFFSET + 2],
        result[MENUJOB_RESULT_STATE_0_OFFSET + 3],
    ]);
    let subcode = i32::from_le_bytes([
        result[MENUJOB_RESULT_SUBCODE_4_OFFSET],
        result[MENUJOB_RESULT_SUBCODE_4_OFFSET + 1],
        result[MENUJOB_RESULT_SUBCODE_4_OFFSET + 2],
        result[MENUJOB_RESULT_SUBCODE_4_OFFSET + 3],
    ]);
    OWN_LOAD_PUMP_STATE.store(i64::from(state), Ordering::SeqCst);
    OWN_LOAD_PUMP_SUBCODE.store(i64::from(subcode), Ordering::SeqCst);
    // Job header diagnostics: +0x68 built flag flips 0->1 on self-build, +0x70 inner-seq ptr 0->built.
    let built_flag = unsafe { safe_read_usize(job + MENUJOB_BUILT_FLAG_68_OFFSET) }
        .map(|v| v as u8)
        .unwrap_or(0);
    let inner_seq = unsafe { safe_read_usize(job + MENUJOB_INNER_SEQ_70_OFFSET) }.unwrap_or(null);
    if fired == 1 || fired.is_multiple_of(OWN_LOAD_STREAM_LOG_INTERVAL) {
        append_autoload_debug(format_args!(
            "own-load-pump: pump #{fired} Run(job=0x{job:x}) state={state} (1=Continue 2=Success 3=Failed) subcode={subcode} (deser 5/2/6) +0x68_built={built_flag} +0x70_seq=0x{inner_seq:x} delta={frame_delta}"
        ));
    }
    if state <= MENUJOB_STATE_CONTINUE {
        return;
    }
    // Terminal: Success (2) or Failed (3). A drain hold in `own_load_continue_fire` retries through
    // `own_load_continue_retry_deferred`, not this pump, so latching here is right.
    OWN_LOAD_PUMP_DONE.store(true, Ordering::SeqCst);
    if state == MENUJOB_STATE_FAILED {
        append_autoload_debug(format_args!(
            "own-load-pump: pump #{fired} reached state=Failed(3) subcode={subcode} -- deser/map FAILED -> NO transition, latch DONE (save-safe)"
        ));
        return;
    }
    // Success: re-verify from live state (the pump can change GameMan+0xc30) before the guarded
    // SetState5 transition.
    let owner = OWN_LOAD_OWNER_CACHED.load(Ordering::SeqCst);
    let c30_live = if gm != null && gm != 0 {
        unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }.unwrap_or(0)
    } else {
        0
    };
    let c30_real =
        c30_live != GAME_MAN_C30_UNSET && c30_live != 0 && c30_live != FULLREAD_C30_M10_DEFAULT;
    let (fp_real, fp_level, _fp_name_len) = unsafe { char_fingerprint(base) };
    append_autoload_debug(format_args!(
        "own-load-pump: *** pump #{fired} reached state=Success(2) subcode={subcode} -- deser+map-stream DONE (m28 mounted); driving title->ingame transition ONCE (owner=0x{owner:x} c30_live=0x{c30_live:x} c30_real={c30_real} fp_real={fp_real} level={fp_level}) ***"
    ));
    // `own_load_continue_fire` re-checks c30_real && fp_real and the new-game flag and aborts with
    // no write on any failure.
    unsafe {
        own_load_continue_fire(base, owner, c30_live, c30_real, fp_real, fp_level, fired);
    }
}
