use super::*;

/// Restore `GLOBAL_CSGaitem` to constructor-pristine (empty gaitemInsTable + full free-queue) at a
/// clean title before the switch reload's fresh deserialize, so char#2's deserialize does not
/// exhaust the free-queue on char#1's leaked items (the AV at live 1.16.2 0x67141a). Sweeps all
/// 0x1400 gaitemInsTable slots, calling the native per-item release
/// RemoveCSGaitemIns(gaitem, &entries[i].unindexedGaItemHandle) on each occupied one; it destructs
/// and deallocates the ins and returns index i to freeTableIdxQueue. The native world/inventory
/// teardown uses the same primitive; our lightweight return-title chain skips it.
///
/// The caller guarantees the old world is torn down (local player absent): PlayerGameData/inventory
/// hold only integer handles, which char#2's deserialize overwrites. Structural validation
/// (heap-aligned singleton, head/end within [0,0x1400)) fails closed. Returns
/// Some((released, slack_before, slack_after)) (slack = 0x13ff - free_count; healthy = 0), None if
/// it declined.
pub(crate) unsafe fn own_load_reset_gaitem_singleton(base: usize) -> Option<(u32, u32, u32)> {
    const NULL: usize = TITLE_OWNER_SCAN_START_ADDRESS;
    const RING_USABLE: u32 = (CSGAITEM_TABLE_CAPACITY as u32) - 1; // 0x13ff (one sentinel slot)
    let gaitem = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GLOBAL_CSGAITEM_SINGLETON_RVA,
            "GLOBAL_CSGAITEM_SINGLETON_RVA",
        ))
    }
    .unwrap_or(NULL);
    if gaitem == NULL || !unsafe { is_heap_aligned_ptr(gaitem) } {
        append_autoload_debug(format_args!(
            "gaitem-reset: GLOBAL_CSGaitem not resident/aligned (0x{gaitem:x}) -- declining pristine-restore (no-op)"
        ));
        return None;
    }
    let free_count = |head: u32, end: u32| -> u32 {
        // Ring distance head..end over capacity 0x1400 = number of poppable free indices.
        end.wrapping_sub(head)
            .wrapping_add(CSGAITEM_TABLE_CAPACITY as u32)
            % (CSGAITEM_TABLE_CAPACITY as u32)
    };
    let head0 =
        unsafe { safe_read_i32(gaitem + CSGAITEM_FREE_QUEUE_HEAD_OFFSET) }.unwrap_or(-1) as u32;
    let end0 =
        unsafe { safe_read_i32(gaitem + CSGAITEM_FREE_QUEUE_END_OFFSET) }.unwrap_or(-1) as u32;
    if head0 as usize >= CSGAITEM_TABLE_CAPACITY || end0 as usize >= CSGAITEM_TABLE_CAPACITY {
        append_autoload_debug(format_args!(
            "gaitem-reset: free-queue head/end out of range (head=0x{head0:x} end=0x{end0:x} cap=0x{:x}) -- singleton not the expected CSGaitemImp; declining (no-op)",
            CSGAITEM_TABLE_CAPACITY
        ));
        return None;
    }
    let slack_before = RING_USABLE.saturating_sub(free_count(head0, end0));
    let remove_ins: unsafe extern "system" fn(usize, usize) = unsafe {
        std::mem::transmute(crate::gated_game_fn(
            CSGAITEM_REMOVE_INS_RVA,
            "CSGAITEM_REMOVE_INS_RVA",
        )?)
    };
    let mut released: u32 = 0;
    for i in 0..CSGAITEM_TABLE_CAPACITY {
        let slot = gaitem + CSGAITEM_INS_TABLE_OFFSET + i * core::mem::size_of::<usize>();
        let ins = unsafe { safe_read_usize(slot) }.unwrap_or(NULL);
        if ins == NULL {
            continue;
        }
        // &entries[i].unindexedGaItemHandle -- its embedded index maps back to slot i (ctor seeds it,
        // alloc preserves it), so RemoveCSGaitemIns frees gaitemInsTable[i] and returns index i.
        let handle_ptr = gaitem + CSGAITEM_ENTRIES_OFFSET + i * CSGAITEM_ENTRY_STRIDE;
        unsafe { remove_ins(gaitem, handle_ptr) };
        released += 1;
    }
    let head1 =
        unsafe { safe_read_i32(gaitem + CSGAITEM_FREE_QUEUE_HEAD_OFFSET) }.unwrap_or(-1) as u32;
    let end1 =
        unsafe { safe_read_i32(gaitem + CSGAITEM_FREE_QUEUE_END_OFFSET) }.unwrap_or(-1) as u32;
    let slack_after = RING_USABLE.saturating_sub(free_count(head1, end1));
    SYSTEM_QUIT_GAITEM_RESET_INVOCATIONS.fetch_add(1, Ordering::SeqCst);
    SYSTEM_QUIT_GAITEM_RESET_RELEASED_COUNT.fetch_add(released as usize, Ordering::SeqCst);
    SYSTEM_QUIT_GAITEM_RESET_LAST_SLACK_BEFORE.store(slack_before as usize, Ordering::SeqCst);
    SYSTEM_QUIT_GAITEM_RESET_LAST_SLACK_AFTER.store(slack_after as usize, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "gaitem-reset: pristine-restore gaitem=0x{gaitem:x} released={released} free-queue head/end 0x{head0:x}/0x{end0:x} -> 0x{head1:x}/0x{end1:x} slack {slack_before}->{slack_after} (0=full); native RemoveCSGaitemIns 0x{:x} per occupied slot",
        er_game_base::mem::game_data_addr(base, CSGAITEM_REMOVE_INS_RVA, "CSGAITEM_REMOVE_INS_RVA")
    ));
    Some((released, slack_before, slack_after))
}

