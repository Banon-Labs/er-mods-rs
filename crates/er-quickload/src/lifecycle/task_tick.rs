//! Per-frame experiment and product lifecycle orchestration.

use super::*;
use er_title_flow::dlc_roots_self_heal_tick;

pub(crate) fn tick_before_player_lookup(task_data: &FD4TaskData) {
    // The title start-game flow blanks the 13 `*_dlc2` DLIO virtual roots on every pass, but their
    // refill job is enqueued only on boot, so a reload leaves `mapstudio_dlc2` empty and
    // WorldBlockRes case 2 waits forever. Calls the game's own refill on the populated -> empty
    // edge. Before the player lookup: the damage happens mid-load.
    unsafe { dlc_roots_self_heal_tick() };
    // A reload parked at MoveMapStep finalize substate 7 fails its 7->8 gate only on !ShouldSave():
    // the suppressed quit-save left GameMan.save_requested set. Clears it so the game's own advancer
    // completes. Epoch-scoped.
    #[cfg(feature = "quit-rows")]
    unsafe {
        maybe_force_finish_stuck_testnet_step()
    };
    input_trace_tick();
    ensure_rawinput_counter_installed();
    // Installing at attach crashed boot (MinHook patching STEP_MoveMap_LoadlistInit's entry in early
    // boot), so install once a player exists; later reloads still call LoadlistInit.
    if unsafe { PlayerIns::local_player_mut() }.is_ok()
        && let Ok(base) = game_module_base()
    {
        unsafe { install_loadlist_init_capture_hook(base) };
    }
    // Native Windows: the separate-window overlay covers boot, title and every loading screen and
    // hides in settled gameplay (the overlay thread reads NATIVE_OVERLAY_SHOW).
    if is_native_windows() {
        // PlayerIns is valid mid-load, so player presence alone releases too early. The native
        // loading screen is up while CS::LoadingScreen::Update ticks LOADING_SCREEN_UPDATE_HITS;
        // own it while that ticks plus a short grace for its fade-out.
        let native_loadscreen_up = {
            pub(crate) use er_telemetry_core::counters::LAST_LOADSCREEN_HITS;
            pub(crate) use er_telemetry_core::counters::LOADSCREEN_GRACE;
            const LOADSCREEN_GRACE_FRAMES: usize = 12;
            let hits = LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst);
            if LAST_LOADSCREEN_HITS.swap(hits, Ordering::SeqCst) != hits {
                LOADSCREEN_GRACE.store(LOADSCREEN_GRACE_FRAMES, Ordering::SeqCst);
            }
            let g = LOADSCREEN_GRACE.load(Ordering::SeqCst);
            if g > 0 {
                LOADSCREEN_GRACE.store(g - 1, Ordering::SeqCst);
                true
            } else {
                false
            }
        };
        // Over the in-world System->Quit ProfileSelect menu the portrait pipeline would draw over the
        // live menu, so the pipeline term is ignored there.
        let profile_menu_up = SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst) != 0
            || SYSTEM_QUIT_PROFILE_LOAD_FLOW_ACTIVE.load(Ordering::SeqCst) != 0;
        // From the slot pick until the load completes, covering the ~5s teardown before the native
        // loading screen starts. Phase stays idle while ProfileSelect is interactive.
        let switch_active =
            SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst) != SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE;
        let owns_surface = save_picker_overlay_active()
            || native_loadscreen_up
            || switch_active
            || (!profile_menu_up
                && match game_module_base() {
                    Ok(base) => !unsafe { portrait_pipeline_idle_in_gameplay(base) },
                    Err(_) => true,
                });
        NATIVE_OVERLAY_SHOW.store(usize::from(owns_surface), Ordering::SeqCst);
        // Picker input from the game task: on Wine it runs from the Present hook, which never installs
        // here. The WH_KEYBOARD_LL hook is focus-independent (the overlay is WS_EX_NOACTIVATE). Both
        // self-gate on missing_save_selection_pending(); native-only so the shared gamepad edge
        // state is never polled twice.
        let _ = std::panic::catch_unwind(ensure_save_picker_keyboard_hook);
        let _ = std::panic::catch_unwind(save_picker_overlay_input_tick);
        // Build the loading-screen stats lines (STATS_TEXT_CACHE) for the overlay's render thread;
        // on Wine save_swap_profile_table builds them for the in-swapchain composite.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            maybe_build_stats_text()
        }));
    }
    if block_input_enabled() {
        enforce_input_block_now();
    } else {
        release_input_block_now();
    }
    // Change-detected GameMan field trace, to diff the boot-load and switch-load trajectories.
    if product_autoload_enabled() {
        snapshot_game_man_on_change();
    }
    // Drains the Save Game row's deferred close itself, so that close and stage 6 -> 7 share a frame.
    unsafe { save_flow_tick() };
    // The save picker writes its row labels into the live `CS::ProfileSummary`; restore any an exit
    // left behind (they rendered as character names on later loading screens, 2026-08-29). After
    // `save_flow_tick` so an abort this frame is swept this frame.
    unsafe { save_picker_sweep_orphaned_row_records() };
    // Then check the records themselves (`oracle_profile_summary_orphaned_record_mask`); before the
    // sweep, every ordinary picker close would set a bit.
    unsafe { save_picker_scan_orphaned_records() };
    if let Ok(base) = game_module_base() {
        unsafe { try_install_game_present_hook(base) };
        // GPU-busy time per frame via timestamp command lists on the game queue (Wine +
        // telemetry measurement only).
        unsafe { try_install_gpu_frame_oracle(base) };
    }
    // Before the player check, so it arms at the title.
    if c30_watch_enabled()
        && let Ok(base) = game_module_base()
    {
        let frame =
            C30_WATCH_FRAME_COUNTER.fetch_add(C30_WATCH_HIT_INCREMENT, Ordering::SeqCst) as u64;
        unsafe { maybe_arm_c30_watch(base, frame) };
    }
    // Observe-only WorldBlockRes::Update pass-through: tracks each block's phase ([+0x35], 2->0xa
    // resident) and FD4 gate ([+0x2f]) as oracle_own_load_wbr_max_phase, to ground WorldResWait
    // stalls (2026-07-18: boot stalled at mms 3 with a valid BlockId and CSRemo idle).
    let _ = (
        own_load_enabled(),
        own_load_continue_enabled(),
        own_load_pump_enabled(),
    );
    install_wbr_update_hook();
    // Observe-only `_Common_Finalize` counter (oracle_common_finalize_count): does the outgoing
    // world's render release fire on a switch.
    install_common_finalize_hook();
    // Pass-through unless our own load trigger arms it; then substitutes a valid saved-map BlockId so
    // the world-res loadlist builds instead of stalling at WorldResWait.
    install_request_move_map_fix_hook();
    // STEP_WorldResWait gate (0x140625ed0; 1.16.2 FUN_140624bd0); see `worldreswait_hold_enabled`.
    install_worldreswait_gate_hook();
    if own_load_enabled()
        && OWN_LOAD_CONTINUE_FIRED.load(Ordering::SeqCst)
        && let Ok(base) = game_module_base()
    {
        let gm = game_man_ptr_or_null();
        let player_present = unsafe { PlayerIns::local_player_mut() }.is_ok();
        unsafe { own_load_stream_observe_recurring(base, gm, player_present) };
    }
    // `GameMan::IsOnlineMode` stays stubbed to `xor eax,eax; ret` (`apply_online_disable`, from
    // `DllMain`) for the whole process: a modded client that reports online can reach official
    // FromSoftware matchmaking and get the player banned. Never restore it. The vanilla multiplayer
    // items it blocked work through the `CanUseGoods` return override for goods rows 102/111/112
    // (bd `vanilla-fingers-usable-by-canusegoods-return-override-2026-09-16`).
    //
    // Frame-time EMA and per-epoch worst frame, read as oracle_fps / oracle_min_fps.
    {
        let d = task_data.delta_time.time;
        if d > 0.0 && d < 1.0 {
            let us = (d * 1_000_000.0) as u32;
            let prev = crate::constants::FRAME_TIME_EMA_US.load(Ordering::Relaxed);
            crate::constants::FRAME_TIME_EMA_US
                .store(((prev / 10) * 9 + us / 10).max(1), Ordering::Relaxed);
            let ep = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
            if crate::constants::FRAME_TIME_WORST_EPOCH.swap(ep, Ordering::Relaxed) != ep {
                crate::constants::FRAME_TIME_WORST_US.store(0, Ordering::Relaxed);
            }
            crate::constants::FRAME_TIME_WORST_US.fetch_max(us, Ordering::Relaxed);
        }
    }
    // Private pump: ticks the built LoadGame job's Run from the game thread (native ExecuteMenuJob
    // call shape) through the loading screen, then SetState5 on Success. Self-gating.
    if own_load_pump_enabled()
        && let Ok(base) = game_module_base()
    {
        let gm = game_man_ptr_or_null();
        let frame_delta = task_data.delta_time.time;
        unsafe { own_load_pump_tick(base, gm, frame_delta) };
    }
    // Zero-input boot to the title menu: the press-any-button advance (hook 0x1407ae4f0, sets
    // [job+0x1e8]=2), then the decoded global accept byte 0x144590c7c=1 so the game's own
    // TitleTopDialog::update runs the open-menu registrar and drains the Continue/Load/NewGame
    // MenuJob chain in its native frame (a direct registrar fire only posted the chain; rows never
    // built). The detour is the product's only handler on 0x7ae4f0 and serves three consumers
    // (`crate::menu_window_run_gate`); the two presses belong to the boot autoload alone.
    let boot_autoload = pab_advance_enabled();
    if crate::menu_window_run_gate::menu_window_run_detour_required(
        boot_autoload,
        cfg!(feature = "quit-rows"),
    ) && let Ok(base) = game_module_base()
    {
        unsafe { install_pab_advance_hook(base) };
        if boot_autoload {
            unsafe { maybe_set_title_accept_byte(base) };
            // The second press, on the list the first one opened.
            unsafe { er_title_flow::maybe_accept_title_command_list(base) };
        }
    }
    // CSNowLoadingHelperImp observers, only after the title accept byte fired (attach-time detours
    // there exited before readiness). `NOW_LOADING_HELPER_HOOKS_INSTALLED` is tri-state: 0 while
    // any of the five observers is still worth retrying, 1 (some live) or 2 (all terminal, none
    // live) after. Not a boolean: "all installed" never latched when one address was refused.
    if product_autoload_enabled()
        && TITLE_ACCEPT_BYTE_GATE_FIRED.load(Ordering::SeqCst)
        && NOW_LOADING_HELPER_HOOKS_INSTALLED.load(Ordering::SeqCst) == 0
    {
        install_now_loading_helper_observer_hooks();
    }
    // Scale the title frame delta so the FadeIn/TextFadeOut/menu Scaleform animations end sooner.
    if title_anim_speedup_enabled()
        && let Ok(base) = game_module_base()
    {
        unsafe { install_title_anim_speed_hook(base) };
        // Read-only timeline of every SetState(owner,int).
        unsafe { install_title_setstate_trace_hook(base) };
        if movemapstep_step_move_map_gate_hold_enabled() {
            unsafe { install_movemapstep_step_move_map_gate_hook(base) };
        }
        // STEP_MoveMap_Update finalize defer for the warm-reload premature teardown; inert unless
        // the er-quickload-reload-defer.txt marker and a committed reload epoch are present.
        unsafe { install_ingamestep_step_movemap_update_defer_hook(base) };
        // The child-done query (1.16.1 dump FUN_140eb5550) returns done at field25=0, so
        // STEP_MoveMap_Update tears the MoveMapStep child down early on load 2. Overridden for that
        // child only (rcx==mms+0x108), on a committed reload.
        unsafe { install_child_done_query_override_hook(base) };
    }
    // Offline boot: force GameMan+0xBC8/0xBC9 = 0 each title frame so the connection-loss handlers
    // stop at their `IsInOnlineMode() && IsServerConnectionEnabled()` guard instead of raising
    // "Cannot connect to network" MessageBoxDialogs at menu-open.
    if online_disable_enabled() {
        // Short-circuit the title-flow check jobs to their no-modal exits: ShowProgressJob::Run is
        // the shared chokepoint for the save/network/sign-in/login checks, NetworkCheckJob::Run the
        // separate J6 job.
        install_network_check_shortcircuit_hook();
        install_show_progress_shortcircuit_hook();
        if let Ok(base) = game_module_base() {
            unsafe { force_offline_connection_bytes(base) };
        }
    }
    // Hold the title menu-open until the missing-save pick, so its rows build against the picked
    // save. Self-gates on `missing_save_selection_pending()`; must arm before the native
    // auto-menu-open (~+38s).
    install_title_open_menu_suppress_hook();
    // GetGR_System_Message log (marker er-quickload-grsysmsg-log.txt): names the menu-open message
    // boxes (connection 4101/4102/4190 vs save 70000/4191). Also carries the corrupted-save
    // oracle (oracle_corrupted_save_seen_id), so it installs whenever a load is expected.
    if grsysmsg_log_enabled() || (!save_override_telemetry_only() && !save_trace_enabled()) {
        install_gr_sysmsg_log_hook();
    }
    // Neutralize FromSoft's timed anti-debug (ported from ProDebug) so debug exceptions reach our
    // VEH. Once, from the game task (`.text` decrypted), before arming breakpoints.
    if anti_antidebug_enabled()
        && let Ok(base) = game_module_base()
    {
        unsafe { apply_anti_antidebug_once(base) };
    }
    if sw_breakpoints_enabled()
        && let Ok(base) = game_module_base()
    {
        unsafe { install_sw_breakpoints_once(base) };
    }
}
