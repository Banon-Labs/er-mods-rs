use super::*;

pub(crate) fn install_system_quit_continue_confirm_hook() {
    if SYSTEM_QUIT_CONTINUE_CONFIRM_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "system-quit-quickload: MH_Initialize for continue_confirm guard failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(CONTINUE_CONFIRM_RVA as u32) else {
        append_autoload_debug(format_args!(
            "system-quit-quickload: failed to resolve continue_confirm rva 0x{CONTINUE_CONFIRM_RVA:x}"
        ));
        return;
    };
    // Through the union: er-reload-trace also observes this address (0xb0fd50) via the
    // `er_effects_union_register_2720` export, and with bare MinHooks whichever installed first would
    // silently drop the other. The hook is a 4-arg UnionFn whose orig call takes the trampoline or
    // the next chained handler.
    let handler: crate::mh::UnionFn = unsafe {
        std::mem::transmute::<*mut c_void, crate::mh::UnionFn>(
            system_quit_continue_confirm_hook as *mut c_void,
        )
    };
    match unsafe {
        crate::mh::register_union_hook(addr, handler, &SYSTEM_QUIT_CONTINUE_CONFIRM_ORIG)
    } {
        Ok(()) => {
            SYSTEM_QUIT_CONTINUE_CONFIRM_INSTALLED.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "system-quit-quickload: UNIONED title Continue confirm 0x{addr:x}; active switch drives a fresh picked-slot deserialize before SetState5 (fail-closed); chains with any companion trace observer"
            ));
        }
        Err(status) => append_autoload_debug(format_args!(
            "system-quit-quickload: union register continue_confirm guard failed: {status:?}"
        )),
    }
}

/// Read-only trace on `EzChildStepBase::RequestFinish` (`EZ_CHILD_STEP_REQUEST_FINISH_RVA`). The
/// quit-to-title teardown ends the MoveMapStep session through it, and the post-switch reload bounce
/// is the same call on the fresh MoveMapStep child. Logs which InGameStep child wrapper is finished
/// and the first game-image caller RVA.
pub(crate) unsafe extern "system" fn system_quit_child_finish_request_hook(wrapper: usize) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let n = SYSTEM_QUIT_CHILD_FINISH_TRACE_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= 64 {
            let mut owner = TITLE_OWNER_PTR.load(Ordering::SeqCst);
            if owner == TITLE_OWNER_SCAN_START_ADDRESS {
                owner = TITLE_SETSTATE_TRACE_LAST_OWNER.load(Ordering::SeqCst);
            }
            let ig = if owner != TITLE_OWNER_SCAN_START_ADDRESS {
                unsafe { safe_read_usize(owner + TITLE_STEP_IN_GAME_STEP_2E8_OFFSET) }.unwrap_or(0)
            } else {
                0
            };
            let kind = if ig != 0 && wrapper == ig + IN_GAME_STEP_MOVE_MAP_WRAPPER_E0_OFFSET {
                "MOVEMAP-CHILD"
            } else if ig != 0 && wrapper == ig + IN_GAME_STEP_STAY_WRAPPER_B8_OFFSET {
                "stay-child"
            } else {
                "other"
            };
            let child =
                unsafe { safe_read_usize(wrapper + EZ_CHILD_STEP_STEPPER_OFFSET) }.unwrap_or(0);
            let caller_rva = crate::crashlog::trace_first_game_caller_rva();
            append_autoload_debug(format_args!(
                "child-finish-request #{n}: kind={kind} wrapper=0x{wrapper:x} child=0x{child:x} ig=0x{ig:x} caller_rva=0x{caller_rva:x}"
            ));
        }
    }));
    let orig = SYSTEM_QUIT_CHILD_FINISH_TRACE_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return;
    }
    let original: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(orig) };
    unsafe { original(wrapper) }
}