/// Synchronous picked-slot feed-deserialize for the System->Quit->Load-Profile switch, so the
/// c30/PGD the confirm streams belong to the picked slot. Same mechanism as `own_load_drive` steps
/// 1-4: read the save (after the first load the redirect has reverted, so this is the file the
/// quit-save just wrote), slice `want_slot`'s body, arm the gated 0x67c400 detour, call the native
/// parser 0x67c590(slot). True only for a real c30 and PlayerGameData fingerprint. Read-only on the
/// .sl2; the deserialize also repoints GameMan+0xac0 to `want_slot`.
pub(crate) unsafe fn own_load_feed_deserialize(base: usize, gm: usize, want_slot: i32) -> bool {
    const C30_ZERO: i32 = 0;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if gm == null || want_slot < OWN_STEPPER_SLOT_ZERO {
        append_autoload_debug(format_args!(
            "own-load-feed: rejected gm=0x{gm:x} slot={want_slot} -- need GameMan + explicit slot (no-write)"
        ));
        return false;
    }
    if own_load_save_rejection_terminal() {
        append_autoload_debug(format_args!(
            "own-load-feed: terminal save rejection already published (fingerprint=0x{:016x}) -- switch remains fail-closed without a resolver retry",
            own_load_save_rejection_fingerprint()
        ));
        return false;
    }
    let Some(sl2_bytes) = (unsafe { own_load_read_sl2_bytes(base) }) else {
        return false;
    };
    let body: &[u8] = match er_save_loader::bnd4::slot_body(&sl2_bytes, want_slot as usize) {
        Ok(b) => b,
        Err(e) => {
            append_autoload_debug(format_args!(
                "own-load-feed: slot_body(slot={want_slot}) failed: {e:?} -- ABORT (no-write)"
            ));
            return false;
        }
    };
    // Leaked so it stays valid for the detour's memcpy (one slot body per switch).
    let leaked: &'static [u8] = Box::leak(body.to_vec().into_boxed_slice());
    OWN_LOAD_BODY_PTR.store(leaked.as_ptr() as usize, Ordering::SeqCst);
    OWN_LOAD_BODY_LEN.store(leaked.len(), Ordering::SeqCst);
    // Install the STEP_RequestWait guard (pass-through until armed) before `continue_confirm` lets
    // the incoming world's RequestWait tick.
    crate::own_load::install_request_wait_guard();
    if !install_own_load_hook() {
        append_autoload_debug(format_args!(
            "own-load-feed: hook install failed -- ABORT (no-write)"
        ));
        return false;
    }
    let c30_before =
        unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }.unwrap_or(GAME_MAN_C30_UNSET);
    OWN_LOAD_GATE.store(true, Ordering::SeqCst);
    let parser: unsafe extern "system" fn(i32) -> i32 = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(DESERIALIZE_SLOT_RVA, "DESERIALIZE_SLOT_RVA") {
                Some(address) => address,
                None => return false,
            },
        )
    };
    let pret = unsafe { parser(want_slot) };
    OWN_LOAD_GATE.store(false, Ordering::SeqCst);
    let fed = OWN_LOAD_FED_BYTES.load(Ordering::SeqCst);
    let c30 =
        unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }.unwrap_or(GAME_MAN_C30_UNSET);
    let ac0 = unsafe { safe_read_i32(gm + FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET) }
        .unwrap_or(OWN_STEPPER_SLOT_NONE);
    let (fp_real, fp_level, fp_name_len) = unsafe { char_fingerprint(base) };
    let c30_real = c30 != GAME_MAN_C30_UNSET && c30 != C30_ZERO && c30 != FULLREAD_C30_M10_DEFAULT;
    let ok = c30_real && fp_real;
    if ok {
        OWN_STEPPER_MOUNT_C30.store(c30, Ordering::SeqCst);
        OWN_STEPPER_DESER_FIRED.store(OWN_STEPPER_DESER_FIRED_OK, Ordering::SeqCst);
    }
    append_autoload_debug(format_args!(
        "own-load-feed: parser 0x{:x}(slot={want_slot}) ret={pret} fed_bytes=0x{fed:x} c30 0x{c30_before:x}->0x{c30:x} c30_real={c30_real} ac0={ac0} fp_real={fp_real}(level={fp_level} name_len={fp_name_len}) ok={ok} (read-only deserialize; NO SetState5, NO save write)",
        er_game_base::mem::game_data_addr(base, DESERIALIZE_SLOT_RVA, "DESERIALIZE_SLOT_RVA")
    ));
    ok
}

