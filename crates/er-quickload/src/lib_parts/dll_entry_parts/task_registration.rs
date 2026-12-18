#[allow(unused_imports)]
use crate::*;

pub(crate) use er_telemetry_core::counters::AUTOLOAD_HANDOFF_PARENT_STATE_FIX_COUNT;

fn poll_cached_mms18_ending_request_advancer() {
    // Observes the post-finalize residual of menuData+0x5e. Native full deserialize owns
    // GameMan::warp_requested, which MoveMapStep::CheckReturnToTitle consumes at finalize case 8;
    // native sets +0x5e while walking 12a->case8 and leaves it set after mms leaves 18.
    //
    // Gated on FRESH_DESER_DONE as well as the phase: the phase goes idle as soon as the slot
    // deserialize is proven (+2029210ms, `world_up=false`, 2026-09-04), ~14s before the world
    // streams in, so the phase gate alone is shut for the whole window that matters. The sibling
    // clear in `er_title_flow::product_core_autoload_tick` is unreachable in-world (its
    // `title_owner()` gate is None there; same run: 71 ticks of 36814 callsite ticks).
    let quickload_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    let switch_reload_committed =
        SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 1;
    if quickload_phase < SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
        && !switch_reload_committed
    {
        return;
    }
    let Ok(base) = game_module_base() else {
        return;
    };
    let Some(md) = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            CS_MENU_MAN_GLOBAL_RVA,
            "CS_MENU_MAN_GLOBAL_RVA",
        ))
    }
    .filter(|m| *m > 0x10000)
    .and_then(|m| unsafe { safe_read_usize(m + CS_MENU_MAN_MENU_DATA_OFFSET) })
    .filter(|d| *d > 0x10000) else {
        return;
    };
    let md_5d = unsafe { safe_read_u8(md + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) }
        .map(|b| b as i32)
        .unwrap_or(-1);
    let md_5e = unsafe { safe_read_u8(md + CS_MENU_DATA_ENDING_FLAG_5E_OFFSET) }
        .map(|b| b as i32)
        .unwrap_or(-1);
    if md_5e != 1 || md_5d != 0 {
        return;
    }
    let owner = TITLE_SETSTATE_TRACE_LAST_OWNER.load(Ordering::SeqCst);
    let ingame = if owner != TITLE_OWNER_SCAN_START_ADDRESS && owner > 0x10000 {
        unsafe { safe_read_usize(owner + TITLE_STEP_IN_GAME_STEP_2E8_OFFSET) }
            .filter(|ig| *ig != TITLE_OWNER_SCAN_START_ADDRESS && *ig > 0x10000)
    } else {
        None
    };
    let request_code = ingame
        .and_then(|ig| unsafe { safe_read_i32(ig + IN_GAME_STEP_REQUEST_CODE_D8_OFFSET) })
        .unwrap_or(-1);
    let mms_step = ingame
        .and_then(|ig| unsafe { safe_read_usize(ig + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) })
        .filter(|mms| *mms != TITLE_OWNER_SCAN_START_ADDRESS && *mms > 0x10000)
        .and_then(|mms| unsafe { safe_read_i32(mms + MOVEMAPSTEP_STATE_48_RE_OFFSET) })
        .unwrap_or(-1);
    // RE on 1.17 (dump :8767 `proj1170`, identity-checked against `eldenring-deobf-1.17.bin`,
    // shift 0; on 2.7.2.0 the evaluator is `MOVEMAP_ADVANCER_RVA`, 0x140afbeb0). The ending
    // evaluator is `FUN_140afb9f0` (1.16.2 `FUN_140afa6d0`), paired by the wide literal
    // `L"CSEzSelectBot.MoveMapStep"` (1.16.2 0x142b60758 / 1.17 0x142b637f8) at +0xc1, body 4491.
    //   * `MOV byte ptr [RAX + 0x5e], BL` @ 0x140afbd0c, unconditional, ahead of the switch; RAX is
    //     `*(CSMenuMan + 8)` (menuData), CSMenuMan global 0x143d6f820. +0x5d feeds the same test.
    //   * `switch (*(param_1 + 0x12a))`: `case 8` calls `FUN_14067bcf0(0)` = `*(GameMan + 0x10) = 0`,
    //     consuming the warp; `FUN_14067a660` returns `*(GameMan + 0x10)`, so
    //     `GAME_MAN_WARP_REQUESTED_10_OFFSET = 0x10` holds on 1.17.
    // While warpRequested==1 the flag drives the live finalize; once case 8 consumes the warp,
    // nothing re-evaluates it and it stays 1.
    //
    // Single writer (2026-09-04, all 779 RIP-relative loads of the CSMenuMan global per build,
    // 100 instructions forward each): +0x5e is written only by the evaluator (1.16.2 0x140afa9ec,
    // 1.17 0x140afbd0c) and read only at 1.16.2 0x140844023 / 1.17 0x140845013, inside
    // `AddEntry(SummonMsgQueue*, SummonMsgData*)` (0x140843f70 / 0x140844f60, +0xa3), which only
    // refuses to enqueue summon messages. Callees handed menuData as an argument would be missed.
    //
    // This flag does not cause the revert to title. `SetState(owner, 2=BeginLogo)` from committed=6
    // comes from `STEP_GameStepWait` (1.16.2 0x140b0cde0 / 1.17 `FUN_140b0e480`, size 437):
    //     if (InGameStep->requestCode_0xd8 == 0) {        // else: returns, no SetState
    //       if (GameMan+0xb7c == 0) {                     // else: state 7
    //         if (GameMan+0xb7d == 0) -> state 2 BeginLogo // else: state 9
    // `CS::TitleStep::STEP_EndFlow` (1.16.2 0x140b0cc00) never reads +0x5e either. The lever to
    // hold off BeginLogo is `InGameStep+0xd8 != 0`.
    //
    // The mms==-1 && MOVEMAP_PENDING shape is only an extra trigger: the 2026-09-04 revert frame
    // had `req_code=0(NONE)`. `md_5d == 0` is the discriminator: a genuine return-title request
    // carries both flags (switch teardown at +2028671ms: `md5d=1 md5e=1`; spurious revert at
    // +2043697ms: `md5d=0 md5e=1`).
    let gm = game_man_ptr_or_null();
    let warp_requested = if gm > PAB_MIN_HEAP_PTR {
        unsafe { safe_read_u8(gm + GAME_MAN_WARP_REQUESTED_10_OFFSET) }
            .map(i32::from)
            .unwrap_or(1)
    } else {
        1
    };
    let warp_consumed = warp_requested == 0;
    let legacy_post_finalize =
        mms_step == -1 && request_code == INGAMESTEP_REQUEST_CODE_MOVEMAP_PENDING;
    // Observe-only: do not restore the write. `warpRequested == 0` turns true when case 8 consumes
    // the warp, inside the finalize, so a clear writes into a live finalize. Runs
    // br-20260904-231726-2f1a and br-20260904-181251-0586 saw it fire once each, 5-6ms before
    // `MMS-CLEANUP: child leaving STEP_MoveMap`, only on the load that ended black.
    // `ENDING_REQUEST_SET_COUNT` counts times the clear would have fired.
    if warp_consumed || legacy_post_finalize {
        let n = ENDING_REQUEST_SET_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= 8 || n.is_power_of_two() {
            append_autoload_debug(format_args!(
                "ENDING-FLAG POST-FINALIZE CLEAR #{n}: WOULD have cleared menuData+0x5e (write REMOVED 2026-09-04) -- phase={quickload_phase} switch_reload_committed={switch_reload_committed} warpRequested={warp_requested} requestCode={request_code} mms={mms_step}; the byte is left exactly as the native evaluator wrote it"
            ));
        }
    }
}

