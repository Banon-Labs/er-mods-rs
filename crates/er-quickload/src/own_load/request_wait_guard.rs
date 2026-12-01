//! `CS::InGameStep::STEP_RequestWait` guard -- the one place a loaded world's session is ended.
//!
//! A System->Quit switch that loads a foreign save mounts and streams the world, then ~10 s later is
//! torn back to the title map (`WORLD LOST #2`, run br-20260905-194101-bd9d).
//!
//! From the named 1.16.2 decompile of `STEP_RequestWait` (1.16.2 0x140aecc10, 2.7.2.0 0x140aee3e0;
//! `FUN_` names are 1.16.2 addresses), the step dispatches on `InGameStep+0xd8` (`requestCode`):
//!
//! ```text
//!   d8 == 0 -> fade + loadingScreenData.field_0x11 = 1, stay in this step
//!   d8 == 1 -> fade + FUN_14067a320(mode) + FUN_140aed270(this, 4)   <- ADVANCES out of RequestWait
//!   d8 == 2 -> field_0x6b0 = 1, field_0x11 = 1,
//!              if (CSMenuMan+0x798 != 0) return;                      <- NowLoading job alive: stay
//!              *(u32*)(this + 0xd8) = 0;                              <- ELSE END THE SESSION
//! ```
//!
//! `STEP_GameStepWait` then reads `d8 == 0` with `GameMan+0xb7c`/`+0xb7d` clear and does
//! `SetMapId(0xff,0xff,0xff,0xff)` + `SetState(2 BeginLogo)`: the black screen. Nothing else in the
//! image stores 0 into `+0xd8`.
//!
//! A healthy load leaves through the `d8 == 1` arm (run br-20260917-150910-3f60: the boot load ticks
//! this step twice, `d8=0` then `d8=1`). The switch mounts the map before `continue_confirm`, so all
//! 22 of its ticks in that run read `d8=2`: the loading bar stays at `frame=1/500` (`FUN_14067a320`,
//! which sets `loadingScreenData +0xc = 0`, `+0x10 = 1`, `+0x8 = mode`, lives only in the advance arm)
//! and the world is torn down. The stale 2 is static fact: `C7 ?? D8 00 00 00 02 00 00 00` matches
//! four times in the image, once in the `InGameStep` family, at `STEP_MoveMap_Update+0x1f6`
//! (0x140aec916), which stores 2 once `FUN_140eb5530(childStep)` reports the move finished.
//!
//! The guard: on entry with `d8 == 2`, a null NowLoading job and a real mounted map, restore
//! `GameMan+0x14` from `GameMan+0xc30` if it reads 0xffffffff, then rewrite d8 to 1, so the original
//! takes its own `d8 == 1` arm. The destination matters: without it `STEP_WorldResWait` waited on
//! block ff/ff/ff/ff (run br-20260905-211954-d2a7). `FUN_14067b290`, the slot deserialize, ends with
//! `SetMoveMapStepBlockId(GameMan+0xc30)`. `FUN_140aed270(this, n)` writes `n` to `InGameStep+0x4c`
//! and range-checks `+0x48` (`移動先ステップ未定義` when out of range). No game function is called or
//! skipped.
//!
//! A per-switch budget (`MAX_CORRECTIONS`) bounds it: once spent, the native store runs and the game
//! returns to the title, so a world that is not coming cannot become a hang.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::{game_module_base, safe_read_i32, safe_read_usize};
use crate::constants::{
    CS_MENU_MAN_GLOBAL_RVA, CSMENUMAN_NOWLOADING_JOB_798_OFFSET, INGAMESTEP_REQUEST_CODE_D8_OFFSET,
    STEP_REQUEST_WAIT_RVA, game_man_ptr_or_null,
};
use crate::mh::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook};
use crate::telemetry::append_autoload_debug;

/// The `requestCode` whose arm clears `+0xd8`.
const REQUEST_CODE_SESSION_END: i32 = 2;

/// The arm that leaves the step: fade, `0x14067b620(mode)` (1.16.2 `FUN_14067a320`) to start the
/// loading bar, then `0x140aeea40(this, 4)` (1.16.2 `FUN_140aed270`).
const REQUEST_CODE_ADVANCE: i32 = 1;

/// `GameMan+0x14` after `STEP_MoveMap_Init` copied it into the MoveMapStep and cleared it.
const MOVEMAP_BLOCK_ID_UNSET: i32 = -1;

/// Conversions allowed per switch; one suffices when it works.
const MAX_CORRECTIONS: usize = 4;

/// The title/new-game default map id: no real world mounted, so the guard leaves a session end alone.
const C30_M10_DEFAULT: i32 = 0xa01_0000;

/// Cap on entry logging.
const MAX_ENTRY_LOGS: usize = 24;

static HOOK_INSTALLED: AtomicUsize = AtomicUsize::new(0);
static ORIG: AtomicUsize = AtomicUsize::new(0);
static ENTRY_LOGS: AtomicUsize = AtomicUsize::new(0);
static TICK_LOGS: AtomicUsize = AtomicUsize::new(0);
static CORRECTIONS_MADE: AtomicUsize = AtomicUsize::new(0);
static MOVEMAP_INIT_REPORTS: AtomicUsize = AtomicUsize::new(0);