pub(crate) use er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_COMMITTED;
pub(crate) use er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_DRAIN_WAITS;
/// Phase machine state for the reload FD4-IO SUBMIT/DRAIN (own_load_switch_reload_fire), persisted
/// across the caller's per-frame retries. 0=idle (do submit once), 1=drain (tick until b80==3),
/// 2=commit (fall through to feed+continue_confirm).
pub(crate) use er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_PHASE;
// The phase values live in er-telemetry-core because er-title-flow's b78 guard reads them; this file
// is the only writer.
pub(crate) use er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_COMMIT;
pub(crate) use er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_DRAIN;
pub(crate) use er_telemetry_core::counters::SWITCH_RELOAD_FD4IO_IDLE;
/// Reload drain bound, below the boot's FULLREAD_DRAIN_MAX (1200): b80 2->3 takes ~17 ticks at boot.
/// On expiry the switch commits without residency rather than hang.
const SWITCH_RELOAD_FD4IO_DRAIN_MAX: usize = 600;

/// Max frames `own_load_switch_reload_fire` holds the reload's continue_confirm for the outgoing
/// world's `_Common_Finalize`. Normally ~0 (the scoped menuData+0x5d ending-drive walks its
/// MoveMapStep 18->19->20 before the title owner appears); on expiry it falls back to the in-place
/// reload. ~15s at 60fps.
const OUTGOING_TEARDOWN_WAIT_MAX: usize = 900;

#[cfg(feature = "quit-rows")]
/// Reset the switch-reload FD4-IO phase machine so each switch re-runs submit -> drain -> commit;
/// otherwise SWITCH_RELOAD_FD4IO_COMMITTED stays 1 and the next switch never loads (run 110005).
pub(crate) fn reset_switch_reload_fd4io_phase() {
    SWITCH_RELOAD_FD4IO_PHASE.store(SWITCH_RELOAD_FD4IO_IDLE, Ordering::SeqCst);
    SWITCH_RELOAD_FD4IO_COMMITTED.store(0, Ordering::SeqCst);
    SWITCH_RELOAD_FD4IO_DRAIN_WAITS.store(0, Ordering::SeqCst);
}

