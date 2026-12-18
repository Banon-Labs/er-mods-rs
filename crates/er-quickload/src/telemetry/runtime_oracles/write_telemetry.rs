#[allow(unused_imports)]
use super::*;

/// The shared `EffectsState`, published so a thread that is not the game task can flush telemetry
/// (for example just before `ExitProcess`, which the game task never sees).
///
/// The only sanctioned access is [`try_write_telemetry_off_game_task`], which uses `try_lock`.
/// Never add a blocking `lock()` here: the caller usually reaches for it because the game task may
/// be wedged, and a wedged task holding this mutex would turn a stale file into a hung process.
static PUBLISHED_EFFECTS_STATE: std::sync::OnceLock<Arc<Mutex<EffectsState>>> =
    std::sync::OnceLock::new();

/// Publish the shared state handle once, at bootstrap.
pub(crate) fn publish_effects_state(state: &Arc<Mutex<EffectsState>>) {
    let _ = PUBLISHED_EFFECTS_STATE.set(Arc::clone(state));
}

/// Flush the telemetry file from a thread that does not own `EffectsState`. Returns whether it
/// actually wrote.
///
/// Non-blocking: a game task frozen mid-tick costs a stale file (recorded as
/// `oracle_save_picker_boot_telemetry_flushed = 0`), not the caller. The short bounded retry covers
/// the task holding the lock for its own tick.
pub(crate) fn try_write_telemetry_off_game_task(player_available: bool, attempts: usize) -> bool {
    let Some(handle) = PUBLISHED_EFFECTS_STATE.get() else {
        return false;
    };
    // Held-but-never-sent channel: the repo's sanctioned bounded wait, not synchronization.
    let (_pace_tx, pace_rx) = std::sync::mpsc::channel::<()>();
    for attempt in 0..attempts.max(1) {
        if let Ok(state) = handle.try_lock() {
            write_telemetry(&state, player_available);
            return true;
        }
        if attempt + 1 < attempts.max(1) {
            let _ = pace_rx.recv_timeout(Duration::from_millis(20));
        }
    }
    false
}

pub(crate) fn write_telemetry_throttled(state: &mut EffectsState, player_available: bool) {
    const TELEMETRY_INTERVAL: Duration = Duration::from_millis(250);

    let now = Instant::now();
    if state
        .last_telemetry_write
        .is_some_and(|last_write| now.duration_since(last_write) < TELEMETRY_INTERVAL)
    {
        return;
    }

    state.last_telemetry_write = Some(now);
    write_telemetry(state, player_available);
}

