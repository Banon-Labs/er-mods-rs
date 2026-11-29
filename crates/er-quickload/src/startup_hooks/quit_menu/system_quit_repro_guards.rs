use super::*;

pub(crate) unsafe extern "system" fn system_quit_profile_load_confirmed_hook(
    action_obj: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let orig = SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        append_autoload_debug(format_args!(
            "system-quit-dup: ProfileLoadDialog confirmed-load trampoline unset for action=0x{action_obj:x} -- fail-closed return 0"
        ));
        return 0;
    }
    // Through the union's own shape: this rides `mh_install_hook_once` -> `register_union_hook`,
    // so the slot may hold the next handler on the address rather than the game trampoline.
    let original: crate::mh::UnionFn = unsafe { std::mem::transmute(orig) };
    let dialog =
        unsafe { safe_read_usize(action_obj + 0x8) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    let profile_window = SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst);
    let system_quit_profile_active = dialog != TITLE_OWNER_SCAN_START_ADDRESS
        && profile_window != 0
        && dialog == profile_window
        && SYSTEM_QUIT_REAL_WINDOWS_HIDDEN.load(Ordering::SeqCst) != 0;
    if !system_quit_profile_active {
        return unsafe { original(action_obj, b, c, d) };
    }

    if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst) >= SYSTEM_QUIT_QUICKLOAD_PHASE_CONFIRMED
        && SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_BLOCK_COUNT.load(Ordering::SeqCst) != 0
    {
        // Close ProfileSelect with the native cancel/back close (`MENU_WINDOW_CLOSE_WITH_FAILED_RVA`;
        // 1.16.1 dump FUN_1407ac980: SetResult(Failed) + window close vmethod) instead of arming the
        // load. Arming it (load_job_ctx+0x14c=2, the Success-close path) starts an in-world load
        // transition (GameMan.saveState/b80 -> 2 -> DoSaveStuff) that, even with the deserialize
        // (0x14067c590; 1.16.2 FUN_14067b290) skipped, sticks at a loading screen and blocks the
        // return-title chain (observed 2026-07-01: save_state=3, functor_call_count=0). Runs in
        // menu-pump ownership, once.
        let load_job_ctx = unsafe { safe_read_usize(dialog + 0x1cc8) }.unwrap_or(0);
        if dialog != 0 && dialog != TITLE_OWNER_SCAN_START_ADDRESS {
            match game_rva(SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_RVA) {
                Ok(close_addr) => {
                    let close_fn: unsafe extern "system" fn(usize) =
                        unsafe { std::mem::transmute(close_addr) };
                    unsafe { close_fn(dialog) };
                    SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_FIRED.store(1, Ordering::SeqCst);
                    SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_COUNT.fetch_add(1, Ordering::SeqCst);
                }
                Err(_) => append_autoload_debug(format_args!(
                    "system-quit-dup: confirm cancel-close ABORT -- failed to resolve close rva 0x{SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_RVA:x}"
                )),
            }
        }
        SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_BLOCK_COUNT.fetch_add(1, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "system-quit-dup: ProfileSelect confirm CANCEL-CLOSED action=0x{action_obj:x} dialog=0x{dialog:x} load_job_ctx=0x{load_job_ctx:x}; NO load-mode armed -> no in-world load transition -> return-title tears down + autoload loads at clean title"
        ));
        return 0;
    }

    SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_ALLOW_COUNT.fetch_add(1, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "system-quit-dup: ProfileSelect confirmed-load transition ALLOWED action=0x{action_obj:x} dialog=0x{dialog:x}; actual load/deser is guarded at LoadJobContext::Run"
    ));
    unsafe { original(action_obj, b, c, d) }
}