pub(crate) fn install_system_quit_child_finish_trace_hook() {
    if SYSTEM_QUIT_CHILD_FINISH_TRACE_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "child-finish-request: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(EZ_CHILD_STEP_REQUEST_FINISH_RVA) else {
        append_autoload_debug(format_args!(
            "child-finish-request: failed to resolve rva 0x{EZ_CHILD_STEP_REQUEST_FINISH_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            system_quit_child_finish_request_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            SYSTEM_QUIT_CHILD_FINISH_TRACE_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "child-finish-request: queue_enable failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    SYSTEM_QUIT_CHILD_FINISH_TRACE_INSTALLED.store(1, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "child-finish-request: hooked EzChildStepBase::RequestFinish 0x{addr:x} -- read-only teardown-requester trace armed"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "child-finish-request: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "child-finish-request: MhHook::new failed: {status:?}"
        )),
    }
}

/// One-shot epoch latch for the `cvar10-warp-clear` log line below.
pub(crate) use er_telemetry_core::counters::TESTNET_FF_FIRED_EPOCH;

/// Lifetime of the load2 `warpRequested` clear, as a per-epoch phase.
///
/// The clear at the bottom of [`maybe_force_finish_stuck_testnet_step`] zeroes `GameMan+0x10` every
/// frame of a map move so `cVar10` stays 0 and a warm reload keeps load1's fin=0 movable window,
/// treating a set `warpRequested` as return-to-title residue. `GameMan+0x10` is what
/// `SetCallForWarp(true)` sets and the only live input to the `cVar10` the advancer (0x140afbeb0;
/// 1.16.2 `FUN_140afa6d0`) gates case 0 on, so an unending clear blocks every later warp, ordinary
/// fast travel included (measured 2026-08-04: `warps_issued: 3, warps_arrived: 1`, the arrival in
/// epoch 0). Its only release, `CAN_MOVE_CONFIRMED`, is set only when the input-harness DLL is
/// loaded. The phases: window seen, then disarmed; once disarmed a set `warpRequested` is a
/// deliberate warp and is left alone.
mod warp_clear_phase {
    use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

    pub(super) const PRE_WINDOW: u8 = 0;
    pub(super) const WINDOW_SEEN: u8 = 1;
    pub(super) const DISARMED: u8 = 2;

    pub(super) static EPOCH: AtomicUsize = AtomicUsize::new(usize::MAX);
    pub(super) static PHASE: AtomicU8 = AtomicU8::new(PRE_WINDOW);

    /// Re-arm on a new load epoch, then report the current phase.
    pub(super) fn phase_for(epoch: usize) -> u8 {
        if EPOCH.swap(epoch, Ordering::SeqCst) != epoch {
            PHASE.store(PRE_WINDOW, Ordering::SeqCst);
        }
        PHASE.load(Ordering::SeqCst)
    }
}

/// True once this epoch's load window has been seen and the world load has since latched done, i.e. the
/// movable-window preservation has served its purpose and must not touch `GameMan+0x10` again.
fn warp_clear_is_disarmed_for_epoch(epoch: usize) -> bool {
    warp_clear_phase::phase_for(epoch) == warp_clear_phase::DISARMED
}

/// Record that this epoch's pre-finalize load window is live (the clear is about to run in it).
fn warp_clear_note_window_entered(epoch: usize) {
    if warp_clear_phase::phase_for(epoch) == warp_clear_phase::PRE_WINDOW {
        warp_clear_phase::PHASE.store(warp_clear_phase::WINDOW_SEEN, Ordering::SeqCst);
    }
}