#[cfg(feature = "quit-rows")]
/// Full per-switch latch reset: the FD4-IO phase machine, the outgoing-world teardown latches and the
/// WorldResWait hold latches. Both arm paths (`switch_slot_arm_programmatic` and the user
/// ProfileSelect `system_quit_arm_quickload_autoload`) must call this; a stale
/// `SWITCH_RELOAD_FD4IO_COMMITTED=1` makes the next switch emit no submit, and the b78 guard then
/// tears the world down at entering world.
pub(crate) fn reset_switch_reload_latches() {
    reset_switch_reload_fd4io_phase();
    // The reload gate detects `_Common_Finalize` as COMMON_FINALIZE_CALLS crossing this baseline.
    er_telemetry_core::counters::OUTGOING_TEARDOWN_BASELINE.store(
        er_telemetry_core::counters::COMMON_FINALIZE_CALLS.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    er_telemetry_core::counters::OUTGOING_TEARDOWN_DONE.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::OUTGOING_TEARDOWN_WAIT_TICKS.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::OUTGOING_TEARDOWN_FAILSOFT.store(0, Ordering::SeqCst);
    reset_worldreswait_hold_latches();
}

/// Submit the native full-save-read for `picked` so the FD4 IO worker pool loads it resident, as the
/// boot native-fullread submit phase does (slot_resolution.rs). On accept GameMan+0xb80=2 and the
/// drain tick advances it to resident(3).
///
/// Returns the initiator's answer: `0x67c4a0` is
/// `if (b80 == 0) { r = builder(dev, 10, flag); if (r) b80 = 2; return r; } return 0;`, so zero means
/// no request and b80 never reaches 3. The device is sampled around the call because
/// `iodev+0x18`/`+0x20` are the only operands that can refuse it
/// (`er_save_suppress::open_the_device_for_a_load`).
unsafe fn own_load_fd4io_submit(base: usize, gm: usize, picked: i32, gate: &str) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // Mark the slot occupied so the native save-load gate accepts it (idempotent, no other effect).
    let gdm = game_data_man_ptr_or_null();
    let summary = if gdm != null {
        unsafe { safe_read_usize(gdm + SLOT_MANAGER_CONTAINER_OFFSET) }.unwrap_or(null)
    } else {
        null
    };
    if summary != null {
        let mark: unsafe extern "system" fn(usize, i32) -> u8 = unsafe {
            std::mem::transmute(
                match crate::gated_game_fn(PROFILE_MARK_SLOT_USED_RVA, "PROFILE_MARK_SLOT_USED_RVA")
                {
                    Some(address) => address,
                    None => return false,
                },
            )
        };
        let _ = unsafe { mark(summary, picked) };
    }
    // Resolve our slot + submit the full read (type-0xa; sets b80=2).
    unsafe { *((gm + GAME_MAN_SLOT_SELECT_B78_OFFSET) as *mut i32) = picked };
    let set_save_slot: unsafe extern "system" fn(i32) = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(
                FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
                "FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA",
            ) {
                Some(address) => address,
                None => return false,
            },
        )
    };
    unsafe { set_save_slot(picked) };
    let submit: unsafe extern "system" fn(i32) -> i32 = unsafe {
        std::mem::transmute(
            match crate::gated_game_fn(B80_FULL_LOAD_INITIATOR_RVA, "B80_FULL_LOAD_INITIATOR_RVA") {
                Some(address) => address,
                None => return false,
            },
        )
    };
    // The argument is a flag the game always passes as 0, not the slot (set by `set_save_slot`
    // above); passing the slot refused every non-zero slot. See `B80_FULL_LOAD_SUBMIT_FLAG`.
    let device_before = er_save_suppress::sample_sl_request_slot();
    let sret = unsafe { submit(B80_FULL_LOAD_SUBMIT_FLAG) };
    let device_after = er_save_suppress::sample_sl_request_slot();
    let b80 = unsafe { safe_read_i32(gm + GAME_MAN_SAVE_STATE_B80_OFFSET) }.unwrap_or(-1);
    append_autoload_debug(format_args!(
        "reload-fd4io: SUBMIT slot={picked} submit 0x{:x} {}",
        er_game_base::mem::game_data_addr(
            base,
            B80_FULL_LOAD_INITIATOR_RVA,
            "B80_FULL_LOAD_INITIATOR_RVA"
        ),
        er_save_suppress::describe_load_submit(sret, b80, gate, device_before, device_after)
    ));
    sret != 0
}

/// One drain tick of the load we submitted: pump the b80 poll and return GameMan+0xb80 so the caller
/// can detect resident(3). Pumps only the lane we own (see `er_save_suppress::load_poll_may_run`;
/// the 2.7.2.0 0x67a810 lane tick would tick another request).
unsafe fn own_load_fd4io_drain_tick(_base: usize, gm: usize) -> i32 {
    let b80 = || unsafe { safe_read_i32(gm + GAME_MAN_SAVE_STATE_B80_OFFSET) }.unwrap_or(-1);
    if !er_save_suppress::load_poll_may_run_now() {
        return b80();
    }
    let poll: unsafe extern "system" fn(u8, u8) -> i32 = unsafe {
        std::mem::transmute(match crate::gated_game_fn(B80_POLL_RVA, "B80_POLL_RVA") {
            Some(address) => address,
            None => return b80(),
        })
    };
    let _ = unsafe { poll(FULLREAD_POLL_ARG, FULLREAD_POLL_ARG) };
    b80()
}