/// Portrait retarget + boot-view cover rearm for a ProfileSelect character switch. Game thread only.
///
/// Make-before-break: retarget the spare/render to the selected slot (`portrait_target_slot`
/// returns it) and re-engage the drive, but leave LOADING_BG_PORTRAIT_RGBA /
/// PROFILE_HAVE_KEYED_FRAME so the prior masked head shows until the new model's first keyed frame.
/// The stale spare candidate and the depth-mask cache are dropped so both are rebuilt for the new
/// character.
pub(crate) unsafe fn portrait_retarget_and_rearm_for_switch(selected_slot: i32, source: &str) {
    PROFILE_SPARE_CANDIDATE.store(0, Ordering::SeqCst);
    PROFILE_SPARE_CANDIDATE_MODEL.store(0, Ordering::SeqCst);
    PROFILE_BAKE_RGBA_CAPTURED.store(0, Ordering::SeqCst);
    invalidate_portrait_depth_mask();
    // Orphan reclaim at the confirm press. The prior window's spared renderer parks in
    // PROFILE_SPARE_ORPHAN, and the switch path never fires the native teardown-all that
    // profile_renderer_teardown_spare_hook reclaims it in, so it kept rendering the previous head
    // into the next window's readback (run jsm-slotstats2-switchqa, 2026-07-06).
    let orphan = PROFILE_SPARE_ORPHAN.swap(0, Ordering::SeqCst);
    if orphan != 0 {
        let deleted = unsafe { delay_delete_enqueue_renderer(orphan) };
        ownership_release(OwnedClass::SparedRenderer);
        append_autoload_debug(format_args!(
            "loading-portrait: reclaimed prior spared renderer 0x{orphan:x} at switch confirm via CSDelayDeleteMan enqueued={deleted} (second-load foreign-head fix)"
        ));
    }
    PROFILE_PORTRAIT_RETARGETS.fetch_add(1, Ordering::SeqCst);
    // Patch the offscreen-size row now, before this switch's profile-table builds (ours and the
    // native TitleTopDialog rebuild), so every renderer snapshots the full-size RT; waiting for the
    // loaded-slot flip left it native 128 (run 20260730-202840).
    {
        let base = er_game_base::mem::game_module_base().unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
        if base != 0 && base != TITLE_OWNER_SCAN_START_ADDRESS {
            let patched = unsafe { patch_profile_offscreen_size_for_slot(base, selected_slot) };
            if !patched {
                append_autoload_debug(format_args!(
                    "loading-portrait: offscreen-size row patch DID NOT land for selected slot {selected_slot} at retarget -- switch-window portrait will build native-size (256) until a later patch succeeds"
                ));
            }
        }
    }
    // Consumed by the first publish after this confirm (oracle_portrait_confirm_to_publish_ms).
    PORTRAIT_CONFIRM_MS.store(
        crate::boot_view_epoch_ms().max(1) as usize,
        Ordering::SeqCst,
    );
    append_autoload_debug(format_args!(
        "loading-portrait: RETARGET to selected slot {selected_slot} at confirm (make-before-break: drive re-engaged, prior masked head holds until the new keyed frame; source={source})"
    ));
    rearm_boot_progress_for_own_menu_load(selected_slot, source);
}

/// Hand System->Quit->Load Character back so it works a second time, and a third.
///
/// Everything this touches is a one-shot the switch just spent: the native return-title request
/// fires only while `RETURN_TITLE_REQUEST_COUNT == 0`, the menu-pump submit only while
/// `DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT == 0`, and the final functor is a
/// `FINAL_FUNCTOR_CALL_COUNT` compare_exchange 0 -> 1. Left spent, the next switch never tears the
/// old world down. The menu-window trackers still point at the windows this switch destroyed, and
/// the quit menu's hide keys off a tracked window being valid.
///
/// Call only after the load has been committed. At arm time the counters are re-consumed by the
/// teardown in flight and even a single switch bounces back to the title (bisect 2026-07-02). At the
/// commit point `SYSTEM_QUIT_QUICKLOAD_PHASE` is out of every return-title gate's range and
/// `GameMan+0xbc4` is 0, so handing the counters back opens nothing until the next arm.
pub(crate) unsafe fn system_quit_rearm_switch_for_next_load(source: &str) {
    let spent = (
        SYSTEM_QUIT_QUICKLOAD_RETURN_TITLE_REQUEST_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_RETURN_TITLE_FINAL_FUNCTOR_CALL_COUNT.load(Ordering::SeqCst),
    );
    SYSTEM_QUIT_QUICKLOAD_RETURN_TITLE_REQUEST_COUNT.store(0, Ordering::SeqCst);
    SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT.store(0, Ordering::SeqCst);
    SYSTEM_QUIT_RETURN_TITLE_FINAL_FUNCTOR_CALL_COUNT.store(0, Ordering::SeqCst);
    unsafe { system_quit_reset_profile_select_state(source) };
    SYSTEM_QUIT_INGAME_TOP_WINDOW.store(0, Ordering::SeqCst);
    SYSTEM_QUIT_OPTION_SETTING_WINDOW.store(0, Ordering::SeqCst);
    // `load=` differs per switch, so the debug log's repeat filter does not drop the second line
    // (every switch hands back 1/1/1; run br-20260905-215045-c4c6 logged two re-arms as one).
    let load = SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.load(Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "system-quit-quickload: System->Quit->Load Character re-armed for the next load (load={load} source={source}) -- handed back the return-title one-shots this switch spent (request={} chain_submit={} final_functor={} -> 0/0/0) and dropped the destroyed IngameTop/OptionSetting/ProfileSelect window trackers; without this the next switch submits nothing, never tears the old world down, and opens its quit menu over a dead ProfileSelect",
        spent.0, spent.1, spent.2
    ));
}

