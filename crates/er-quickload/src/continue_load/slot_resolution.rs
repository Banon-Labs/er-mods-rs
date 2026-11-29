use super::*;

/// Abort when the profile summary reports zero active slots for a settle window: the selected save
/// did not load, and the game would otherwise stall on the new-game privacy policy, which shows only
/// when the active profile has no character. `profile_slot_active != 0` means the save loaded.
pub(crate) unsafe fn save_load_watchdog() {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    if save_override_telemetry_only() {
        return;
    }
    let gdm = crate::game_data_man_ptr_or_null();
    if gdm == NULL {
        return;
    }
    let summary =
        unsafe { safe_read_usize(gdm + crate::SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(NULL);
    if summary == NULL {
        return; // still booting
    }
    // Slot-active array at summary + size_of::<usize>() (same read as telemetry).
    let active = unsafe { safe_read_usize(summary + core::mem::size_of::<usize>()) }.unwrap_or(0);
    if active != 0 {
        SAVE_WATCHDOG_ZERO_FRAMES.store(0, Ordering::SeqCst);
        // First load done: writes and later loads go to the real default dir, not the redirect.
        if !SAVE_FIRST_LOAD_DONE.swap(true, Ordering::SeqCst) {
            append_autoload_debug(format_args!(
                "save-override: FIRST-LOAD-DONE (profile_slot_active=0x{active:x}) -- reverting %APPDATA% redirect to the real default dir for writes + subsequent loads"
            ));
        }
        return;
    }
    let n = SAVE_WATCHDOG_ZERO_FRAMES.fetch_add(1, Ordering::SeqCst) + 1;
    if n == 1 {
        append_autoload_debug(format_args!(
            "save-override: watchdog -- profile summary present but ZERO active slots (no character); counting toward abort budget {SAVE_WATCHDOG_ZERO_BUDGET}"
        ));
    }
    if n >= SAVE_WATCHDOG_ZERO_BUDGET {
        append_autoload_debug(format_args!(
            "save-override: WATCHDOG ABORT -- profile summary reports ZERO active slots after {n} frames; the selected save did NOT load (no character -> privacy policy / new-game). Aborting."
        ));
        eprintln!(
            "er-quickload: WATCHDOG ABORT -- selected save not loaded (no character in active profile); aborting."
        );
        std::process::abort();
    }
}
/// Resolve the full-read target slot: the missing-save picker's choice, else OWN_STEPPER_SLOT
/// (trigger-file "slot=N"), else the configured autoload slot, else FULLREAD_DEFAULT_SLOT.
pub(crate) fn native_fullread_slot() -> i32 {
    if let Some(slot) = missing_save_picker_selected_slot() {
        return slot;
    }
    let configured = OWN_STEPPER_SLOT.load(Ordering::SeqCst);
    if configured >= OWN_STEPPER_SLOT_ZERO {
        return configured;
    }
    if let Some(slot) = configured_autoload_slot()
        && slot >= OWN_STEPPER_SLOT_ZERO
    {
        return slot;
    }
    FULLREAD_DEFAULT_SLOT
}
/// Return `GameMan::requestedSaveSlotLoadIndex` to the no-request sentinel. Every done exit needs
/// this, the commit handoff included: the in-game save manager services any >=0 request in the
/// first frames after world arrival, running a second full deserialize into the live world that
/// exhausts the CSGaitemImp free queue (gaitemInsTable[-1] AV, 1.16.2 0x67141a; 6/6 picker-boot
/// crashes 2026-07-07). gm-snap showed continue_confirm leaves the request at 0 until the crash.
unsafe fn fullread_disarm_slot_request(gm: usize, reason: &str) {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    if gm == NULL {
        return;
    }
    let prev =
        unsafe { *((gm + GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_B78_OFFSET) as *const i32) };
    if prev == OWN_STEPPER_SLOT_NONE {
        return;
    }
    unsafe {
        *((gm + GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_B78_OFFSET) as *mut i32) =
            OWN_STEPPER_SLOT_NONE;
    }
    FULLREAD_REQ_DISARM_COUNT.fetch_add(1, Ordering::SeqCst);
    FULLREAD_REQ_DISARM_LAST_PREV_SLOT.store(prev as u32 as usize, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "native-fullread: DISARM requestedSaveSlotLoadIndex {prev} -> {OWN_STEPPER_SLOT_NONE} ({reason}) -- no pending native load request may survive a non-commit exit"
    ));
}
/// Count a title-time call of the save deserialize `0x14067c590`, before the call so a run that dies
/// inside it still leaves the count. Its only caller in the image is `CS::MoveMapStep::DoSaveStuff`
/// (in-world, from `MoveMapStep::Update`); a correct run reports `oracle_title_time_deser_calls=0`.
fn note_title_time_deser(slot: i32, reason: &str) {
    let total =
        er_telemetry_core::counters::TITLE_TIME_DESER_CALLS.fetch_add(1, Ordering::SeqCst) + 1;
    er_telemetry_core::counters::TITLE_TIME_DESER_LAST_SLOT
        .store(slot as usize + 1, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "native-fullread: TITLE-TIME DESER about to call 0x{DESERIALIZE_SLOT_RVA:x}(slot={slot}) reason={reason} -- call #{total}; a correct product run reports oracle_title_time_deser_calls=0, so this is either the narrow loose-save fallback or a routing regression"
    ));
}
/// Native full-save-read chain, one phase per frame at the live title menu (where the FD4 IO worker
/// pool 0x14485a178 drains the submit), reached through the er-title-flow seam. 2.7.2.0 addresses:
///   SUBMIT: set `GameMan::requestedSaveSlotLoadIndex`, set_save_slot 0x14067bb10
///           (`GameMan::saveSlot`), submit full read 0x14067c4a0 (type-0xa).
///   DRAIN:  tick lane 0x14067a810 + poll 0x14067a480 until `GameMan::saveState==3`.
///   DESER:  deserialize 0x14067c590(slot) (`GameMan::stayInMultipleAreaBlockId` = real map).
///   GUARD:  real loaded map and character fingerprint.
///   then, only if the guard passes and native_fullread_commit_enabled(): continue_confirm
///           0x140b0fd50(rcx=shim{[owner]=live_title_owner}); non-NewGame branch when
///           owner+0x284!=1, sets owner+0xbc=c30 + SetState5 (autosaves; the sole save write).
pub(crate) unsafe fn native_fullread_tick(owner: usize, base: usize, n: u64) {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const WAIT_INC: usize = 1;
    let gm = game_man_ptr_or_null();
    let phase = FULLREAD_PHASE.load(Ordering::SeqCst);
    let system_quit_slot = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
    if system_quit_slot < TITLE_PROFILE_SLOT_COUNT {
        if phase != FULLREAD_PHASE_DONE {
            append_autoload_debug(format_args!(
                "native-fullread: STAND-DOWN for System->Quit selected slot {system_quit_slot}; native requestedSaveSlotLoadIndex/MoveMapStep path owns this switch (phase={phase})"
            ));
            FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
        }
        return;
    }
    // A save committed through the missing-save picker is loaded by the game: the commit releases
    // the held save-data `ShowProgressJob`, which re-reads the container and calls the game's own
    // LoadGame builder (bd `dead-boot-picker-is-the-only-loader-on-1171-2026-09-13`). A second full
    // read races it; the game refuses ours via `FUN_140e6f200`, which frees the request object the
    // native job still uses, and every later poll answers 4 (runs 2026-09-13 11:23 and 11:28: stuck
    // on `PREPARING SAVE 6/11`, `c30=0xa010000`).
    let picker_committed =
        er_telemetry_core::counters::SAVE_PICKER_OVERLAY_PICK_COUNT.load(Ordering::SeqCst) != 0;
    if picker_committed {
        if phase != FULLREAD_PHASE_DONE {
            append_autoload_debug(format_args!(
                "native-fullread: STAND-DOWN -- the missing-save picker committed a save and the released native save-data job owns this load (phase={phase})"
            ));
            FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
        }
        return;
    }
    if phase == FULLREAD_PHASE_DONE {
        if n % FULLREAD_LOG_INTERVAL == NULL as u64 {
            let loaded_map = if gm != NULL {
                unsafe {
                    *((gm + GAME_MAN_STAY_IN_MULTIPLE_AREA_BLOCK_ID_C30_OFFSET) as *const i32)
                }
            } else {
                GAME_MAN_C30_UNSET
            };
            let (_fp_real, level, _name_len) = unsafe { char_fingerprint(base) };
            append_autoload_debug(format_args!(
                "native-fullread: DONE -- observing native pump (#{n}) stayInMultipleAreaBlockId=0x{loaded_map:x} level={level}"
            ));
        }
        return;
    }
    // The Load-Game node scan is only a readiness gate; the chain never uses the node. Skipped for
    // direct-file sources and a real boot summary record: the title's rows are ref-counted
    // CS::MenuMemberFuncJob nodes chained into a FixOrderJobSequence by the registrar 0x1409b3be0 and
    // owned by the menu manager, so a flat scan of the dialog finds none (2026-09-06, 1280 qwords).
    let direct_file_source =
        direct_save_file_source_active() || er_profile_summary_core::boot_slot_summary_real();
    let action = unsafe { title_menu_action_ready(owner, base) };
    if action.is_none() && !direct_file_source {
        if n % NATIVE_LOAD_LOG_INTERVAL == NULL as u64 {
            append_autoload_debug(format_args!(
                "native-fullread: waiting for semantic Load-Game action readiness (#{n}) gm=0x{gm:x} -- TitleTopDialog/registry/node/action not all validated yet"
            ));
        }
        return;
    }
    if gm == NULL {
        if n % NATIVE_LOAD_LOG_INTERVAL == NULL as u64 {
            let (node, registry) = action
                .as_ref()
                .map_or((NULL, NULL), |a| (a.node, a.registry));
            append_autoload_debug(format_args!(
                "native-fullread: waiting for GameMan after menu ready node=0x{node:x} registry=0x{registry:x} (#{n})"
            ));
        }
        return;
    }
    let slot = native_fullread_slot();
    let read_i32 = |off: usize| unsafe { *((gm + off) as *const i32) };

    if phase == FULLREAD_PHASE_SUBMIT {
        // Mark the slot occupied: the native save-load gate (0x14067c500) reads
        // ProfileSummary->saveSlotsStates[slot], which a missing-save boot leaves 0.
        // MarkProfileIndexAsUsed 0x262260(profileSummary, slot) has no other side effect.
        let gdm_for_mark = game_data_man_ptr_or_null();
        let summary = if gdm_for_mark != NULL {
            unsafe { safe_read_usize(gdm_for_mark + SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(NULL)
        } else {
            NULL
        };
        if summary != NULL {
            let mark: unsafe extern "system" fn(usize, i32) -> u8 = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(
                        PROFILE_MARK_SLOT_USED_RVA,
                        "PROFILE_MARK_SLOT_USED_RVA",
                    ) {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            let _ = unsafe { mark(summary, slot) };
        }
        // The resolver (1.16.2 0x1406793c0) returns this field, so the native chain uses our slot.
        unsafe { *((gm + GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_B78_OFFSET) as *mut i32) = slot };
        let set_save_slot: unsafe extern "system" fn(i32) = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(
                    FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
                    "FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA",
                ) {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        unsafe { set_save_slot(slot) };
        // Sets `GameMan::saveState=2`, the deserialize arm.
        let submit: unsafe extern "system" fn(i32) -> i32 = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(
                    B80_FULL_LOAD_INITIATOR_RVA,
                    "B80_FULL_LOAD_INITIATOR_RVA",
                ) {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        // Not `submit(slot)`: the argument is a flag the game always passes as 0, and the slot
        // was already set by `set_save_slot` above. See `B80_FULL_LOAD_SUBMIT_FLAG`.
        let sret = unsafe { submit(B80_FULL_LOAD_SUBMIT_FLAG) };
        let save_state = read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET);
        let save_slot = read_i32(GAME_MAN_SAVE_SLOT_AC0_OFFSET);
        let requested_slot = read_i32(GAME_MAN_REQUESTED_SAVE_SLOT_LOAD_INDEX_B78_OFFSET);
        append_autoload_debug(format_args!(
            "native-fullread: SUBMIT slot={slot} requestedSaveSlotLoadIndex={requested_slot} (0x{:x} write) set_save_slot 0x{:x} saveSlot={save_slot} submit 0x{:x} ret={sret} saveState={}({save_state}) -> DRAIN",
            base,
            er_game_base::mem::game_data_addr(
                base,
                FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
                "FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA"
            ),
            er_game_base::mem::game_data_addr(
                base,
                B80_FULL_LOAD_INITIATOR_RVA,
                "B80_FULL_LOAD_INITIATOR_RVA"
            ),
            er_title_flow::game_man_save_state_name(save_state),
        ));
        timeline_event(
            "T_fullread_submit",
            n,
            format_args!("slot={slot} saveState={save_state}"),
        );
        FULLREAD_DRAIN_WAITS.store(NULL, Ordering::SeqCst);
        FULLREAD_PHASE.store(FULLREAD_PHASE_DRAIN, Ordering::SeqCst);
        return;
    }

    if phase == FULLREAD_PHASE_DRAIN {
        // Lane = the saveState 1/2 IO tick; 3 = resident (the 0x280000 buffer drained).
        let lane: unsafe extern "system" fn() -> i32 = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(B80_LANE1_DRIVER_RVA, "B80_LANE1_DRIVER_RVA") {
                    Some(address) => address,
                    None => return,
                },
            )
        };
        let _ = unsafe { lane() };
        let poll: unsafe extern "system" fn(u8, u8) -> i32 = unsafe {
            std::mem::transmute(match crate::gated_game_fn(B80_POLL_RVA, "B80_POLL_RVA") {
                Some(address) => address,
                None => return,
            })
        };
        let _ = unsafe { poll(FULLREAD_POLL_ARG, FULLREAD_POLL_ARG) };
        let save_state = read_i32(GAME_MAN_SAVE_STATE_B80_OFFSET);
        let loaded_map = read_i32(GAME_MAN_STAY_IN_MULTIPLE_AREA_BLOCK_ID_C30_OFFSET);
        let w = FULLREAD_DRAIN_WAITS.fetch_add(WAIT_INC, Ordering::SeqCst) as u64;
        if w % FULLREAD_LOG_INTERVAL == NULL as u64 {
            let (_fp, level, _nl) = unsafe { char_fingerprint(base) };
            append_autoload_debug(format_args!(
                "native-fullread: DRAIN waits={w} saveState={}({save_state}) stayInMultipleAreaBlockId=0x{loaded_map:x} level={level}",
                er_title_flow::game_man_save_state_name(save_state),
            ));
        }
        if save_state == GAME_MAN_SAVE_STATE_RESIDENT {
            append_autoload_debug(format_args!(
                "native-fullread: saveState reached RESIDENT(3) after {w} drain ticks -- the LIVE worker pool DRAINED the full read -> DESER"
            ));
            FULLREAD_PHASE.store(FULLREAD_PHASE_DESER, Ordering::SeqCst);
        } else if w >= FULLREAD_DRAIN_MAX {
            append_autoload_debug(format_args!(
                "native-fullread: saveState STUCK at {save_state} after {w} drain ticks (full read never resident) -- TIMEOUT (no write) -> DONE"
            ));
            unsafe { fullread_disarm_slot_request(gm, "drain-timeout") };
            FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
            // The game refused the read. Its load-poll answers go to the picker's reason text: the
            // game's own message box saying so is suppressed with every pre-world message box.
            let answers = er_save_suppress::load_poll_answers_seen();
            let measured = answers
                .iter()
                .filter(|answer| !matches!(answer, 0 | 1))
                .map(|answer| {
                    format!(
                        "{} (code {answer})",
                        er_save_suppress::load_poll_answer_meaning(*answer)
                    )
                })
                .collect::<Vec<_>>();
            let detail = if measured.is_empty() {
                format!(
                    "The game never finished reading it: the save stayed unloaded after {w} tries and the game reported no error."
                )
            } else {
                format!("The game stopped reading it: {}.", measured.join(", then "))
            };
            er_save_picker_core::reason::record_reason_detail(detail);
            crate::offer_missing_save_picker(
                er_save_picker_core::reason::MissingSaveReason::FullReadRefusedByGame,
            );
        }
        return;
    }

    if phase == FULLREAD_PHASE_DESER {
        // Two failures on a 2nd+ consecutive switch (2026-07-16):
        //  (a) the native deser's inner CSGaitemImp::Deserialize (2.7.2.0 game+0x672430) runs on the
        //      previous character's gaitem table -> AV at 1.16.2 game+0x67141a. Reset the singleton
        //      first (own_load_reset_gaitem_singleton, the release continue_confirm uses).
        //  (b) the native deser reads the game's resident IO buffer, which on switch 2 is an m10-null
        //      level-9 shell (c30=0xa010000), so the guard never passes. Feed our on-disk slot bytes
        //      through the same native parser instead (own_load_feed_deserialize arms OWN_LOAD_GATE),
        //      latching FRESH_DESER_DONE=1 so exactly one deserialize happens per switch.
        let picked = SYSTEM_QUIT_QUICKLOAD_SELECTED_SLOT.load(Ordering::SeqCst);
        let switch_feed_case = picked < TITLE_PROFILE_SLOT_COUNT
            && gm != TITLE_OWNER_SCAN_START_ADDRESS
            && unsafe { PlayerIns::local_player_mut() }.is_err()
            && SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.load(Ordering::SeqCst) == 0;
        // The boot default save with a real live summary record and no player yet: the same feed.
        // A title-time deserialize on boot is also a known hazard (runs 2026-09-06 09:59/10:04:
        // playable, then ~2.2s after world entry `WORLD LOST: c30 0xe000000 -> 0xa010000`); the
        // deserialize belongs in-world, from `CS::MoveMapStep::DoSaveStuff`.
        let boot_feed_case = !switch_feed_case
            && gm != TITLE_OWNER_SCAN_START_ADDRESS
            && unsafe { PlayerIns::local_player_mut() }.is_err()
            && er_profile_summary_core::boot_slot_summary_real();
        let dret = if switch_feed_case {
            unsafe { own_load_reset_gaitem_singleton(base) };
            if unsafe { own_load_feed_deserialize(base, gm, picked as i32) } {
                SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.store(1, Ordering::SeqCst);
                // slot+1: ground truth for the published-vs-loaded portrait oracle.
                er_telemetry_core::counters::SYSTEM_QUIT_FRESH_DESER_DONE_SLOT
                    .store(picked + 1, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "native-fullread: DESER-path FEED of picked slot {picked} OK -- loaded map now real, gaitem reset; GUARD->COMMIT continue_confirm streams (FRESH_DESER_DONE=1, no double-feed)"
                ));
                1
            } else {
                append_autoload_debug(format_args!(
                    "native-fullread: DESER-path FEED of picked slot {picked} FAILED -- falling back to native deser"
                ));
                let deser: unsafe extern "system" fn(i32) -> i32 = unsafe {
                    std::mem::transmute(
                        match crate::gated_game_fn(DESERIALIZE_SLOT_RVA, "DESERIALIZE_SLOT_RVA") {
                            Some(address) => address,
                            None => return,
                        },
                    )
                };
                note_title_time_deser(slot, "switch-feed-fallback");
                unsafe { deser(slot) }
            }
        } else if boot_feed_case {
            // Failure (b) on boot too (run 2026-09-06 09:46:35: resident after 17 ticks, then the
            // native deser gave `c30=0xa010000 level=9`). The slot's live `CS::ProfileSummary`
            // record is real (boot container repair), so this feeds an already-decoded slot.
            unsafe { own_load_reset_gaitem_singleton(base) };
            if unsafe { own_load_feed_deserialize(base, gm, slot) } {
                append_autoload_debug(format_args!(
                    "native-fullread: DESER-path FEED of BOOT slot {slot} OK -- loaded map now real, gaitem reset; GUARD->COMMIT continue_confirm streams the character"
                ));
                1
            } else {
                append_autoload_debug(format_args!(
                    "native-fullread: DESER-path FEED of BOOT slot {slot} FAILED -- no fallback to the title-time native deser, which is documented to return an m10-null level-9 shell here; going to GUARD so the run fails visibly instead of loading a stub"
                ));
                0
            }
        } else {
            let deser: unsafe extern "system" fn(i32) -> i32 = unsafe {
                std::mem::transmute(
                    match crate::gated_game_fn(DESERIALIZE_SLOT_RVA, "DESERIALIZE_SLOT_RVA") {
                        Some(address) => address,
                        None => return,
                    },
                )
            };
            note_title_time_deser(slot, "boot-fullread");
            unsafe { deser(slot) }
        };
        // Clear the warp request the deserialize raised. `0x14067c590` ends with
        // `SetMoveMapStepBlockId(GameMan+0xc30)` and `warpRequested = true`; in-world the map move
        // consumes it, but at the title nothing does, and the ending-request evaluator's first
        // in-world call sees it (run 2026-09-06 10:38:51, at evaluator entry: `rt5d=0 warp=1 b7c=0
        // b7d=0`; `GameManIsWarpRequested()` is term 7 of nine, one true term sets `cVar10`), raising
        // `menuData+0x5e` and ending in `WORLD LOST`. The destination is `GameMan+0x14`
        // (moveMapStepBlockId), which the same deserialize sets (`0xe000000` on those runs).
        if gm != TITLE_OWNER_SCAN_START_ADDRESS {
            let warp_before = unsafe {
                er_game_base::mem::safe_read_u8(
                    gm + er_title_flow::GAME_MAN_WARP_REQUESTED_10_OFFSET,
                )
            }
            .unwrap_or(0);
            if warp_before != 0 {
                unsafe {
                    *((gm + er_title_flow::GAME_MAN_WARP_REQUESTED_10_OFFSET) as *mut u8) = 0;
                }
                append_autoload_debug(format_args!(
                    "native-fullread: cleared GameMan+0x10 warpRequested ({warp_before} -> 0) that the title-time deserialize raised -- unconsumed at the title, it is the ending-request term that tore the loaded world back to the title map"
                ));
            }
        }
        let loaded_map = read_i32(GAME_MAN_STAY_IN_MULTIPLE_AREA_BLOCK_ID_C30_OFFSET);
        let save_slot = read_i32(GAME_MAN_SAVE_SLOT_AC0_OFFSET);
        let (_fp, level, _nl) = unsafe { char_fingerprint(base) };
        append_autoload_debug(format_args!(
            "native-fullread: DESER slot={slot} ret={dret} stayInMultipleAreaBlockId=0x{loaded_map:x} saveSlot={save_slot} level={level} -> GUARD"
        ));
        timeline_event(
            "T_fullread_deser",
            n,
            format_args!("stayInMultipleAreaBlockId=0x{loaded_map:x} level={level}"),
        );
        FULLREAD_DRAIN_WAITS.store(NULL, Ordering::SeqCst);
        FULLREAD_PHASE.store(FULLREAD_PHASE_GUARD, Ordering::SeqCst);
        return;
    }

    /// A full-read exit that loaded nothing offers the save picker; otherwise the title has no path
    /// to a character. One-shot (`arm_missing_save_picker_after_boot` reports whether it armed).
    fn fullread_offer_save_picker(reason: er_save_picker_core::reason::MissingSaveReason) {
        let armed = crate::offer_missing_save_picker(reason);
        append_autoload_debug(format_args!(
            "native-fullread: armed_by_this_call={armed} -- the full read refused to load a character (reason={} fault={:?}), so the missing-save picker is offered instead of leaving the title with no way forward",
            reason.log_tag(),
            reason.fault()
        ));
    }

    if phase == FULLREAD_PHASE_GUARD {
        // The hard gate for the only save write: a real loaded map and the character fingerprint.
        let loaded_map = read_i32(GAME_MAN_STAY_IN_MULTIPLE_AREA_BLOCK_ID_C30_OFFSET);
        let (fp_real, level, name_len) = unsafe { char_fingerprint(base) };
        // `FULLREAD_C30_M10_DEFAULT` (0xa010000, `m10_01_00_00`) is what an empty-shell deserialize
        // leaves, but also the Chapel of Anticipation, where every character starts (a fresh
        // character measured 2026-09-21: `c30=0xa010000 level=10`, real name). So m10 counts as real
        // when the slot's live `CS::ProfileSummary` record is real and saved on that same map.
        // `profile_slot_fingerprint` answers `(false, -1, 0, 0)` on an unreadable record.
        let fullread_slot = native_fullread_slot();
        let (slot_is_real, slot_map, _slot_level, _slot_name_len) =
            unsafe { profile_slot_fingerprint(fullread_slot) };
        let loaded_map_is_this_slots_own_map = slot_is_real && slot_map == loaded_map;
        let loaded_map_real = loaded_map != GAME_MAN_C30_UNSET
            && (loaded_map != FULLREAD_C30_M10_DEFAULT || loaded_map_is_this_slots_own_map);
        // A concrete source (direct file, or the default user save) accepts any real level; the
        // `>= 10` floor is a heuristic for the diagnostic path only (a level-7 default save was
        // refused by it, 2026-09-06). The map and fingerprint tests stay required either way.
        let min_level = if direct_save_file_source_active() || default_user_save_source_active() {
            1
        } else {
            FULLREAD_MIN_REAL_LEVEL
        };
        let level_real = level >= min_level;
        // Do not weaken this guard. `continue_confirm` + SetState5 with no loaded character starts a
        // new game: run 2026-09-06 10:26:57 passed a summary-record-only guard and reached the
        // character-creation intro (`name="_" level=9 c30=0xa010000`), one autosave from
        // overwriting slot 0.
        let guard_pass = loaded_map_real && fp_real && level_real;
        let commit = native_fullread_commit_enabled();
        let guard_waits = FULLREAD_DRAIN_WAITS.fetch_add(WAIT_INC, Ordering::SeqCst) as u64;
        append_autoload_debug(format_args!(
            "native-fullread: GUARD waits={guard_waits} stayInMultipleAreaBlockId=0x{loaded_map:x} loaded_map_real={loaded_map_real} (slot {fullread_slot} record: real={slot_is_real} map=0x{slot_map:x}, own_map={loaded_map_is_this_slots_own_map}) fp_real={fp_real} level={level} level_real={level_real} name_len={name_len} -> guard_pass={guard_pass} commit_gate={commit}"
        ));
        if !guard_pass {
            const DIRECT_FILE_GUARD_SETTLE_TICKS: u64 = 120;
            if direct_save_file_source_active() && guard_waits < DIRECT_FILE_GUARD_SETTLE_TICKS {
                if guard_waits % FULLREAD_LOG_INTERVAL == NULL as u64 {
                    append_autoload_debug(format_args!(
                        "native-fullread: GUARD settling direct-file source waits={guard_waits}/{DIRECT_FILE_GUARD_SETTLE_TICKS} stayInMultipleAreaBlockId=0x{loaded_map:x} level={level} name_len={name_len} -- native profile/loaded-map writers can lag DESER by several frames; holding requestedSaveSlotLoadIndex and rechecking"
                    ));
                }
                return;
            }
            append_autoload_debug(format_args!(
                "native-fullread: GUARD FAIL (stayInMultipleAreaBlockId=0x{loaded_map:x} level={level}) -- NO continue_confirm, NO SetState5, NO save write -> DONE (save-safe)"
            ));
            unsafe { fullread_disarm_slot_request(gm, "guard-fail") };
            FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
            fullread_offer_save_picker(
                er_save_picker_core::reason::MissingSaveReason::FullReadGuardFailed,
            );
            return;
        }
        if !commit {
            append_autoload_debug(format_args!(
                "native-fullread: GUARD PASS (stayInMultipleAreaBlockId=0x{loaded_map:x} level={level}) but VERIFY-ONLY (commit sub-gate OFF) -- NO continue_confirm, NO SetState5 -> DONE (save-safe). Set ER_QUICKLOAD_FULLREAD_COMMIT=1 / er-quickload-fullread-commit.txt to commit."
            ));
            unsafe { fullread_disarm_slot_request(gm, "verify-only") };
            FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
            return;
        }
        // continue_confirm 0x140b0fd50(rcx=&shim{[owner]=title_owner}) (disasm): reads shim+8, takes
        // the NewGame branch only when owner+0x284 == 1, else writes owner+0xbc, calls SetState5,
        // then touches owner+0x138/+0x300. Use the live title owner; the stale GameDataMan+8 owner
        // can crash at owner+0x300.
        let owner_obj = owner;
        if owner_obj == NULL {
            append_autoload_debug(format_args!(
                "native-fullread: COMMIT ABORT -- title owner is null -> DONE (no write)"
            ));
            unsafe { fullread_disarm_slot_request(gm, "commit-abort-owner-null") };
            FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
            fullread_offer_save_picker(
                er_save_picker_core::reason::MissingSaveReason::FullReadCommitAborted,
            );
            return;
        }
        let new_game_flag =
            unsafe { *((owner_obj + TITLE_OWNER_NEW_GAME_FLAG_284_OFFSET) as *const u8) };
        const CONTINUE_CONFIRM_NEW_GAME_BRANCH_FLAG: u8 = 1;
        if new_game_flag == CONTINUE_CONFIRM_NEW_GAME_BRANCH_FLAG {
            append_autoload_debug(format_args!(
                "native-fullread: COMMIT ABORT -- owner+0x284={new_game_flag} would take continue_confirm NewGame branch -> DONE (no write)"
            ));
            unsafe { fullread_disarm_slot_request(gm, "commit-abort-new-game-flag") };
            FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
            fullread_offer_save_picker(
                er_save_picker_core::reason::MissingSaveReason::FullReadWouldStartNewGame,
            );
            return;
        }
        let shim = &raw mut OWN_STEPPER_SHIM;
        unsafe { (*shim)[OWN_STEPPER_SHIM_OWNER_IDX] = owner_obj };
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
            "native-fullread: *** COMMIT continue_confirm 0x{:x}(shim=0x{shim_ptr:x} owner=0x{owner_obj:x}) stayInMultipleAreaBlockId=0x{loaded_map:x} level={level} owner+0x284={new_game_flag} -- SetState5 (AUTOSAVES) ***",
            er_game_base::mem::game_data_addr(base, CONTINUE_CONFIRM_RVA, "CONTINUE_CONFIRM_RVA")
        ));
        timeline_event(
            "T_fullread_confirm",
            n,
            format_args!("stayInMultipleAreaBlockId=0x{loaded_map:x} level={level}"),
        );
        unsafe { confirm(shim_ptr) };
        // continue_confirm starts the native world stream but does not reliably consume
        // `GameMan::requestedSaveSlotLoadIndex` (see `fullread_disarm_slot_request`);
        // `GameMan::saveSlot` still carries the selected slot.
        unsafe { fullread_disarm_slot_request(gm, "commit-after-confirm") };
        append_autoload_debug(format_args!(
            "native-fullread: continue_confirm returned + requestedSaveSlotLoadIndex disarmed -- native pump now streams the real world (#{n}) -> DONE"
        ));
        FULLREAD_PHASE.store(FULLREAD_PHASE_DONE, Ordering::SeqCst);
    }
}
/// The slot holding the highest-level real character (lowest index on a tie), judged by
/// `profile_slot_fingerprint`, not the `profile_summary+0x8` active byte (the DLL writes that itself).
/// `OWN_STEPPER_SLOT_NONE` when none; callers must not load it (a null slot starts a new game).
pub(crate) unsafe fn best_active_slot() -> i32 {
    let mut best_slot = OWN_STEPPER_SLOT_NONE;
    let mut best_level: u32 = 0;
    let mut slot: i32 = OWN_STEPPER_SLOT_ZERO;
    while (slot as usize) < TITLE_PROFILE_SLOT_COUNT {
        let (is_real, _map, level, _name_len) = unsafe { profile_slot_fingerprint(slot) };
        if is_real && level > best_level {
            best_level = level;
            best_slot = slot;
        }
        slot += 1;
    }
    best_slot
}
/// The configured slot if it holds a real character, else `best_active_slot()`.
pub(crate) unsafe fn resolve_active_load_slot(configured: i32) -> i32 {
    if configured >= OWN_STEPPER_SLOT_ZERO && unsafe { profile_slot_fingerprint(configured).0 } {
        return configured;
    }
    unsafe { best_active_slot() }
}
pub(crate) unsafe fn requested_slot_identity(slot: i32, loaded_map: i32) -> RequestedSlotIdentity {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const BAD_I32: i32 = -1;
    const ZERO_U32: u32 = 0;
    const NAME_LEN_NONE: usize = 0;
    let mut result = RequestedSlotIdentity {
        matches: false,
        profile_summary: NULL,
        profile_map: BAD_I32,
        profile_level: ZERO_U32,
        profile_name_len: NAME_LEN_NONE,
        pgd_level: ZERO_U32,
        pgd_name_len: NAME_LEN_NONE,
    };
    if slot < OWN_STEPPER_SLOT_ZERO {
        return result;
    }
    let gdm = game_data_man_ptr_or_null();
    if gdm == NULL {
        return result;
    }
    let pgd =
        unsafe { safe_read_usize(gdm + GAME_DATA_MAN_PLAYER_GAME_DATA_08_OFFSET) }.unwrap_or(NULL);
    let profile_summary =
        unsafe { safe_read_usize(gdm + SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(NULL);
    result.profile_summary = profile_summary;
    if pgd == NULL || profile_summary == NULL {
        return result;
    }
    let rec = profile_summary_record_address(profile_summary, slot as usize);
    let profile_map = unsafe { safe_read_usize(rec + PROFILE_SUMMARY_MAP_OFFSET) }
        .map(|value| value as u32 as i32)
        .unwrap_or(BAD_I32);
    let profile_level = unsafe { safe_read_usize(rec + PROFILE_SUMMARY_LEVEL_OFFSET) }
        .map(|value| value as u32)
        .unwrap_or(ZERO_U32);
    let (profile_name, profile_name_len) = unsafe { read_utf16_name_units(rec) };
    let pgd_level = unsafe { safe_read_usize(pgd + PGD_LEVEL_68_OFFSET) }
        .map(|value| value as u32)
        .unwrap_or(ZERO_U32);
    let (pgd_name, pgd_name_len) = unsafe { read_utf16_name_units(pgd + PGD_NAME_9C_OFFSET) };
    let profile_name_empty = utf16_name_empty_like(&profile_name, profile_name_len);
    let pgd_name_empty = utf16_name_empty_like(&pgd_name, pgd_name_len);
    result.profile_map = profile_map;
    result.profile_level = profile_level;
    result.profile_name_len = profile_name_len;
    result.pgd_level = pgd_level;
    result.pgd_name_len = pgd_name_len;
    result.matches = profile_map == loaded_map
        && profile_level == pgd_level
        && profile_name_len == pgd_name_len
        && !profile_name_empty
        && !pgd_name_empty
        && utf16_names_equal(&profile_name, &pgd_name, pgd_name_len);
    result
}
pub(crate) use er_loading_portrait_core::char_fingerprint;
/// Log one `LOAD-CORRECTNESS` record at the first in-world frame: GameMan loaded map, save slot and
/// name-is-empty, plus the CS::PlayerGameData fingerprint (name, level, runes, rune memory,
/// chr_type, 8 stats), comparable field for field between a native and a DLL-driven load.
pub(crate) unsafe fn dump_load_correctness(_base: usize, frame: u64) {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const BAD_I32: i32 = -1;
    const ZERO_U16: u16 = 0;
    const ZERO_U32: u32 = 0;
    const NAME_UNKNOWN: u8 = 0xff;
    const U16_STRIDE: usize = 2;
    const U32_STRIDE: usize = 4;
    const IDX_START: usize = 0;
    const IDX_STEP: usize = 1;
    // Peak-load latch gate: a genuinely loaded character has level>=1 and a non-empty name.
    const MIN_REAL_LATCH_LEVEL: usize = 1;
    const NAME_LEN_EMPTY: usize = 0;
    let gm = game_man_ptr_or_null();
    let ri32 = |addr: usize| -> i32 {
        unsafe { safe_read_usize(addr) }
            .map(|v| v as u32 as i32)
            .unwrap_or(BAD_I32)
    };
    let ru32 = |addr: usize| -> u32 {
        unsafe { safe_read_usize(addr) }
            .map(|v| v as u32)
            .unwrap_or(ZERO_U32)
    };
    let (loaded_map, save_slot, name_empty) = if gm != NULL {
        (
            ri32(gm + GAME_MAN_STAY_IN_MULTIPLE_AREA_BLOCK_ID_C30_OFFSET),
            ri32(gm + GAME_MAN_SAVE_SLOT_AC0_OFFSET),
            unsafe { safe_read_usize(gm + GAME_MAN_NAME_IS_EMPTY_E70_OFFSET) }
                .map(|v| v as u8)
                .unwrap_or(NAME_UNKNOWN),
        )
    } else {
        (BAD_I32, BAD_I32, NAME_UNKNOWN)
    };
    // [0x144588268] (1.16.2) -> GameDataMan; PlayerGameData (the save data) = [GameDataMan + 0x08].
    let gdm = game_data_man_ptr_or_null();
    let pgd = if gdm != NULL {
        unsafe { safe_read_usize(gdm + GAME_DATA_MAN_PLAYER_GAME_DATA_08_OFFSET) }.unwrap_or(NULL)
    } else {
        NULL
    };
    if pgd == NULL {
        append_autoload_debug(format_args!(
            "LOAD-CORRECTNESS frame={frame} pgd=NULL gm_stayInMultipleAreaBlockId=0x{loaded_map:x} gm_saveSlot={save_slot} name_empty={name_empty}"
        ));
        return;
    }
    let level = ru32(pgd + PGD_LEVEL_68_OFFSET);
    let runes = ru32(pgd + PGD_RUNE_COUNT_6C_OFFSET);
    let rune_mem = ru32(pgd + PGD_RUNE_MEMORY_70_OFFSET);
    let chr_type = ru32(pgd + PGD_CHR_TYPE_98_OFFSET);
    // character_name: up to 17 UTF-16LE units, to the first NUL.
    let mut name_units = [ZERO_U16; PGD_NAME_LEN_U16];
    let mut i = IDX_START;
    while i < PGD_NAME_LEN_U16 {
        name_units[i] = unsafe { safe_read_usize(pgd + PGD_NAME_9C_OFFSET + i * U16_STRIDE) }
            .map(|v| v as u16)
            .unwrap_or(ZERO_U16);
        i += IDX_STEP;
    }
    let mut nlen = IDX_START;
    while nlen < PGD_NAME_LEN_U16 && name_units[nlen] != ZERO_U16 {
        nlen += IDX_STEP;
    }
    let name = String::from_utf16(&name_units[..nlen]).unwrap_or_default();
    let mut stats = [ZERO_U32; PGD_STAT_COUNT];
    let mut s = IDX_START;
    while s < PGD_STAT_COUNT {
        stats[s] = ru32(pgd + PGD_STAT_BASE_3C_OFFSET + s * U32_STRIDE);
        s += IDX_STEP;
    }
    append_autoload_debug(format_args!(
        "LOAD-CORRECTNESS frame={frame} gm_stayInMultipleAreaBlockId=0x{loaded_map:x} gm_saveSlot={save_slot} name_empty={name_empty} pgd=0x{pgd:x} chr_type={chr_type} name={name:?} level={level} runes={runes} rune_mem={rune_mem} stats={stats:?}"
    ));
    // Latched so a later quit-to-title, which resets the live oracle_char_* fields, cannot erase
    // the proof of this run's load. Keeps the highest-level character seen.
    if (level as usize) >= MIN_REAL_LATCH_LEVEL && nlen > NAME_LEN_EMPTY {
        LOADED_PEAK_SEEN_COUNT.fetch_add(1, Ordering::SeqCst);
        if (level as usize) >= LOADED_PEAK_LEVEL.load(Ordering::SeqCst) {
            LOADED_PEAK_LEVEL.store(level as usize, Ordering::SeqCst);
            LOADED_PEAK_C30.store(loaded_map, Ordering::SeqCst);
            LOADED_PEAK_NAME_LEN.store(nlen, Ordering::SeqCst);
            if let Ok(mut latched) = LOADED_PEAK_NAME.lock() {
                latched.clear();
                latched.push_str(&name);
            }
        }
    }
}
