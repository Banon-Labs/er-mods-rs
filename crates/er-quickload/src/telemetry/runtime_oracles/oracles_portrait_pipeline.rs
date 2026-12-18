#[allow(unused_imports)]
use super::*;

// Portrait-pipeline oracles: cross-slot swap tripwires, the nude-armor detector, Scaleform handler
// lifecycle, the Game-Options pane, the GX command queue, the ownership ledger, readback stall and
// tear measurement, the teardown fence, buffer provenance, render-resource release, idle-anim
// binding, and the face / published-vs-loaded identity checks.
//
// Self-contained: no local crosses either boundary.

pub(super) fn write_portrait_pipeline_oracles(body: &mut String, base: usize) {
    const NULL_PTR: usize = 0;
    let format_optional_ptr = format_optional_oracle_ptr;
    write_portrait_bridge_hold_oracles(body);
    // Cross-slot swap tripwires: the pinned content-RT (0 = never latched), pin moves after first
    // latch (>0 in one window = unstable source), per-slot target build kicks (0 = never requested),
    // and the max non-target renderers holding a live model during the feed window (>0 = a foreign
    // character built on the loading screen).
    push_json_usize(
        body,
        "oracle_portrait_rt_pin",
        PROFILE_RT_PIN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_rt_pin_switches",
        PROFILE_RT_PIN_SWITCHES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_target_kicks",
        PROFILE_TARGET_KICKS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_foreign_models",
        PROFILE_FOREIGN_MODELS_MAX.load(Ordering::SeqCst),
    );
    // Nude-portrait armor oracle, sampled every tick off the profile renderer's live stage-0 ChrAsm
    // (+0x130, not the +0x548 inbox) with 1.16.2 FUN_1409e6fb0's override arithmetic: the
    // EquipParamProtector rows the model build requests. `bad_frames > 0` fails permanently;
    // `sampled_frames == 0` also fails. `capture_verdict` 0 = no capture-frame sample (not a pass).
    // unk0/unkd4/unkd8 must read -1; non-negative is the whole-outfit override that renders nude.
    // Param ids read -2147483648 when never sampled, -1 when the slot is empty.
    push_json_usize(
        body,
        "oracle_portrait_equip_window",
        PORTRAIT_EQUIP_ORACLE_WINDOW.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_slot",
        PORTRAIT_EQUIP_ORACLE_SLOT.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_sampled_frames",
        PORTRAIT_EQUIP_SAMPLED_FRAMES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_bad_frames",
        PORTRAIT_EQUIP_BAD_FRAMES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_bad_frames_total",
        PORTRAIT_EQUIP_BAD_FRAMES_TOTAL.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_bad_mask",
        PORTRAIT_EQUIP_BAD_MASK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_windows_sampled",
        PORTRAIT_EQUIP_WINDOWS_SAMPLED.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_windows_bad",
        PORTRAIT_EQUIP_WINDOWS_BAD.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_capture_verdict",
        PORTRAIT_EQUIP_CAPTURE_VERDICT.load(Ordering::SeqCst),
    );
    // The equipment repair: `restore_kicks` counts build kicks where the write-back ran;
    // `restore_failures > 0` means a portrait was built from the native feed's stripped ChrAsm.
    // `restore_noop_kicks` counts characters genuinely wearing nothing there. The four
    // `restore_record_*` ids are what the save says the character has.
    push_json_usize(
        body,
        "oracle_portrait_equip_restore_kicks",
        PORTRAIT_EQUIP_RESTORE_KICKS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_model_arm_style_writes",
        PORTRAIT_MODEL_ARM_STYLE_WRITES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_inbox_arm_style_writes",
        PORTRAIT_EQUIP_INBOX_ARM_STYLE_WRITES.load(Ordering::SeqCst),
    );
    // Records put back after the game's return-title save
    // (`reapply_profile_summary_after_return_title_save`); the mask says which slots.
    push_json_usize(
        body,
        "oracle_profile_summary_reapplied_after_return_title",
        er_telemetry_core::counters::PROFILE_SUMMARY_REAPPLIED_AFTER_RETURN_TITLE
            .load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_profile_summary_reapplied_slot_mask",
        er_telemetry_core::counters::PROFILE_SUMMARY_REAPPLIED_SLOT_MASK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_restore_noop_kicks",
        PORTRAIT_EQUIP_RESTORE_NOOP_KICKS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_restore_failures",
        PORTRAIT_EQUIP_RESTORE_FAILURES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_restore_weapon_slots",
        PORTRAIT_EQUIP_RESTORE_WEAPON_SLOTS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_restore_ammo_slots",
        PORTRAIT_EQUIP_RESTORE_AMMO_SLOTS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_equip_restore_protector_slots",
        PORTRAIT_EQUIP_RESTORE_PROTECTOR_SLOTS.load(Ordering::SeqCst),
    );
    {
        let unpack = crate::portrait_equip_unpack;
        let effective =
            |slot: usize| unpack(PORTRAIT_EQUIP_FIRST_EFFECTIVE_ID[slot].load(Ordering::SeqCst));
        let captured =
            |slot: usize| unpack(PORTRAIT_EQUIP_CAPTURE_EFFECTIVE_ID[slot].load(Ordering::SeqCst));
        let recorded =
            |slot: usize| unpack(PORTRAIT_EQUIP_RECORD_PARAM_ID[slot].load(Ordering::SeqCst));
        body.push_str(&format!(
            "  \"oracle_portrait_equip_effective_head\": {},\n  \"oracle_portrait_equip_effective_chest\": {},\n  \"oracle_portrait_equip_effective_hands\": {},\n  \"oracle_portrait_equip_effective_legs\": {},\n  \"oracle_portrait_equip_capture_head\": {},\n  \"oracle_portrait_equip_capture_chest\": {},\n  \"oracle_portrait_equip_capture_hands\": {},\n  \"oracle_portrait_equip_capture_legs\": {},\n  \"oracle_portrait_equip_record_head\": {},\n  \"oracle_portrait_equip_record_chest\": {},\n  \"oracle_portrait_equip_unk0\": {},\n  \"oracle_portrait_equip_unkd4\": {},\n  \"oracle_portrait_equip_unkd8\": {},\n  \"oracle_portrait_equip_restore_record_right_weapon\": {},\n  \"oracle_portrait_equip_restore_record_left_weapon\": {},\n  \"oracle_portrait_equip_restore_record_hands\": {},\n  \"oracle_portrait_equip_restore_record_legs\": {},\n  \"oracle_portrait_equip_live_right_weapon\": {},\n  \"oracle_portrait_equip_live_left_weapon\": {},\n  \"oracle_portrait_equip_live_arm_style\": {},\n  \"oracle_portrait_equip_record_arm_style\": {},\n  \"oracle_portrait_model_arm_style_readback\": {},\n  \"oracle_portrait_equip_inbox_arm_style_fed\": {},\n  \"oracle_portrait_equip_inbox_arm_style_readback\": {},\n",
            effective(0),
            effective(1),
            effective(2),
            effective(3),
            captured(0),
            captured(1),
            captured(2),
            captured(3),
            recorded(0),
            recorded(1),
            unpack(PORTRAIT_EQUIP_FIRST_UNK0.load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_FIRST_UNKD4.load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_FIRST_UNKD8.load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_RESTORE_RECORD_ID[0].load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_RESTORE_RECORD_ID[1].load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_RESTORE_RECORD_ID[2].load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_RESTORE_RECORD_ID[3].load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_LIVE_WEAPON_ID[0].load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_LIVE_WEAPON_ID[1].load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_LIVE_ARM_STYLE.load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_RECORD_ARM_STYLE.load(Ordering::SeqCst)),
            unpack(PORTRAIT_MODEL_ARM_STYLE_READBACK.load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_INBOX_ARM_STYLE_FED.load(Ordering::SeqCst)),
            unpack(PORTRAIT_EQUIP_INBOX_ARM_STYLE_READBACK.load(Ordering::SeqCst)),
        ));
    }
    // Scaleform menu-handler lifecycle guard (repeated-switch ProfileSelect UAF). double_frees > 0
    // proves the guard caught+skipped the crash; ctors/dtors give the churn context.
    push_json_usize(
        body,
        "oracle_scaleform_handler_double_frees",
        SCALEFORM_HANDLER_DOUBLE_FREES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_scaleform_handler_ctors",
        SCALEFORM_HANDLER_CTORS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_scaleform_handler_dtors",
        SCALEFORM_HANDLER_DTORS.load(Ordering::SeqCst),
    );
    // Game-Options pane visibility (read-only): on OptionSetting re-entry each pane's
    // DisplayInfo.Visible is read. blank_detected > 0 = the WindowList container resolved but its
    // pane was not visible (row list black).
    push_json_usize(
        body,
        "oracle_optionsetting_pane_sample_count",
        OPTIONSETTING_PANE_SAMPLE_COUNT.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_windowlist_resolved",
        OPTIONSETTING_PANE_LAST_WINDOWLIST_RESOLVED.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_windowlist_visible",
        OPTIONSETTING_PANE_LAST_WINDOWLIST_VISIBLE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_resolved_mask",
        OPTIONSETTING_PANE_LAST_RESOLVED_MASK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_visible_mask",
        OPTIONSETTING_PANE_LAST_VISIBLE_MASK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_last_datatype",
        OPTIONSETTING_PANE_LAST_DATATYPE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_guard_skips",
        OPTIONSETTING_PANE_GUARD_SKIPS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_composite_bound",
        OPTIONSETTING_PANE_COMPOSITE_BOUND.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_blank_detected_count",
        OPTIONSETTING_PANE_BLANK_DETECTED_COUNT.load(Ordering::SeqCst),
    );
    // Real row-pane signal: current tab dialog (composite+0xb8) and its pane proxy (dialog+0x1200)
    // DisplayInfo.Visible, the object the game's tab-select toggles. real_blank_detected fires only
    // when the actively-shown pane goes hidden after a visible one was seen.
    push_json_usize(
        body,
        "oracle_optionsetting_current_dialog",
        OPTIONSETTING_CURRENT_DIALOG.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_current_pane_visible",
        OPTIONSETTING_CURRENT_PANE_VISIBLE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_current_pane_datatype",
        OPTIONSETTING_CURRENT_PANE_DATATYPE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_actively_shown",
        OPTIONSETTING_ACTIVELY_SHOWN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_last_flag",
        OPTIONSETTING_LAST_FLAG.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_current_pane_ever_visible",
        OPTIONSETTING_CURRENT_PANE_EVER_VISIBLE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_real_blank_detected_count",
        OPTIONSETTING_REAL_BLANK_DETECTED_COUNT.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_current_tab",
        OPTIONSETTING_CURRENT_TAB.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_current_tab_at_blank",
        OPTIONSETTING_CURRENT_TAB_AT_BLANK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_pane_fix_applied",
        OPTIONSETTING_PANE_FIX_APPLIED.load(Ordering::SeqCst),
    );
    // The visible tab dialog's rows classified by action pointer: tab 0 with cloned_mask != 0 means
    // our rows leaked into Game Options; the Quit tab with no cloned_mask means they were not
    // injected.
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_sample_count",
        OPTIONSETTING_ACTIVE_ROW_SAMPLE_COUNT.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_dialog",
        OPTIONSETTING_ACTIVE_ROW_DIALOG.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_tab",
        OPTIONSETTING_ACTIVE_ROW_TAB.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_count",
        OPTIONSETTING_ACTIVE_ROW_COUNT.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_cloned_mask",
        OPTIONSETTING_ACTIVE_ROW_CLONED_MASK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_native_save_mask",
        OPTIONSETTING_ACTIVE_ROW_NATIVE_SAVE_MASK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_action_hash",
        OPTIONSETTING_ACTIVE_ROW_ACTION_HASH.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_label_hash",
        OPTIONSETTING_ACTIVE_ROW_LABEL_HASH.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_active_row_quit_label_mask",
        OPTIONSETTING_ACTIVE_ROW_QUIT_LABEL_MASK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_game_options_cloned_row_hits",
        OPTIONSETTING_GAME_OPTIONS_CLONED_ROW_HITS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_optionsetting_game_options_quit_label_hits",
        OPTIONSETTING_GAME_OPTIONS_QUIT_LABEL_HITS.load(Ordering::SeqCst),
    );
    // GX command-queue overflow forensics (repeated-switch crash at 1.16.2 0x1aeaf05): max_fill climbing
    // toward cap across switches = the accumulating-producer signature; top_producers names the
    // caller RVAs (entries tagged +self passed through our DLL).
    push_json_usize(
        body,
        "oracle_gx_cmdqueue_cap",
        GX_CMD_QUEUE_CAP_SEEN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_gx_cmdqueue_max_fill",
        GX_CMD_QUEUE_MAX_FILL.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_gx_cmdqueue_switch_max_fill",
        GX_CMD_QUEUE_SWITCH_MAX_FILL.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_gx_cmdqueue_reserves",
        GX_CMD_QUEUE_SUBMITS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_gx_cmdqueue_nearfull_hits",
        GX_CMD_QUEUE_NEARFULL_HITS.load(Ordering::SeqCst),
    );
    // Spared renderers reclaimed via CSDelayDeleteMan (~1/switch) and the count currently spared.
    push_json_usize(
        body,
        "oracle_profile_spare_orphans_deleted",
        PROFILE_SPARE_ORPHANS_DELETED.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_profile_renderer_spare_hits",
        PROFILE_RENDERER_SPARE_HITS.load(Ordering::SeqCst),
    );
    // Ownership ledger: spared_outstanding and its high-water should stay at the bound (1); a
    // climbing value is a leak. No violation check runs on the live switch boundary
    // (`system_quit_arm_quickload_autoload` would be its place), so none is emitted.
    push_json_usize(
        body,
        "oracle_ownership_spared_outstanding",
        crate::ownership_outstanding(crate::constants::OwnedClass::SparedRenderer),
    );
    push_json_usize(
        body,
        "oracle_ownership_spared_max_outstanding",
        OWNED_MAX_OUTSTANDING[crate::constants::OwnedClass::SparedRenderer as usize]
            .load(Ordering::SeqCst),
    );
    // Loading-portrait select-then-show: retargets = confirm-time swaps to the newly-selected
    // character; skipped_unkeyed = frames not published because the depth mask was not applied yet
    // (never render an unmasked model); have_keyed = a masked frame is available to display.
    push_json_usize(
        body,
        "oracle_portrait_retargets",
        PROFILE_PORTRAIT_RETARGETS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_publish_skipped_unkeyed",
        PROFILE_PUBLISH_SKIPPED_UNKEYED.load(Ordering::SeqCst),
    );
    // Windows that drove the model but published no portrait; the readiness watcher fails the run
    // on non-zero (`..._fail_cause`: 1=torn 2=unkeyed 3=badiou 4=lowmask).
    push_json_usize(
        body,
        "oracle_portrait_window_publish_failures",
        PORTRAIT_WINDOW_PUBLISH_FAILURES.load(Ordering::SeqCst),
    );
    // Readback cost split: average microseconds per coherent readback spent in the GPU wait vs the
    // CPU de-swizzle and mask/key.
    {
        let n = PORTRAIT_RB_COUNT.load(Ordering::SeqCst).max(1);
        let mn = PORTRAIT_RB_MASK_COUNT.load(Ordering::SeqCst).max(1);
        push_json_usize(
            body,
            "oracle_portrait_rb_count",
            PORTRAIT_RB_COUNT.load(Ordering::SeqCst),
        );
        push_json_usize(
            body,
            "oracle_portrait_rb_wait_avg_us",
            PORTRAIT_RB_WAIT_US_SUM.load(Ordering::SeqCst) / n,
        );
        push_json_usize(
            body,
            "oracle_portrait_rb_deswizzle_avg_us",
            PORTRAIT_RB_DESWIZZLE_US_SUM.load(Ordering::SeqCst) / n,
        );
        push_json_usize(
            body,
            "oracle_portrait_rb_mask_avg_us",
            PORTRAIT_RB_MASK_US_SUM.load(Ordering::SeqCst) / mn,
        );
    }
    push_json_usize(
        body,
        "oracle_portrait_window_publish_fail_cause",
        PORTRAIT_WINDOW_PUBLISH_FAIL_CAUSE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_have_keyed_frame",
        PROFILE_HAVE_KEYED_FRAME.load(Ordering::SeqCst),
    );
    // Torn readback: tear score of the last publish attempt and the run max, keyed frames skipped
    // as torn vs published clean (clean == 0 with a high max means every frame tears), and
    // clean_min, the lowest clean score (baseline).
    push_json_usize(
        body,
        "oracle_portrait_tear_last",
        PROFILE_TEAR_SCORE_LAST.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_tear_max",
        PROFILE_TEAR_SCORE_MAX.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_tear_clean_min",
        PROFILE_TEAR_SCORE_CLEAN_MIN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_publish_clean",
        PROFILE_PUBLISH_CLEAN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_last_publish_ms",
        er_telemetry_core::counters::PORTRAIT_LAST_PUBLISH_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_last_draw_tick_ms",
        er_telemetry_core::counters::PORTRAIT_LAST_DRAW_TICK_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_publish_skipped_torn",
        PROFILE_PUBLISH_SKIPPED_TORN.load(Ordering::SeqCst),
    );
    // Last loading window's animated (drive) vs displayed frames; drive << display means the head
    // froze early.
    push_json_usize(
        body,
        "oracle_portrait_drive_frames_last_window",
        PROFILE_DRIVE_FRAMES_WINDOW_LAST.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_display_frames_last_window",
        PROFILE_DISPLAY_FRAMES_WINDOW_LAST.load(Ordering::SeqCst),
    );
    // Teardown fence: skips = pump frames yielded to a live teardown; waits = teardowns that paused
    // for a mid-drive pump; timeouts must stay 0 (one frame past the 10ms cap, unfenced).
    push_json_usize(
        body,
        "oracle_portrait_drive_fence_skips",
        PROFILE_DRIVE_FENCE_SKIPS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_teardown_fence_waits",
        PROFILE_TEARDOWN_FENCE_WAITS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_teardown_fence_timeouts",
        PROFILE_TEARDOWN_FENCE_TIMEOUTS.load(Ordering::SeqCst),
    );
    // Color/depth source provenance: only bundle-provenance color may display; unpaired counts
    // frames held back for lacking it.
    push_json_usize(
        body,
        "oracle_portrait_color_from_bundle",
        crate::PROFILE_COLOR_FROM_BUNDLE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_color_from_scan",
        crate::PROFILE_COLOR_FROM_SCAN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_depth_from_chain",
        crate::PROFILE_DEPTH_FROM_CHAIN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_depth_from_bfs",
        crate::PROFILE_DEPTH_FROM_BFS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_publish_skipped_unpaired",
        crate::PROFILE_PUBLISH_SKIPPED_UNPAIRED.load(Ordering::SeqCst),
    );
    // Partial-mask skips (mask under the floor) and how long the bridge held before the window's
    // first publish.
    push_json_usize(
        body,
        "oracle_portrait_publish_skipped_lowmask",
        PROFILE_PUBLISH_SKIPPED_LOWMASK.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_first_keyed_display_last_window",
        PROFILE_WINDOW_FIRST_KEYED_DISPLAY_LAST.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_depth_key_degenerate",
        crate::DEPTH_KEY_DEGENERATE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_depth_key_second_pass",
        crate::DEPTH_KEY_SECOND_PASS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_publish_skipped_badiou",
        crate::PROFILE_PUBLISH_SKIPPED_BADIOU.load(Ordering::SeqCst),
    );
    push_json_str(
        body,
        "oracle_gx_cmdqueue_top_producers",
        &crate::gx_cmd_queue_hist_top(8),
    );
    push_json_str(
        body,
        "oracle_gx_cmdqueue_buckets",
        &crate::gx_cmd_queue_bucket_summary(),
    );
    push_json_usize(
        body,
        "oracle_gx_cmdarena_min_remaining",
        GX_CMD_ARENA_MIN_REMAINING.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_gx_cmdarena_switch_min_remaining",
        GX_CMD_ARENA_SWITCH_MIN_REMAINING.load(Ordering::SeqCst),
    );
    {
        let (dd_pending, dd_highwater) = unsafe { crate::delay_delete_pending() }
            .map(|(p, h)| (p as i64, h as i64))
            .unwrap_or((-1, -1));
        body.push_str(&format!(
            "  \"oracle_delaydelete_pending\": {dd_pending},\n"
        ));
        body.push_str(&format!(
            "  \"oracle_delaydelete_highwater\": {dd_highwater},\n"
        ));
    }
    // Render resources the native return-title release would free. `CS::InGameStep::_Common_Finalize`
    // (2.7.2.0 RVA 0xaeeb50) resets g_GxDrawContext's per-window render outputs (FUN_1419eaf90) and
    // frees GLOBAL_CSDistViewManager / GLOBAL_WorldChrMan / GLOBAL_MapItemMan / bullet+dmg managers;
    // own_load_switch_reload_fire skips it (bd PHASE3-render-release-is-CommonFinalize). Passive reads
    // only (bd gpu-frame-us-ecl-piggyback-oracle-crashes-native-path). RE (dump
    // pc_eldenring_runtime.1.16.2.exe): the 0xaed380 disasm loads these GLOBAL_* data globals; the
    // GxDrawContext ctor (0x1419e4740 -> FUN_1419e3dc0) lays out a DLKR container {allocator@+0x120,
    // begin@+0x128, end@+0x130, cap@+0x138}, and +0x128 == begin matches
    // present_overlay::find_game_swapchain. WorldChrMan list counts are in write_player_presence_oracle.
    {
        const G_GX_DRAW_CONTEXT_RVA: usize = er_loading_portrait_core::GX_DRAW_CONTEXT_RVA;
        const GXDC_OUTPUT_VEC_BEGIN_OFFSET: usize = 0x128;
        const GXDC_OUTPUT_VEC_END_OFFSET: usize = 0x130;
        const GXDC_OUTPUT_VEC_CAP_OFFSET: usize = 0x138;
        // Per-window render-output entry stride (present_overlay RE: 0x170 bytes, first qword = the
        // output object). Only the count uses it; the raw byte span is emitted too.
        const GXDC_OUTPUT_ENTRY_STRIDE: usize = 0x170;
        // GLOBAL_* render managers _Common_Finalize frees (data RVAs read off the 1.16.2 0xaed380
        // disasm; the constant is the 2.7.2.0 rva, same 0x143d_xxxx block as GameDataMan/CSSystemStep).
        const GLOBAL_CS_DIST_VIEW_MANAGER_RVA: usize = 0x3d6e650;
        const GLOBAL_MAP_ITEM_MAN_RVA: usize = er_game_base::rva::GLOBAL_MAP_ITEM_MAN_RVA;
        const RENDER_READ_FAIL: i64 = -1;
        const MIN_VALID_PTR: usize = 0x10000;
        let gxdc = unsafe {
            crate::safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                G_GX_DRAW_CONTEXT_RVA,
                "G_GX_DRAW_CONTEXT_RVA",
            ))
        }
        .filter(|p| *p >= MIN_VALID_PTR)
        .unwrap_or(NULL_PTR);
        let (out_span_bytes, out_count, out_capacity) = if gxdc == NULL_PTR {
            (RENDER_READ_FAIL, RENDER_READ_FAIL, RENDER_READ_FAIL)
        } else {
            let begin = unsafe { crate::safe_read_usize(gxdc + GXDC_OUTPUT_VEC_BEGIN_OFFSET) };
            let end = unsafe { crate::safe_read_usize(gxdc + GXDC_OUTPUT_VEC_END_OFFSET) };
            let cap = unsafe { crate::safe_read_usize(gxdc + GXDC_OUTPUT_VEC_CAP_OFFSET) };
            match (begin, end, cap) {
                (Some(b), Some(e), Some(c)) if e >= b && c >= b => {
                    let span = e - b;
                    let cap_span = c - b;
                    (
                        span as i64,
                        (span / GXDC_OUTPUT_ENTRY_STRIDE) as i64,
                        (cap_span / GXDC_OUTPUT_ENTRY_STRIDE) as i64,
                    )
                }
                _ => (RENDER_READ_FAIL, RENDER_READ_FAIL, RENDER_READ_FAIL),
            }
        };
        let distview = unsafe {
            crate::safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                GLOBAL_CS_DIST_VIEW_MANAGER_RVA,
                "GLOBAL_CS_DIST_VIEW_MANAGER_RVA",
            ))
        }
        .filter(|p| *p >= MIN_VALID_PTR)
        .unwrap_or(NULL_PTR);
        let mapitemman = unsafe {
            crate::safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                GLOBAL_MAP_ITEM_MAN_RVA,
                "GLOBAL_MAP_ITEM_MAN_RVA",
            ))
        }
        .filter(|p| *p >= MIN_VALID_PTR)
        .unwrap_or(NULL_PTR);
        body.push_str(&format!(
            "  \"oracle_gxdc_ptr\": {},\n  \"oracle_gxdc_output_span_bytes\": {out_span_bytes},\n  \"oracle_gxdc_output_count\": {out_count},\n  \"oracle_gxdc_output_capacity\": {out_capacity},\n  \"oracle_render_distview_mgr_ptr\": {},\n  \"oracle_render_mapitem_mgr_ptr\": {},\n",
            format_optional_ptr(gxdc),
            format_optional_ptr(distview),
            format_optional_ptr(mapitemman),
        ));
    }
    push_json_usize(
        body,
        "oracle_portrait_multi_model_publish_skips",
        PROFILE_MULTI_MODEL_PUBLISH_SKIPS.load(Ordering::SeqCst),
    );
    // Idle-anim bind (bd portrait-anim-bind-RE-corrects-6hz-gate-2026-07-03): bind_state 1 = an idle
    // anim bound, 2 = no candidate resolved; handle_before != sentinel means the native anim-0 bind
    // resolved; sentinel is the null-handle global (0x143b40490; 1.16.2 DAT_143b39470).
    // motion_metric diffs the depth-keyed alpha silhouette (lighting-immune), luma_flicker diffs luma
    // on the same grid (the lighting control). "Animates" = bind_state 1 and motion_metric_max > 0.
    push_json_usize(
        body,
        "oracle_portrait_anim_bind_state",
        PORTRAIT_ANIM_BIND_STATE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_facedata_neq_ticks",
        PORTRAIT_FACEDATA_NEQ_TICKS.load(Ordering::SeqCst),
    );
    // At each build kick for a slot owned by a foreign-save preview, the record's FaceDataBuffer is
    // re-hashed against the fingerprint the preview stored; `mismatches > 0` = a different face.
    push_json_usize(
        body,
        "oracle_portrait_face_identity_checks",
        PORTRAIT_FACE_IDENTITY_CHECKS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_face_identity_mismatches",
        PORTRAIT_FACE_IDENTITY_MISMATCHES.load(Ordering::SeqCst),
    );
    // Published-vs-loaded identity, asserted at every loading-window close: a portrait built for
    // the wrong slot. 0 mismatches with 0 `_checks` is unexercised, not a pass.
    push_json_usize(
        body,
        "oracle_portrait_published_identity_checks",
        er_telemetry_core::counters::PORTRAIT_PUBLISHED_IDENTITY_CHECKS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_published_slot_mismatches",
        er_telemetry_core::counters::PORTRAIT_PUBLISHED_SLOT_MISMATCHES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_published_name_hash_mismatches",
        er_telemetry_core::counters::PORTRAIT_PUBLISHED_NAME_HASH_MISMATCHES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_pump_draws",
        PROFILE_PERFRAME_MODEL_DRAWS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_pump_block_r",
        PORTRAIT_PUMP_BLOCK_R.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_pump_block_vtable",
        PORTRAIT_PUMP_BLOCK_VTABLE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_pump_block_off",
        PORTRAIT_PUMP_BLOCK_OFF.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_pump_block_off_resource",
        PORTRAIT_PUMP_BLOCK_OFF_RESOURCE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_pump_block_multi",
        PORTRAIT_PUMP_BLOCK_MULTI.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_drive_ticks",
        PORTRAIT_DRIVE_TICKS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_anim_bind_attempts",
        PORTRAIT_ANIM_BIND_ATTEMPTS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_anim_bound_id",
        PORTRAIT_ANIM_BOUND_ID.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_anim_handle_before",
        PORTRAIT_ANIM_HANDLE_BEFORE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_anim_handle",
        PORTRAIT_ANIM_HANDLE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_anim_sentinel",
        PORTRAIT_ANIM_SENTINEL.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_motion_metric_last",
        PORTRAIT_MOTION_METRIC_LAST.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_motion_metric_max",
        PORTRAIT_MOTION_METRIC_MAX.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_luma_flicker_last",
        PORTRAIT_LUMA_FLICKER_LAST.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_luma_flicker_max",
        PORTRAIT_LUMA_FLICKER_MAX.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_loading_bar_hook_installed",
        LOADING_SCREEN_UPDATE_HOOK_INSTALLED.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_loading_bar_update_hits",
        LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_loading_screen_last_this",
        LOADING_SCREEN_LAST_THIS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_loading_screen_last_data",
        LOADING_SCREEN_LAST_DATA.load(Ordering::SeqCst),
    );
}