pub(crate) unsafe fn system_quit_arm_quickload_autoload(selected_slot: i32, source: &str) {
    const NO_SLOT: usize = usize::MAX;
    if selected_slot < 0 {
        append_autoload_debug(format_args!(
            "system-quit-quickload: not arming autoload from {source} -- invalid selected_slot={selected_slot}"
        ));
        return;
    }
    let system_dialog = SYSTEM_QUIT_QUICKLOAD_RETURN_CHAIN_SYSTEM_DIALOG.load(Ordering::SeqCst);
    if system_dialog == 0 || system_dialog == TITLE_OWNER_SCAN_START_ADDRESS {
        SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.store(NO_SLOT, Ordering::SeqCst);
        SYSTEM_QUIT_QUICKLOAD_RETURN_CHAIN_SYSTEM_DIALOG.store(0, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "system-quit-quickload: not arming direct native chain from {source} -- missing preserved original System dialog selected_slot={selected_slot}"
        ));
        return;
    }
    // The CSGaitemImp deserialize/lookup/finalize guards stay uninstalled: emptying gaitemInsTable
    // handles left a non-canonical entry that crashed GetGaitemIns->GetGaitemHandle (2.7.2.0
    // 0x6723c0), and they would corrupt the autoload's own post-title load while phase is 1..3.
    //
    // The load-only guard keeps the picked slot from deserializing into the live world; it forwards
    // the real load at a clean title.
    install_system_quit_inworld_load_guard();
    // Neutralizes the native RequestLoadSlot (1.16.1 dump FUN_14067b2f0) so GameMan.saveState/b80
    // never reaches 2 during the switch: that NowLoading transition froze the menu pump.
    install_system_quit_request_load_slot_guard();
    // install_system_quit_gaitem_deserialize_hook() is not wired here (reverted 2026-07-16): its
    // skip path during the return-title transition leaves the gaitem singleton inconsistent and the
    // game DL_PANICs from the gaitem code (game+0x672b43 on 2.7.2.0, 0x671843 on 1.16.2), breaking
    // the first switch. The stale-table AV it was meant to backstop (0x67271a on 2.7.2.0, 0x67141a on
    // 1.16.2) on the 2nd+ consecutive switch is still open.
    //
    // The clean-title confirm must drive a fresh deserialize of this switch's picked slot.
    SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.store(0, Ordering::SeqCst);
    // The orphaned-title-window close budget and its one-shot diagnostics are per switch
    // (`MAX_CLOSE_REQUESTS_PER_SWITCH`); this is where a switch begins.
    er_telemetry_core::counters::ORPHAN_TITLE_WINDOW_CLOSE_REQUESTS.store(0, Ordering::SeqCst);
    crate::startup_hooks::quit_menu::profile_rows_system_quit_menu::reset_orphan_title_window_diagnostics();
    // Lets every switch drive its own picked-slot feed-deserialize -> continue_confirm
    // (own_load_switch_reload_fire).
    SYSTEM_QUIT_SWITCH_MENU_FREE_RELOAD_FIRED.store(0, Ordering::SeqCst);
    // A stale SWITCH_RELOAD_FD4IO_COMMITTED=1 made own_load_switch_reload_fire short-circuit, so
    // FRESH_DESER_DONE stayed 0 and the b78 guard wrote requestedSaveSlotLoad=-1 every frame (the
    // load3 softlock, 2026-07-23).
    crate::own_load::reset_switch_reload_latches();
    // The return-title one-shots are not reset here: an arm-time reset regressed even the single
    // switch (bisect 2026-07-02: a second title bounce after the load). They are handed back after
    // the commit by `system_quit_rearm_switch_for_next_load`.
    SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.store(selected_slot as usize, Ordering::SeqCst);
    // A spurious boot self-reload arms from the title (player absent), a real switch with the player
    // present; the in-world time-based disarm cancels only the former.
    let arm_player_absent = unsafe { PlayerIns::local_player_mut() }.is_err();
    SYSTEM_QUIT_ARM_PLAYER_WAS_ABSENT.store(usize::from(arm_player_absent), Ordering::SeqCst);
    unsafe { portrait_retarget_and_rearm_for_switch(selected_slot, source) };
    SYSTEM_QUIT_QUICKLOAD_PHASE.store(SYSTEM_QUIT_QUICKLOAD_PHASE_CONFIRMED, Ordering::SeqCst);
    OWN_STEPPER_SLOT.store(selected_slot, Ordering::SeqCst);
    PRODUCT_AUTOLOAD_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    OWN_STEPPER_PHASE.store(OWN_STEPPER_PHASE_MENU, Ordering::SeqCst);
    TFC_CONTINUE_FIRED.store(0, Ordering::SeqCst);
    TFC_FORCED_CONTINUE_HANDOFF_MS.store(0, Ordering::SeqCst);
    OWN_LOAD_FORCED_CONTINUE_HANDOFF_MS.store(0, Ordering::SeqCst);
    TFC_LOAD_VEC_WAIT_TICKS.store(0, Ordering::SeqCst);
    OWN_STEPPER_MENU_OPENED.store(OWN_STEPPER_MENU_OPENED_NO, Ordering::SeqCst);
    TITLE_ACCEPT_BYTE_GATE_FIRED.store(false, Ordering::SeqCst);
    TITLE_OWNER_PTR.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    TITLE_OWNER_SCAN_COUNTDOWN.store(TITLE_OWNER_SCAN_COUNTDOWN_READY, Ordering::SeqCst);
    OWN_LOAD_CONTINUE_FIRED.store(false, Ordering::SeqCst);
    // `pab_advance_try` early-returns on `PAB_ADVANCE_FIRED != 0` and nothing else writes it back,
    // so without this every switch after boot waited at press-any-button (run
    // br-20260917-134409-b1f9: 19.9-36.5 s title-resident, past the 20 s cover cap). The settle
    // counter is `fetch_add`-only and its job pointer belongs to the last switch, so both go too.
    er_telemetry_core::counters::PAB_ADVANCE_FIRED.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::PAB_ADVANCE_SETTLE.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::PAB_ADVANCE_SETTLE_JOB.store(0, Ordering::SeqCst);
    // FULLREAD_PHASE reaches FULLREAD_PHASE_DONE after the first switch's Continue, so the next
    // switch's title had nothing driving its native Continue. Reset it and drop the MENU_CONTINUE_*
    // pointers captured from the torn-down menu; the continue_confirm/world-up guards still keep a
    // load out of a live world.
    FULLREAD_PHASE.store(FULLREAD_PHASE_SUBMIT, Ordering::SeqCst);
    FULLREAD_DRAIN_WAITS.store(0, Ordering::SeqCst);
    MENU_CONTINUE_ITEM.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    MENU_CONTINUE_ENTRY.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    MENU_CONTINUE_FUNCTOR.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    MENU_CONTINUE_DOCALL.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    MENU_CONTINUE_ROUTER.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    MENU_CONTINUE_INDEX.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
    SYSTEM_QUIT_QUICKLOAD_LAST_TITLE_OWNER.store(0, Ordering::SeqCst);
    SYSTEM_QUIT_QUICKLOAD_AUTOLOAD_HANDOFF_COUNT.store(0, Ordering::SeqCst);
    SYSTEM_QUIT_PROFILE_LOAD_JOB_POST_RETURN_TITLE_FIRED.store(0, Ordering::SeqCst);
    PROFILE_REFRESH_KICKED.store(0, Ordering::SeqCst);
    PORTRAIT_RENDER_WINDOW_DONE.store(0, Ordering::SeqCst);
    SWITCH_ORACLE_TICK.store(0, Ordering::SeqCst);
    SWITCH_ORACLE_STABLE_FRAMES.store(0, Ordering::SeqCst);
    SWITCH_ORACLE_MAX_STABLE_FRAMES.store(0, Ordering::SeqCst);
    // Pre-clear the stale `CSMenuMan->disableSaveMenu` (+0x13c, read by `CanShowSaveMenu`, 2.7.2.0
    // 0x14080e390) that makes `ShouldSave` (2.7.2.0 0x14067a6d0) abort on the 2nd switch; see
    // `system_quit_clear_disable_save_menu`. The per-frame clears follow.
    let base = er_game_base::mem::game_module_base().unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    if base != TITLE_OWNER_SCAN_START_ADDRESS {
        let dsm_prev =
            unsafe { system_quit_clear_disable_save_menu(base, "arm-quickload-return-title") };
        append_autoload_debug(format_args!(
            "system-quit-quickload: arm pre-clear CSMenuMan->disableSaveMenu was {dsm_prev} (>0 = switch-2 quit-save was BLOCKED; cleared so bc4 can pump 1->2->3 and the world tears down) selected_slot={selected_slot} source={source}"
        ));
    }
    SYSTEM_QUIT_QUICKLOAD_PHASE.store(
        SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED,
        Ordering::SeqCst,
    );
    append_autoload_debug(format_args!(
        "system-quit-quickload: armed product Continue autoload selected_slot={selected_slot} source={source}; will direct-submit native return-title chain once ProfileSelect closes system_dialog=0x{system_dialog:x}"
    ));
}