/// `GameMan.moveMapStepBlockId` (Ghidra offset 20). `STEP_MoveMap_Init` copies it into the
/// MoveMapStep's `mapId` and then writes 0xffffffff back over it.
const GAME_MAN_MOVEMAP_STEP_BLOCK_ID_14_OFFSET: usize = 0x14;

/// Cap on init reports (a map move happens on every warp, grace rest and death).
const MAX_INIT_REPORTS: usize = 32;

/// Reset the per-switch log and correction budgets, at the `continue_confirm` commit just before
/// the incoming world's `RequestWait` can tick.
pub(crate) fn arm_request_wait_guard_for_switch() {
    ENTRY_LOGS.store(0, Ordering::SeqCst);
    TICK_LOGS.store(0, Ordering::SeqCst);
    CORRECTIONS_MADE.store(0, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "requestwait-observer: armed for this switch -- every STEP_RequestWait tick is logged with its d8, and a stale session-end on a real world is converted to the advance arm (budget {MAX_CORRECTIONS})"
    ));
}

/// `CSMenuMan+0x798` -- the NowLoading MenuJob. `STEP_RequestWait` returns early while it is non-null,
/// so a non-null read means the native code will not end the session this tick.
fn nowloading_job() -> usize {
    let Ok(base) = game_module_base() else {
        return 0;
    };
    unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            CS_MENU_MAN_GLOBAL_RVA,
            "CS_MENU_MAN_GLOBAL_RVA",
        ))
    }
    .filter(|&m| m > 0x10000)
    .and_then(|m| unsafe { safe_read_usize(m + CSMENUMAN_NOWLOADING_JOB_798_OFFSET) })
    .unwrap_or(0)
}

/// `GameMan+0xc30` -- the mounted map id, or the m10 default when no world is up.
fn mounted_map_id() -> i32 {
    let gm = game_man_ptr_or_null();
    if gm <= 0x10000 {
        return C30_M10_DEFAULT;
    }
    unsafe { safe_read_i32(gm + er_title_flow::GAME_MAN_SAVED_MAP_C30_OFFSET) }
        .unwrap_or(C30_M10_DEFAULT)
}

/// `GameMan+0x14` (`moveMapStepBlockId`) -- the destination `STEP_MoveMap_Init` copies into the
/// MoveMapStep's `mapId` and then clears behind itself.
fn movemap_step_block_id() -> i32 {
    let gm = game_man_ptr_or_null();
    if gm <= 0x10000 {
        return MOVEMAP_BLOCK_ID_UNSET;
    }
    unsafe { safe_read_i32(gm + GAME_MAN_MOVEMAP_STEP_BLOCK_ID_14_OFFSET) }
        .unwrap_or(MOVEMAP_BLOCK_ID_UNSET)
}

/// Put a destination back into `GameMan+0x14`, the way the slot deserialize's own trailing
/// `SetMoveMapStepBlockId(GameMan+0xc30)` does. Returns whether the write landed.
fn set_movemap_step_block_id(block: i32) -> bool {
    let gm = game_man_ptr_or_null();
    if gm <= 0x10000 {
        return false;
    }
    unsafe {
        er_game_base::mem::safe_write_i32(gm + GAME_MAN_MOVEMAP_STEP_BLOCK_ID_14_OFFSET, block)
    }
}