/// Menu-free clean-title reload of the picked slot for a System->Quit->Load-Profile switch. The
/// warm-rebuilt TitleTopDialog never reaches Loop after return-title (press-start SceneObjProxy at
/// dialog+0xb78 unbound), so the title open-menu path deadlocks. Instead: reset the gaitem singleton
/// -> feed the picked slot through the native parser (real c30 + PGD) -> latch FRESH_DESER_DONE ->
/// native continue_confirm (SetState5 streams the world). One-shot per switch. True only when it
/// fired continue_confirm; false means "not yet / could not" and the caller keeps waiting. The
/// caller must have proven the old world is torn down (player absent).
pub(crate) unsafe fn own_load_switch_reload_fire(
    base: usize,
    gm: usize,
    owner: usize,
    picked: i32,
    n: u64,
) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // (a) The title owner flickers during the warm rebuild: a bad frame returns false without
    // consuming state. The new-game flag must be clear (continue_confirm's load branch).
    if owner == null {
        return false;
    }
    let new_game_flag =
        match unsafe { safe_read_usize(owner + TITLE_OWNER_NEW_GAME_FLAG_284_OFFSET) } {
            Some(v) => v as u8,
            None => return false,
        };
    if new_game_flag != FULLREAD_OWNER_NEW_GAME_OK {
        return false;
    }
    // (a.5) Outgoing-world teardown gate: hold continue_confirm until the outgoing world's
    // `_Common_Finalize` ran (COMMON_FINALIZE_CALLS past the arm-time baseline), so the reload builds
    // a fresh world rather than loading over the live WorldChrMan/CSDistViewManager/g_GxDrawContext
    // (~5x heavier render). The menuData+0x5d ending-drive (title_tick_cover) usually finished it
    // already. On timeout, latch FAILSOFT (the in-place holds re-engage via
    // outgoing_teardown_suppresses_holds) and reload in place.
    if crate::gating::outgoing_teardown_enabled()
        && crate::gating::switch_reload_active()
        && er_telemetry_core::counters::OUTGOING_TEARDOWN_DONE.load(Ordering::SeqCst) == 0
        && er_telemetry_core::counters::OUTGOING_TEARDOWN_FAILSOFT.load(Ordering::SeqCst) == 0
    {
        let baseline =
            er_telemetry_core::counters::OUTGOING_TEARDOWN_BASELINE.load(Ordering::SeqCst);
        let calls = er_telemetry_core::counters::COMMON_FINALIZE_CALLS.load(Ordering::SeqCst);
        if calls > baseline {
            er_telemetry_core::counters::OUTGOING_TEARDOWN_DONE.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "outgoing-teardown: OBSERVED _Common_Finalize (calls={calls} > baseline={baseline}) -- OUTGOING world released; reload rebuilds FRESH (in-place holds stay disabled) (#{n})"
            ));
        } else {
            let waited = er_telemetry_core::counters::OUTGOING_TEARDOWN_WAIT_TICKS
                .fetch_add(1, Ordering::SeqCst)
                + 1;
            if waited >= OUTGOING_TEARDOWN_WAIT_MAX {
                er_telemetry_core::counters::OUTGOING_TEARDOWN_FAILSOFT.store(1, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "outgoing-teardown: FAIL-SOFT after {waited} frames without _Common_Finalize (calls={calls} baseline={baseline}) -- falling back to OLD in-place reload; the two holds re-engage (#{n})"
                ));
            } else {
                if waited == 1 || waited.is_multiple_of(120) {
                    append_autoload_debug(format_args!(
                        "outgoing-teardown: waiting for OUTGOING _Common_Finalize (calls={calls} baseline={baseline} waited={waited}/{OUTGOING_TEARDOWN_WAIT_MAX}) -- holding continue_confirm so the reload rebuilds fresh (#{n})"
                    ));
                }
                return false;
            }
        }
    }
    // (b) FD4-IO residency: submit the full read, drain until GameMan+0xb80==resident(3), then
    // feed+continue_confirm, so the world streams with its resources resident (as at boot) rather
    // than resource-less. The one-shot is claimed by SWITCH_RELOAD_FD4IO_COMMITTED.
    {
        let phase = SWITCH_RELOAD_FD4IO_PHASE.load(Ordering::SeqCst);
        if phase == SWITCH_RELOAD_FD4IO_IDLE {
            // The builder's real precondition: `saveState == 0` can coexist with a device latched by
            // a forgotten save. `open_the_device_for_a_load` reads both operands and asks the game's
            // own poll to release a drainable orphan; nothing here writes a device field.
            let gate = er_save_suppress::open_the_device_for_a_load("switch reload load submit");
            let waited = SWITCH_RELOAD_FD4IO_DRAIN_WAITS.load(Ordering::SeqCst);
            let expired = waited >= SWITCH_RELOAD_FD4IO_DRAIN_MAX;
            if !gate.admits() && !expired {
                let w = SWITCH_RELOAD_FD4IO_DRAIN_WAITS.fetch_add(1, Ordering::SeqCst) + 1;
                if w == 1 || w.is_multiple_of(120) {
                    append_autoload_debug(format_args!(
                        "reload-fd4io: SUBMIT held at the gate ({w}/{SWITCH_RELOAD_FD4IO_DRAIN_MAX}) -- {}",
                        gate.describe()
                    ));
                }
                return false;
            }
            if SWITCH_RELOAD_FD4IO_PHASE
                .compare_exchange(
                    SWITCH_RELOAD_FD4IO_IDLE,
                    SWITCH_RELOAD_FD4IO_DRAIN,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                SWITCH_RELOAD_FD4IO_DRAIN_WAITS.store(0, Ordering::SeqCst);
                let accepted = unsafe {
                    own_load_fd4io_submit(
                        base,
                        gm,
                        picked,
                        er_save_suppress::load_gate_outcome_label(gate.outcome),
                    )
                };
                if !accepted {
                    // Un-arm the unsatisfiable drain: retry from idle while budget remains (the poll
                    // reports "in flight" until the SL worker finishes, 177ms measured), else commit
                    // fail-soft. b78 + set_save_slot are already written, so the warp target is armed.
                    let next = if expired {
                        append_autoload_debug(format_args!(
                            "reload-fd4io: SUBMIT refused after the full {waited}-frame gate budget -- COMMIT without FD4-IO residency (the DRAIN timeout's fail-soft, reached without the empty wait); {}",
                            gate.describe()
                        ));
                        SWITCH_RELOAD_FD4IO_COMMIT
                    } else {
                        SWITCH_RELOAD_FD4IO_IDLE
                    };
                    SWITCH_RELOAD_FD4IO_PHASE.store(next, Ordering::SeqCst);
                    SWITCH_RELOAD_FD4IO_DRAIN_WAITS.store(waited + 1, Ordering::SeqCst);
                }
            }
            if SWITCH_RELOAD_FD4IO_PHASE.load(Ordering::SeqCst) != SWITCH_RELOAD_FD4IO_COMMIT {
                return false;
            }
        }
        if phase == SWITCH_RELOAD_FD4IO_DRAIN {
            let b80 = unsafe { own_load_fd4io_drain_tick(base, gm) };
            let w = SWITCH_RELOAD_FD4IO_DRAIN_WAITS.fetch_add(1, Ordering::SeqCst);
            let resident = b80 == FULLREAD_B80_RESIDENT;
            if resident || w >= SWITCH_RELOAD_FD4IO_DRAIN_MAX {
                // Keep GameMan+0xb78 (= picked slot) armed through SetState5/MoveMap finalize: it is
                // the warp target MoveMapStep finalize case 8 consumes before advancing mms18, and
                // without it STEP_MoveMap self-loops at 18 with warp=1. On this path b78 is cleared by
                // system_quit_inworld_load_skip_hook (system_quit_repro_guards.rs), which hooks
                // 0x67c590 (== DESERIALIZE_SLOT_RVA, called by own_load_feed_deserialize). The
                // er-title-flow b78 guard's window closes once FRESH_DESER_DONE=1 below.
                append_autoload_debug(format_args!(
                    "reload-fd4io: DRAIN done b80={b80} waits={w} resident={resident}{} -> COMMIT (feed+continue_confirm); b78 kept armed (warp target) through finalize",
                    if resident {
                        ""
                    } else {
                        " (TIMEOUT -- committing without residency, fail-soft to old behavior)"
                    }
                ));
                SWITCH_RELOAD_FD4IO_PHASE.store(SWITCH_RELOAD_FD4IO_COMMIT, Ordering::SeqCst);
            } else {
                return false;
            }
        }
        // Commit exactly once.
        if SWITCH_RELOAD_FD4IO_COMMITTED
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
    }
    // (c) Defuse the CSGaitemImp free-queue exhaustion AV (see `own_load_reset_gaitem_singleton`).
    let _ = unsafe { own_load_reset_gaitem_singleton(base) };
    // (d) Feed the picked slot through the native parser (real c30 + PGD fingerprint).
    if !unsafe { own_load_feed_deserialize(base, gm, picked) } {
        append_autoload_debug(format_args!(
            "own-load-switch-reload: feed-deserialize of picked slot {picked} FAILED -- NOT firing continue_confirm; switch fails closed (one-shot claimed, no re-attempt)"
        ));
        return false;
    }
    // (e) The continue_confirm hook reads FRESH_DESER_DONE==1 to take the forward->SetState5 path
    // and to prevent a double feed.
    SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE.store(1, Ordering::SeqCst);
    // Which slot's deserialize completed (slot+1), for the portrait oracle: `GameMan.save_slot`
    // (ac0) is also written by `set_save_slot` and the game's selector.
    er_telemetry_core::counters::SYSTEM_QUIT_FRESH_DESER_DONE_SLOT
        .store((picked + 1) as usize, Ordering::SeqCst);
    // (f) Fire the guarded continue_confirm (own_load_continue_fire re-checks c30_real && fp_real &&
    // owner+0x284==0 before the save-writing SetState5).
    let c30 =
        unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }.unwrap_or(GAME_MAN_C30_UNSET);
    let c30_real = c30 != GAME_MAN_C30_UNSET && c30 != 0 && c30 != FULLREAD_C30_M10_DEFAULT;
    let (fp_real, fp_level, _nl) = unsafe { char_fingerprint(base) };
    append_autoload_debug(format_args!(
        "own-load-switch-reload: picked slot {picked} mounted (c30=0x{c30:x} c30_real={c30_real} fp_real={fp_real} level={fp_level}); firing native continue_confirm owner=0x{owner:x} (hook forwards -> SetState5 streams + performs switch cleanup) presses=0 (#{n})"
    ));
    // Arm the STEP_WorldResWait settle hold at the SetState5/continue point (no-op without the opt-in
    // marker or outside an in-world switch).
    arm_worldreswait_hold();
    // Retire our own return-title request (`menuData+0x5d`, written 1 by the switch arm so the
    // outgoing MoveMapStep child walks 18 -> Cleanup -> Finish). It is process-global
    // (`GLOBAL_CSMenuMan->menuData`), so left set it passes to the incoming child (run
    // br-20260905-024539-2daf: `ENDCOND[... md5d=1 md5e=1]`, child walks to `state=20 field25=9`,
    // `InGameStep+0xd8` drains 1 -> 2 -> 0, and `STEP_GameStepWait`, with no stay-in-6 branch for
    // d8 == 0 and `GameMan+0xb7c`/`+0xb7d` clear in the 1.16.2 decompile, does
    // `SetMapId(0xff,0xff,0xff,0xff)` + `SetState(2 BeginLogo)`: a black screen). Cleared here, the
    // last instant it refers only to the outgoing world, whose teardown it already drove.
    if let Some(menu_data) = unsafe { resolve_menu_data(base) } {
        let previous =
            unsafe { safe_read_u8(menu_data + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) }
                .unwrap_or(0);
        if previous != 0 {
            unsafe {
                *((menu_data + CS_MENU_DATA_RETURN_TITLE_REQUEST_5D_OFFSET) as *mut u8) = 0;
            }
            let cleared = er_telemetry_core::counters::SWITCH_RETURN_TITLE_REQUEST_RETIRED_COUNT
                .fetch_add(1, Ordering::SeqCst)
                + 1;
            append_autoload_debug(format_args!(
                "own-load-switch-reload: retired our own return-title request menuData+0x5d {previous}->0 #{cleared} before the incoming world is created -- it was served by the OUTGOING teardown, and leaving it set makes the incoming child walk 18->20, drain InGameStep+0xd8, and hit the STEP_GameStepWait teardown (the black screen)"
            ));
        }
    }
    // Arm the session-end guard before the incoming world ticks: with the map already mounted, the
    // first `STEP_RequestWait` tick can see `requestCode == 2` (see `request_wait_guard`).
    crate::own_load::arm_request_wait_guard_for_switch();
    unsafe { own_load_continue_fire(base, owner, c30, c30_real, fp_real, fp_level, n) };
    // Retire the warp our deserialize armed: `DESERIALIZE_SLOT_RVA` (0x14067c590; 1.16.2
    // `FUN_14067b290`) ends with `SetMoveMapStepBlockId(GameMan+0xc30)`, `initialAreaEntityId = 0`,
    // `warpRequested = true`. Natively that warp is the load; here `own_load_continue_fire` already
    // made the transition, so it is a surplus second map move (run br-20260905-212504-9b8d: warp
    // armed +57581ms, world up ~+57.9s, warp executes +66141ms, requestwait-tick #2 d8=2 at
    // +67031ms ends the session). The boot load never arms it.
    if c30_real {
        let gm = crate::constants::game_man_ptr_or_null();
        if gm > TITLE_OWNER_SCAN_START_ADDRESS {
            let previous =
                unsafe { safe_read_u8(gm + GAME_MAN_WARP_REQUESTED_10_OFFSET) }.unwrap_or(0);
            if previous != 0 {
                unsafe {
                    *((gm + GAME_MAN_WARP_REQUESTED_10_OFFSET) as *mut u8) = 0;
                }
                append_autoload_debug(format_args!(
                    "own-load-switch-reload: retired the warp our own deserialize armed (GameMan+0x10 {previous}->0) -- continue_confirm has already performed this transition, and leaving it set fires a SECOND map move ~8.5s later whose completion re-enters STEP_RequestWait at d8=2 and ends the session"
                ));
            }
        }
    }
    // Re-arm the switch's one-shot teardown gates (request_count, chain_submit_count,
    // final_functor_call_count) so a second switch works (run br-20260905-212926-4ed9: switch #2 armed
    // and did nothing with all three still spent). The re-arm in `system_quit_continue_confirm_hook`
    // never runs here: `system_quit_inworld_load_skip_hook` on 0x67c590 sets the phase idle during
    // our feed, so the confirm is classified non-switch (`continue_confirm_fresh_deser_count` 0 in
    // all 40 runs in ~/.cache/er-me3-runs). After the commit, not at arm: an arm-time reset is
    // re-consumed by the teardown still in flight (2026-07-02 bisect).
    #[cfg(feature = "quit-rows")]
    unsafe {
        crate::system_quit_rearm_switch_for_next_load("own-load-switch-reload-commit")
    };
    true
}