/// Guard on the load-only routine (1.16.1 dump `FUN_14067b380(slot)`). While the switch transition
/// is active (phase in `CONFIRMED..AUTOLOAD_HANDOFF`) and the old world is up, skip the
/// deserialize+warp and report success, so `DoSaveStuff` clears its pending slot and ProfileSelect
/// closes with nothing loaded. Otherwise forwards to the real load.
///
/// Union-shaped, not `fn(i32)`: the native takes one integer in ECX and touches no XMM register
/// (2.7.2.0 `0x14067c590`: 112 instructions, zero XMM), so `b`/`c`/`d` are forwarded untouched, and
/// `orig` may be the next handler in the chain rather than the game trampoline.
pub(crate) unsafe extern "system" fn system_quit_inworld_load_skip_hook(
    slot_arg: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let slot = slot_arg as u32 as i32;
    let phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    let in_transition = (SYSTEM_QUIT_QUICKLOAD_PHASE_CONFIRMED
        ..SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF)
        .contains(&phase);
    let world_up = unsafe { PlayerIns::local_player_mut() }.is_ok();
    if in_transition && world_up {
        let n = SYSTEM_QUIT_INWORLD_LOAD_SKIP_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
        append_autoload_debug(format_args!(
            "system-quit-quickload: in-world load SKIPPED #{n} slot={slot} phase={phase} (old world still up) -- ProfileSelect close proceeds; return-title tears down; autoload loads at clean title"
        ));
        // 1 is success: DoSaveStuff's caller advances (clearing MoveMapStep+0x12c) instead of
        // retrying the in-world load.
        return 1;
    }
    SYSTEM_QUIT_INWORLD_LOAD_ALLOW_COUNT.fetch_add(1, Ordering::SeqCst);
    let orig = SYSTEM_QUIT_INWORLD_LOAD_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return 0;
    }
    let original: crate::mh::UnionFn = unsafe { std::mem::transmute(orig) };
    let ret = unsafe { original(slot_arg, b, c, d) };
    let selected = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
    if ret != 0 && selected < TITLE_PROFILE_SLOT_COUNT && slot == selected as i32 {
        SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.store(1, Ordering::SeqCst);
        // slot+1: ground truth for the published-vs-loaded portrait oracle.
        er_telemetry_core::counters::SYSTEM_QUIT_FRESH_DESER_DONE_SLOT
            .store((slot + 1) as usize, Ordering::SeqCst);
        SYSTEM_QUIT_QUICKLOAD_PHASE.store(SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE, Ordering::SeqCst);
        let gm = game_man_ptr_or_null();
        if gm != TITLE_OWNER_SCAN_START_ADDRESS {
            unsafe {
                *((gm + GAME_MAN_REQUESTED_SLOT_B78_OFFSET) as *mut i32) = OWN_STEPPER_SLOT_NONE;
            }
        }
        if let Ok(gm_typed) = unsafe { eldenring::cs::GameMan::instance_mut() } {
            er_save_loader::GameManSaveAccess::set_save_requested(gm_typed, false);
        }
        let n = SYSTEM_QUIT_INWORLD_LOAD_ALLOW_COUNT.load(Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "system-quit-quickload: native slot deserialize proof OK via 0x67c590 slot={slot} ret={ret} prior_phase={phase} world_up={world_up} allow_count={n} -> phase IDLE, cleared GameMan+0xb78/save_requested; native owns warp_requested finalize/autoclear"
        ));
    }
    ret
}