unsafe extern "system" fn step_request_wait_hook(in_game_step: usize) {
    let d8 =
        unsafe { safe_read_i32(in_game_step + INGAMESTEP_REQUEST_CODE_D8_OFFSET) }.unwrap_or(-1);
    // Log every tick, not only d8 == 2: whether the step is ever ticked at d8 == 1 is the divergence.
    let ticks = TICK_LOGS.fetch_add(1, Ordering::SeqCst);
    if ticks < MAX_ENTRY_LOGS {
        append_autoload_debug(format_args!(
            "requestwait-tick #{}: d8={d8} ({}) -- d8==1 advances out of this step, d8==2 ends the session once the NowLoading job is gone",
            ticks + 1,
            match d8 {
                0 => "fade, stay in step",
                1 => "ADVANCE to step 4",
                2 => "session-end arm",
                _ => "other",
            }
        ));
    }
    if d8 == REQUEST_CODE_SESSION_END {
        let nowloading = nowloading_job();
        let c30 = mounted_map_id();
        let world_is_real = c30 != C30_M10_DEFAULT && c30 != 0 && c30 != -1;
        let logs = ENTRY_LOGS.fetch_add(1, Ordering::SeqCst);
        if logs < MAX_ENTRY_LOGS {
            append_autoload_debug(format_args!(
                "requestwait-observer: STEP_RequestWait tick d8=2 (the session-end arm) nowloading798=0x{nowloading:x} c30=0x{c30:x} world_is_real={world_is_real} -- the native code clears InGameStep+0xd8 here iff nowloading798 == 0"
            ));
        }
        if nowloading == 0 && world_is_real {
            // Destination first: the `d8 == 1` arm advances into a step that reads `GameMan+0x14`.
            let n = CORRECTIONS_MADE.fetch_add(1, Ordering::SeqCst) + 1;
            if n > MAX_CORRECTIONS {
                if n == MAX_CORRECTIONS + 1 {
                    append_autoload_debug(format_args!(
                        "requestwait-guard: conversion budget spent after {MAX_CORRECTIONS} -- letting the native store of 0 into InGameStep+0xd8 run. The world goes back to the title exactly as it did before this guard existed; suppressing the teardown forever would trade a black screen for a hang"
                    ));
                }
            } else {
                let block_before = movemap_step_block_id();
                let restored =
                    block_before == MOVEMAP_BLOCK_ID_UNSET && set_movemap_step_block_id(c30);
                let wrote = unsafe {
                    er_game_base::mem::safe_write_i32(
                        in_game_step + INGAMESTEP_REQUEST_CODE_D8_OFFSET,
                        REQUEST_CODE_ADVANCE,
                    )
                };
                append_autoload_debug(format_args!(
                    "requestwait-guard: CONVERTED session-end #{n} -- InGameStep+0xd8 2 -> 1 (wrote={wrote}) on a real world (c30=0x{c30:x}) whose NowLoading job is gone. The original now takes its d8==1 arm: 0x14067b620 (1.16.2 FUN_14067a320) starts the loading bar (loadingScreenData +0xc=0 +0x10=1 +0x8=mode) and 0x140aeea40(this,4) (1.16.2 FUN_140aed270) advances out of this step. GameMan+0x14 read 0x{block_before:x}, restored={restored} from GameMan+0xc30=0x{c30:x} -- without a destination the move that step starts waits on block ff/ff/ff/ff forever"
                ));
            }
        }
    }
    let orig = ORIG.load(Ordering::SeqCst);
    if orig == 0 {
        return;
    }
    let orig: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(orig) };
    unsafe { orig(in_game_step) }
}

/// Install the detour. Idempotent, and harmless until `arm_request_wait_guard_for_switch` gives it a budget.
pub(crate) fn install_request_wait_guard() -> bool {
    if HOOK_INSTALLED.load(Ordering::SeqCst) != 0 {
        return true;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "requestwait-guard: MH_Initialize failed: {status:?}"
            ));
            return false;
        }
    }
    let Ok(addr) = er_game_base::mem::game_rva_for_hook(STEP_REQUEST_WAIT_RVA as u32) else {
        append_autoload_debug(format_args!(
            "requestwait-guard: failed to resolve STEP_RequestWait rva 0x{STEP_REQUEST_WAIT_RVA:x}"
        ));
        return false;
    };
    match unsafe { MhHook::new(addr as *mut c_void, step_request_wait_hook as *mut c_void) } {
        Ok(hook) => {
            ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "requestwait-guard: queue_enable failed: {status:?}"
                ));
                return false;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    HOOK_INSTALLED.store(1, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "requestwait-guard: hooked STEP_RequestWait at 0x{addr:x} (the 2.7.2.0 entry). Pass-through until a switch arms it"
                    ));
                    true
                }
                status => {
                    append_autoload_debug(format_args!(
                        "requestwait-guard: MH_ApplyQueued failed: {status:?}"
                    ));
                    false
                }
            }
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "requestwait-guard: MhHook::new failed: {status:?}"
            ));
            false
        }
    }
}

/// Log `GameMan+0x14` (moveMapStepBlockId) at `STEP_MoveMap_Init` entry -- the value that init is
/// about to copy into the MoveMapStep's `mapId` (+0xdc) and then clear.
///
/// Read-only: the slot deserialize `FUN_14067b290` (1.16.2 0x14067b290, driven by
/// `own_load_feed_deserialize`) ends with `SetMoveMapStepBlockId(GameMan+0xc30)` and
/// `warpRequested = true`, so the native flow sets this field itself. Stalled run
/// br-20260905-201903-c409: MoveMapStep+0xdc was 0xffffffff.
pub(crate) fn report_destination_block_at_init() {
    let hits = MOVEMAP_INIT_REPORTS.fetch_add(1, Ordering::SeqCst) + 1;
    if hits > MAX_INIT_REPORTS {
        return;
    }
    let gm = game_man_ptr_or_null();
    let block = if gm > 0x10000 {
        unsafe { safe_read_i32(gm + GAME_MAN_MOVEMAP_STEP_BLOCK_ID_14_OFFSET) }.unwrap_or(-1)
    } else {
        -1
    };
    let saved = if gm > 0x10000 {
        unsafe { safe_read_i32(gm + er_title_flow::GAME_MAN_SAVED_MAP_C30_OFFSET) }.unwrap_or(-1)
    } else {
        -1
    };
    append_autoload_debug(format_args!(
        "movemap-init-block #{hits}: GameMan+0x14 (moveMapStepBlockId) = 0x{block:x}, GameMan+0xc30 (the save's map) = 0x{saved:x} -- this init copies +0x14 into MoveMapStep+0xdc and then clears it. 0xffffffff here means the load has no destination and STEP_WorldResWait will wait forever"
    ));
}