pub(crate) fn write_telemetry(state: &EffectsState, player_available: bool) {
    if BOOTSTRAP_TELEMETRY_SEEN
        .compare_exchange(
            BOOTSTRAP_TELEMETRY_UNSEEN,
            BOOTSTRAP_TELEMETRY_SEEN_VALUE,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
        .is_ok()
    {
        write_bootstrap_event(
            BOOTSTRAP_EVENT_TELEMETRY_WRITE,
            if player_available {
                BOOTSTRAP_DETAIL_PLAYER_AVAILABLE
            } else {
                BOOTSTRAP_DETAIL_PLAYER_UNAVAILABLE
            },
        );
    }

    let player_seen =
        player_available || IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES;
    let path = telemetry_path();
    let mut body = String::new();
    let seamless_loaded = seamless_coop_loaded();
    let runtime_mode = if seamless_loaded {
        RUNTIME_MODE_SEAMLESS
    } else {
        RUNTIME_MODE_VANILLA_OR_UNKNOWN
    };
    body.push_str("{\n");
    body.push_str(&format!("  \"player_available\": {player_available},\n"));
    body.push_str(&format!("  \"player_seen\": {player_seen},\n"));
    body.push_str(&format!("  \"runtime_mode\": \"{runtime_mode}\",\n"));
    body.push_str(&format!("  \"seamless_coop_loaded\": {seamless_loaded},\n"));
    // Non-zero: describing one fault faulted again on the same thread and the VEH re-entrancy
    // latch caught it (unlatched, each level cost 4704 bytes of stack until Wine's `abort_thread`
    // killed the process with no crash record). With a non-zero count, the first
    // `access-violation` line in the crash log is the real fault.
    body.push_str(&format!(
        "  \"oracle_veh_reentrant_refusals\": {},\n",
        VEH_REENTRANT_REFUSALS.load(Ordering::SeqCst)
    ));
    // 0 = never tripped; nonzero packs (loaded_slot<<16)|(render_target_slot<<8)|cond
    // (cond bit0 = wrong slot, bit1 = null loaded renderer). Diagnostic runs also crash on it.
    body.push_str(&format!(
        "  \"oracle_portrait_render_semaphore\": {},\n",
        PORTRAIT_RENDER_SEMAPHORE_STATE.load(Ordering::SeqCst)
    ));
    // repairs = native-setup rebuilds of a fully-empty renderer table at builder entry;
    // guard_skips = builder calls dropped because a slot would null-deref at [entry+0x754].
    body.push_str(&format!(
        "  \"oracle_profileselect_table_repairs\": {},\n  \"oracle_profileselect_table_guard_skips\": {},\n",
        PROFILE_SELECT_TABLE_REPAIR_COUNT.load(Ordering::SeqCst),
        PROFILE_SELECT_TABLE_GUARD_SKIP_COUNT.load(Ordering::SeqCst)
    ));
    body.push_str(&format!(
        "  \"seamless_coop_marker\": {},\n",
        if seamless_loaded {
            format!("\"{}\"", json_escape(SEAMLESS_COOP_MARKER))
        } else {
            "null".to_owned()
        }
    ));
    body.push_str(&format!(
        "  \"current_animation_id\": {},\n",
        state
            .current_animation_id
            .map_or_else(|| "null".to_owned(), |id| id.to_string())
    ));
    body.push_str(&format!(
        "  \"expected_animation_seen\": {},\n",
        state.expected_animation_seen
    ));
    body.push_str(&format!(
        "  \"autoload_save_extension\": {},\n",
        state.autoload.save_extension().map_or_else(
            || "null".to_owned(),
            |extension| format!("\"{}\"", json_escape(extension))
        )
    ));
    body.push_str(&format!(
        "  \"autoload_slot\": {},\n",
        state
            .autoload
            .slot()
            .map_or_else(|| "null".to_owned(), |slot| slot.to_string())
    ));
    body.push_str(&format!(
        "  \"autoload_method\": \"{}\",\n",
        state.autoload.method().label()
    ));
    body.push_str(&format!(
        "  \"autoload_require_title_bootstrap\": {},\n",
        state.autoload.requires_title_bootstrap()
    ));
    body.push_str(&format!(
        "  \"title_handoff_complete\": {},\n",
        TITLE_HANDOFF_COMPLETE.load(Ordering::SeqCst) != TITLE_HANDOFF_INCOMPLETE
    ));
    // phase+1: 0 = never ran, 5 = PHASE_DONE (the readiness watcher tears down on it).
    body.push_str(&format!(
        "  \"oracle_cold_char_mount_phase\": {},\n",
        crate::COLD_CHAR_MOUNT_PHASE_PUB.load(Ordering::SeqCst)
    ));
    // phase+1: 0 = never ran, 2 = PHASE_DONE (the readiness watcher tears down on it).
    body.push_str(&format!(
        "  \"oracle_own_load_phase\": {},\n",
        crate::OWN_LOAD_PHASE_PUB.load(Ordering::SeqCst)
    ));
    // Own-load world-stream values, mirrored per frame so a reader can tell a stalled load (all
    // frozen) from a slow one. The UNREAD sentinel becomes JSON null: the pointer chain was null or
    // the read faulted, distinct from a real 0.
    let fmt_stream = |v: i64, hex: bool| -> String {
        if v == crate::OWN_LOAD_STREAM_FIELD_UNREAD {
            "null".to_owned()
        } else if hex {
            format!("\"{v:#x}\"")
        } else {
            v.to_string()
        }
    };
    body.push_str(&format!(
        "  \"oracle_own_load_stream_frames\": {},\n  \"oracle_own_load_stream_recur_frames\": {},\n  \"oracle_own_load_continue_fired\": {},\n  \"oracle_own_load_forced_continue_handoff_ms\": {},\n  \"oracle_tfc_forced_continue_handoff_ms\": {},\n  \"oracle_own_load_stream_owner_state\": {},\n  \"oracle_own_load_stream_owner_req_state\": {},\n  \"oracle_own_load_stream_mms_state\": {},\n  \"oracle_own_load_stream_block_count\": {},\n  \"oracle_own_load_stream_req_coord\": {},\n  \"oracle_own_load_stream_io_inflight\": {},\n  \"oracle_own_load_stream_io_reqhandle\": {},\n  \"oracle_own_load_stream_c30\": {},\n  \"oracle_own_load_stream_player_present\": {},\n  \"oracle_own_load_ingame_phase\": {},\n  \"oracle_own_load_req_blockid\": {},\n  \"oracle_own_load_target_block_present\": {},\n  \"oracle_own_load_wbr_update_calls\": {},\n  \"oracle_own_load_wbr_max_phase\": {},\n  \"oracle_own_load_wbr_any_gate_set\": {},\n  \"oracle_own_load_install_job_fired\": {},\n  \"oracle_own_load_pump_fired\": {},\n  \"oracle_own_load_pump_state\": {},\n  \"oracle_own_load_pump_subcode\": {},\n  \"oracle_own_load_pump_done\": {},\n",
        crate::OWN_LOAD_STREAM_FRAMES.load(Ordering::SeqCst),
        crate::OWN_LOAD_STREAM_RECUR_FRAMES.load(Ordering::SeqCst),
        crate::OWN_LOAD_CONTINUE_FIRED.load(Ordering::SeqCst),
        crate::OWN_LOAD_FORCED_CONTINUE_HANDOFF_MS.load(Ordering::SeqCst),
        crate::TFC_FORCED_CONTINUE_HANDOFF_MS.load(Ordering::SeqCst),
        fmt_stream(
            crate::OWN_LOAD_STREAM_OWNER_STATE.load(Ordering::SeqCst),
            false
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_OWNER_REQ_STATE.load(Ordering::SeqCst),
            false
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_MMS_STATE.load(Ordering::SeqCst),
            false
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_BLOCK_COUNT.load(Ordering::SeqCst),
            false
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_REQ_COORD.load(Ordering::SeqCst),
            true
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_IO_INFLIGHT.load(Ordering::SeqCst),
            true
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_IO_REQHANDLE.load(Ordering::SeqCst),
            true
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_C30.load(Ordering::SeqCst),
            true
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_PLAYER_PRESENT.load(Ordering::SeqCst),
            false
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_INGAME_PHASE.load(Ordering::SeqCst),
            false
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_REQ_BLOCKID.load(Ordering::SeqCst),
            true
        ),
        fmt_stream(
            crate::OWN_LOAD_STREAM_TARGET_BLOCK_PRESENT.load(Ordering::SeqCst),
            false
        ),
        crate::OWN_LOAD_WBR_UPDATE_CALLS.load(Ordering::SeqCst),
        fmt_stream(
            crate::OWN_LOAD_WBR_MAX_PHASE.load(Ordering::SeqCst) as i64,
            true
        ),
        crate::OWN_LOAD_WBR_ANY_GATE_SET.load(Ordering::SeqCst),
        crate::OWN_LOAD_INSTALL_JOB_FIRED.load(Ordering::SeqCst),
        crate::OWN_LOAD_PUMP_FIRED.load(Ordering::SeqCst),
        fmt_stream(
            crate::OWN_LOAD_PUMP_STATE.load(Ordering::SeqCst),
            false
        ),
        fmt_stream(
            crate::OWN_LOAD_PUMP_SUBCODE.load(Ordering::SeqCst),
            false
        ),
        crate::OWN_LOAD_PUMP_DONE.load(Ordering::SeqCst),
    ));
    // fixups >= 1: the render-handoff fix substituted last_c30 for the invalid last_before BlockId.
    body.push_str(&format!(
        "  \"oracle_request_move_map_hook_calls\": {},\n  \"oracle_request_move_map_hook_fixups\": {},\n  \"oracle_request_move_map_last_before\": \"0x{:x}\",\n  \"oracle_request_move_map_last_c30\": \"0x{:x}\",\n",
        crate::REQUEST_MOVE_MAP_HOOK_CALLS.load(Ordering::SeqCst),
        crate::REQUEST_MOVE_MAP_FIXUPS.load(Ordering::SeqCst),
        crate::REQUEST_MOVE_MAP_LAST_BEFORE.load(Ordering::SeqCst),
        crate::REQUEST_MOVE_MAP_LAST_C30.load(Ordering::SeqCst),
    ));
    body.push_str(&format!(
        "  \"oracle_testnet_ff_fired_epoch\": {},\n",
        crate::TESTNET_FF_FIRED_EPOCH.load(Ordering::SeqCst),
    ));
    let product_core_blocker = PRODUCT_CORE_LAST_BLOCKER.load(Ordering::SeqCst);
    let format_scan_ptr = |value: usize| -> String {
        if value == TITLE_OWNER_SCAN_START_ADDRESS {
            "null".to_owned()
        } else {
            format!("\"0x{value:x}\"")
        }
    };
    let title_owner_state_bits = TITLE_OWNER_SCAN_LAST_STATE_BITS.load(Ordering::SeqCst);
    let (return_title_global_flag, csmenuman, csmenuman_menu_data, csmenuman_menu_data_flag_5d) =
        if let Ok(base) = game_module_base() {
            let global_flag = unsafe {
                safe_read_u8(er_game_base::mem::game_data_addr(
                    base,
                    RETURN_TITLE_FINAL_FUNCTOR_GLOBAL_FLAG_RVA,
                    "RETURN_TITLE_FINAL_FUNCTOR_GLOBAL_FLAG_RVA",
                ))
            };
            let menu_man = unsafe {
                safe_read_usize(er_game_base::mem::game_data_addr(
                    base,
                    GLOBAL_CSMENUMAN_RVA,
                    "GLOBAL_CSMENUMAN_RVA",
                ))
            }
            .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
            let menu_data = if menu_man != TITLE_OWNER_SCAN_START_ADDRESS && menu_man != 0 {
                unsafe { safe_read_usize(menu_man + CSMENUMAN_MENU_DATA_08_OFFSET) }
                    .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS)
            } else {
                TITLE_OWNER_SCAN_START_ADDRESS
            };
            let menu_data_flag = if menu_data != TITLE_OWNER_SCAN_START_ADDRESS && menu_data != 0 {
                unsafe { safe_read_u8(menu_data + CSMENUMAN_MENU_DATA_RETURN_TITLE_FLAG_5D_OFFSET) }
            } else {
                None
            };
            (global_flag, menu_man, menu_data, menu_data_flag)
        } else {
            (
                None,
                TITLE_OWNER_SCAN_START_ADDRESS,
                TITLE_OWNER_SCAN_START_ADDRESS,
                None,
            )
        };
    let format_optional_u8 = |value: Option<u8>| -> String {
        value.map_or_else(|| "null".to_owned(), |v| v.to_string())
    };
    body.push_str(&format!(
        "  \"product_autoload_armed\": {},\n  \"product_core_callsite_ticks\": {},\n  \"product_core_callsite_base_ok_ticks\": {},\n  \"product_core_callsite_slot_ok_ticks\": {},\n  \"product_core_callsite_last_slot\": {},\n  \"product_core_autoload_ticks\": {},\n  \"product_core_ready_blocks\": {},\n  \"product_core_ready_successes\": {},\n  \"product_core_owner_ticks\": {},\n  \"product_core_last_owner\": {},\n  \"product_core_last_title_dialog\": {},\n  \"product_core_last_title_dialog_vt\": {},\n  \"product_core_last_title_in_loop\": {},\n  \"product_core_last_title_in_textfadeout\": {},\n  \"product_core_last_menu_opened_latch\": {},\n  \"product_core_last_press_start_proxy\": {},\n  \"product_core_last_press_start_vt\": {},\n  \"product_core_last_press_start_context\": {},\n  \"product_core_last_return_title_job_predicate_bc4\": {},\n  \"product_core_return_title_final_global_flag\": {},\n  \"product_core_csmenuman\": {},\n  \"product_core_csmenuman_menu_data\": {},\n  \"product_core_csmenuman_menu_data_return_title_flag_5d\": {},\n  \"product_core_last_phase\": {},\n  \"product_core_ready_blocker\": \"{}\",\n  \"title_owner_scan_attempts\": {},\n  \"title_owner_scan_vtable_hits\": {},\n  \"title_owner_scan_table_rejects\": {},\n  \"title_owner_scan_state_rejects\": {},\n  \"title_owner_scan_cached_owner\": {},\n  \"title_owner_scan_last_candidate\": {},\n  \"title_owner_scan_last_table\": {},\n  \"title_owner_scan_last_state\": {},\n",
        product_autoload_enabled(),
        PRODUCT_CORE_CALLSITE_TICKS.load(Ordering::SeqCst),
        PRODUCT_CORE_CALLSITE_BASE_OK_TICKS.load(Ordering::SeqCst),
        PRODUCT_CORE_CALLSITE_SLOT_OK_TICKS.load(Ordering::SeqCst),
        PRODUCT_CORE_CALLSITE_LAST_SLOT.load(Ordering::SeqCst),
        PRODUCT_CORE_AUTOLOAD_TICKS.load(Ordering::SeqCst),
        PRODUCT_CORE_READY_BLOCKS.load(Ordering::SeqCst),
        PRODUCT_CORE_READY_SUCCESSES.load(Ordering::SeqCst),
        PRODUCT_CORE_OWNER_TICKS.load(Ordering::SeqCst),
        format_scan_ptr(PRODUCT_CORE_LAST_OWNER.load(Ordering::SeqCst)),
        format_scan_ptr(PRODUCT_CORE_LAST_TITLE_DIALOG.load(Ordering::SeqCst)),
        format_scan_ptr(PRODUCT_CORE_LAST_TITLE_DIALOG_VT.load(Ordering::SeqCst)),
        PRODUCT_CORE_LAST_TITLE_IN_LOOP.load(Ordering::SeqCst) != 0,
        PRODUCT_CORE_LAST_TITLE_IN_TEXTFADEOUT.load(Ordering::SeqCst) != 0,
        PRODUCT_CORE_LAST_MENU_OPENED_LATCH.load(Ordering::SeqCst),
        format_scan_ptr(PRODUCT_CORE_LAST_PRESS_START_PROXY.load(Ordering::SeqCst)),
        format_scan_ptr(PRODUCT_CORE_LAST_PRESS_START_VT.load(Ordering::SeqCst)),
        format_scan_ptr(PRODUCT_CORE_LAST_PRESS_START_CONTEXT.load(Ordering::SeqCst)),
        PRODUCT_CORE_LAST_RETURN_TITLE_JOB_PREDICATE_BC4.load(Ordering::SeqCst),
        format_optional_u8(return_title_global_flag),
        format_scan_ptr(csmenuman),
        format_scan_ptr(csmenuman_menu_data),
        format_optional_u8(csmenuman_menu_data_flag_5d),
        PRODUCT_CORE_LAST_PHASE.load(Ordering::SeqCst),
        json_escape(product_core_ready_blocker_label(product_core_blocker)),
        TITLE_OWNER_SCAN_ATTEMPTS.load(Ordering::SeqCst),
        TITLE_OWNER_SCAN_VTABLE_HITS.load(Ordering::SeqCst),
        TITLE_OWNER_SCAN_TABLE_REJECTS.load(Ordering::SeqCst),
        TITLE_OWNER_SCAN_STATE_REJECTS.load(Ordering::SeqCst),
        format_scan_ptr(TITLE_OWNER_PTR.load(Ordering::SeqCst)),
        format_scan_ptr(TITLE_OWNER_SCAN_LAST_CANDIDATE.load(Ordering::SeqCst)),
        format_scan_ptr(TITLE_OWNER_SCAN_LAST_TABLE.load(Ordering::SeqCst)),
        if title_owner_state_bits == usize::MAX {
            "null".to_owned()
        } else {
            (title_owner_state_bits as u32 as i32).to_string()
        }
    ));
    // Ending-latch residual. `menuData+0x5e` is the MoveMapStep ending flag: on 1.17
    // (`eldenring-deobf-1.17.bin`) the evaluator `FUN_140afb9f0` writes it on every call as
    // `MOV byte ptr [RAX + 0x5e], BL` @ `0x140afbd0c`, `RAX = *(CSMenuMan + 8)`, with `+0x5d`
    // (return-title request) among its inputs. Once `case 8` of its `0x12a` walk consumes the warp
    // (`FUN_14067bcf0(0)` = `*(GameMan + 0x10) = 0`), nothing re-evaluates the flag, so `+0x5e` = 1
    // with `+0x5d` = 0 is a residual, not a live request (pairing evidence and single-writer scan:
    // `task_registration.rs`). `_residual_live` is that shape; `_clears` counts the guard removing it.
    //
    // Not a pending-teardown signal: the revert `SetState(6 -> 2=BeginLogo)` is decided by
    // `STEP_GameStepWait` (1.16.2 `0x140b0cde0` / 1.17 `FUN_140b0e480`) from exactly
    // `InGameStep+0xd8 == 0`, `GameMan+0xb7c == 0` and `GameMan+0xb7d == 0`; `menuData+0x5e` is not
    // read there. Its only reader is `AddEntry(SummonMsgQueue*, SummonMsgData*)` (summon-message
    // enqueue). For teardown, read `GAMESTEPWAIT[req_d8 b7c b7d]` from `title-setstate-trace`.
    let menu_data_ending_flag_5e =
        if csmenuman_menu_data != TITLE_OWNER_SCAN_START_ADDRESS && csmenuman_menu_data != 0 {
            unsafe { safe_read_u8(csmenuman_menu_data + CS_MENU_DATA_ENDING_FLAG_5E_OFFSET) }
        } else {
            None
        };
    body.push_str(&format!(
        "  \"oracle_menu_data_ending_flag_5e\": {},\n  \"oracle_menu_data_ending_residual_live\": {},\n  \"oracle_menu_data_ending_residual_clears\": {},\n",
        format_optional_u8(menu_data_ending_flag_5e),
        menu_data_ending_flag_5e == Some(1) && csmenuman_menu_data_flag_5d == Some(0),
        ENDING_REQUEST_SET_COUNT.load(Ordering::SeqCst)
    ));
    // `_resets` stays 0 in a healthy session; 1 means a torn-down switch-load left
    // `SYSTEM_QUIT_QUICKLOAD_PHASE` stuck at TITLE_OWNER_SEEN (which disables `Load Character from
    // File` for the process). `_ticks` is the live debounce counter.
    body.push_str(&format!(
        "  \"oracle_switch_phase_stale_latch_ticks\": {},\n  \"oracle_switch_phase_stale_latch_resets\": {},\n",
        er_telemetry_core::counters::SWITCH_PHASE_TITLE_OWNER_SEEN_STALE_TICKS
            .load(Ordering::SeqCst),
        er_telemetry_core::counters::SWITCH_PHASE_TITLE_OWNER_SEEN_STALE_RESETS
            .load(Ordering::SeqCst)
    ));
    // Did a network disconnect force the return to title?
    // `CS::CSLuaEventScriptImitation::RegistReturnTitle` (1.17 `0x14059e700`) sets `CSMenuMan+0x494`
    // to 1, and all six of its callers are disconnect handlers (`OnDisconnectEOSServer`,
    // `OnDisconnectGameServer`, `OnFailedGetBlockNum`, `OnLanCutError`, `OnNpServerSignOut`,
    // `OnSuspendResumeLanDisconnect`). A 1 means the session dropped; our code is not on that path.
    // A pure read, so it cannot perturb the run it measures.
    let regist_return_title_flag_494 =
        if csmenuman != TITLE_OWNER_SCAN_START_ADDRESS && csmenuman != 0 {
            unsafe { safe_read_u8(csmenuman + CSMENUMAN_REGIST_RETURN_TITLE_FLAG_494_OFFSET) }
        } else {
            None
        };
    body.push_str(&format!(
        "  \"oracle_regist_return_title_disconnect_flag\": {},\n",
        format_optional_u8(regist_return_title_flag_494)
    ));
    // The dim behind the link field: `_derived` = the bytes handed to Scaleform carried the
    // placement, `_resolved` = the running movie's root still has it, `_stage_rect` = the screen
    // region a luma probe should sample.
    #[cfg(feature = "quit-rows")]
    body.push_str(&crate::build_url_backdrop_telemetry());
    body.push_str(&format!(
        "  \"autoload_attempts\": {},\n",
        state.autoload.attempts()
    ));
    body.push_str(&format!(
        "  \"game_task_ticks\": {},\n",
        state.game_task_ticks
    ));
    write_oracle_telemetry(&mut body);
    body.push_str(&format!(
        "  \"safe_input_confirm_count\": {},\n",
        state.safe_input.confirm_count
    ));
    body.push_str(&format!(
        "  \"safe_input_pulses_sent\": {},\n",
        state.safe_input.pulses_sent
    ));
    body.push_str(&format!(
        "  \"safe_input_hooks_requested\": {},\n",
        state.safe_input.hooks_requested
    ));
    body.push_str(&format!(
        "  \"safe_input_hook_frames_remaining\": {},\n",
        SAFE_INPUT_CONFIRM_FRAMES_REMAINING.load(Ordering::SeqCst)
    ));
    body.push_str(&format!(
        "  \"safe_input_last_status\": {},\n",
        state.safe_input.last_status.as_ref().map_or_else(
            || "null".to_owned(),
            |status| format!("\"{}\"", json_escape(status))
        )
    ));
    body.push_str(&format!(
        "  \"system_quit_profile_load_activate_count\": {},\n  \"system_quit_profile_load_confirmed_block_count\": {},\n  \"system_quit_profile_load_confirmed_allow_count\": {},\n  \"system_quit_profile_load_job_run_block_count\": {},\n  \"system_quit_profile_load_job_run_last_job\": {},\n  \"system_quit_profile_load_job_run_last_list\": {},\n  \"system_quit_profile_load_job_run_last_profile_id\": {},\n  \"system_quit_profile_load_job_post_return_title_fired\": {},\n  \"system_quit_quickload_phase\": {},\n  \"system_quit_quickload_selected_slot\": {},\n  \"system_quit_quickload_return_title_request_count\": {},\n  \"system_quit_return_title_final_functor_call_count\": {},\n  \"system_quit_quickload_native_quit_action_count\": {},\n  \"system_quit_direct_return_title_chain_submit_count\": {},\n  \"system_quit_direct_return_title_chain_ready_block_count\": {},\n  \"system_quit_direct_return_title_chain_last_dialog\": {},\n  \"system_quit_direct_return_title_chain_last_queue_ready\": {},\n  \"system_quit_skip_restore_after_quickload_count\": {},\n  \"system_quit_quickload_title_owner_seen_count\": {},\n  \"system_quit_quickload_autoload_handoff_count\": {},\n  \"system_quit_quickload_last_title_owner\": {},\n  \"system_quit_profile_load_activate_last_dialog\": {},\n  \"system_quit_profile_load_activate_last_cursor\": {},\n  \"system_quit_profile_load_activate_last_bound\": {},\n  \"system_quit_profileselect_native_close_count\": {},\n  \"system_quit_save_game_text_substitution_count\": {},\n  \"system_quit_save_game_action_count\": {},\n  \"system_quit_save_game_confirm_count\": {},\n  \"system_quit_save_game_close_count\": {},\n  \"system_quit_open_save_dir_action_count\": {},\n  \"system_quit_open_save_dir_success_count\": {},\n  \"system_quit_open_save_dir_failure_count\": {},\n  \"system_quit_load_build_url_action_count\": {},\n  \"system_quit_load_build_url_request_count\": {},\n  \"system_quit_load_build_url_refused_count\": {},\n  \"system_quit_load_build_url_failed_count\": {},\n  \"system_quit_load_build_url_imported_count\": {},\n  \"system_quit_load_build_url_editor_open_count\": {},\n  \"system_quit_load_build_url_accepted_count\": {},\n  \"system_quit_load_build_url_rejected_count\": {},\n  \"system_quit_load_build_url_cancelled_count\": {},\n  \"system_quit_load_build_url_last_rejection\": {},\n  \"oracle_build_url_portrait_refresh_attempts\": {},\n  \"oracle_build_url_portrait_record_sync_state\": {},\n  \"oracle_build_url_portrait_record_syncs\": {},\n  \"oracle_build_url_portrait_record_slot_plus1\": {},\n  \"oracle_build_url_portrait_record_level\": {},\n  \"oracle_build_url_portrait_record_fingerprint\": {},\n  \"oracle_build_url_portrait_renderer_fingerprint\": {},\n  \"oracle_build_url_portrait_equip_verdict\": {},\n  \"oracle_build_url_portrait_kicks\": {},\n  \"oracle_build_url_portrait_kick_refusals\": {},\n  \"oracle_build_url_portrait_render_verdict\": {},\n  \"oracle_build_url_portrait_rebuild_verdict\": {},\n  \"oracle_build_url_portrait_model_ins_before\": {},\n  \"oracle_build_url_portrait_model_ins_after\": {},\n  \"oracle_build_url_portrait_model_absent_seen\": {},\n  \"oracle_build_url_portrait_parts_before\": {},\n  \"oracle_build_url_portrait_parts_after\": {},\n  \"oracle_build_url_portrait_steps_seen\": {},\n  \"oracle_build_url_portrait_draw_bits\": {},\n  \"oracle_build_url_portrait_draw_task_calls\": {},\n  \"oracle_build_url_portrait_draw_calls_at_kick\": {},\n  \"oracle_build_url_portrait_modelres_resolved\": {},\n  \"oracle_build_url_portrait_modelres_requested\": {},\n  \"oracle_build_url_portrait_modelres_pending\": {},\n  \"oracle_build_url_quit_face_armed\": {},\n  \"oracle_build_url_quit_face_refresh_owed\": {},\n  \"oracle_build_url_quit_face_attempts\": {},\n  \"oracle_build_url_quit_face_refusals\": {},\n  \"oracle_build_url_quit_face_refusal_reason\": {},\n  \"oracle_build_url_quit_face_calls\": {},\n  \"oracle_build_url_quit_face_dialog\": {},\n  \"oracle_build_url_quit_face_renderer\": {},\n  \"oracle_build_url_quit_face_fingerprint_before\": {},\n  \"oracle_build_url_quit_face_fingerprint_after\": {},\n  \"oracle_build_url_quit_face_live_fingerprint\": {},\n  \"oracle_build_url_quit_face_input_verdict\": {},\n  \"oracle_build_url_quit_face_render_verdict\": {},\n  \"oracle_build_url_quit_face_rebuild_verdict\": {},\n  \"oracle_build_url_quit_face_model_ins_before\": {},\n  \"oracle_build_url_quit_face_model_ins_after\": {},\n  \"oracle_build_url_quit_face_model_absent_seen\": {},\n  \"oracle_build_url_quit_face_parts_before\": {},\n  \"oracle_build_url_quit_face_parts_after\": {},\n  \"oracle_build_url_quit_face_steps_seen\": {},\n  \"oracle_build_url_quit_face_draw_bits\": {},\n  \"oracle_build_url_quit_face_draw_task_calls\": {},\n  \"oracle_build_url_quit_face_draw_calls_at_call\": {},\n  \"system_quit_generate_build_link_action_count\": {},\n  \"system_quit_generate_build_link_request_count\": {},\n  \"system_quit_generate_build_link_refused_count\": {},\n  \"system_quit_generate_build_link_stale_latch_count\": {},\n  \"system_quit_generate_build_link_encoded_count\": {},\n  \"system_quit_generate_build_link_last_url_len\": {},\n  \"system_quit_generate_build_link_clipboard_count\": {},\n  \"system_quit_generate_build_link_opened_count\": {},\n  \"system_quit_generate_build_link_failed_count\": {},\n  \"system_quit_save_game_armed_dialog\": {},\n  \"system_quit_request_load_slot_block_count\": {},\n  \"system_quit_request_load_slot_allow_count\": {},\n  \"system_quit_inworld_load_skip_count\": {},\n",
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_BLOCK_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_ALLOW_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_BLOCK_COUNT.load(Ordering::SeqCst),
        format_scan_ptr(SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_JOB.load(Ordering::SeqCst)),
        format_scan_ptr(SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_LIST.load(Ordering::SeqCst)),
        SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_PROFILE_ID.load(Ordering::SeqCst),
        SYSTEM_QUIT_PROFILE_LOAD_JOB_POST_RETURN_TITLE_FIRED.load(Ordering::SeqCst),
        SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst),
        SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst),
        SYSTEM_QUIT_QUICKLOAD_RETURN_TITLE_REQUEST_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_RETURN_TITLE_FINAL_FUNCTOR_CALL_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_QUICKLOAD_NATIVE_QUIT_ACTION_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_SUBMIT_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_READY_BLOCK_COUNT.load(Ordering::SeqCst),
        format_scan_ptr(SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_LAST_DIALOG.load(Ordering::SeqCst)),
        SYSTEM_QUIT_DIRECT_RETURN_TITLE_CHAIN_LAST_QUEUE_READY.load(Ordering::SeqCst),
        SYSTEM_QUIT_SKIP_RESTORE_AFTER_QUICKLOAD_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_QUICKLOAD_TITLE_OWNER_SEEN_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_QUICKLOAD_AUTOLOAD_HANDOFF_COUNT.load(Ordering::SeqCst),
        format_scan_ptr(SYSTEM_QUIT_QUICKLOAD_LAST_TITLE_OWNER.load(Ordering::SeqCst)),
        format_scan_ptr(SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_LAST_DIALOG.load(Ordering::SeqCst)),
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_LAST_CURSOR.load(Ordering::SeqCst),
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_LAST_BOUND.load(Ordering::SeqCst),
        SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_SAVE_GAME_TEXT_SUBSTITUTION_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_SAVE_GAME_ACTION_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_SAVE_GAME_CONFIRM_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_SAVE_GAME_CLOSE_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_OPEN_SAVE_DIR_ACTION_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_OPEN_SAVE_DIR_SUCCESS_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_OPEN_SAVE_DIR_FAILURE_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_ACTION_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_REQUEST_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_REFUSED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_FAILED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_IMPORTED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_EDITOR_OPEN_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_ACCEPTED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_REJECTED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_CANCELLED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_LOAD_BUILD_URL_LAST_REJECTION.load(Ordering::SeqCst),
        // The character panel's portrait after an import. `_equip_verdict`: 0 unmeasured, 1 the
        // renderer stage agrees with the record, 2 still on the previous loadout; kicks only say a
        // rebuild was asked for. `_record_slot_plus1` is the slot the record was re-derived for
        // (the panel's renderer binds slot 0's record).
        BUILD_URL_PORTRAIT_REFRESH_ATTEMPTS.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_RECORD_SYNC_STATE.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_RECORD_SYNCS.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_RECORD_SLOT_PLUS1.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_RECORD_LEVEL.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_RECORD_FINGERPRINT.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_RENDERER_FINGERPRINT.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_EQUIP_VERDICT.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_KICKS.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_KICK_REFUSALS.load(Ordering::SeqCst),
        // The headline: a right `_equip_verdict` is not a draw. `_render_verdict` reaches 1 only
        // when the model object was also torn down and rebuilt with different parts: 0 unproven,
        // 1 proven, 2 the input took and the image is stale, 3 rebuilt unchanged, 4 input wrong.
        BUILD_URL_PORTRAIT_RENDER_VERDICT.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_REBUILD_VERDICT.load(Ordering::SeqCst),
        format_scan_ptr(BUILD_URL_PORTRAIT_MODEL_INS_BEFORE.load(Ordering::SeqCst)),
        format_scan_ptr(BUILD_URL_PORTRAIT_MODEL_INS_AFTER.load(Ordering::SeqCst)),
        BUILD_URL_PORTRAIT_MODEL_ABSENT_SEEN.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_PARTS_BEFORE.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_PARTS_AFTER.load(Ordering::SeqCst),
        // `_steps_seen` is a bitmask of `renderer+0x40` values: a rebuild walks 6,7,8,1,2,3,4,5,6,
        // so only bit 6 means the renderer never moved; bits 2 and 4 are the setup steps.
        // `_draw_bits`: bit0 per-frame submit task registered, bit1 offscreen scene registered with
        // the render system, bit2 the model's parts are in a scene. `_render_verdict` = 1 needs all.
        BUILD_URL_PORTRAIT_STEPS_SEEN.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_DRAW_BITS.load(Ordering::SeqCst),
        // `_draw_task_calls` counts runs of the draw task (1.16.1 dump `FUN_140bba7d0`) for the
        // kicked renderer; only a delta over `_draw_calls_at_kick` proves the offscreen was
        // rasterized after the rebuild. While `_modelres_resolved` and `_requested` disagree, the
        // parts file has not arrived and the resource request early-outs.
        BUILD_URL_PORTRAIT_DRAW_TASK_CALLS.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_DRAW_CALLS_AT_KICK.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_MODELRES_RESOLVED.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_MODELRES_REQUESTED.load(Ordering::SeqCst),
        BUILD_URL_PORTRAIT_MODELRES_PENDING.load(Ordering::SeqCst),
        // The System>Quit panel's own portrait: the `CS::CSMenuFaceModelRend` at
        // `OptionSettingTopDialog+0x1890` that fills `SYSTEX_Menu_StatusFace`. `_armed` counts
        // imports that owed it a refresh, `_refresh_owed` what the latch has left; `_armed` > 0
        // with no `_calls` or `_refusals` means the panel was never on screen (not a failure).
        // `_refusal_reason`: 1 address unmapped for this build, 2 window is not a
        // `CS::OptionSettingTopDialog`, 3 dialog built with no portrait, 4 renderer slot empty,
        // 5 slot holds another class, 6 `CSMenuMan` absent.
        //
        // `_render_verdict` uses the same conjunction as `oracle_build_url_portrait_render_verdict`
        // (only 1 passes). Its input compares `_fingerprint_after` with `_live_fingerprint`, the
        // renderer's own copy of the face buffer at `+0x630`; `_fingerprint_before` is what the
        // panel rendered when the import landed.
        BUILD_URL_QUIT_FACE_ARMED.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_REFRESH_OWED.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_ATTEMPTS.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_REFUSALS.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_REFUSAL_REASON.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_CALLS.load(Ordering::SeqCst),
        format_scan_ptr(BUILD_URL_QUIT_FACE_DIALOG.load(Ordering::SeqCst)),
        format_scan_ptr(BUILD_URL_QUIT_FACE_RENDERER.load(Ordering::SeqCst)),
        BUILD_URL_QUIT_FACE_FINGERPRINT_BEFORE.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_FINGERPRINT_AFTER.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_LIVE_FINGERPRINT.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_INPUT_VERDICT.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_RENDER_VERDICT.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_REBUILD_VERDICT.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_MODEL_INS_BEFORE.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_MODEL_INS_AFTER.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_MODEL_ABSENT_SEEN.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_PARTS_BEFORE.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_PARTS_AFTER.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_STEPS_SEEN.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_DRAW_BITS.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_DRAW_TASK_CALLS.load(Ordering::SeqCst),
        BUILD_URL_QUIT_FACE_DRAW_CALLS_AT_CALL.load(Ordering::SeqCst),
        // Generate Build Link: `encoded` counts URLs built, `clipboard`/`opened` the two steps
        // that can fail afterwards, `stale_latch` presses that recovered a latch nothing owned.
        SYSTEM_QUIT_GENERATE_BUILD_LINK_ACTION_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GENERATE_BUILD_LINK_REQUEST_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GENERATE_BUILD_LINK_REFUSED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GENERATE_BUILD_LINK_STALE_LATCH_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GENERATE_BUILD_LINK_ENCODED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GENERATE_BUILD_LINK_LAST_URL_LEN.load(Ordering::SeqCst),
        SYSTEM_QUIT_GENERATE_BUILD_LINK_CLIPBOARD_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GENERATE_BUILD_LINK_OPENED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GENERATE_BUILD_LINK_FAILED_COUNT.load(Ordering::SeqCst),
        format_scan_ptr(SYSTEM_QUIT_SAVE_GAME_ARMED_DIALOG.load(Ordering::SeqCst)),
        SYSTEM_QUIT_REQUEST_LOAD_SLOT_BLOCK_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_REQUEST_LOAD_SLOT_ALLOW_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_INWORLD_LOAD_SKIP_COUNT.load(Ordering::SeqCst)
    ));
    // System->Quit row identity. `_quit_refused_ambiguous_row_count` counts ExitProcess refused
    // because the activated row was not positively Return to Desktop. The only discriminator is the
    // dialog's list cursor, so `_row_last_discriminator` reads 1 for every resolution
    // (`_last_input_kind`: 1 pad/keyboard, 2 mouse) and `_resolved_by_cursor_row_count` must equal
    // `resolve_count - ambiguous_count`. `_refused_disagreement_count` counts rows where the
    // captured row table and the live label at the cursor contradicted each other (nothing ran).
    // `_grid_*` is read live off the dialog's `CS::GridControl`; with six rows in a 2x3 grid,
    // `navigable_cells == 6` (the mouse hit-test bound, `cols * rows`), `item_count == 6` (the
    // cursor bound, `GridControl::SetItemCount`) and `rows >= 2` (enables up/down). Differing
    // values mean a row failed to build.
    body.push_str(&format!(
        "  \"oracle_system_quit_row_table_dialog\": {},\n  \"oracle_system_quit_row_index_save_game\": {},\n  \"oracle_system_quit_row_index_return_desktop\": {},\n  \"oracle_system_quit_row_index_load_profile\": {},\n  \"oracle_system_quit_row_index_load_save_profiles\": {},\n  \"oracle_system_quit_row_index_load_build_url\": {},\n  \"oracle_system_quit_row_index_generate_build_link\": {},\n  \"oracle_system_quit_row_resolve_count\": {},\n  \"oracle_system_quit_row_resolved_by_cursor_row_count\": {},\n  \"oracle_system_quit_row_ambiguous_count\": {},\n  \"oracle_system_quit_row_refused_disagreement_count\": {},\n  \"oracle_system_quit_grid_cols\": {},\n  \"oracle_system_quit_grid_rows\": {},\n  \"oracle_system_quit_grid_navigable_cells\": {},\n  \"oracle_system_quit_grid_item_count\": {},\n  \"oracle_system_quit_row_last_discriminator\": {},\n  \"oracle_system_quit_row_last_resolved_row\": {},\n  \"oracle_system_quit_row_last_ambiguity\": {},\n  \"oracle_system_quit_row_last_cursor\": {},\n  \"oracle_system_quit_row_last_cursor_label_kind\": {},\n  \"oracle_system_quit_row_last_input_kind\": {},\n  \"oracle_system_quit_quit_refused_ambiguous_row_count\": {},\n  \"oracle_system_quit_quit_authorized_count\": {},\n  \"oracle_system_quit_action_alias_false_quit_claims\": {},\n",
        format_scan_ptr(SYSTEM_QUIT_ROW_TABLE_DIALOG.load(Ordering::SeqCst)),
        SYSTEM_QUIT_ROW_INDEX_SAVE_GAME_PLUS1
            .load(Ordering::SeqCst)
            .wrapping_sub(1) as isize,
        SYSTEM_QUIT_ROW_INDEX_RETURN_DESKTOP_PLUS1
            .load(Ordering::SeqCst)
            .wrapping_sub(1) as isize,
        SYSTEM_QUIT_ROW_INDEX_LOAD_PROFILE_PLUS1
            .load(Ordering::SeqCst)
            .wrapping_sub(1) as isize,
        SYSTEM_QUIT_ROW_INDEX_LOAD_SAVE_PROFILES_PLUS1
            .load(Ordering::SeqCst)
            .wrapping_sub(1) as isize,
        SYSTEM_QUIT_ROW_INDEX_LOAD_BUILD_URL_PLUS1
            .load(Ordering::SeqCst)
            .wrapping_sub(1) as isize,
        SYSTEM_QUIT_ROW_INDEX_GENERATE_BUILD_LINK_PLUS1
            .load(Ordering::SeqCst)
            .wrapping_sub(1) as isize,
        SYSTEM_QUIT_ROW_RESOLVE_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_ROW_RESOLVED_BY_CURSOR_ROW_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_ROW_AMBIGUOUS_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_ROW_REFUSED_DISAGREEMENT_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GRID_COLS.load(Ordering::SeqCst),
        SYSTEM_QUIT_GRID_ROWS.load(Ordering::SeqCst),
        SYSTEM_QUIT_GRID_NAVIGABLE_CELLS.load(Ordering::SeqCst),
        SYSTEM_QUIT_GRID_ITEM_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_ROW_LAST_DISCRIMINATOR.load(Ordering::SeqCst),
        SYSTEM_QUIT_ROW_LAST_RESOLVED_ROW.load(Ordering::SeqCst),
        SYSTEM_QUIT_ROW_LAST_AMBIGUITY.load(Ordering::SeqCst),
        SYSTEM_QUIT_ROW_LAST_CURSOR_PLUS1
            .load(Ordering::SeqCst)
            .wrapping_sub(1) as isize,
        SYSTEM_QUIT_ROW_LAST_CURSOR_LABEL_KIND.load(Ordering::SeqCst),
        SYSTEM_QUIT_ROW_LAST_INPUT_KIND.load(Ordering::SeqCst),
        SYSTEM_QUIT_QUIT_REFUSED_AMBIGUOUS_ROW_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_QUIT_AUTHORIZED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_ACTION_ALIAS_FALSE_QUIT_CLAIMS.load(Ordering::SeqCst)
    ));
    // `_surface`: which picker this session runs (0 in-game, 1 OS dialog), whether or not it opened.
    // The picker writes its browse-row labels into the live `CS::ProfileSummary`, so
    // `_row_records_restored` must keep up with `_open_count`; fewer restores means the game's
    // records still hold UI strings. `_restore_unwritable` counts restores skipped because the
    // summary allocation moved.
    body.push_str(&format!(
        "  \"oracle_save_picker_surface\": {},\n  \"oracle_save_picker_mode_active\": {},\n  \"oracle_save_picker_open_count\": {},\n  \"oracle_save_picker_repopulate_count\": {},\n  \"oracle_save_picker_pick_count\": {},\n  \"oracle_save_picker_pick_reject_count\": {},\n  \"oracle_save_picker_resubmit_count\": {},\n  \"oracle_save_picker_cancel_count\": {},\n  \"oracle_save_picker_staged_row_count\": {},\n  \"oracle_save_picker_row_records_restored\": {},\n  \"oracle_save_picker_row_records_restore_unwritable\": {},\n  \"oracle_save_picker_row_records_restore_deferred\": {},\n",
        SAVE_PICKER_SURFACE.load(Ordering::SeqCst),
        SAVE_PICKER_MODE_ACTIVE.load(Ordering::SeqCst),
        SAVE_PICKER_OPEN_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_REPOPULATE_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_PICK_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_PICK_REJECT_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_RESUBMIT_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_CANCEL_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_STAGED_ROW_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_ROW_RECORDS_RESTORED.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_ROW_RECORDS_RESTORE_UNWRITABLE
            .load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_ROW_RECORDS_RESTORE_DEFERRED
            .load(Ordering::SeqCst)
    ));
    // OS file-dialog surface; all 0 unless `oracle_save_picker_surface` is 1. `_ticks_frozen` says
    // whether the game task kept ticking while the menu pump was blocked: `> 0` the freeze saved
    // the flow, `0` with a dialog open means the whole frame stalled. `_savelike_opens` attributes
    // shell browsing traffic that would otherwise pollute the save CreateFileW diagnostics.
    //
    // `_owner_hwnd` must be non-zero. A System>Quit open owns the dialog to the cover
    // (`_owner_is_cover = 1`, `_owner_hwnd == _dim_hwnd`), since an owned window is always above its
    // owner; 0 there means the cover missed the arm handshake. At the missing-save boot 0 is
    // correct (no cover). It must never be `ErEffectsLoadingOverlay`.
    body.push_str(&format!(
        "  \"oracle_save_picker_os_dialog_open\": {},\n  \"oracle_save_picker_os_open_count\": {},\n  \"oracle_save_picker_os_closed_with_path\": {},\n  \"oracle_save_picker_os_cancel_count\": {},\n  \"oracle_save_picker_os_error_count\": {},\n  \"oracle_save_picker_os_last_error\": {},\n  \"oracle_save_picker_os_reject_count\": {},\n  \"oracle_save_picker_os_last_reject_reason\": {},\n  \"oracle_save_picker_os_reopen_count\": {},\n  \"oracle_save_picker_os_reopen_exhausted\": {},\n  \"oracle_save_picker_os_ticks_frozen\": {},\n  \"oracle_save_picker_os_owner_hwnd\": {},\n  \"oracle_save_picker_os_owner_is_cover\": {},\n  \"oracle_save_picker_os_savelike_opens\": {},\n  \"oracle_save_dest_confirm_pending\": {},\n",
        er_telemetry_core::counters::SAVE_PICKER_OS_DIALOG_OPEN.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_OPEN_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_CLOSED_WITH_PATH.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_CANCEL_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_ERROR_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_LAST_ERROR.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_REJECT_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_LAST_REJECT_REASON.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_REOPEN_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_REOPEN_EXHAUSTED.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_TICKS_FROZEN.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_OWNER_HWND.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_OWNER_IS_COVER.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_SAVELIKE_OPENS.load(Ordering::SeqCst),
        SAVE_DEST_CONFIRM_PENDING.load(Ordering::SeqCst)
    ));
    // The OS dialog at the missing-save boot, where a cancel quits the game.
    //
    // Read `_boot_telemetry_flushed` first: `0` means the picker thread could not take the state
    // mutex before quitting, so every field here predates the cancel and
    // `er-quickload-bootstrap.jsonl` (`boot_picker_cancel_exit`) is the authoritative record.
    // Without it, a working cancel and a dialog that never returned leave identical fields.
    //
    // `_boot_game_ticks_at_open` / `_at_answer` are sampled on both sides of the blocking dialog:
    // equal values mean the game did not tick while it was up. `_boot_open_count > 1` means the
    // one-shot open latch leaked. `_boot_fallback_count > 0`: comdlg32 was unusable and the in-game
    // browser took over.
    body.push_str(&format!(
        "  \"oracle_save_picker_os_boot_state\": {},\n  \"oracle_save_picker_os_boot_open_count\": {},\n  \"oracle_save_picker_os_boot_pick_count\": {},\n  \"oracle_save_picker_os_boot_cancel_exit_count\": {},\n  \"oracle_save_picker_os_boot_exit_performed\": {},\n  \"oracle_save_picker_boot_telemetry_flushed\": {},\n  \"oracle_save_picker_boot_game_ticks_at_open\": {},\n  \"oracle_save_picker_boot_game_ticks_at_answer\": {},\n  \"oracle_game_task_ticks_total\": {},\n  \"oracle_save_picker_os_boot_fallback_count\": {},\n  \"oracle_save_picker_os_boot_defer_ticks\": {},\n",
        er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_STATE.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_OPEN_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_PICK_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_CANCEL_EXIT_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_EXIT_PERFORMED.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_BOOT_TELEMETRY_FLUSHED.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_BOOT_GAME_TICKS_AT_OPEN.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_BOOT_GAME_TICKS_AT_ANSWER.load(Ordering::SeqCst),
        er_telemetry_core::counters::GAME_TASK_TICKS_TOTAL.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_FALLBACK_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_DEFER_TICKS.load(Ordering::SeqCst)
    ));
    // The screen dim raised while an OS dialog blocks the menu thread. The game renders nothing
    // meanwhile, so `_frames` advancing between the dialog's OPENED/CLOSED log lines is the proof
    // the dim (on our own thread) animated. `_arm_count == _disarm_count` with `_armed == 0` proves
    // teardown. `_z_self` must land between `_z_foreign` (comdlg32) and `_z_game`.
    body.push_str(&format!(
        "  \"oracle_save_picker_dim_armed\": {},\n  \"oracle_save_picker_dim_arm_count\": {},\n  \"oracle_save_picker_dim_disarm_count\": {},\n  \"oracle_save_picker_dim_frames\": {},\n  \"oracle_save_picker_dim_alive_ms\": {},\n  \"oracle_save_picker_dim_teardown_reason\": {},\n  \"oracle_save_picker_dim_stage\": {},\n  \"oracle_save_picker_dim_selftest\": {},\n  \"oracle_save_picker_dim_hwnd\": {},\n  \"oracle_save_picker_dim_game_hwnd\": {},\n  \"oracle_save_picker_dim_update_fails\": {},\n  \"oracle_save_picker_dim_z_self\": {},\n  \"oracle_save_picker_dim_z_game\": {},\n  \"oracle_save_picker_dim_z_foreign\": {},\n  \"oracle_save_picker_dim_full_pushes\": {},\n  \"oracle_save_picker_dim_foreign_fg_hwnd\": {},\n  \"oracle_save_picker_dim_owner_set\": {},\n  \"oracle_save_picker_dim_owner_readback\": {},\n  \"oracle_save_picker_dim_arm_wait_ms\": {},\n  \"oracle_save_picker_dim_arm_wait_timeouts\": {},\n  \"oracle_save_picker_dim_reanchor_count\": {},\n",
        er_telemetry_core::counters::SAVE_PICKER_DIM_ARMED.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_ARM_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_DISARM_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_FRAMES.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_ALIVE_MS.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_TEARDOWN_REASON.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_STAGE.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_SELFTEST.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_HWND.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_GAME_HWND.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_UPDATE_FAILS.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_SELF.load(Ordering::SeqCst) as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_GAME.load(Ordering::SeqCst) as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_FOREIGN.load(Ordering::SeqCst) as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_FULL_PUSHES.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_FOREIGN_FG_HWND.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_OWNER_SET.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_OWNER_READBACK.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_ARM_WAIT_MS.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_ARM_WAIT_TIMEOUTS.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_REANCHOR_COUNT.load(Ordering::SeqCst)
    ));
    // Two opposite z-order failures, counted in frames:
    //   `_z_covering_dialog` > 0  -- the cover was in front of comdlg32, over its controls.
    //   `_z_behind_game` > 0      -- cosmetic: the cover was invisible; the dialog still worked.
    // Unknown ordinals (before comdlg32 existed) are not counted. Each `_first_*` quartet holds the
    // first offending sample and its ms into the arm's cover (`-1` = never fired); the `_ms`
    // separates a bring-up transient from a stacking that never took.
    body.push_str(&format!(
        "  \"oracle_save_picker_dim_z_behind_game\": {},\n  \"oracle_save_picker_dim_z_behind_game_first_self\": {},\n  \"oracle_save_picker_dim_z_behind_game_first_game\": {},\n  \"oracle_save_picker_dim_z_behind_game_first_foreign\": {},\n  \"oracle_save_picker_dim_z_behind_game_first_ms\": {},\n  \"oracle_save_picker_dim_z_covering_dialog\": {},\n  \"oracle_save_picker_dim_z_covering_dialog_first_self\": {},\n  \"oracle_save_picker_dim_z_covering_dialog_first_game\": {},\n  \"oracle_save_picker_dim_z_covering_dialog_first_foreign\": {},\n  \"oracle_save_picker_dim_z_covering_dialog_first_ms\": {},\n",
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_BEHIND_GAME.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_BEHIND_GAME_FIRST_SELF.load(Ordering::SeqCst)
            as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_BEHIND_GAME_FIRST_GAME.load(Ordering::SeqCst)
            as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_BEHIND_GAME_FIRST_FOREIGN.load(Ordering::SeqCst)
            as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_BEHIND_GAME_FIRST_MS.load(Ordering::SeqCst)
            as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_COVERING_DIALOG.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_COVERING_DIALOG_FIRST_SELF.load(Ordering::SeqCst)
            as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_COVERING_DIALOG_FIRST_GAME.load(Ordering::SeqCst)
            as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_COVERING_DIALOG_FIRST_FOREIGN
            .load(Ordering::SeqCst) as isize,
        er_telemetry_core::counters::SAVE_PICKER_DIM_Z_COVERING_DIALOG_FIRST_MS.load(Ordering::SeqCst)
            as isize
    ));
    // Z-order of the `05_010_ProfileSelect` surface both Load rows open, from the game's own
    // per-frame draw bit. `_samples` = 0 means the menu pump never ran (nothing measured); with row
    // presses in `oracle_system_quit_row_resolve_count` that is a picker on screen with no pump.
    //   `_occluded_frames` > 0 late in a run -- `02_040_OptionSetting` is still drawn over the
    //       picker (a few at the start, before the hide fires, are expected).
    //   `_clear_frames` rising -- the picker is frontmost.
    // `_first_occluded_flags` / `_last_flags` are raw bytes (`-1` = never sampled): a hidden
    // `02_040_OptionSetting` reads 0x1, a drawn one 0x7. `_top_alive_frames` is `02_000_IngameTop`
    // aliveness only: it reports `menu_id = 0xffff` and has no flag byte or draw bit.
    body.push_str(&format!(
        "  \"oracle_profile_select_z_samples\": {},\n  \"oracle_profile_select_z_occluded_frames\": {},\n  \"oracle_profile_select_z_clear_frames\": {},\n  \"oracle_profile_select_z_first_occluded_flags\": {},\n  \"oracle_profile_select_z_last_flags\": {},\n  \"oracle_profile_select_z_last_menu_id\": {},\n  \"oracle_profile_select_z_top_alive_frames\": {},\n",
        er_telemetry_core::counters::PROFILE_SELECT_Z_SAMPLES.load(Ordering::SeqCst),
        er_telemetry_core::counters::PROFILE_SELECT_Z_OCCLUDED_FRAMES.load(Ordering::SeqCst),
        er_telemetry_core::counters::PROFILE_SELECT_Z_CLEAR_FRAMES.load(Ordering::SeqCst),
        er_telemetry_core::counters::PROFILE_SELECT_Z_FIRST_OCCLUDED_FLAGS.load(Ordering::SeqCst)
            as isize,
        er_telemetry_core::counters::PROFILE_SELECT_Z_LAST_FLAGS.load(Ordering::SeqCst) as isize,
        er_telemetry_core::counters::PROFILE_SELECT_Z_LAST_MENU_ID.load(Ordering::SeqCst) as isize,
        er_telemetry_core::counters::PROFILE_SELECT_Z_TOP_ALIVE_FRAMES.load(Ordering::SeqCst)
    ));
    // Per-slot info fields (Level caption/value, PlayTime) on browse rows with no character. `_hidden`
    // > 0 proves the suppression reached real rows; `_non_display` > 0 or a `_last_datatype` other
    // than 10 says the native visibility setter ignored the field, i.e. the text is still on screen.
    body.push_str(&format!(
        "  \"oracle_profile_row_slot_info_hidden_rows\": {},\n  \"oracle_profile_row_slot_info_shown_rows\": {},\n  \"oracle_profile_row_slot_info_vis_skips\": {},\n  \"oracle_profile_row_slot_info_non_display\": {},\n  \"oracle_profile_row_slot_info_last_datatype\": {},\n",
        PROFILE_ROW_SLOT_INFO_HIDDEN_ROWS.load(Ordering::SeqCst),
        PROFILE_ROW_SLOT_INFO_SHOWN_ROWS.load(Ordering::SeqCst),
        PROFILE_ROW_SLOT_INFO_VIS_SKIPS.load(Ordering::SeqCst),
        PROFILE_ROW_SLOT_INFO_NON_DISPLAY.load(Ordering::SeqCst),
        PROFILE_ROW_SLOT_INFO_LAST_DATATYPE.load(Ordering::SeqCst) as isize
    ));
    // `CS::MenuSaveDataSummary`'s populate is shared by every character-summary surface (the
    // System>Quit `GameEnd` panel included), so `_foreign` with `_missing_field` is this mod
    // declining to draw on a movie it never edited. `_own` = 0 while the profile list is on screen
    // means the probe field stopped resolving (the GFX edit is not live).
    body.push_str(&format!(
        "  \"oracle_profile_own_summary_rows\": {},\n  \"oracle_profile_foreign_summary_rows\": {},\n  \"oracle_profile_stats_push_missing_field\": {},\n",
        PROFILE_OWN_SUMMARY_ROWS.load(Ordering::SeqCst),
        PROFILE_FOREIGN_SUMMARY_ROWS.load(Ordering::SeqCst),
        PROFILE_STATS_PUSH_MISSING_FIELD.load(Ordering::SeqCst)
    ));
    // Live-editor guard. `_window_run_ticks` rises once per rendered ProfileSelect frame;
    // `_deferred_applies` counts web-UI edits the frame thread left for the in-band row populate
    // because that view was on screen (each one a crash avoided).
    body.push_str(&format!(
        "  \"oracle_profile_select_window_run_ticks\": {},\n  \"oracle_profile_editor_deferred_applies\": {},\n",
        er_telemetry_core::counters::PROFILE_SELECT_WINDOW_RUN_TICKS.load(Ordering::SeqCst),
        er_telemetry_core::counters::PROFILE_EDITOR_DEFERRED_APPLIES.load(Ordering::SeqCst)
    ));
    // Per-slot name/attribute caches: `_reloads` counts refills from the picker's bytes when a save
    // is previewed, `_invalidations` drops when the preview is withdrawn. Both 0 after a save swap
    // means the rows describe a save no longer on screen.
    body.push_str(&format!(
        "  \"oracle_profile_slot_cache_preview_reloads\": {},\n  \"oracle_profile_slot_cache_invalidations\": {},\n",
        er_telemetry_core::counters::PROFILE_SLOT_CACHE_PREVIEW_RELOADS.load(Ordering::SeqCst),
        er_telemetry_core::counters::PROFILE_SLOT_CACHE_INVALIDATIONS.load(Ordering::SeqCst)
    ));
    // Save-file rows showing when the file was last written in place of the native playtime.
    // `_rows` > 0 proves the row model carried our text into the native populate; `_stage_failures`
    // > 0 means the model field was unreadable and the row kept the game's own playtime string.
    body.push_str(&format!(
        "  \"oracle_profile_row_last_saved_rows\": {},\n  \"oracle_profile_row_last_saved_stage_failures\": {},\n",
        PROFILE_ROW_LAST_SAVED_ROWS.load(Ordering::SeqCst),
        PROFILE_ROW_LAST_SAVED_STAGE_FAILURES.load(Ordering::SeqCst)
    ));
    // Consecutive ticks on which the autoload fingerprinted its Continue slot as empty-like and
    // refused to submit it; the same counter the picker fallback escalation reads. One tick with a
    // real slot resets it to 0, so a ProfileSummary still filling never accumulates. On a working
    // fallback its first non-zero poll precedes oracle_save_picker_overlay_armed.
    body.push_str(&format!(
        "  \"oracle_autoload_empty_slot_rejections\": {},\n",
        er_telemetry_core::counters::PRODUCT_CONTINUE_EMPTY_PROFILE_TICKS.load(Ordering::SeqCst)
    ));
    // Why the picker is up. `_reason` is an `er_save_picker_core::reason::MissingSaveReason` code
    // naming the arming site. `_unrecorded` counts arms no caller claimed (a defect); `_repick`
    // counts chosen saves that failed and brought the picker back.
    body.push_str(&format!(
        "  \"oracle_missing_save_reason\": {},\n  \"oracle_missing_save_reason_arms\": {},\n  \"oracle_missing_save_reason_unrecorded\": {},\n  \"oracle_missing_save_repick_count\": {},\n",
        er_telemetry_core::counters::MISSING_SAVE_PICKER_ARM_REASON.load(Ordering::SeqCst),
        er_telemetry_core::counters::MISSING_SAVE_PICKER_ARM_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::MISSING_SAVE_PICKER_UNRECORDED_ARMS.load(Ordering::SeqCst),
        er_telemetry_core::counters::MISSING_SAVE_PICKER_REPICK_COUNT.load(Ordering::SeqCst)
    ));
    body.push_str(&format!(
        "  \"oracle_save_picker_overlay_armed\": {},\n  \"oracle_save_picker_overlay_open_count\": {},\n  \"oracle_save_picker_overlay_draw_hits\": {},\n  \"oracle_save_picker_overlay_input_hits\": {},\n  \"oracle_save_picker_overlay_poll_count\": {},\n  \"oracle_save_picker_overlay_held_polls\": {},\n  \"oracle_save_picker_kbd_hook_hits\": {},\n  \"oracle_save_picker_overlay_pick_count\": {},\n  \"oracle_save_picker_overlay_pick_reject_count\": {},\n",
        SAVE_PICKER_OVERLAY_ARMED.load(Ordering::SeqCst),
        SAVE_PICKER_OVERLAY_OPEN_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_OVERLAY_DRAW_HITS.load(Ordering::SeqCst),
        SAVE_PICKER_OVERLAY_INPUT_HITS.load(Ordering::SeqCst),
        SAVE_PICKER_OVERLAY_POLL_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_OVERLAY_HELD_POLLS.load(Ordering::SeqCst),
        SAVE_PICKER_KBD_HOOK_HITS.load(Ordering::SeqCst),
        SAVE_PICKER_OVERLAY_PICK_COUNT.load(Ordering::SeqCst),
        SAVE_PICKER_OVERLAY_PICK_REJECT_COUNT.load(Ordering::SeqCst)
    ));
    // The load-error screen: raised means a load was judged unable to finish, draw hits mean the
    // player could see it, and a refused exit means Close Game was pressed during a save write.
    body.push_str(&format!(
        "  \"oracle_load_error_screen_armed\": {},\n  \"oracle_load_error_screen_arm_count\": {},\n  \"oracle_load_error_screen_draw_hits\": {},\n  \"oracle_load_error_screen_exit_refused\": {},\n",
        crate::LOAD_ERROR_SCREEN_ARMED.load(Ordering::SeqCst),
        crate::LOAD_ERROR_SCREEN_ARM_COUNT.load(Ordering::SeqCst),
        crate::LOAD_ERROR_SCREEN_DRAW_HITS.load(Ordering::SeqCst),
        crate::LOAD_ERROR_SCREEN_EXIT_REFUSED.load(Ordering::SeqCst)
    ));
    body.push_str(&format!(
        "  \"system_quit_continue_confirm_fresh_deser_done\": {},\n  \"system_quit_continue_confirm_fresh_deser_count\": {},\n  \"system_quit_continue_confirm_block_count\": {},\n  \"system_quit_continue_confirm_allow_count\": {},\n  \"system_quit_continue_confirm_non_switch_count\": {},\n  \"system_quit_continue_confirm_world_up_count\": {},\n  \"system_quit_continue_confirm_unproven_forward_count\": {},\n",
        SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst),
        SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_CONTINUE_CONFIRM_BLOCK_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_CONTINUE_CONFIRM_NON_SWITCH_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_CONTINUE_CONFIRM_WORLD_UP_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_CONTINUE_CONFIRM_UNPROVEN_FORWARD_COUNT.load(Ordering::SeqCst)
    ));
    // Six counters describe "loads" by different event classes (a 3-load session reads activate=4,
    // allow=3, epoch=2, pick=2). `oracle_total_world_loads` is the load count; the signature shows
    // every witness and `_mismatches` is nonzero when they contradict each other. Decomposition, and
    // why the epoch is an index: er_telemetry_core::load_count.
    {
        let witnesses = er_telemetry_core::load_count::LoadCountWitnesses {
            continue_confirm_forwards: SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT
                .load(Ordering::SeqCst),
            switch_reload_commits: SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT
                .load(Ordering::SeqCst),
            non_switch_forwards: SYSTEM_QUIT_CONTINUE_CONFIRM_NON_SWITCH_COUNT
                .load(Ordering::SeqCst),
            world_up_forwards: SYSTEM_QUIT_CONTINUE_CONFIRM_WORLD_UP_COUNT.load(Ordering::SeqCst),
            continue_confirm_blocks: SYSTEM_QUIT_CONTINUE_CONFIRM_BLOCK_COUNT
                .load(Ordering::SeqCst),
            picker_activations: SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_PICKER_COUNT
                .load(Ordering::SeqCst),
            slot_activations: SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_SLOT_COUNT.load(Ordering::SeqCst),
            total_activations: SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_COUNT.load(Ordering::SeqCst),
            picker_picks: SAVE_PICKER_PICK_COUNT.load(Ordering::SeqCst),
            picker_pick_rejects: SAVE_PICKER_PICK_REJECT_COUNT.load(Ordering::SeqCst),
            picker_repopulates: SAVE_PICKER_REPOPULATE_COUNT.load(Ordering::SeqCst),
        };
        let mismatches = witnesses.mismatches();
        er_telemetry_core::counters::LOAD_COUNT_MISMATCH_BITS
            .store(mismatches.bits() as usize, Ordering::SeqCst);
        body.push_str(&format!(
            "  \"oracle_total_world_loads\": {},\n  \"oracle_current_load_index\": {},\n  \"oracle_load_count_mismatches\": {},\n  \"oracle_load_count_mismatch_bits\": {},\n  \"oracle_load_count_mismatch_names\": \"{}\",\n  \"oracle_load_count_witness_signature\": \"{}\",\n",
            witnesses.total_world_loads(),
            witnesses
                .current_load_index()
                .map(|index| index as isize)
                .unwrap_or(-1),
            mismatches.count(),
            mismatches.bits(),
            mismatches.names(),
            witnesses.signature()
        ));
    }
    // count > 0: a non-commit full-read exit cleared the pending native slot request, so the save
    // manager cannot service a stale request into the live world (the gaitem free-queue AV at
    // 1.16.2 0x67141a). `_last_prev_slot` is the cleared i32 slot, u32-packed (0xffffffff = none).
    body.push_str(&format!(
        "  \"oracle_fullread_req_disarm_count\": {},\n  \"oracle_fullread_req_disarm_last_prev_slot\": {},\n",
        FULLREAD_REQ_DISARM_COUNT.load(Ordering::SeqCst),
        FULLREAD_REQ_DISARM_LAST_PREV_SLOT.load(Ordering::SeqCst) as u32 as i32
    ));
    // `overrides` > 0: the save container's stored last-used slot disagreed with the user's pick and
    // the LoadGame job was redirected to the pick. `last_native_slot` is the replaced slot
    // (u32-packed i32).
    body.push_str(&format!(
        "  \"oracle_loadgame_builder_slot_overrides\": {},\n  \"oracle_loadgame_builder_last_native_slot\": {},\n",
        LOADGAME_BUILDER_SLOT_OVERRIDES.load(Ordering::SeqCst),
        LOADGAME_BUILDER_LAST_NATIVE_SLOT.load(Ordering::SeqCst) as u32 as i32
    ));
    // Per-window portrait target latch. `retargets_suppressed` counts refused mid-loading-screen
    // character changes. `window_target_slot` is the committed slot +1, or 0 between windows.
    // `pick_promotions` counts guessed latches replaced by the user's explicit pick (the boot window
    // commits at ~+1s, before the picker is answered). `target_from_pick` = 1: latched from the
    // pick, nothing may replace it. `target_source` is what the yield rule compares: 0 uncommitted,
    // 1 ac0, 2 the b78 load-request register, 3 the user's pick; a load ending at 1 never saw
    // better than ac0 for the face it showed.
    body.push_str(&format!(
        "  \"oracle_portrait_window_target_slot\": {},\n  \"oracle_portrait_window_retargets_suppressed\": {},\n  \"oracle_portrait_window_target_from_pick\": {},\n  \"oracle_portrait_window_target_source\": {},\n  \"oracle_portrait_window_target_pick_promotions\": {},\n",
        PORTRAIT_WINDOW_TARGET_SLOT.load(Ordering::SeqCst),
        PORTRAIT_WINDOW_RETARGETS_SUPPRESSED.load(Ordering::SeqCst),
        PORTRAIT_WINDOW_TARGET_FROM_PICK.load(Ordering::SeqCst),
        PORTRAIT_WINDOW_TARGET_SOURCE.load(Ordering::SeqCst),
        PORTRAIT_WINDOW_TARGET_PICK_PROMOTIONS.load(Ordering::SeqCst)
    ));
    // `_suppressed_count` > 0: the title's auto menu-open was suppressed while a missing-save pick
    // was pending (0 on an early pick). A suppressed call is dropped, not queued, so the rows build
    // post-pick only if the title re-issues `open_menu`; `_passthrough_after_suppress_count` = 0
    // after a late pick means it never did.
    //
    // `boot_save_container_matches_runtime`: 0 undecided, 1 the boot default-save check accepted the
    // container this runtime opens (or armed the picker), 2 mismatch (e.g. the check took
    // `ER0000.sl2` while ersc.dll opened `ER0000.co2`).
    body.push_str(&format!(
        "  \"oracle_title_open_menu_suppressed_count\": {},\n  \"oracle_title_open_menu_passthrough_count\": {},\n  \"oracle_title_open_menu_passthrough_after_suppress_count\": {},\n  \"oracle_boot_save_container_matches_runtime\": {},\n",
        TITLE_OPEN_MENU_SUPPRESSED_COUNT.load(Ordering::SeqCst),
        TITLE_OPEN_MENU_PASSTHROUGH_COUNT.load(Ordering::SeqCst),
        TITLE_OPEN_MENU_PASSTHROUGH_AFTER_SUPPRESS_COUNT.load(Ordering::SeqCst),
        BOOT_SAVE_CONTAINER_MATCHES_RUNTIME.load(Ordering::SeqCst)
    ));
    body.push_str(&format!(
        "  \"system_quit_optionsetting_direct_visible_reapply_count\": {},\n  \"system_quit_optionsetting_direct_visible_last_tab\": {},\n  \"system_quit_optionsetting_direct_visible_last_old_current\": {},\n  \"system_quit_optionsetting_direct_visible_last_selected\": {},\n  \"system_quit_optionsetting_direct_refresh_count\": {},\n  \"system_quit_optionsetting_direct_refresh_last_selected\": {},\n",
        SYSTEM_QUIT_OPTIONSETTING_DIRECT_VISIBLE_REAPPLY_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_OPTIONSETTING_DIRECT_VISIBLE_LAST_TAB.load(Ordering::SeqCst),
        format_scan_ptr(SYSTEM_QUIT_OPTIONSETTING_DIRECT_VISIBLE_LAST_OLD_CURRENT.load(Ordering::SeqCst)),
        format_scan_ptr(SYSTEM_QUIT_OPTIONSETTING_DIRECT_VISIBLE_LAST_SELECTED.load(Ordering::SeqCst)),
        SYSTEM_QUIT_OPTIONSETTING_DIRECT_REFRESH_COUNT.load(Ordering::SeqCst),
        format_scan_ptr(SYSTEM_QUIT_OPTIONSETTING_DIRECT_REFRESH_LAST_SELECTED.load(Ordering::SeqCst))
    ));
    body.push_str(&format!(
        "  \"system_quit_gaitem_reset_invocations\": {},\n  \"system_quit_gaitem_reset_released_count\": {},\n  \"system_quit_gaitem_reset_last_slack_before\": {},\n  \"system_quit_gaitem_reset_last_slack_after\": {},\n",
        SYSTEM_QUIT_GAITEM_RESET_INVOCATIONS.load(Ordering::SeqCst),
        SYSTEM_QUIT_GAITEM_RESET_RELEASED_COUNT.load(Ordering::SeqCst),
        SYSTEM_QUIT_GAITEM_RESET_LAST_SLACK_BEFORE.load(Ordering::SeqCst),
        SYSTEM_QUIT_GAITEM_RESET_LAST_SLACK_AFTER.load(Ordering::SeqCst)
    ));
    // Suppression state and bypass counters come from er-save-suppress accessors (its publish sink
    // is a no-op in the product; this writer is the export path); the flow stage/counters are the
    // product-side state machine. Key save-flow progress on oracle_save_flow_stage, not on
    // msgbox/modal oracles. oracle_save_bypass_final_status is null until the first bypassed save
    // reports a terminal status, then latched (0 = success).
    let bypass_final_status = er_save_suppress::bypass_final_status_raw();
    body.push_str(&format!(
        "  \"oracle_save_suppress_armed\": {},\n  \"oracle_save_suppress_submits_swallowed\": {},\n  \"oracle_save_suppress_submits_passed_through\": {},\n  \"oracle_save_suppress_status_faked\": {},\n  \"oracle_save_suppress_status_faked_idle\": {},\n  \"oracle_save_suppress_prologue_mismatches\": {},\n  \"oracle_save_suppress_settle_events\": {},\n  \"oracle_save_bypass_armed_total\": {},\n  \"oracle_save_bypass_allowed_total\": {},\n  \"oracle_save_bypass_allowed_failed_total\": {},\n  \"oracle_save_bypass_expired_total\": {},\n  \"oracle_save_bypass_final_status\": {},\n  \"oracle_save_flow_stage\": {},\n  \"oracle_save_flow_gate_latch_blocked\": {},\n  \"oracle_save_flow_commit_complete_count\": {},\n  \"oracle_save_flow_row_press_count\": {},\n  \"oracle_save_flow_commit_verify_fail_count\": {},\n",
        er_save_suppress::is_armed(),
        er_save_suppress::submits_swallowed(),
        er_save_suppress::submits_passed_through(),
        er_save_suppress::status_faked(),
        er_save_suppress::status_faked_idle(),
        er_save_suppress::prologue_mismatches(),
        er_save_suppress::settle_events(),
        er_save_suppress::bypass_armed_total(),
        er_save_suppress::bypass_allowed_total(),
        er_save_suppress::bypass_allowed_failed_total(),
        er_save_suppress::bypass_expired_total(),
        if bypass_final_status == er_save_suppress::BYPASS_FINAL_STATUS_NONE {
            "null".to_owned()
        } else {
            bypass_final_status.to_string()
        },
        SAVE_FLOW_STAGE.load(Ordering::SeqCst),
        SAVE_FLOW_GATE_LATCH_BLOCKED_COUNT.load(Ordering::SeqCst),
        SAVE_FLOW_COMMIT_COMPLETE_COUNT.load(Ordering::SeqCst),
        // Separates two presses from two bypass arms for one press.
        SAVE_FLOW_ROW_PRESS_COUNT.load(Ordering::SeqCst),
        // The game said the save succeeded and the file check disagreed.
        SAVE_FLOW_COMMIT_VERIFY_FAIL_COUNT.load(Ordering::SeqCst),
    ));
    // Write completion. `oracle_save_job_*` come from the observer on `SaveLoad2::SLSaveSession`'s
    // job body: `starts`, `completions`, and `last_result` (0 = success, 4294967295 = the result
    // object was unreadable).
    //   * `observer_installed == false` -> completion falls back to the watchdog all session.
    //   * `final_status_source` names what ended the last commit ("worker-job-completion",
    //     "native-poll", "native-enqueue-failed", or "none").
    //   * `commit_watchdog_count > 0` -> commits that ended unobserved (an instrumentation failure);
    //     check `commit_job_start_tick` (0 = never seen to start) first.
    body.push_str(&format!(
        "  \"oracle_save_job_observer_installed\": {},\n  \"oracle_save_job_starts\": {},\n  \"oracle_save_job_completions\": {},\n  \"oracle_save_job_last_result\": {},\n  \"oracle_save_job_no_trampoline\": {},\n  \"oracle_save_bypass_final_status_source\": \"{}\",\n  \"oracle_save_bypass_completed_via_job\": {},\n  \"oracle_save_bypass_completed_via_poll\": {},\n  \"oracle_save_flow_commit_watchdog_count\": {},\n  \"oracle_save_flow_commit_job_start_tick\": {},\n",
        er_save_suppress::save_job_observer_installed(),
        er_save_suppress::save_job_starts(),
        er_save_suppress::save_job_completions(),
        er_save_suppress::save_job_last_result(),
        er_save_suppress::save_job_no_trampoline(),
        er_save_suppress::bypass_final_status_source_label(
            er_save_suppress::bypass_final_status_source()
        ),
        er_save_suppress::bypass_completed_via_job_total(),
        er_save_suppress::bypass_completed_via_poll_total(),
        SAVE_FLOW_COMMIT_WATCHDOG_COUNT.load(Ordering::SeqCst),
        SAVE_FLOW_COMMIT_JOB_START_TICK.load(Ordering::SeqCst),
    ));
    // Which write branch ran (`FUN_` names are 1.16.2's). `SaveLoad2::SLSaveSession`'s job body
    // `FUN_14240fd70` picks one of two write paths from a probe (`FUN_142413230`) that mounts the
    // container on disk and asks whether every supplied block still fits its entry:
    //   * `_in_place_calls` -- `FUN_1424142e0`, the per-block patcher, when everything fits;
    //     counts once per block, so it is not a save count.
    //   * `_full_rebuild_calls` -- `FUN_142413860`, one whole-buffer write from offset 0, when a
    //     block outgrew its entry or no usable container existed (rare per the decompile).
    //
    // Read `_observers_installed` first: below 2, a missing observer's counter reads 0 without
    // meaning no write. At 2, both 0 means no save was written.
    //
    // `_no_trampoline` must stay 0: non-zero means an observer ran before its trampoline was stored
    // and returned the writers' failure code (6); the file is untouched but that save was refused.
    body.push_str(&format!(
        "  \"oracle_save_write_branch_observers_installed\": {},\n  \"oracle_save_write_full_rebuild_calls\": {},\n  \"oracle_save_write_in_place_calls\": {},\n  \"oracle_save_write_branch_no_trampoline\": {},\n",
        er_save_suppress::write_branch_observers_installed(),
        er_save_suppress::write_full_rebuild_calls(),
        er_save_suppress::write_in_place_calls(),
        er_save_suppress::write_branch_no_trampoline(),
    ));
    // Save-dispatch attribution: the native chain between "request flags set" and "SL enqueue
    // arrives". A save lane returning 0 touches nothing, so the request stays latched and is
    // re-entered every frame, leaving only `oracle_save_bypass_expired_total` as a trace.
    //
    // observers_installed == 0 -> the rest are meaningless; dispatch_calls == 0 -> the dispatcher
    // never ran; declines > 0 -> it ran and refused.
    //
    // A lane calls the serializer (0x14067ef00; 1.16.2 FUN_14067dc00) only after null-checking its
    // MainHeap buffers, so serialize_calls climbing proves the 0x280000 (combined lane: also
    // 0x60000) allocations succeeded; declines climbing without it means the lane bailed earlier.
    //
    // serialize_failures > 0 -> the character serializer refused, at serialize_last_fail_step
    // (decoded from serialize_last_fail_bytes = _DAT_143d69920, the stream position where the
    // cascade stopped). "byte-counter-unreadable" means only that the counter could not be read;
    // the serializer's first gate is unreachable here (SAVE_SERIALIZE_BYTES_RVA in er-save-suppress).
    body.push_str(&format!(
        "  \"oracle_save_dispatch_observers_installed\": {},\n  \"oracle_save_dispatch_calls\": {},\n  \"oracle_save_dispatch_declines\": {},\n  \"oracle_save_dispatch_declines_with_bypass\": {},\n  \"oracle_save_dispatch_last_lane\": {},\n  \"oracle_save_serialize_calls\": {},\n  \"oracle_save_serialize_failures\": {},\n  \"oracle_save_serialize_last_fail_bytes\": {},\n  \"oracle_save_serialize_last_fail_step\": \"{}\",\n",
        er_save_suppress::dispatch_observers_installed(),
        er_save_suppress::dispatch_calls(),
        er_save_suppress::dispatch_declines(),
        er_save_suppress::dispatch_declines_with_bypass(),
        er_save_suppress::dispatch_last_lane(),
        er_save_suppress::serialize_calls(),
        er_save_suppress::serialize_failures(),
        er_save_suppress::serialize_last_fail_bytes(),
        er_save_suppress::serialize_last_fail_step(),
    ));
    // The SL request slot: the operands of the submit builders' precondition
    // `iodev+0x10 == 0 && iodev+0x20 == 0` (`FUN_140e6ef60` / `FUN_140e6ec70`, 1.16.2). Meaningful
    // when `oracle_save_dispatch_declines_with_bypass` is non-zero (a lane that allocated and
    // serialized yet returned 0): the call site guarantees the builder's other four operands.
    //
    //   save-content-latched-0x10               a previous save request was never released
    //   load-job-latched-0x18+0x20              a completed load still owns the shared job slot
    //   orphan-job-latched-0x20                 a job whose poll never reached a terminal case
    //   precondition-clear-builder-alloc-refused the guard passed; the NetworkHeap alloc refused
    //
    // `oracle_save_swallow_release_left_dirty` non-zero: this DLL's swallow left the precondition
    // failing (`_swallow_slot_after_*` names the field). Zero with swallows recorded clears it.
    let slot_hex = |field: Option<usize>| -> String {
        field.map_or_else(|| "null".to_owned(), |value| format!("\"0x{value:x}\""))
    };
    let decline_slot = er_save_suppress::decline_slot();
    let swallow_after = er_save_suppress::swallow_slot_after();
    let swallow_before = er_save_suppress::swallow_slot_before();
    body.push_str(&format!(
        "  \"oracle_save_suppress_release_unavailable\": {},\n  \"oracle_save_swallow_release_left_dirty\": {},\n  \"oracle_save_swallow_iodev_mismatch\": {},\n  \"oracle_save_iodev_slot_read_failures\": {},\n  \"oracle_save_dispatch_last_decline_reason\": \"{}\",\n  \"oracle_save_dispatch_last_decline_save_state\": {},\n  \"oracle_save_decline_iodev_save_content\": {},\n  \"oracle_save_decline_iodev_load_content\": {},\n  \"oracle_save_decline_iodev_job\": {},\n  \"oracle_save_decline_iodev_file_cap\": {},\n  \"oracle_save_swallow_before_iodev_save_content\": {},\n  \"oracle_save_swallow_before_iodev_job\": {},\n  \"oracle_save_swallow_after_iodev_save_content\": {},\n  \"oracle_save_swallow_after_iodev_load_content\": {},\n  \"oracle_save_swallow_after_iodev_job\": {},\n  \"oracle_save_swallow_after_iodev_file_cap\": {},\n  \"oracle_save_flow_request_retractions\": {},\n  \"oracle_save_flow_retract_declined\": {},\n",
        er_save_suppress::release_unavailable(),
        er_save_suppress::swallow_release_left_dirty(),
        er_save_suppress::swallow_iodev_mismatch(),
        er_save_suppress::slot_read_failures(),
        er_save_suppress::decline_bail_reason_label(),
        // A positive control, expected 0. `FUN_14067b940`'s only caller `FUN_140afb880` gates the
        // dispatch on `cVar6 = FUN_14067a080(); if (cVar6 == 0) return;`, and `FUN_14067a080` is
        // `MOV RAX,[0x143d69918]; CMP dword [RAX+0xb80],0; SETZ AL; RET` (1.16.2), i.e.
        // `saveState == 0`, so a game-originated decline always reads 0. `u32::MAX` = never
        // sampled. Non-zero isolates a dispatch this DLL made outside the native gate
        // (`er-save-loader`'s three direct calls, each behind `save_state() != 0`, racing the tick).
        er_save_suppress::decline_save_state(),
        slot_hex(decline_slot.map(|slot| slot.save_content)),
        slot_hex(decline_slot.map(|slot| slot.load_content)),
        slot_hex(decline_slot.map(|slot| slot.job)),
        slot_hex(decline_slot.map(|slot| slot.file_cap)),
        slot_hex(swallow_before.map(|slot| slot.save_content)),
        slot_hex(swallow_before.map(|slot| slot.job)),
        slot_hex(swallow_after.map(|slot| slot.save_content)),
        slot_hex(swallow_after.map(|slot| slot.load_content)),
        slot_hex(swallow_after.map(|slot| slot.job)),
        slot_hex(swallow_after.map(|slot| slot.file_cap)),
        SAVE_FLOW_REQUEST_RETRACTIONS.load(Ordering::SeqCst),
        SAVE_FLOW_RETRACT_DECLINED.load(Ordering::SeqCst),
    ));
    // The wedge's birth. The fields above are last-writer-wins; these are first-writer-wins over
    // `iodev+0x10 != 0 && saveState == 0` (`FUN_` names are 1.16.2's).
    //   _first_latched_save_content  the `SLSaveContent` still on the device; an exact match in the
    //                                accept records of er-quickload-continue-trace.log names the
    //                                submit that wedged.
    //   _first_latched_job           `iodev+0x20`. Non-zero: the submit reached `FUN_140e6fb50`;
    //                                zero: it never enqueued (the `FUN_140e6ec70`
    //                                latch-without-accept shape; `saveState` never written).
    //   _first_latched_ms            host log epoch (the debug log's `[+<n>ms]`);
    //                                `18446744073709551615` = never seen or no clock sink.
    //   _first_latched_call          1-based dispatch entry it happened on.
    //
    // `_latched_declines` near `oracle_save_dispatch_declines` means the wedge stood all run; zero
    // with declines recorded rules the wedge out. With observers_installed == 0 all read "never".
    let first_latched = er_save_suppress::dispatch_first_latched_slot();
    body.push_str(&format!(
        "  \"oracle_save_dispatch_latched_declines\": {},\n  \"oracle_save_dispatch_first_latched_save_content\": {},\n  \"oracle_save_dispatch_first_latched_job\": {},\n  \"oracle_save_dispatch_first_latched_ms\": {},\n  \"oracle_save_dispatch_first_latched_call\": {},\n  \"oracle_save_dispatch_first_latched_lane\": {},\n",
        er_save_suppress::dispatch_latched_declines(),
        slot_hex(first_latched.map(|slot| slot.save_content)),
        slot_hex(first_latched.map(|slot| slot.job)),
        er_save_suppress::dispatch_first_latched_ms(),
        er_save_suppress::dispatch_first_latched_call(),
        er_save_suppress::dispatch_first_latched_lane(),
    ));
    // The load consumer, the other owner of the shared `iodev+0x20` job (1.16.2 `FUN_` names).
    // A completed load is released only by its consumer (`FUN_14067b100` -> `FUN_140e6e380` ->
    // `FUN_140e6f200`); `FUN_140e6e080` case 0x14 returns success without releasing, which is what
    // drives `GameMan+0xb80` to resident(3). The switch reload substitutes that consumer, so it must
    // still run the native one for the device side effect.
    //   _stranded > 0      a completed load kept the job and the payload was substituted anyway:
    //                      no save can be built for the rest of the process, and
    //                      oracle_save_dispatch_last_decline_reason latches at
    //                      "load-job-latched-0x18+0x20".
    //   _releases > 0      the native consumer freed the slot at the substitution site.
    //   _still_held        the native guard kept an unfinished load (asked early, correctly got
    //                      nothing when `_stranded` is 0).
    let consumer_after = er_save_suppress::load_consumer_slot_after();
    body.push_str(&format!(
        "  \"oracle_save_load_consumer_calls\": {},\n  \"oracle_save_load_consumer_releases\": {},\n  \"oracle_save_load_consumer_still_held\": {},\n  \"oracle_save_load_consumer_stranded\": {},\n  \"oracle_save_load_consumer_last_outcome\": \"{}\",\n  \"oracle_save_load_consumer_after_iodev_load_content\": {},\n  \"oracle_save_load_consumer_after_iodev_job\": {},\n",
        er_save_suppress::load_consumer_calls(),
        er_save_suppress::load_consumer_releases(),
        er_save_suppress::load_consumer_still_held(),
        er_save_suppress::load_consumer_stranded(),
        er_save_suppress::load_consumer_last_outcome_label(),
        slot_hex(consumer_after.map(|slot| slot.load_content)),
        slot_hex(consumer_after.map(|slot| slot.job)),
    ));
    // The forgotten save request, after which saving is dead for the process (1.16.2 `FUN_` names).
    // `iodev+0x10`/`+0x20` are freed only by `FUN_140e6f200`, reached on the save side only by the
    // poll `FUN_140e6e430` (from `DoSaveStuff`, gated on `GameMan::IsSaveState1()`, or the
    // "saving..." MenuJob). Every submit sets `saveState = 1` at its commit tail, so `+0x10 != 0`
    // with `saveState == 0` means nothing polls the device again and every later submit fails
    // `iodev+0x10 == 0 && iodev+0x20 == 0` (measured 2026-08-31 after one System->Quit->Load
    // Character reload: 6,177 refusals in 6,186 dispatches).
    //   _detections > 0          the process entered that state.
    //   _released                times the game's own poll recovered it; detections > 0 with 0
    //                            released lost the save system.
    //   _still_latched           the native guard kept an unfinished job (transient is normal;
    //                            persistent means it never goes terminal).
    //   _shared_device_skips     latched saves the drain left because the load side owned the
    //                            device too.
    //   _poll_unavailable        the poll address never resolved for this build.
    let orphan_after = er_save_suppress::save_orphan_slot_after();
    body.push_str(&format!(
        "  \"oracle_save_orphan_detections\": {},\n  \"oracle_save_orphan_drains\": {},\n  \"oracle_save_orphan_released\": {},\n  \"oracle_save_orphan_still_latched\": {},\n  \"oracle_save_orphan_shared_device_skips\": {},\n  \"oracle_save_orphan_poll_unavailable\": {},\n  \"oracle_save_orphan_last_status\": {},\n  \"oracle_save_orphan_last_outcome\": \"{}\",\n  \"oracle_save_orphan_after_iodev_save_content\": {},\n  \"oracle_save_orphan_after_iodev_job\": {},\n",
        er_save_suppress::save_orphan_detections(),
        er_save_suppress::save_orphan_drains(),
        er_save_suppress::save_orphan_released(),
        er_save_suppress::save_orphan_still_latched(),
        er_save_suppress::save_orphan_shared_device_skips(),
        er_save_suppress::save_orphan_poll_unavailable(),
        er_save_suppress::save_orphan_last_status(),
        er_save_suppress::save_orphan_last_outcome_label(),
        slot_hex(orphan_after.map(|slot| slot.save_content)),
        slot_hex(orphan_after.map(|slot| slot.job)),
    ));
    // The load lane's half: `+0x20` is shared, so the orphan also fails the load builders'
    // `iodev+0x18 == 0 && iodev+0x20 == 0`. The switch reload's submit gate reads that precondition.
    //   oracle_load_gate_refusals > 0   a load submit would have been refused by the device.
    //   oracle_load_gate_repairs        times the game's own poll reopened it; refusals > 0 with no
    //                                   repairs is a load nothing could unblock.
    body.push_str(&format!(
        "  \"oracle_load_gate_refusals\": {},\n  \"oracle_load_gate_repairs\": {},\n",
        er_save_suppress::load_gate_refusals(),
        er_save_suppress::load_gate_repairs(),
    ));
    // Save-state witnesses: who created the orphan (three native writes leave the same signature).
    //   _abandoning_writes > 0        a save was stranded in this run.
    //   _first_site                   which wrapper did it first.
    //   _first_caller_rva             the game RVA that called it (0 = unattributed).
    //   _first_after                  saveState right after: 0 completes the orphan, 3 needs a
    //                                 second writer.
    //   _*_calls                      forwarding counts; both 0 means the witness never installed.
    //   _owner_restores               the load poll's `saveState = 0` put back to 1 so the game's
    //                                 pump finishes the save; equal to `_abandoning_writes` at that
    //                                 site means every wedge was intercepted.
    //   _owner_restore_failures       wedges the repair could not write (GameMan unaddressable).
    let witness_slot = er_save_suppress::save_state_first_slot();
    body.push_str(&format!(
        "  \"oracle_save_state_load_poll_calls\": {},\n  \"oracle_save_state_save_lane_calls\": {},\n  \"oracle_save_state_abandoning_writes\": {},\n  \"oracle_save_state_first_site\": \"{}\",\n  \"oracle_save_state_first_caller_rva\": \"0x{:x}\",\n  \"oracle_save_state_first_after\": {},\n  \"oracle_save_state_first_iodev_save_content\": {},\n  \"oracle_save_state_first_iodev_job\": {},\n  \"oracle_save_state_owner_restores\": {},\n  \"oracle_save_state_owner_restore_failures\": {},\n",
        er_save_suppress::save_state_load_poll_calls(),
        er_save_suppress::save_state_save_lane_calls(),
        er_save_suppress::save_state_abandoning_writes(),
        er_save_suppress::save_state_first_site_label(),
        er_save_suppress::save_state_first_caller_rva(),
        er_save_suppress::save_state_first_after(),
        slot_hex(witness_slot.map(|slot| slot.save_content)),
        slot_hex(witness_slot.map(|slot| slot.job)),
        er_save_suppress::save_state_owner_restores(),
        er_save_suppress::save_state_owner_restore_failures(),
    ));
    // The other three stores that can take `saveState` off 1 (`save_state_writers.rs`), completing
    // the set the image byte-scan found on both builds (22 stores each, pairing at +0xE50).
    // `FUN_` names are 1.16.2's.
    //   _writer_sites_installed   how many of the three chained; read first (0 = none watching).
    //   _menujob_loadwait_calls   FUN_140678e00, the MenuJob load-save-data wait step.
    //   _save_lane_alt_calls      FUN_1406794b0; its caller FUN_14082a0f0 picks it or
    //                             FUN_140679510 on a float.
    //   _setter_calls             GameMan::SetSaveState. Its only caller is the MoveMapStep
    //                             210-second watchdog, which forces the field without the SL device.
    //   _setter_first_arg         what it was asked to write (4294967295 = never called; the
    //                             watchdog passes 0).
    //   _setter_first_ms          host log epoch (18446744073709551615 = never / no clock sink).
    //   _writer_state_exits       witnessed calls across which saveState left 1, healthy included.
    //   _writer_exits_at_wedge    that count frozen at the wedge's birth (18446744073709551615 =
    //                             no wedge). 0 with sites installed: the write came through none
    //                             of the six watched stores.
    //   _wedge_writer_verdict     that reading as one sentence.
    body.push_str(&format!(
        "  \"oracle_save_state_writer_sites_installed\": {},\n  \"oracle_save_state_menujob_loadwait_calls\": {},\n  \"oracle_save_state_save_lane_alt_calls\": {},\n  \"oracle_save_state_setter_calls\": {},\n  \"oracle_save_state_setter_first_arg\": {},\n  \"oracle_save_state_setter_first_ms\": {},\n  \"oracle_save_state_writer_calls\": {},\n  \"oracle_save_state_writer_state_exits\": {},\n  \"oracle_save_state_writer_calls_at_wedge\": {},\n  \"oracle_save_state_writer_exits_at_wedge\": {},\n  \"oracle_save_state_wedge_writer_verdict\": \"{}\",\n",
        er_save_suppress::save_state_writer_sites_installed(),
        er_save_suppress::save_state_menujob_loadwait_calls(),
        er_save_suppress::save_state_save_lane_alt_calls(),
        er_save_suppress::save_state_setter_calls(),
        er_save_suppress::save_state_setter_first_arg(),
        er_save_suppress::save_state_setter_first_ms(),
        er_save_suppress::save_state_writer_calls(),
        er_save_suppress::save_state_writer_state_exits(),
        er_save_suppress::save_state_writer_calls_at_wedge(),
        er_save_suppress::save_state_writer_exits_at_wedge(),
        er_save_suppress::wedge_writer_verdict(),
    ));
    // Which submit latched the SL device's `+0x10`/`+0x20`, and did its lane accept
    // (`save_submit_latch.rs`). A submit that latched and whose lane never accepted never wrote
    // `saveState = 1`, so the writer set above stays silent. `FUN_` names are 1.16.2's.
    //   _sites_installed          how many of FUN_140e6ef60 / FUN_140e6ec70 / FUN_140e6fb50
    //                             chained; read first. 2 is expected while suppression is armed
    //                             (the enqueue binds its own bare detour then).
    //   _*_calls                  forwarding counts per site.
    //   _latches                  observed iodev+0x10 transitions 0 -> pointer.
    //   _latches_without_accept   latches whose builder returned 0 with the content resident.
    //   _latches_self_released    builders that latched and undid it via FUN_140e6f200.
    //   _wedge_latch_match        whether the wedged content is one an observed latch installed;
    //                             only `same-content-attributed` makes the site/return fields its
    //                             attribution.
    //   _wedge_latch_site         which submit put it there.
    //   _wedge_builder_return     that builder's RAX (the game reads AL); 18446744073709551615 =
    //                             never observed.
    //   _wedge_lane_return        what the calling lane returned.
    //   _wedge_lane_state         GameMan.saveState after that lane: 1 accept, 0 with a latched
    //                             device the wedge, 4294967295 unsampled.
    //   _wedge_lane_accepted      the pair as one answer; `null` for the two lanes
    //                             `observe_dispatch` does not wrap.
    //   _verdict                  the whole block as one sentence.
    body.push_str(&format!(
        "  \"oracle_save_submit_sites_installed\": {},\n  \"oracle_save_submit_combined_calls\": {},\n  \"oracle_save_submit_char_calls\": {},\n  \"oracle_save_submit_enqueue_calls\": {},\n  \"oracle_save_submit_latches\": {},\n  \"oracle_save_submit_latches_without_accept\": {},\n  \"oracle_save_submit_latches_self_released\": {},\n  \"oracle_save_submit_last_latch_content\": {},\n  \"oracle_save_submit_last_latch_site\": \"{}\",\n  \"oracle_save_submit_wedge_latch_match\": \"{}\",\n  \"oracle_save_submit_wedge_latch_content\": {},\n  \"oracle_save_submit_wedge_latch_site\": \"{}\",\n  \"oracle_save_submit_wedge_latch_ms\": {},\n  \"oracle_save_submit_wedge_builder_return\": {},\n  \"oracle_save_submit_wedge_lane_return\": {},\n  \"oracle_save_submit_wedge_lane_state\": {},\n  \"oracle_save_submit_wedge_lane_accepted\": {},\n  \"oracle_save_submit_verdict\": \"{}\",\n",
        er_save_suppress::submit_sites_installed(),
        er_save_suppress::submit_combined_calls(),
        er_save_suppress::submit_char_calls(),
        er_save_suppress::submit_enqueue_calls(),
        er_save_suppress::submit_latches(),
        er_save_suppress::submit_latches_without_accept(),
        er_save_suppress::submit_latches_self_released(),
        slot_hex(er_save_suppress::latch_content()),
        er_save_suppress::submit_site_label(er_save_suppress::latch_site()),
        er_save_suppress::latch_match_label(er_save_suppress::wedge_latch_match()),
        slot_hex(er_save_suppress::wedge_latch_content()),
        er_save_suppress::submit_site_label(er_save_suppress::wedge_latch_site()),
        er_save_suppress::wedge_latch_ms(),
        er_save_suppress::wedge_latch_builder_return(),
        er_save_suppress::wedge_latch_lane_return(),
        er_save_suppress::wedge_latch_lane_state(),
        match er_save_suppress::wedge_lane_accepted() {
            Some(accepted) => accepted.to_string(),
            // Not `false`: the two lanes `observe_dispatch` does not wrap leave this unmeasured.
            None => "null".to_owned(),
        },
        er_save_suppress::submit_latch_verdict(),
    ));
    // The flow's one confirm box ("Are you sure you want to overwrite this file?"). It is captured
    // into the flow's own dialog slot and does not feed `MSGBOX_LAST_DIALOG` /
    // `oracle_blocking_modal_present`, so the startup auto-accept never reaches it; key save-flow
    // probes on `oracle_save_flow_stage` and these counters.
    body.push_str(&format!(
        "  \"oracle_save_flow_overwrite_box_open_count\": {},\n  \"oracle_save_flow_overwrite_box_yes_count\": {},\n  \"oracle_save_flow_overwrite_box_no_count\": {},\n  \"oracle_save_flow_abort_count\": {},\n  \"oracle_save_flow_box_build_timeout_count\": {},\n  \"oracle_save_flow_recipe_unavailable\": {},\n  \"oracle_save_dest_overwrite_unconfirmable_count\": {},\n",
        SAVE_FLOW_BOX_OPEN_COUNTS[0].load(Ordering::SeqCst),
        SAVE_FLOW_BOX_YES_COUNTS[0].load(Ordering::SeqCst),
        SAVE_FLOW_BOX_NO_COUNTS[0].load(Ordering::SeqCst),
        SAVE_FLOW_ABORT_COUNT.load(Ordering::SeqCst),
        SAVE_FLOW_BOX_BUILD_TIMEOUT_COUNT.load(Ordering::SeqCst),
        SAVE_FLOW_RECIPE_UNAVAILABLE.load(Ordering::SeqCst),
        // Non-zero = a user chose an existing destination on a build whose confirm recipe failed
        // verification, and the overwrite was refused rather than performed unconfirmed.
        SAVE_DEST_OVERWRITE_UNCONFIRMABLE_COUNT.load(Ordering::SeqCst),
    ));
    // `_undecidable_count`: boxes whose answer could not be read (a failure, kept out of the No
    // counts). `_emit_count`: native verdicts the `CS::MenuJob::EmitResult` observer attributed to
    // a live confirm box (>= 1 per answered box); `_emit_installed`: whether that observer is live.
    body.push_str(&format!(
        "  \"oracle_save_flow_overwrite_box_undecidable_count\": {},\n  \"oracle_save_flow_box_identity_lost_count\": {},\n  \"oracle_save_flow_box_emit_count\": {},\n  \"oracle_save_flow_box_emit_installed\": {},\n  \"oracle_save_flow_enqueue_missing_count\": {},\n",
        SAVE_FLOW_BOX_UNDECIDABLE_COUNTS[0].load(Ordering::SeqCst),
        SAVE_FLOW_BOX_IDENTITY_LOST_COUNT.load(Ordering::SeqCst),
        SAVE_FLOW_BOX_EMIT_COUNT.load(Ordering::SeqCst),
        MENU_JOB_EMIT_RESULT_INSTALLED.load(Ordering::SeqCst),
        // Non-zero = a Save Game press fired but the save never reached the writer.
        SAVE_FLOW_ENQUEUE_MISSING_COUNT.load(Ordering::SeqCst),
    ));
    // Save destination: the browser and the scoped write-open redirect that sends the native
    // writer's container to the chosen destination instead of the loaded save. `redirect_hits` is
    // one per dirty block (the in-place writer opens the container per block); 0 is the failure.
    // `seeded_count` makes those block writes land in a real container; `target_structure_ok`
    // proves a complete BND4. `live_file_mutated` means the redirect leaked onto the loaded save;
    // `live_overwrite_count` counts commits meant to rewrite the loaded save.
    //
    // `picker_open_retry_count`: opens where no picker ran and the menu pump kept the request
    // armed. Only a deferred in-game MenuJob submit legitimately causes one, so with the OS surface
    // it must be 0 (positive = a Cancel retried, reopening comdlg32 forever).
    //
    // Per-commit: `redirect_hits`, `target_written_ok`, `target_structure_ok`, `live_file_mutated`,
    // `live_bak_mutated` and `live_stat_unreadable` describe the last-armed commit
    // (`er_telemetry_core::counters::save_dest_reset_commit_verdicts` clears them at every arm).
    // Cumulative, never cleared: the `*_count` / `commit_fail` / `restore_*` counters and
    // `live_file_mutated_total`.
    body.push_str(&format!(
        "  \"oracle_save_dest_picker_open_count\": {},\n  \"oracle_save_dest_picker_open_retry_count\": {},\n  \"oracle_save_dest_target_existing_count\": {},\n  \"oracle_save_dest_target_new_count\": {},\n  \"oracle_save_dest_commit_count\": {},\n  \"oracle_save_dest_cancel_count\": {},\n  \"oracle_save_dest_redirect_armed\": {},\n  \"oracle_save_dest_redirect_hits\": {},\n  \"oracle_save_dest_seeded_count\": {},\n  \"oracle_save_dest_seed_fail_count\": {},\n  \"oracle_save_dest_target_written_ok\": {},\n  \"oracle_save_dest_target_structure_ok\": {},\n  \"oracle_save_dest_commit_fail\": {},\n  \"oracle_save_dest_live_file_mutated\": {},\n  \"oracle_save_dest_live_file_mutated_total\": {},\n  \"oracle_save_dest_live_bak_mutated\": {},\n  \"oracle_save_dest_live_overwrite_count\": {},\n",
        SAVE_DEST_PICKER_OPEN_COUNT.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_DEST_PICKER_OPEN_RETRY_COUNT.load(Ordering::SeqCst),
        SAVE_DEST_TARGET_EXISTING_COUNT.load(Ordering::SeqCst),
        SAVE_DEST_TARGET_NEW_COUNT.load(Ordering::SeqCst),
        SAVE_DEST_COMMIT_COUNT.load(Ordering::SeqCst),
        SAVE_DEST_CANCEL_COUNT.load(Ordering::SeqCst),
        SAVE_DEST_REDIRECT_ARMED.load(Ordering::SeqCst),
        SAVE_DEST_REDIRECT_HITS.load(Ordering::SeqCst),
        SAVE_DEST_SEEDED_COUNT.load(Ordering::SeqCst),
        SAVE_DEST_SEED_FAIL_COUNT.load(Ordering::SeqCst),
        SAVE_DEST_TARGET_WRITTEN_OK.load(Ordering::SeqCst),
        SAVE_DEST_TARGET_STRUCTURE_OK.load(Ordering::SeqCst),
        SAVE_DEST_COMMIT_FAIL.load(Ordering::SeqCst),
        SAVE_DEST_LIVE_FILE_MUTATED.load(Ordering::SeqCst),
        er_telemetry_core::counters::SAVE_DEST_LIVE_FILE_MUTATED_TOTAL.load(Ordering::SeqCst),
        SAVE_DEST_LIVE_BAK_MUTATED.load(Ordering::SeqCst),
        SAVE_DEST_LIVE_OVERWRITE_COUNT.load(Ordering::SeqCst),
    ));
    // Destination-commit decisions the commit refused to guess at:
    //   * `identity_unknown_abort` / `no_writer_observer_abort` -- commits that did not fire;
    //   * `self_redirect_blocked` -- a destination proven to be the loaded save under another
    //     spelling;
    //   * `foreign_open_passed` -- write-opens of a same-named save container elsewhere, left alone;
    //   * `disarm_deferred` / `disarm_unproven` -- the redirect window waiting for the writer, and
    //     dropped without proof the writer ran;
    //   * `live_stat_unreadable` / `restore_suppressed` / `restore_failed` -- the loaded save's
    //     read-only guarantee and declined or failed snapshot restores.
    // `degraded_*`: a commit fired with suppression unarmed, completed by the SL writer's own job
    // signal (no bypass token to watch).
    body.push_str(&format!(
        "  \"oracle_save_dest_identity_unknown_abort\": {},\n  \"oracle_save_dest_self_redirect_blocked\": {},\n  \"oracle_save_dest_no_writer_observer_abort\": {},\n  \"oracle_save_dest_foreign_open_passed\": {},\n  \"oracle_save_dest_disarm_deferred\": {},\n  \"oracle_save_dest_disarm_unproven\": {},\n  \"oracle_save_dest_live_stat_unreadable\": {},\n  \"oracle_save_dest_restore_suppressed\": {},\n  \"oracle_save_dest_restore_failed\": {},\n  \"oracle_save_flow_degraded_fire\": {},\n  \"oracle_save_flow_degraded_complete_count\": {},\n  \"oracle_save_flow_degraded_unobserved_count\": {},\n",
        SAVE_DEST_IDENTITY_UNKNOWN_ABORT.load(Ordering::SeqCst),
        SAVE_DEST_SELF_REDIRECT_BLOCKED.load(Ordering::SeqCst),
        SAVE_DEST_NO_WRITER_OBSERVER_ABORT.load(Ordering::SeqCst),
        SAVE_DEST_FOREIGN_OPEN_PASSED.load(Ordering::SeqCst),
        SAVE_DEST_DISARM_DEFERRED.load(Ordering::SeqCst),
        SAVE_DEST_DISARM_UNPROVEN.load(Ordering::SeqCst),
        SAVE_DEST_LIVE_STAT_UNREADABLE.load(Ordering::SeqCst),
        SAVE_DEST_RESTORE_SUPPRESSED.load(Ordering::SeqCst),
        SAVE_DEST_RESTORE_FAILED.load(Ordering::SeqCst),
        SAVE_FLOW_DEGRADED_FIRE.load(Ordering::SeqCst),
        SAVE_FLOW_DEGRADED_COMPLETE_COUNT.load(Ordering::SeqCst),
        SAVE_FLOW_DEGRADED_UNOBSERVED_COUNT.load(Ordering::SeqCst),
    ));
    body.push_str(&format!(
        "  \"autoload_last_status\": {},\n",
        state.autoload.last_status().map_or_else(
            || "null".to_owned(),
            |status| format!("\"{}\"", json_escape(status))
        )
    ));
    write_game_man_telemetry(&mut body);
    write_save_redirect_telemetry(&mut body);
    write_save_data_snapshot_telemetry(&mut body);
    body.push_str(&format!(
        "  \"last_driver_command\": {}\n",
        state.last_driver_command.as_ref().map_or_else(
            || "null".to_owned(),
            |command| format!("\"{}\"", json_escape(command))
        )
    ));
    body.push_str("}\n");

    let tmp_path = path.with_extension("json.tmp");
    if fs::write(&tmp_path, body).is_ok() {
        let _ = fs::rename(tmp_path, path);
    }
}