/// Registers through the union: the menu-trace observer (`b80_deserialize`,
/// `trace/menu_trace_hooks.rs`) unions the same `0x67c590` at boot, and a bare `MhHook::new` got
/// `MH_ERROR_ALREADY_CREATED`, leaving the guard absent (run br-20260831-160354-2513,
/// `system_quit_inworld_load_skip_count = 0`).
///
/// `mh_install_hook_once` rather than a permanent claim: this installer runs on every switch arm,
/// and a failure (module base unreadable, refused address) must leave the next arm free to retry.
pub(crate) fn install_system_quit_inworld_load_guard() {
    // Unresolved on purpose: `register_union_hook` inside `mh_install_hook_once` owns the single
    // build and detour-allowlist check, and reports any refusal.
    let Ok(addr) = game_rva_for_hook(SYSTEM_QUIT_INWORLD_LOAD_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-quickload: failed to resolve in-world load rva 0x{SYSTEM_QUIT_INWORLD_LOAD_RVA:x}"
        ));
        return;
    };
    mh_install_hook_once(
        &SYSTEM_QUIT_INWORLD_LOAD_INSTALLED,
        SYSTEM_QUIT_INWORLD_LOAD_NOT_INSTALLED,
        SYSTEM_QUIT_INWORLD_LOAD_INSTALLED_YES,
        addr,
        system_quit_inworld_load_skip_hook as *mut c_void,
        &SYSTEM_QUIT_INWORLD_LOAD_ORIG,
        "in-world load guard",
    );
}