/// `GLOBAL_CSMenuMan->menuData`, or `None` on any fault-tolerant read failure. Pure reads.
unsafe fn resolve_menu_data(base: usize) -> Option<usize> {
    unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            CS_MENU_MAN_GLOBAL_RVA,
            "CS_MENU_MAN_GLOBAL_RVA",
        ))
    }
    .filter(|&m| m > 0x10000)
    .and_then(|m| unsafe { safe_read_usize(m + CS_MENU_MAN_MENU_DATA_OFFSET) })
    .filter(|&d| d > 0x10000)
}

/// Resolve `mss = GameDataMan->menuSystemSaveLoad = *(*(base + GAME_DATA_MAN_GLOBAL_RVA) +
/// GAME_DATA_MAN_MENU_SAVELOAD_60_OFFSET)` (static-verified: `GetMenuSystemSaveLoad`, 1.16.2
/// 0x140256360, is exactly `GLOBAL_GameDataMan->menuSystemSaveLoad`). `None` on any read failure.
pub(crate) unsafe fn resolve_menu_system_save_load(base: usize) -> Option<usize> {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let gdm = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GAME_DATA_MAN_GLOBAL_RVA,
            "GAME_DATA_MAN_GLOBAL_RVA",
        ))
    }
    .filter(|&v| v != null && v != 0)?;
    unsafe { safe_read_usize(gdm + GAME_DATA_MAN_MENU_SAVELOAD_60_OFFSET) }
        .filter(|&v| v != null && v != 0)
}