/// This epoch's world clock is live after its window was seen -> disarm the clear for the epoch.
///
/// "The load finished" (`requestCode` leaving 1) never happens: the park this clear maintains is
/// `mms_step=18, fin12a=0, requestCode=1`, held indefinitely (run product-invasion-warp-20260804-1440,
/// 3.4 minutes). `BOOT_VIEW_EPOCH_WORLD_LIVE` is reachable: the world clock advances only while the
/// world sim steps.
///
/// Releasing `GameMan+0x10` lets `cVar10` reach 1: case 0 fades to black and sets
/// `field25_0x12a = 5`, 5/6 walk to 7, and case 7 advances only when `!ShouldSave() &&
/// !FUN_140679370()` (1.16.2), i.e. `GameMan+0xb72` and `+0xb73` clear. In epoch 1 both stayed set
/// (`gm-snap: save_requested=true ... b73=1`) while epoch 0 drained in 24-55ms, and case 8 is the only
/// `SetCallForWarp(false)`, so the release needs the case-7 satisfier in
/// [`maybe_force_finish_stuck_testnet_step`] (`case7_gate_clear_at_release` in
/// `scripts/er-launch-gate.py`).
///
/// `warp_clear_note_window_entered` and this function run on the same frame, so WINDOW_SEEN adds no
/// temporal separation: if `BOOT_VIEW_EPOCH_WORLD_LIVE` is already set when the window opens, the
/// clear never writes. The captured run reloaded to a character with less play time, so the latch
/// could not misfire early; the reverse order (+176s, past the 1000ms threshold) is untested.
#[allow(
    dead_code,
    reason = "withheld until the case-7 satisfier lands; see the doc comment"
)]
fn warp_clear_note_world_live(epoch: usize) {
    if warp_clear_phase::phase_for(epoch) != warp_clear_phase::WINDOW_SEEN {
        return;
    }
    if crate::constants::BOOT_VIEW_EPOCH_WORLD_LIVE.load(Ordering::SeqCst) != epoch {
        return;
    }
    warp_clear_phase::PHASE.store(warp_clear_phase::DISARMED, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "cvar10-warp-clear: DISARMED for epoch {epoch} -- this load's window was seen and the world clock is now live, so GameMan+0x10 is left alone from here (a later warpRequested is a deliberate warp, not return-title residue)"
    ));
}