fn poll_autoload_handoff_parent_state_guard() {
    if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        != SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
        || SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst) == 0
    {
        return;
    }
    let owner = PRODUCT_CORE_LAST_OWNER.load(Ordering::SeqCst);
    if owner == TITLE_OWNER_SCAN_START_ADDRESS || owner <= 0x10000 {
        return;
    }
    let Some(ingame) = (unsafe { safe_read_usize(owner + TITLE_STEP_IN_GAME_STEP_2E8_OFFSET) })
        .filter(|ig| *ig != TITLE_OWNER_SCAN_START_ADDRESS && *ig > 0x10000)
    else {
        return;
    };
    let committed =
        unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) }.unwrap_or(-1);
    let requested = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_OFFSET) }.unwrap_or(-1);
    let parent_is_ending = matches!(committed, TITLE_STEP_END_FLOW | TITLE_STEP_END_FLOW_WAIT)
        || matches!(requested, TITLE_STEP_END_FLOW | TITLE_STEP_END_FLOW_WAIT);
    if !parent_is_ending {
        return;
    }
    let request_code =
        unsafe { safe_read_i32(ingame + IN_GAME_STEP_REQUEST_CODE_D8_OFFSET) }.unwrap_or(-1);
    let mms_step = unsafe { safe_read_usize(ingame + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) }
        .filter(|mms| *mms != TITLE_OWNER_SCAN_START_ADDRESS && *mms > 0x10000)
        .and_then(|mms| unsafe { safe_read_i32(mms + MOVEMAPSTEP_STATE_48_RE_OFFSET) })
        .unwrap_or(-1);
    unsafe {
        *((owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) as *mut i32) = TITLE_STEP_GAME_STEP_WAIT;
        *((owner + TITLE_OWNER_STATE_OFFSET) as *mut i32) = TITLE_STEP_GAME_STEP_WAIT;
    }
    let n = AUTOLOAD_HANDOFF_PARENT_STATE_FIX_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
    append_autoload_debug(format_args!(
        "AUTOLOAD-HANDOFF PARENT STATE FIX #{n}: TitleStep {committed}/{requested} -> GameStepWait(6) during handoff (InGameStep=0x{ingame:x} requestCode={request_code} mms={mms_step}); prevents EndFlow/EndFlowWait returning the loaded world to title"
    ));
}