/// The "engine filled enough to drive our own load" gate, unlike `game_man_instance_resolved`, which
/// is true from BootPhase4. True iff the live TitleTopDialog's TitleFlowContext `*(dialog+0xa38)` is
/// a plausible heap pointer (before construction it reads as garbage like 0x8080808080808080, which
/// the LoadGame job's first `Run` dereferences: a ~25s AV at the bare title) and the regulation
/// manager exists.
pub(crate) unsafe fn loadgame_build_ctx_ready(base: usize) -> bool {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // The same dialog (owner+0xe0, vtable-gated) and ctx `own_load_pump_fire` builds with.
    let owner = TITLE_OWNER_PTR.load(Ordering::SeqCst);
    if owner == null || owner == 0 {
        return false;
    }
    let dialog = unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }.unwrap_or(0);
    if dialog == 0 {
        return false;
    }
    let dialog_vt = unsafe { safe_read_usize(dialog) }.unwrap_or(0);
    if dialog_vt
        != er_game_base::mem::game_data_addr(
            base,
            TITLE_TOP_DIALOG_VTABLE_RVA,
            "TITLE_TOP_DIALOG_VTABLE_RVA",
        )
    {
        return false;
    }
    let ctx = unsafe { safe_read_usize(dialog + DIALOG_OWNER_CTX_A38_OFFSET) }.unwrap_or(0);
    if !(ctx > OWNER_CTX_MIN_PLAUSIBLE_PTR && ctx < OWNER_CTX_MAX_PLAUSIBLE_PTR) {
        return false;
    }
    // Native (1.16.1 dump) `FUN_14082d090` checks this singleton before comparing regulation versions.
    let regulation_manager = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GLOBAL_CS_REGULATION_MANAGER_RVA,
            "GLOBAL_CS_REGULATION_MANAGER_RVA",
        ))
    }
    .unwrap_or(0);
    regulation_manager != 0 && regulation_manager != null
}