/// Guard on `CS::GameMan::RequestLoadSlot(slot)` (2.7.2.0 0x67c500), the source of
/// GameMan.saveState/b80=2 for an explicit-slot in-world load: the MoveMapStep load steps call it,
/// and saveState=2 starts the 02_904_NowLoading transition that freezes the menu pump before the
/// queued return-title chain runs. During the switch with the old world up it returns "not armed"
/// (0) without calling the original; otherwise it forwards. The boot/Continue autoload uses the
/// sentinel variants (0x14067c590 slot 10 / 0x14067c870 slot 0xb; 1.16.2 FUN_14067b290 /
/// FUN_14067b570), which this hook does not touch.
///
/// Union-shaped like its in-world-load sibling: one integer in ECX, zero XMM (2.7.2.0
/// `0x14067c500`: 40 instructions).
pub(crate) unsafe extern "system" fn system_quit_request_load_slot_hook(
    slot_arg: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let slot = slot_arg as u32;
    let phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    // Half-open range, not `!= IDLE`: the clean-title reload runs at AUTOLOAD_HANDOFF with a present
    // player, and its own RequestLoadSlot must go through.
    let switch_active = (SYSTEM_QUIT_QUICKLOAD_PHASE_CONFIRMED
        ..SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF)
        .contains(&phase);
    let world_up = unsafe { PlayerIns::local_player_mut() }.is_ok();
    if switch_active && world_up {
        let n = SYSTEM_QUIT_REQUEST_LOAD_SLOT_BLOCK_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= 8 || n.is_multiple_of(120) {
            append_autoload_debug(format_args!(
                "system-quit-quickload: in-world load REQUEST neutralized #{n} slot={slot} phase={phase} (old world still up) -- saveState/b80 kept idle so no NowLoading; return-title tears down + autoload loads at clean title"
            ));
        }
        // RequestLoadSlot's own "declined to arm" result (saveState!=0 or a failed profile check).
        return 0;
    }
    SYSTEM_QUIT_REQUEST_LOAD_SLOT_ALLOW_COUNT.fetch_add(1, Ordering::SeqCst);
    let orig = SYSTEM_QUIT_REQUEST_LOAD_SLOT_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return 0;
    }
    let original: crate::mh::UnionFn = unsafe { std::mem::transmute(orig) };
    unsafe { original(slot_arg, b, c, d) }
}

/// Registers through the union, as [`install_system_quit_inworld_load_guard`] does: the menu trace's
/// `b80_loadsavedata` observer unions the same 0x67c500.
pub(crate) fn install_system_quit_request_load_slot_guard() {
    // Unresolved on purpose; see the sibling installer.
    let Ok(addr) = game_rva_for_hook(SYSTEM_QUIT_REQUEST_LOAD_SLOT_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-quickload: failed to resolve RequestLoadSlot rva 0x{SYSTEM_QUIT_REQUEST_LOAD_SLOT_RVA:x}"
        ));
        return;
    };
    mh_install_hook_once(
        &SYSTEM_QUIT_REQUEST_LOAD_SLOT_INSTALLED,
        SYSTEM_QUIT_REQUEST_LOAD_SLOT_NOT_INSTALLED,
        SYSTEM_QUIT_REQUEST_LOAD_SLOT_INSTALLED_YES,
        addr,
        system_quit_request_load_slot_hook as *mut c_void,
        &SYSTEM_QUIT_REQUEST_LOAD_SLOT_ORIG,
        "RequestLoadSlot guard",
    );
}