/// Reload-epoch finalize helpers: the case-7 save-drain satisfier and the load2 `warpRequested`
/// clear. Called per-frame from `tick_before_player_lookup`; a no-op on the boot epoch.
///
/// Despite the name, this must never finish `CS::TestNetStep`: that is the in-world network step (it
/// owns SosSignMan, BloodstainMan and WanderGhostMan and runs the PartyMemberInfo and joining-player
/// updates) and runs for the whole map stay. Read statically out of 2.7.2.0:
///
/// - `MoveMapStep::STEP_InitAnim` 0x140af92f0 constructs it (ctor 0x140b07600) and registers it
///   into `MoveMapStep+0x108` through `EzChildStepBase::RegisterStepTask` 0x140eb8b00. Its state
///   table (written at 0x1400a47e0) has two entries, 0 = `STEP_Update` 0x140b08780 and
///   1 = `STEP_Finish` 0x140b08770, and the base constructor starts it at state 0.
///   Nothing has to "start" it.
/// - It leaves `STEP_Update` only when its `+0xb4` finish flag is set: the tail of `STEP_Update`
///   (0x140b09049) then bumps `+0x4c` to 1, and `STEP_Finish` writes -1. `+0xb4` is written only by
///   `CSSetFinishHelper<TestNetStep>` 0x140afb560, which only
///   `EzChildStepBase::RequestFinish` 0x140eb8ad0 calls.
/// - The game's one call of that on `MoveMapStep+0x108` is case 8 of the finalize advancer
///   0x140afbeb0 (`FUN_140afa6d0` in 1.16.2; call at 0x140afcde2) -- the map-leave teardown.
/// - `InGameStep::STEP_MoveMap_Update` 0x140aedef0 returns every frame until the
///   MoveMapStep finishes and only then writes requestCode (`InGameStep+0xd8`) = 2. So
///   `requestCode == 1, mms == 18, fin == 0` is the ordinary in-world state, not a stall.
///
/// Finishing the step there leaves it at state -1 for the session: summon signs invisible, sign
/// joins never completing. `oracle_testnet_step_current_state` records the step's state.
pub(crate) unsafe fn maybe_force_finish_stuck_testnet_step() {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let epoch = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
    // The boot load has no reload residue to clear and no reload-time save drain to satisfy.
    if epoch == 0 {
        return;
    }
    let mut owner = TITLE_OWNER_PTR.load(Ordering::SeqCst);
    if owner == null {
        owner = TITLE_SETSTATE_TRACE_LAST_OWNER.load(Ordering::SeqCst);
    }
    let ig = if owner != null {
        unsafe { safe_read_usize(owner + TITLE_STEP_IN_GAME_STEP_2E8_OFFSET) }
            .filter(|v| *v >= 0x10000)
    } else {
        None
    };
    // requestCode is 1 for the whole map stay. Falls back to the oracle's value: the title-owner
    // scan can be stale while write_oracle has already resolved the live MoveMapStep.
    let request_code = ig
        .map(|ig| unsafe { safe_read_i32(ig + IN_GAME_STEP_REQUEST_CODE_D8_OFFSET) }.unwrap_or(-1))
        .unwrap_or_else(|| SWITCH_ORACLE_REQUEST_CODE.load(Ordering::SeqCst));
    if request_code != 1 {
        return;
    }
    let mms_from_ingame = ig.and_then(|ig| {
        unsafe { safe_read_usize(ig + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) }.filter(|v| *v >= 0x10000)
    });
    let mms_from_oracle = ORACLE_RELIABLE_MMS_PTR.load(Ordering::SeqCst);
    let mms = mms_from_ingame.or_else(|| (mms_from_oracle >= 0x10000).then_some(mms_from_oracle));
    let Some(mms) = mms else {
        return;
    };
    // The load2 softlock parks at MoveMapStep+0x12a == 7 (save/remo-drain wait): the advancer's
    // (0x140afbeb0; 1.16.1 dump FUN_140afa7c0) 7->8 gate (FUN_14067a170 && !ShouldSave &&
    // !FUN_140679460 && FUN_140a9ceb0(CSRemo)) never passes for a warm reload, which has not played.
    let fin = unsafe { safe_read_u8(mms + MOVEMAPSTEP_FINALIZE_SUBSTATE_12A_OFFSET) }
        .map(i32::from)
        .unwrap_or(-1);
    let mms_state = unsafe { safe_read_i32(mms + MOVEMAPSTEP_STATE_48_RE_OFFSET) }.unwrap_or(-1);
    // Case-7 save-drain satisfier (gate decompiled from 1.16.2 FUN_140afa6d0, 2026-07-21). The
    // finalize walk (fin 5->9) runs after the fin=0 movable window and exits loading mode; held at
    // fin=0, load2/load3 stay in loading mode at a flat 20fps. Gate 7->8 = saveState==0 &&
    // !ShouldSave() && !ngp && CSRemo drained, and on a warm reload `GameMan+0xb72` and `+0xb73` stay
    // set (the finalize's own RequestSave(false) autosave is suppressed there). Clearing them lets
    // the game run 7->8->9 natively; a forced field25 write tore the world down.
    //
    // Reachable in product through `world_live_for_epoch`: `CAN_MOVE_CONFIRMED` is set only with
    // the input-harness DLL loaded, and gated on it alone an ordinary fast travel on epoch 1 hung at
    // fin12a=7 (2026-08-05). Only for fin 1..=7: at fin=0 there is nothing to unblock and clearing
    // would suppress a legitimate autosave. Per frame, because `case 0` re-sets both flags every pass
    // via `SaveRequest_Profile(false)`.
    let move_proven_for_reload = crate::constants::CAN_MOVE_CONFIRMED.load(Ordering::SeqCst)
        && crate::constants::MOVE_PROBE_EPOCH.load(Ordering::SeqCst) == epoch;
    let world_live_for_epoch =
        crate::constants::BOOT_VIEW_EPOCH_WORLD_LIVE.load(Ordering::SeqCst) == epoch;
    let finalize_walk_underway = (1..=7).contains(&fin);
    if (move_proven_for_reload || (world_live_for_epoch && finalize_walk_underway))
        && (13..=18).contains(&mms_state)
    {
        if let Ok(gm) = unsafe { eldenring::cs::GameMan::instance() } {
            let gm_addr = gm as *const _ as usize;
            let ss = core::mem::offset_of!(eldenring::cs::GameMan, save_state);
            let sr = core::mem::offset_of!(eldenring::cs::GameMan, save_requested);
            let companion = crate::constants::GAME_MAN_SAVE_REQUEST_COMPANION_B73_OFFSET;
            if unsafe { safe_read_u8(gm_addr + ss) }.unwrap_or(0) != 0 {
                unsafe { *((gm_addr + ss) as *mut u8) = 0 };
            }
            if unsafe { safe_read_u8(gm_addr + sr) }.unwrap_or(0) != 0 {
                unsafe { *((gm_addr + sr) as *mut u8) = 0 };
            }
            if unsafe { safe_read_u8(gm_addr + companion) }.unwrap_or(0) != 0 {
                unsafe { *((gm_addr + companion) as *mut u8) = 0 };
            }
            static SATISFY_LOG_EPOCH: core::sync::atomic::AtomicUsize =
                core::sync::atomic::AtomicUsize::new(usize::MAX);
            if SATISFY_LOG_EPOCH.swap(epoch, Ordering::SeqCst) != epoch {
                append_autoload_debug(format_args!(
                    "case7-savedrain-satisfy: epoch {epoch} move_proven={move_proven_for_reload} world_live={world_live_for_epoch} mms={mms_state} fin={fin} -> cleared saveState+saveRequested(0xb72)+companion(0xb73) so the finalize completes 7->8->9 natively (this is what unblocks ordinary fast travel on epoch>=1)"
                ));
            }
        }
        return;
    }
    if warp_clear_is_disarmed_for_epoch(epoch) {
        return;
    }
    // Movable-window preservation: the advancer (1.16.1 dump FUN_140afa7c0) case 0 returns while
    // the ending-request `cVar10` is 0, so load1 stays at fin=0 (movable; can_move ramps to 60
    // frames). On load2 the return-title residue `warpRequested` (GameMan+0x10) makes cVar10=1, the
    // finalize runs early (fin 5->7) and the character freezes. So warpRequested is cleared every
    // frame of mms 13..=18 (character loaded, warp consumed), before case 0 at mms=18. Epoch 0 is
    // never touched.
    if !(13..=18).contains(&mms_state) || fin >= 5 {
        return;
    }
    warp_clear_note_window_entered(epoch);
    // The park is the steady state, so the disarm is decided on this frame, before the write. It
    // depends on the case-7 satisfier above running on the same `world_live_for_epoch`
    // (`case7_gate_clear_at_release` in `scripts/er-launch-gate.py`).
    warp_clear_note_world_live(epoch);
    if warp_clear_is_disarmed_for_epoch(epoch) {
        return;
    }
    // Never write saveState here. saveState == 1 means the native save lane owns the SL device
    // mid-write; clearing it disarms `DoSaveStuff`'s `IsSaveState1` arm and every later save is
    // declined. A hardware write watchpoint on `GameMan+0xb80` (run `wedge-watchpoint-20260831-q`,
    // `scripts/er-winedbg-watchpoint.py`) caught the game's `movl $1,0xb80(%rcx)` (0x14067ced4 on
    // 2.7.2.0, 0x14067ca24 on 1.17) followed 113-226 ms later by an `er_quickload.dll` store of 0.
    // `+0xb80` is not an input to `cVar10` (assigned in `FUN_140afa6d0` from
    // `menuData->field_0x5d`, `GameMan+0x10`, `+0xb7c`, `+0xb7d`, `FUN_140e62aa0() == 8` and the
    // bot/pad/session bools). A/B on `scripts/run-samechar-3x-threedll.sh`: declines 1 -> 0, load2
    // bar step 1 -> 500. A load that needs the device idle waits for the native drain (~100-250 ms).
    if let Ok(gm) = unsafe { eldenring::cs::GameMan::instance() } {
        let gm_addr = gm as *const _ as usize;
        let warp_off = crate::constants::GAME_MAN_WARP_REQUESTED_10_OFFSET;
        let warp = unsafe { safe_read_u8(gm_addr + warp_off) }.unwrap_or(0);
        if warp != 0 {
            unsafe { *((gm_addr + warp_off) as *mut u8) = 0 };
            if TESTNET_FF_FIRED_EPOCH.swap(epoch, Ordering::SeqCst) != epoch {
                append_autoload_debug(format_args!(
                    "cvar10-warp-clear: load2 epoch {epoch} mms={mms_state} fin={fin} warpRequested was set -> cleared GameMan+0x10 to hold cVar10=0 (fin=0 movable window like load1)"
                ));
            }
        }
    }
}