/// RAII timer: records the game-task body duration (any return path) into GAME_TASK_LAST_US.
struct GameTaskTimer(std::time::Instant);
impl Drop for GameTaskTimer {
    fn drop(&mut self) {
        er_telemetry_core::counters::GAME_TASK_LAST_US
            .store(self.0.elapsed().as_micros() as usize, Ordering::SeqCst);
    }
}

/// Set once this boot has asked for the picker because no slot was named.
static NO_SLOT_PICKER_OFFERED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Arm the missing-save picker when the product autoload has no slot to load (user directive
/// 2026-09-05: a save that cannot be loaded is caught by opening the picker).
///
/// Without this the no-player tick skips `product_core_autoload_tick` for want of a slot and
/// returns, so nothing downstream ever arms the picker: every other boot-time arm
/// (`product_continue_offer_picker_if_boot_is_dead`, the full-read and Continue-slot give-ups)
/// runs inside that tick. Run br-20260905-010646-bdbd sat at `PREPARING SAVE 6/11` this way with
/// `configured autoload slot=<unset> from nothing` and no arm line.
///
/// One-shot: the arm itself is idempotent, but it logs every call it declines, and this runs per
/// frame while the picker is up. `resolve_active_load_slot` calls it too, for the same case.
pub(crate) fn offer_picker_when_no_slot_is_named() {
    if NO_SLOT_PICKER_OFFERED.swap(true, Ordering::SeqCst) {
        return;
    }
    let armed = arm_missing_save_picker_after_boot(
        er_save_picker_core::reason::MissingSaveReason::NoSlotNamed,
    );
    append_autoload_debug(format_args!(
        "autoload: no slot to load and nothing named one -- missing-save picker armed_by_this_call={armed}"
    ));
}

pub(crate) fn spawn_game_task(state: Arc<Mutex<EffectsState>>) {
    std::thread::spawn(move || {
        write_bootstrap_event(
            BOOTSTRAP_EVENT_GAME_TASK_THREAD_STARTED,
            BOOTSTRAP_DETAIL_START,
        );
        let Some(cs_task) = wait_for_task_instance() else {
            // Inert rather than spinning: a `yield_now` spin here kept the game from opening a window.
            append_autoload_debug(format_args!(
                "game task: CSTaskImp never appeared -- no per-frame tick registered; the DLL \
                 stays inert rather than spinning"
            ));
            return;
        };
        write_bootstrap_event(
            BOOTSTRAP_EVENT_GAME_TASK_INSTANCE_READY,
            BOOTSTRAP_DETAIL_DONE,
        );
        // Boot-phase marker: ends the pre-instance engine-init gap in the [+Nms] timeline.
        if er_boot_profiler::profiler_enabled() {
            append_autoload_debug(format_args!("boot-phase: cstask_instance_ready"));
        }

        cs_task.run_recurring(
            move |task_data: &FD4TaskData| {
                let _gt = GameTaskTimer(std::time::Instant::now());
                // Lock-free liveness beat any thread can read (`EffectsState::game_task_ticks` is
                // published only by this task's telemetry writes).
                er_telemetry_core::counters::GAME_TASK_TICKS_TOTAL.fetch_add(1, Ordering::SeqCst);
                if er_boot_profiler::profiler_enabled()
                    && BOOT_FIRST_FRAME_LOGGED
                        .swap(GAME_TASK_TICK_INCREMENT as usize, Ordering::SeqCst)
                        == 0
                {
                    append_autoload_debug(format_args!("boot-phase: first_game_frame"));
                }
                tick_before_player_lookup(task_data);
                poll_autoload_handoff_parent_state_guard();
                // Picker input runs on the render thread (the only one that reads OS keys under
                // Wine); only the one-shot pick completion runs here.
                save_picker_overlay_process_completion();
                // A commit deferred until the engine tears down the rebuilt title menu. Retried
                // above the player split: both branches below can return early during a switch.
                unsafe {
                    crate::own_load_continue_retry_deferred(
                        er_telemetry_core::counters::GAME_TASK_TICKS_TOTAL.load(Ordering::SeqCst)
                            as u64,
                    )
                };
                let Ok(player) = (unsafe { PlayerIns::local_player_mut() }) else {
                    let mut state = state_or_return(&state);
                    state.game_task_ticks += GAME_TASK_TICK_INCREMENT;
                    // Answer the container question DllMain could not. Idempotent.
                    resolve_deferred_save_override();
                    // Repair the profile summary before the title builds its Continue row. The game
                    // deserializes `CS::ProfileSummary` once per boot; an empty read leaves all ten
                    // records zeroed and Continue is inserted disabled and never re-armed (run
                    // 2026-09-05 21:29:58: repaired at +13956ms, row built at +11131ms).
                    // Self-throttling.
                    refresh_boot_default_profile_summary();
                    // Read-only observer on the MoveMap ending-request evaluator, from the boot tick
                    // because the black screen also reproduces on the first autoload. Idempotent.
                    er_title_flow::install_movemap_advancer_probe();
                    // MessageBoxDialog builder hook: captures each dialog for the startup-modal
                    // oracle and the save-flow confirm poll, and answers none of them.
                    if online_disable_enabled() {
                        install_auto_accept_hook();
                    }
                    if let Ok(base) = game_module_base() {
                        unsafe { profile_editor_necromancy_tick(base) };
                    }
                    #[cfg(feature = "quit-rows")]
                    unsafe { system_quit_profile_select_top_menu_tick() };
                    // Product autoload: drive the native title open-menu predicate and save-load
                    // core from the game task, without input injection.
                    if product_autoload_enabled() {
                        PRODUCT_CORE_CALLSITE_TICKS.fetch_add(1, Ordering::SeqCst);
                        let base_result = game_module_base();
                        if base_result.is_ok() {
                            PRODUCT_CORE_CALLSITE_BASE_OK_TICKS.fetch_add(1, Ordering::SeqCst);
                        }
                        let quickload_slot =
                            SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
                        let slot_result = if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
                            >= SYSTEM_QUIT_QUICKLOAD_PHASE_CONFIRMED
                            && quickload_slot != usize::MAX
                        {
                            Some(quickload_slot as i32)
                        } else {
                            // The on-screen pick outranks the config slot, matching
                            // `continue_load::slot_resolution::native_fullread_slot`; two resolvers
                            // that disagree aim the portrait at one character and load another.
                            // UNPROVEN: no live run has exercised this order.
                            missing_save_picker_selected_slot()
                                .or_else(|| state.autoload.slot())
                        };
                        if let Some(slot) = slot_result {
                            PRODUCT_CORE_CALLSITE_SLOT_OK_TICKS.fetch_add(1, Ordering::SeqCst);
                            PRODUCT_CORE_CALLSITE_LAST_SLOT.store(slot as usize, Ordering::SeqCst);
                        }
                        if let (Ok(base), Some(slot)) = (base_result, slot_result) {
                            unsafe {
                                product_core_autoload_tick(base, slot, state.game_task_ticks)
                            };
                            // The first-character portrait bake into the now-loading forge is off
                            // (2026-07-03); switch portraits use the per-frame overlay instead.
                            let _ = maybe_capture_portrait_gxtexture;
                        }
                        if slot_result.is_none() && !state.autoload.completed() {
                            offer_picker_when_no_slot_is_named();
                        }
                        write_telemetry_throttled(&mut state, false);
                        return;
                    }
                    // Diagnostic, default-off: on ProfileSelect, mark the target slot used and kick
                    // the async character-model build so the live head renders offscreen (the
                    // capture keeps the gx once the model latches +0x778). Menu phase only.
                    if force_profile_render_enabled() {
                        if let Ok(base) = game_module_base() {
                            unsafe {
                                force_profile_render_tick(base, FORCE_PROFILE_RENDER_MANUAL_SLOT)
                            };
                        }
                        write_telemetry_throttled(&mut state, false);
                        return;
                    }
                    // Patch the idx10 step-fn slot so the FD4 scheduler runs our handler each frame.
                    if own_stepper_enabled() || native_continue_enabled() || own_load_enabled() {
                        if let Ok(base) = game_module_base() {
                            unsafe { own_stepper_patch_once(base) };
                        }
                        write_telemetry_throttled(&mut state, false);
                        return;
                    }
                    #[cfg(feature = "autoload")]
                    process_safe_input_request(&mut state);
                    process_autoload_request(&mut state);
                    write_telemetry_throttled(&mut state, false);
                    return;
                };

                let mut state = state_or_return(&state);
                state.game_task_ticks += GAME_TASK_TICK_INCREMENT;
                IN_WORLD_REACHED.store(IN_WORLD_REACHED_YES, Ordering::SeqCst);
                // Can-move probe: inject a forward stick and prove the character moves for >=60
                // frames, the only signal that separates a playable load from a frozen one. Only
                // once rendered (render_group 1c4 + enable_render 1c5): the player is present from
                // mms=13, ~14s earlier, and probing then latched a false DISPROVEN (run 092119).
                let char_rendered = player.chr_ins.chr_flags1c4.is_render_group_enabled()
                    && player.chr_ins.chr_flags1c5.enable_render();
                if char_rendered {
                    let p = player.chr_ins.modules.physics.position;
                    crate::can_move_probe::tick((p.0, p.1, p.2));
                }
                // No programmatic switch trigger: a second load must come from the Quit menu.
                poll_cached_mms18_ending_request_advancer();
                if let Ok(base) = game_module_base() {
                    unsafe {
                        profile_editor_necromancy_tick(base);
                    }
                }
                // Disarm the spurious boot self-reload. The boot autoload's ProfileSelect navigation
                // trips `system_quit_arm_quickload_autoload` and arms a return-title reload of the
                // character just loaded; left armed, it tears down load #1 and the reload crashes at
                // MoveMapStep 18 (1.16.2 assert AV 0x1eb9999). It arms with the player absent; a
                // genuine switch arms in-world, so only arms with ARM_PLAYER_WAS_ABSENT are disarmed
                // (a time-only gate cancelled real switches). Counts continuous armed frames.
                if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
                    >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
                    && SYSTEM_QUIT_ARM_PLAYER_WAS_ABSENT.load(Ordering::SeqCst) == 1
                {
                    let armed = SYSTEM_QUIT_INWORLD_ARMED_STABLE_TICKS.fetch_add(1, Ordering::SeqCst) + 1;
                    if armed == SYSTEM_QUIT_INWORLD_ARMED_DISARM_TICKS {
                        SYSTEM_QUIT_QUICKLOAD_PHASE
                            .store(SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE, Ordering::SeqCst);
                        SYSTEM_QUIT_INWORLD_ARMED_DISARM_COUNT.fetch_add(1, Ordering::SeqCst);
                        append_autoload_debug(format_args!(
                            "system-quit-quickload: SPURIOUS boot self-reload arm (armed while player absent) DISARMED after {armed} continuous in-world frames -> phase IDLE; destructive reload suppressed (genuine in-world switches are NOT disarmed)"
                        ));
                    }
                } else {
                    SYSTEM_QUIT_INWORLD_ARMED_STABLE_TICKS.store(0, Ordering::SeqCst);
                }
                // Reload completion latch: once the committed slot (FRESH_DESER_DONE=1) has a stable
                // player, return the switch phase to idle so the return-title branch stops driving
                // the loaded world. FRESH_DESER_DONE proves only the deserialize/SetState5 handoff.
                // The movement-proof variant (wait for this epoch's can-move proof too) is retired.
                let movement_proof_required = false;
                let current_epoch = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
                let movement_proven_for_epoch = CAN_MOVE_CONFIRMED.load(Ordering::SeqCst)
                    && MOVE_PROBE_EPOCH.load(Ordering::SeqCst) == current_epoch;
                let native_movemap_child_done = if movement_proof_required {
                    let owner = TITLE_SETSTATE_TRACE_LAST_OWNER.load(Ordering::SeqCst);
                    let ingame = if owner != TITLE_OWNER_SCAN_START_ADDRESS && owner > 0x10000 {
                        unsafe { safe_read_usize(owner + TITLE_STEP_IN_GAME_STEP_2E8_OFFSET) }
                            .filter(|ig| *ig != TITLE_OWNER_SCAN_START_ADDRESS && *ig > 0x10000)
                    } else {
                        None
                    };
                    ingame
                        .and_then(|ig| unsafe { safe_read_usize(ig + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) })
                        .filter(|mms| *mms != TITLE_OWNER_SCAN_START_ADDRESS && *mms > 0x10000)
                        .and_then(|mms| unsafe { safe_read_i32(mms + MOVEMAPSTEP_STATE_48_RE_OFFSET) })
                        .unwrap_or(-1)
                        == -1
                } else {
                    true
                };
                let menu_free_reload_ready = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE
                    .load(Ordering::SeqCst)
                    == 1
                    && (!movement_proof_required
                        || (native_movemap_child_done && movement_proven_for_epoch));
                if SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
                    >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
                    && menu_free_reload_ready
                {
                    let stable =
                        SYSTEM_QUIT_MENU_FREE_STABLE_TICKS.fetch_add(1, Ordering::SeqCst) + 1;
                    let required_stable = if movement_proof_required {
                        1
                    } else {
                        SYSTEM_QUIT_MENU_FREE_STABLE_TICKS_THRESHOLD
                    };
                    if stable == required_stable {
                        SYSTEM_QUIT_QUICKLOAD_PHASE
                            .store(SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE, Ordering::SeqCst);
                        if let Ok(gm_typed) = unsafe { eldenring::cs::GameMan::instance_mut() } {
                            er_save_loader::GameManSaveAccess::set_save_requested(gm_typed, false);
                        }
                        append_autoload_debug(format_args!(
                            "menu-free reload COMPLETION: picked char stable in-world {stable} frames (FRESH_DESER_DONE=1 movement_required={movement_proof_required} movement_proven={movement_proven_for_epoch} native_movemap_child_done={native_movemap_child_done}) -> phase IDLE, cleared save_requested; native owns warp_requested autoclear; return-title chain disarmed so the loaded world persists for the next switch"
                        ));
                    }
                } else {
                    SYSTEM_QUIT_MENU_FREE_STABLE_TICKS.store(0, Ordering::SeqCst);
                }
                if product_autoload_enabled()
                    && SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
                        >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
                {
                    PRODUCT_CORE_CALLSITE_TICKS.fetch_add(1, Ordering::SeqCst);
                    let quickload_slot = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
                    if let (Ok(base), true) = (game_module_base(), quickload_slot != usize::MAX) {
                        PRODUCT_CORE_CALLSITE_BASE_OK_TICKS.fetch_add(1, Ordering::SeqCst);
                        PRODUCT_CORE_CALLSITE_SLOT_OK_TICKS.fetch_add(1, Ordering::SeqCst);
                        PRODUCT_CORE_CALLSITE_LAST_SLOT.store(quickload_slot, Ordering::SeqCst);
                        unsafe {
                            product_core_autoload_tick(
                                base,
                                quickload_slot as i32,
                                state.game_task_ticks,
                            )
                        };
                    }
                    PLAYER_CURRENT_ANIMATION_ID.store(0, Ordering::SeqCst);
                    write_telemetry_throttled(&mut state, false);
                    return;
                }
                if (own_stepper_enabled() || native_continue_enabled())
                    && let Ok(base) = game_module_base() {
                        unsafe {
                            cleanup_title_dialog_after_world_once(base, state.game_task_ticks)
                        };
                    }
                // Once, on the first in-world frame: the load-correctness record and the
                // T_controllable marker, comparable between native-menu and DLL-driven loads.
                if (own_stepper_enabled() || native_continue_enabled())
                    && LOAD_CORRECTNESS_DUMPED
                        .swap(GAME_TASK_TICK_INCREMENT as usize, Ordering::SeqCst)
                        == LOAD_CORRECTNESS_NOT_DUMPED
                    && let Ok(base) = game_module_base() {
                        timeline_event(
                            "T_controllable",
                            state.game_task_ticks,
                            format_args!("player=1"),
                        );
                        unsafe { dump_load_correctness(base, state.game_task_ticks) };
                    }
                let observation = observe_animation(player, state.last_write_idx);
                state.current_animation_id = observation.current_animation_id;
                PLAYER_CURRENT_ANIMATION_ID.store(
                    observation.current_animation_id.unwrap_or(0),
                    Ordering::SeqCst,
                );
                if observation.current_animation_id == Some(APPEAR_ANIMATION_ID)
                    || observation.appear_newly_queued
                {
                    state.expected_animation_seen = true;
                }
                state.last_write_idx = Some(observation.write_idx);

                process_global_driver_command(&mut state);
                write_telemetry_throttled(&mut state, true);
            },
            CSTaskGroupIndex::FrameBegin,
        );
        write_bootstrap_event(
            BOOTSTRAP_EVENT_GAME_TASK_RECURRING_REGISTERED,
            BOOTSTRAP_DETAIL_DONE,
        );
        // Loading-portrait render pump, registered in every candidate draw phase so one runs inside a
        // live GX frame.
        let portrait_phases = [
            CSTaskGroupIndex::Draw_Pre,
            CSTaskGroupIndex::GraphicsStep,
            CSTaskGroupIndex::DrawStep,
            CSTaskGroupIndex::DrawBegin,
            CSTaskGroupIndex::GameSceneDraw,
            CSTaskGroupIndex::AdhocDraw,
            CSTaskGroupIndex::DrawEnd,
            CSTaskGroupIndex::Draw_Post,
        ];
        for (i, phase) in portrait_phases.into_iter().enumerate() {
            cs_task.run_recurring(
                move |task_data: &FD4TaskData| unsafe {
                    profile_lookat_phase_draw_tick(i, task_data)
                },
                phase,
            );
        }
        cs_task.run_recurring(
            move |_task_data: &FD4TaskData| profile_lookat_phase_diag_tick(),
            CSTaskGroupIndex::FrameBegin,
        );
        // Build import (System>Quit "Load Build from URL"): mutates inventory, `CSGaitemImp`,
        // `PlayerGameData` and equipment through game functions, so it needs the game thread. An
        // idle frame costs one atomic load.
        #[cfg(feature = "quit-rows")]
        cs_task.run_recurring(
            move |_task_data: &FD4TaskData| {
                // Safety: FrameBegin runs on the game task thread, the context the runtime requires;
                // every step inside it is individually precondition-checked (params streamed,
                // character present).
                unsafe { system_quit_build_import_tick() };
            },
            CSTaskGroupIndex::FrameBegin,
        );
        // Build export (System>Quit "Generate Build Link"): reads game-thread-only state. Ticks even
        // when idle: its tick counter is the stale-latch witness (`er_build_import_runtime::export`).
        #[cfg(feature = "quit-rows")]
        cs_task.run_recurring(
            move |_task_data: &FD4TaskData| {
                // Safety: FrameBegin runs on the game task thread; every step inside is
                // precondition-checked (params streamed, character present).
                unsafe { system_quit_build_export_tick() };
            },
            CSTaskGroupIndex::FrameBegin,
        );
        // Post-Continue game-thread driver for our own profile renderers (the other
        // force_profile_render_tick call sites return before Continue). They own their model for
        // our lifetime, unlike the dying menu model. Self-gating, so an every-frame call is idempotent.
        cs_task.run_recurring(
            move |_task_data: &FD4TaskData| {
                let _bt = std::time::Instant::now();
                if let Ok(base) = game_module_base() {
                    // Here, not in product_core_autoload_tick, which the `save_requested` path
                    // never enters. Self-gating per slot.
                    unsafe { maybe_register_stats_panel_textures(base) };
                    if portrait_render_drive_enabled() {
                        unsafe {
                            force_profile_render_tick(base, FORCE_PROFILE_RENDER_MANUAL_SLOT)
                        };
                    }
                }
                er_telemetry_core::counters::BUILD_DRIVER_LAST_US
                    .store(_bt.elapsed().as_micros() as usize, Ordering::SeqCst);
            },
            CSTaskGroupIndex::FrameBegin,
        );
    });
}