/// Guard on the native title Continue confirm `0x140b0fd50` (rcx = the {[+8]=owner} shim; reads
/// GameMan+0xc30 -> owner+0xbc -> SetState(5); picks no slot). Static RE 2026-07-02: the post-switch
/// clean-title reload deserializes nothing, so it re-streams the resident character. During a switch
/// the picked slot is deserialized first (`own_load_feed_deserialize`: on-disk read -> gated 0x67c400
/// feed -> native parser 0x67c590) so ac0/c30/PGD name it. With no valid picked slot the confirm is
/// blocked: streaming stale state would load the wrong character, and the post-load autosave would
/// write it into the picked slot. Phase idle passes through.
pub(crate) unsafe extern "system" fn system_quit_continue_confirm_hook(
    shim: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    // This confirm captures GameMan+0xc30 into the TitleStep and forwards to SetState5 ->
    // STEP_PlayGame -> InGameStep::RequestMoveMap. On a redirect load the captured BlockId can be
    // stale/-1, and RequestMoveMap then stalls at WorldResWait; the fixup substitutes the
    // deserialized saved-map BlockId only when the param is invalid.
    crate::own_load::arm_request_move_map_fixup();
    // This hook replaced the trace's `cap_continue_confirm` on the same address (two MinHooks on one
    // target fail), so it reproduces that logging and confirm latch when tracing is on.
    if trace_continue_enabled() {
        let owner = if shim != TITLE_OWNER_SCAN_START_ADDRESS {
            unsafe {
                safe_read_usize(shim + OWN_STEPPER_SHIM_OWNER_IDX * core::mem::size_of::<usize>())
            }
            .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
        } else {
            TITLE_OWNER_SCAN_START_ADDRESS
        };
        append_continue_trace(format_args!(
            "CAP continue_confirm this=0x{shim:x} owner=0x{owner:x} {} {}",
            trace_callers_summary(),
            b80_mount_trace_summary()
        ));
        OWN_STEPPER_CONFIRMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    let phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    // Inclusive of AUTOLOAD_HANDOFF, unlike the in-world guards: the clean-title reload's confirm
    // fires at TITLE_OWNER_SEEN or AUTOLOAD_HANDOFF.
    let switch_active = (SYSTEM_QUIT_QUICKLOAD_PHASE_CONFIRMED
        ..=SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF)
        .contains(&phase);
    if switch_active {
        let selected = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
        let world_up = unsafe { PlayerIns::local_player_mut() }.is_ok();
        if world_up {
            // Never deserialize into a live world; forward and log. Counted for the load-count
            // identity `allow == fresh_deser + non_switch + world_up` (er_telemetry_core::load_count).
            SYSTEM_QUIT_CONTINUE_CONFIRM_WORLD_UP_COUNT.fetch_add(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "system-quit-quickload: continue_confirm called while OLD WORLD STILL UP phase={phase} selected={selected} shim=0x{shim:x} -- forwarding WITHOUT fresh deserialize (unexpected caller)"
            ));
        } else if SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 0
            && selected >= TITLE_PROFILE_SLOT_COUNT
        {
            let n = SYSTEM_QUIT_CONTINUE_CONFIRM_BLOCK_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
            append_autoload_debug(format_args!(
                "system-quit-quickload: continue_confirm BLOCKED #{n} -- switch active (phase={phase}) but no valid picked slot ({selected}); refusing to stream stale pre-switch state"
            ));
            return 0;
        } else {
            let slot = selected as i32;
            let base =
                er_game_base::mem::game_module_base().unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
            let _gm = game_man_ptr_or_null();
            let native_slot_proven =
                SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 1;
            append_autoload_debug(format_args!(
                "system-quit-quickload: continue_confirm intercepted at clean title phase={phase} slot={slot} native_slot_proven={native_slot_proven} shim=0x{shim:x}"
            ));
            if !native_slot_proven {
                // GameMan+0xb78 stays armed: clearing it here left the native stream unable to reach
                // stable-world proof (2026-07-30 slot-1 repro). `#n` is this branch's own counter;
                // ALLOW_COUNT is incremented once at the tail.
                let n = SYSTEM_QUIT_CONTINUE_CONFIRM_UNPROVEN_FORWARD_COUNT
                    .fetch_add(1, Ordering::SeqCst)
                    + 1;
                SYSTEM_QUIT_QUICKLOAD_PHASE.store(
                    SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF,
                    Ordering::SeqCst,
                );
                append_autoload_debug(format_args!(
                    "system-quit-quickload: continue_confirm FORWARD #{n} -- native requested-slot proof did not fire for slot={slot}; leaving GameMan+0xb78 armed as the warp target and holding phase at AUTOLOAD_HANDOFF until stable-world proof fires (runtime evidence: clearing b78 here strands the native stream; setting DONE/IDLE here lets the next switch overlap unfinished MoveMap)"
                ));
            }
            {
                let n = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT
                    .fetch_add(1, Ordering::SeqCst)
                    + 1;
                // Load committed. AUTOLOAD_HANDOFF stops the product-core autoload's switch branch
                // (title.rs), whose redundant b78 load would compete with this SetState5 stream and
                // bounce the loaded world back to the title ~4s later, and leaves the in-world load
                // guards inert. The phase stays here until the streamed load reaches a stable world,
                // so every return-title gate excludes AUTOLOAD_HANDOFF.
                SYSTEM_QUIT_QUICKLOAD_PHASE.store(
                    SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF,
                    Ordering::SeqCst,
                );
                // GameMan+0xb78 stays armed through the SetState5/MoveMap finalize: clearing it first
                // made TitleStep fall back to title (run samechar-3x-phaseearly).
                // The final functor's "rebuild the title" flags are level flags nothing resets; left
                // set on a resident world they re-request quit-to-title.
                let menu_man = unsafe {
                    safe_read_usize(er_game_base::mem::game_data_addr(
                        base,
                        CS_MENU_MAN_GLOBAL_RVA,
                        "CS_MENU_MAN_GLOBAL_RVA",
                    ))
                }
                .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
                if menu_man != TITLE_OWNER_SCAN_START_ADDRESS
                    && unsafe { is_heap_aligned_ptr(menu_man) }
                    && let Some(menu_data) =
                        unsafe { safe_read_usize(menu_man + CS_MENU_MAN_MENU_DATA_OFFSET) }
                    && menu_data != TITLE_OWNER_SCAN_START_ADDRESS
                    && unsafe { is_heap_aligned_ptr(menu_data) }
                {
                    unsafe {
                        *((menu_data + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) as *mut u8) = 0;
                        *((menu_data + CS_MENU_DATA_ENDING_FLAG_5E_OFFSET) as *mut u8) = 0;
                    }
                }
                unsafe {
                    er_game_base::mem::write_global_u8(
                        base,
                        RETURN_TITLE_REBUILD_FLAG_DAT_RVA,
                        "RETURN_TITLE_REBUILD_FLAG_DAT_RVA",
                        0,
                    )
                };
                // A residual save_requested would drive an immediate quit-save on the reload.
                // warp_requested is left alone: MoveMapStep finalize case 8 autoclears it after mms18.
                if let Ok(gm_typed) = unsafe { eldenring::cs::GameMan::instance_mut() } {
                    er_save_loader::GameManSaveAccess::set_save_requested(gm_typed, false);
                }
                // The product path re-arms at the end of `own_load_switch_reload_fire`; this covers a
                // confirm that arrives without our feed having run.
                unsafe {
                    system_quit_rearm_switch_for_next_load("post-switch-commit-menu-hygiene")
                };
                append_autoload_debug(format_args!(
                    "system-quit-quickload: native Continue handoff commit OK #{n} slot={slot} -- forwarding continue_confirm so SetState5 streams; phase stays AUTOLOAD_HANDOFF until stable-world proof + keep GameMan+0xb78 armed through native finalize + cleared return-title rebuild flags (menuData+0x5d/0x5e, DAT, save_requested) + native-owned warp_requested finalize/autoclear + RESET return-title one-shots for the NEXT switch only (return-title gates exclude AUTOLOAD_HANDOFF)"
                ));
            }
        }
    }
    // Total world loads, boot included: one increment per forwarded confirm, each in exactly one
    // bucket (switch reload FRESH_DESER_COUNT, WORLD_UP_COUNT, or the boot/title NON_SWITCH_COUNT),
    // so `allow == fresh_deser + non_switch + world_up`, audited by `er_telemetry_core::load_count`.
    if !switch_active {
        SYSTEM_QUIT_CONTINUE_CONFIRM_NON_SWITCH_COUNT.fetch_add(1, Ordering::SeqCst);
    }
    SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.fetch_add(1, Ordering::SeqCst);
    let orig = SYSTEM_QUIT_CONTINUE_CONFIRM_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return 0;
    }
    let original: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    unsafe { original(shim, b, c, d) }
}