pub(crate) unsafe extern "system" fn system_quit_profile_load_job_run_hook(
    job: usize,
    result: usize,
    fd4_time: usize,
    d: usize,
) -> usize {
    let orig = SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        append_autoload_debug(format_args!(
            "system-quit-dup: ProfileLoadDialog load-job trampoline unset for job=0x{job:x} -- fail-closed result=0x{result:x}"
        ));
        if result > TITLE_OWNER_SCAN_START_ADDRESS && unsafe { safe_read_usize(result) }.is_some() {
            unsafe {
                *(result as *mut i32) = MENU_JOB_STATE_SUCCESS;
                *((result + 4) as *mut i32) = 0;
            }
        }
        return result;
    }
    let original: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    let profile_window = SYSTEM_QUIT_PROFILE_SELECT_WINDOW.load(Ordering::SeqCst);
    let list = unsafe { safe_read_usize(job + 0x50) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    let profile_id = unsafe { safe_read_i32(job + 0x58) }.unwrap_or(-1);
    let context_arg =
        unsafe { safe_read_usize(job + 0x60) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_JOB.store(job, Ordering::SeqCst);
    SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_LIST.store(list, Ordering::SeqCst);
    SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_PROFILE_ID.store(profile_id as usize, Ordering::SeqCst);
    SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_LAST_CONTEXT_ARG.store(context_arg, Ordering::SeqCst);
    // Block any ProfileLoad job while our in-world ProfileSelect is up (System windows hidden, our
    // window present): the only load job that runs then is our flow's. A `list == profile_window +
    // 0x50` match missed once and the in-world deserialize crashed in GetGaitemIns->GetGaitemHandle
    // (2.7.2.0 0x6723c0). `list` is kept for telemetry.
    let _ = list;
    let system_quit_profile_active =
        profile_window != 0 && SYSTEM_QUIT_REAL_WINDOWS_HIDDEN.load(Ordering::SeqCst) != 0;
    if !system_quit_profile_active {
        return unsafe { original(job, result, fd4_time, d) };
    }

    SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_BLOCK_COUNT.fetch_add(1, Ordering::SeqCst);
    unsafe { system_quit_arm_quickload_autoload(profile_id, "ProfileSelectLoadJobRun") };
    if result > TITLE_OWNER_SCAN_START_ADDRESS && unsafe { safe_read_usize(result) }.is_some() {
        unsafe {
            // Success(2): the load-job is the second link of the native chain (msgbox -> loadjob ->
            // confirm-lambda, 1.16.1 dump FUN_1409a4ee0), and Failed(3) aborts it so ProfileSelect
            // never closes (verified 2026-07-01). No load is committed here: the saveState/b80=2 arm
            // is RequestLoadSlot (1.16.1 dump FUN_14067b2f0), neutralized during the switch.
            *(result as *mut i32) = MENU_JOB_STATE_SUCCESS;
            *((result + 4) as *mut i32) = 0;
        }
    }
    if SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_FIRED.load(Ordering::SeqCst) == 0 {
        match game_rva(SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_RVA) {
            Ok(close_addr) => {
                let close_fn: unsafe extern "system" fn(usize) =
                    unsafe { std::mem::transmute(close_addr) };
                unsafe { close_fn(profile_window) };
                SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_FIRED.store(1, Ordering::SeqCst);
                SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_COUNT.fetch_add(1, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "system-quit-dup: ProfileSelect load-job Run native-closed ProfileSelect directly after save-safe block window=0x{profile_window:x} close=0x{close_addr:x}; does not depend on a later confirm-lambda callback"
                ));
            }
            Err(_) => append_autoload_debug(format_args!(
                "system-quit-dup: ProfileSelect load-job Run close skipped -- failed to resolve close rva 0x{SYSTEM_QUIT_PROFILESELECT_NATIVE_CLOSE_RVA:x}"
            )),
        }
    }
    if let Ok(base) = game_module_base()
        && fd4_time > TITLE_OWNER_SCAN_START_ADDRESS
        && unsafe { safe_read_usize(fd4_time) }.is_some()
    {
        // Never store `game_data_addr`'s off-build 0 as a vptr.
        let vftable = er_game_base::mem::game_data_addr(
            base,
            FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA,
            "FD4_TIME_TEMPLATE_FLOAT_VFTABLE_RVA",
        );
        if vftable != TITLE_OWNER_SCAN_START_ADDRESS {
            unsafe { *(fd4_time as *mut usize) = vftable };
        }
    }
    append_autoload_debug(format_args!(
        "system-quit-dup: ProfileSelect load-job Run BLOCKED save-safe job=0x{job:x} result=0x{result:x} list=0x{list:x} profile_id={profile_id} context_arg=0x{context_arg:x}; returning Success after direct native-close (in-world saveState=2 arm is blocked at RequestLoadSlot); no captured LoadJob is retained or replayed"
    ));
    result
}

pub(crate) fn install_system_quit_profile_load_activate_hook() {
    let Ok(addr) = game_rva_for_hook(SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-dup: failed to resolve ProfileLoadDialog activation rva 0x{SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_RVA:x}"
        ));
        return;
    };
    mh_install_hook_once(
        &SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_INSTALLED,
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_NOT_INSTALLED,
        SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_INSTALLED_YES,
        addr,
        system_quit_profile_load_activate_hook as *mut c_void,
        &SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_ORIG,
        "ProfileLoadDialog activation",
    );
}

pub(crate) fn install_system_quit_profile_load_confirmed_hook() {
    let Ok(addr) = game_rva_for_hook(SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-dup: failed to resolve ProfileLoadDialog confirmed-load rva 0x{SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_RVA:x}"
        ));
        return;
    };
    mh_install_hook_once(
        &SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_INSTALLED,
        SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_NOT_INSTALLED,
        SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_INSTALLED_YES,
        addr,
        system_quit_profile_load_confirmed_hook as *mut c_void,
        &SYSTEM_QUIT_PROFILE_LOAD_CONFIRMED_ORIG,
        "ProfileLoadDialog confirmed-load",
    );
}

pub(crate) fn install_system_quit_profile_load_job_run_hook() {
    let Ok(addr) = game_rva_for_hook(SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_RVA) else {
        append_autoload_debug(format_args!(
            "system-quit-dup: failed to resolve ProfileLoadDialog load-job Run rva 0x{SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_RVA:x}"
        ));
        return;
    };
    mh_install_hook_once(
        &SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_INSTALLED,
        SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_NOT_INSTALLED,
        SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_INSTALLED_YES,
        addr,
        system_quit_profile_load_job_run_hook as *mut c_void,
        &SYSTEM_QUIT_PROFILE_LOAD_JOB_RUN_ORIG,
        "ProfileLoadDialog load-job Run",
    );
}
