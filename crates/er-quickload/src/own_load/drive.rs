use std::{
    ffi::c_void,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::mh::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook};
use fromsoftware_shared::FromStatic;

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{crashlog::*, ffi::*, hooks::*, telemetry::*};

use super::*;

// ===== save-safe verify-only own-load buffer-feed probe ===============
//
// Mechanism (static-validated 2026-06-22 on 1.16.2; 2.7.2.0 addresses below): hook the FSM-gated
// save read 0x67c400(rcx=out_buf, edx=size). While the one-shot gate `OWN_LOAD_GATE` is set, memcpy
// our sliced plaintext BND4 slot body (`er_save_loader::bnd4::slot_body`) into out_buf for
// min(edx, body.len()) bytes and return al=1; otherwise call the original. Then call the native
// parser 0x67c590(slot) unchanged: it allocs the buffer, invokes our hooked 0x67c400, and runs the
// real parse (c30 write 0x67d070 + stream deserialize + char-apply). The gate is required:
// 0x67c400 has 4 callers including the native menu loader. Verify is read-back only:
// GameMan+0xc30 (map id) + the PlayerGameData fingerprint. No SetState5, no autosave.

/// FSM-gated save read 0x67c400(rcx=out_buf, edx=size) -> al. The leaf read helper our parser
/// 0x67c590 invokes (and the native menu loader -- hence the mandatory gate). 2.7.2.0 rva.
const GATED_SAVE_READ_RVA: usize = 0x67c400;

/// One-shot gate: true only for the single 0x67c590(slot) call we make from `own_load_drive`; every
/// other read passes straight through.
pub(super) static OWN_LOAD_GATE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Trampoline to the original 0x67c400 (set on hook install).
static GATED_SAVE_READ_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub(crate) use er_telemetry_core::counters::OWN_LOAD_BODY_LEN;
/// The sliced plaintext slot body the hook feeds: a leaked `&'static [u8]`, exposed to the detour
/// as (ptr, len) atomics so the game-thread detour reads it lock-free. Set before arming the gate.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_BODY_PTR;
/// Count of bytes the gated hook fed into the engine buffer on the latched call (verify telemetry).
pub(crate) use er_telemetry_core::counters::OWN_LOAD_FED_BYTES;
/// One-shot install guard for the 0x67c400 detour.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_HOOK_INSTALLED;

/// Destination handed to the pass-through consumer call in [`run_native_load_consumer`].
///
/// The consumer (1.16.2 `FUN_140e6e380`) copies `min(dest_size, content_size)` bytes and then calls
/// the release (`SL_RELEASE_REQUEST_RVA`, 0x140e72760; 1.16.2 `FUN_140e6f200`) unconditionally, so
/// the destination size does not matter; the payload is discarded. Sized to stay on the stack.
const CONSUMER_SCRATCH_BYTES: usize = 64;

/// Run the original `0x67c400` against a scratch destination, purely for the device side
/// effect the feed would otherwise swallow, and measure what it did to the shared job slot.
///
/// `0x67c400` is the consumer of a completed load and the only unconditional caller of the device's
/// request teardown (1.16.2 call tree):
///
/// ```text
///   FUN_14067b100(out, size)              gate: saveState == 3 && GameMan+0xdf0 == 0
///     -> FUN_140e6e380(iodev, out, size)  gate: +0x18 && +0x20
///                                               && FUN_14240a180(job) == 0
///                                               && FUN_14240a1f0(job) == 0x14
///          memcpy(out, content, n)
///          FUN_140e6f200(iodev)           <-- releases +0x10/+0x18/+0x20/+0x28
/// ```
///
/// The load side never releases itself: `FUN_140e6e080` case 0x14 with a zero `param_2` (the shape
/// of the b80 poll `0x67a480(0, 0)`) returns 0 having called nothing, and that return drives
/// `GameMan+0xb80` to resident(3). So a completed load still holds `iodev+0x18`/`+0x20` until this
/// call runs, and the submit builders gate on `iodev+0x10 == 0 && iodev+0x20 == 0`: swallowing it
/// blocked every later save
/// (`oracle_save_dispatch_last_decline_reason = "load-job-latched-0x18+0x20"`).
///
/// It cannot race a live load: the game's own guard decides, on its own thread, releasing only when
/// `FUN_14240a1f0(job) == 0x14` (complete) and `FUN_14240a180(job) == 0` (success). The outcome is
/// measured and published either way.
///
/// The scratch destination keeps the engine buffer holding only our bytes.
unsafe fn run_native_load_consumer(origin: &str) {
    let orig = GATED_SAVE_READ_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        // The install order rules this out; the stranded-request oracle would report it.
        return;
    }
    let before = er_save_suppress::sample_sl_request_slot();
    let mut scratch = [0_u8; CONSUMER_SCRATCH_BYTES];
    let consumer: unsafe extern "system" fn(usize, u32) -> u8 =
        unsafe { std::mem::transmute(orig) };
    let consumed =
        unsafe { consumer(scratch.as_mut_ptr() as usize, CONSUMER_SCRATCH_BYTES as u32) };
    let after = er_save_suppress::sample_sl_request_slot();
    let outcome = er_save_suppress::note_load_consumer(before, after, origin, true);
    if outcome == er_save_suppress::LOAD_CONSUMER_RELEASED {
        // Report only this instant's device state: a save can still be orphaned onto the device
        // later by a separate mechanism (2026-08-31).
        append_autoload_debug(format_args!(
            "own-load: native load consumer 0x67c400 ran before the feed (ret={consumed}) and \
             RELEASED this load's iodev job. Device AT THIS INSTANT: {}. This says nothing \
             about later saves: the save side is orphaned by a separate mechanism, and \
             `oracle_save_orphan_detections` / `oracle_save_dispatch_declines` are what report \
             it",
            er_save_suppress::describe_slot(after)
        ));
    }
}

/// Gated detour for 0x67c400. While `OWN_LOAD_GATE` is set, runs the original against a
/// scratch destination so the native load consumer performs its device teardown, then copies
/// our sliced plaintext slot body into the engine-allocated out_buf (`rcx`) for
/// `min(size, body.len())` bytes and returns al=1 -- the engine parses our bytes while the
/// device is left in the state the native read would have left it. Otherwise it is a pure
/// pass-through to the original (the native menu loader's reads are never disturbed).
pub(crate) unsafe extern "system" fn gated_save_read_hook(out_buf: usize, size: u32) -> u8 {
    const FEED_SUCCESS_RET: u8 = 1;
    if OWN_LOAD_GATE.load(Ordering::SeqCst) {
        let body_ptr = OWN_LOAD_BODY_PTR.load(Ordering::SeqCst);
        let body_len = OWN_LOAD_BODY_LEN.load(Ordering::SeqCst);
        if out_buf != TITLE_OWNER_SCAN_START_ADDRESS && body_ptr != 0 && body_len != 0 {
            // Pay the substituted call's device release first, where the native body would.
            unsafe { run_native_load_consumer("own-load 0x67c400 feed") };
            // The engine's requested size (edx), not an assumed 0x280000.
            let n = core::cmp::min(size as usize, body_len);
            unsafe {
                std::ptr::copy_nonoverlapping(body_ptr as *const u8, out_buf as *mut u8, n);
            }
            OWN_LOAD_FED_BYTES.store(n, Ordering::SeqCst);
            return FEED_SUCCESS_RET;
        }
    }
    let orig = GATED_SAVE_READ_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return FEED_SUCCESS_RET;
    }
    let orig: unsafe extern "system" fn(usize, u32) -> u8 = unsafe { std::mem::transmute(orig) };
    unsafe { orig(out_buf, size) }
}

/// Install the gated 0x67c400 detour. Idempotent; a pure pass-through until the gate is armed.
pub(crate) fn install_own_load_hook() -> bool {
    if OWN_LOAD_HOOK_INSTALLED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC {
        return true;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!("own-load: MH_Initialize failed: {status:?}"));
            return false;
        }
    }
    let Ok(read_addr) = game_rva_for_hook(GATED_SAVE_READ_RVA as u32) else {
        append_autoload_debug(format_args!(
            "own-load: failed to resolve 0x{GATED_SAVE_READ_RVA:x} rva"
        ));
        return false;
    };
    match unsafe {
        MhHook::new(
            read_addr as *mut c_void,
            gated_save_read_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            GATED_SAVE_READ_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!("own-load: queue_enable failed: {status:?}"));
                return false;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    OWN_LOAD_HOOK_INSTALLED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "own-load: hooked 0x{read_addr:x} (GATED feed of sliced .sl2 body; pass-through until armed)"
                    ));
                    true
                }
                status => {
                    append_autoload_debug(format_args!(
                        "own-load: MH_ApplyQueued failed: {status:?}"
                    ));
                    false
                }
            }
        }
        Err(status) => {
            append_autoload_debug(format_args!("own-load: MhHook::new failed: {status:?}"));
            false
        }
    }
}

// ===== WorldBlockRes::Update diagnostic detour
//
// Why a map block never reaches loadstate phase 0xa on the menu-free own-load path.
// `WorldBlockRes::Update` (2.7.2.0 0x140615b70) is the per-block phase state machine (switch on
// [this+0x35]); 9->0xa fires only when the FD4 file-load completion gate [this+0x2f] != 0. It is
// ticked per block per frame by the FieldArea/WorldAreaRes block-update loop (FUN_14062f840 /
// FUN_14063a930). The detour only reads and counts (~33 blocks per frame, so no per-call log).
//
// Reading: wbr_update_calls == 0 across the stall => the update loop is not ticking.
//          calls > 0, max_phase < 0xa, any_gate_set = false => the FD4 file-load never completes.

/// `CS::WorldBlockRes::Update` real entry (2.7.2.0 rva via `WORLDBLOCKRES_UPDATE_RE_RVA`).
const WORLDBLOCKRES_UPDATE_RVA: usize = WORLDBLOCKRES_UPDATE_RE_RVA;
/// Phase byte the switch dispatches on: `this+0x35` (9 -> 0xa is the residency transition).
const WBR_PHASE_35_OFFSET: usize = 0x35;
/// FD4 file-load completion gate: `this+0x2f` (recomputed each tick; !=0 lets phase 9 advance to 0xa).
const WBR_GATE_2F_OFFSET: usize = 0x2f;

/// Max phase byte ([this+0x35]) seen across all observed calls. <0xa across the stall == the block's
/// resource-stream never reached residency.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_WBR_MAX_PHASE;
/// Total calls to `WorldBlockRes::Update` observed via the detour (per-block-per-frame; 0 == the
/// FieldArea update loop never ticked our block on this path).
pub(crate) use er_telemetry_core::counters::OWN_LOAD_WBR_UPDATE_CALLS;
/// Whether any observed block had its FD4 completion gate ([this+0x2f]) set non-zero. false across the
/// stall == the FD4 file-load never completed for any block (the IO/CSFile gap).
pub(crate) static OWN_LOAD_WBR_ANY_GATE_SET: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// FD4FileCap pointers already dispatched `AddDefaultFileLoadProcess` for:
/// `AppendFileLoadProcessor` does not early-out on an already-present processor.
#[allow(dead_code)] // Retained: One-shot guard for the m28 dispatch lever; kept with the AppendFileLoadProcessor finding its doc records.
static OWN_LOAD_M28_DISPATCHED_CAPS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Trampoline to the original `WorldBlockRes::Update` (set on hook install).
static WBR_UPDATE_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
/// Cap-layout diagnostic: when the engine's own WBR `this` is at the stuck phase 2, dump its
/// candidate cap fields read-only. Throttled (the hook fires ~500k times).
pub(crate) use er_telemetry_core::counters::WBR_PHASE2_DIAG_CALLS;
const WBR_PHASE2_DIAG_MAX: usize = 24;
const WBR_STUCK_PHASE: u8 = 2;
/// One-shot install guard for the `WorldBlockRes::Update` diagnostic detour.
pub(crate) use er_telemetry_core::counters::WBR_UPDATE_HOOK_INSTALLED;

/// Read one byte off the receiver the engine is currently running a method on.
///
/// `safe_read_u8` is a `ReadProcessMemory` syscall per byte. `this` arrived in `rcx` as the receiver
/// of the call in progress, and the original dereferences it unconditionally, so a direct read costs
/// nothing in safety (one 245s session: 1,613,163 `oracle_own_load_wbr_update_calls`, two reads
/// each).
///
/// # Safety
///
/// `addr` must lie inside a live object. Callers pass `this + <field offset>` after checking `this`
/// is non-null; a garbage `this` faults here exactly as it would inside the original.
unsafe fn read_live_u8(addr: usize) -> u8 {
    unsafe { (addr as *const u8).read_volatile() }
}

/// `__fastcall WorldBlockRes::Update(this)` diagnostic detour (`rcx` = WorldBlockRes*). Reads
/// [this+0x35] (phase) and [this+0x2f] (gate) into atomics, writes nothing into `this`, and returns
/// the original's value unchanged (safe for a void or value return).
pub(crate) unsafe extern "system" fn wbr_update_hook(this: usize) -> usize {
    // Relaxed: nothing orders against this counter, and it runs ~1.6 million times a session.
    OWN_LOAD_WBR_UPDATE_CALLS.fetch_add(1, Ordering::Relaxed);
    if this != TITLE_OWNER_SCAN_START_ADDRESS {
        {
            let phase = unsafe { read_live_u8(this + WBR_PHASE_35_OFFSET) };
            OWN_LOAD_WBR_MAX_PHASE.fetch_max(u64::from(phase), Ordering::SeqCst);
            if phase == WBR_STUCK_PHASE {
                let n = WBR_PHASE2_DIAG_CALLS.fetch_add(1, Ordering::SeqCst);
                if n < WBR_PHASE2_DIAG_MAX {
                    let rd = |p: usize| unsafe { safe_read_usize(p) }.unwrap_or(0);
                    let info = rd(this + BLOCK_INNER_8_OFFSET);
                    let area = if info != 0 {
                        unsafe { safe_read_i32(info + BLOCK_AREA_C_OFFSET) }.unwrap_or(-1) & 0xff
                    } else {
                        -1
                    };
                    // Phase 2->3 gate: per cap, loadState byte (engine does movzbl 0x88; 4 =
                    // complete), +0x90 byte count, +0x78 load-process. The block advances only when
                    // both caps reach loadState 4 with +0x90 != 0.
                    let cap0 = rd(this + WORLDBLOCKRES_FILECAP_40_OFFSET);
                    let cap1 = rd(this + WORLDBLOCKRES_FILECAP2_48_OFFSET);
                    let capb = |cap: usize, off: usize| -> i32 {
                        if cap != 0 {
                            unsafe { safe_read_u8(cap + off) }
                                .map(i32::from)
                                .unwrap_or(-1)
                        } else {
                            -1
                        }
                    };
                    let capq = |cap: usize, off: usize| -> usize {
                        if cap != 0 { rd(cap + off) } else { 0 }
                    };
                    let ls0 = capb(cap0, FILECAP_LOADSTATE_88_OFFSET);
                    let ls1 = capb(cap1, FILECAP_LOADSTATE_88_OFFSET);
                    let by0 = capq(cap0, 0x90);
                    let by1 = capq(cap1, 0x90);
                    let lp0 = capq(cap0, FILECAP_LOAD_PROCESS_78_OFFSET);
                    let lp1 = capq(cap1, FILECAP_LOAD_PROCESS_78_OFFSET);
                    let gate2f = unsafe { safe_read_u8(this + WBR_GATE_2F_OFFSET) }.unwrap_or(255);
                    let flag2d = unsafe { safe_read_u8(this + 0x2d) }.unwrap_or(255);
                    append_autoload_debug(format_args!(
                        "wbr-phase2: this=0x{this:x} area=0x{area:x} container=0x{:x} +0x2d={flag2d} +0x2f(gate)={gate2f} cap0=0x{cap0:x} ls0={ls0} by0=0x{by0:x} lp0=0x{lp0:x} | cap1=0x{cap1:x} ls1={ls1} by1=0x{by1:x} lp1=0x{lp1:x} #{n}",
                        rd(this + 0x18)
                    ));
                    // cap0 header sweep for the requested-resource name pointer and +0xa0/+0xa8
                    // (blank request vs unmounted .dcx), plus the alt-gate object *(WBR+0x8)+0x28.
                    if cap0 != 0 && n < 4 {
                        let info8 = rd(this + 0x08);
                        append_autoload_debug(format_args!(
                            "wbr-phase2-cap0: cap0=0x{cap0:x} +00=0x{:x} +08=0x{:x} +10=0x{:x} +18=0x{:x} +20=0x{:x} +28=0x{:x} +30=0x{:x} +38=0x{:x} +40=0x{:x} +48=0x{:x} +50=0x{:x} +98=0x{:x} +a0=0x{:x} +a8=0x{:x} | info8=0x{info8:x} info8+0x28=0x{:x} #{n}",
                            rd(cap0),
                            rd(cap0 + 0x08),
                            rd(cap0 + 0x10),
                            rd(cap0 + 0x18),
                            rd(cap0 + 0x20),
                            rd(cap0 + 0x28),
                            rd(cap0 + 0x30),
                            rd(cap0 + 0x38),
                            rd(cap0 + 0x40),
                            rd(cap0 + 0x48),
                            rd(cap0 + 0x50),
                            rd(cap0 + 0x98),
                            rd(cap0 + 0xa0),
                            rd(cap0 + 0xa8),
                            if info8 != 0 { rd(info8 + 0x28) } else { 0 }
                        ));
                    }
                }
            }
        }
        // Latching: skipped once the gate has been seen set.
        if !OWN_LOAD_WBR_ANY_GATE_SET.load(Ordering::Relaxed)
            && unsafe { read_live_u8(this + WBR_GATE_2F_OFFSET) } != 0
        {
            OWN_LOAD_WBR_ANY_GATE_SET.store(true, Ordering::SeqCst);
        }
    }
    let orig = WBR_UPDATE_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return TITLE_OWNER_SCAN_START_ADDRESS;
    }
    let orig: unsafe extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(orig) };
    unsafe { orig(this) }
}

/// Install the observe-only `WorldBlockRes::Update` diagnostic detour. Idempotent; a pure-read
/// pass-through.
pub(crate) fn install_wbr_update_hook() -> bool {
    if WBR_UPDATE_HOOK_INSTALLED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC {
        return true;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!("wbr-update: MH_Initialize failed: {status:?}"));
            return false;
        }
    }
    // Unresolved, so `MhHook::new` owns the single build check (the 2.7.2.0 detour allowlist);
    // resolving twice once landed the detour on a different function (2026-08-30).
    let Ok(update_addr) = game_rva_for_hook(WORLDBLOCKRES_UPDATE_RVA as u32) else {
        append_autoload_debug(format_args!(
            "wbr-update: failed to resolve 0x{WORLDBLOCKRES_UPDATE_RVA:x} rva"
        ));
        return false;
    };
    match unsafe { MhHook::new(update_addr as *mut c_void, wbr_update_hook as *mut c_void) } {
        Ok(hook) => {
            WBR_UPDATE_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!("wbr-update: queue_enable failed: {status:?}"));
                return false;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    WBR_UPDATE_HOOK_INSTALLED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "wbr-update: hooked 0x{update_addr:x} (OBSERVE-ONLY phase/gate diagnostic; pure pass-through)"
                    ));
                    true
                }
                status => {
                    append_autoload_debug(format_args!(
                        "wbr-update: MH_ApplyQueued failed: {status:?}"
                    ));
                    false
                }
            }
        }
        Err(status) => {
            append_autoload_debug(format_args!("wbr-update: MhHook::new failed: {status:?}"));
            false
        }
    }
}

// ===== _Common_Finalize observe-only teardown oracle
//
// `CS::InGameStep::_Common_Finalize` is at 2.7.2.0 0x140aeeb50 == RVA 0xaeeb50 (1.16.2 0x140aed380).
// Ghidra on the 1.16.2 dump: STEP_MoveMap_Finish (0x140aec050) calls `_Common_Finalize@140aed380`,
// whose body frees GLOBAL_WorldChrMan, GLOBAL_CSDistViewManager (LOD), g_GxDrawContext
// (FUN_1419eaf90), GLOBAL_CSBulletManager/DmgMan/MapItemMan, WorldRes::ResetAreaInfoLists, unloads
// the loadlistlist FileCaps, and sets CSHavokMan+0x90+0x74 (EventFlagCaller name
// "CS::InGameStep::_Common_Finalize"). It DLPanics on null world singletons, so it runs only with a
// live world: never on the boot autoload (load1), once per switch reload.
//
// scripts/dump-deobf-shift.py falsely maps 0x140aed380 -> 0x140aed290 (shift -0xf0), mid-instruction
// in the adjacent step-setter FUN_140aed270 ("移動先ステップ未定義"); hooking there crashed load1's
// MoveMap-finish on 2026-07-23. The 2.7.2.0 entry's first instruction is `mov [rsp+0x10],rbx`
// (a clean 5 bytes).
//
// The detour bumps COMMON_FINALIZE_CALLS and calls the original: the teardown oracle stays flat
// across an in-place switch reload and increments once per switch routed through the release.
/// `_Common_Finalize` real entry, 2.7.2.0 rva (see the section note on the false 0xf0-lower match).
const COMMON_FINALIZE_RVA: usize = 0xaeeb50;
/// Trampoline to the original `_Common_Finalize` (set on hook install).
static COMMON_FINALIZE_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);

/// `__fastcall _Common_Finalize(rcx=InGameStep*)` observe-only detour. Increments the teardown oracle,
/// then calls the original unchanged (void return). Nothing in `param_1` is read or written by us.
pub(crate) unsafe extern "system" fn common_finalize_hook(ingame: usize) {
    er_telemetry_core::counters::COMMON_FINALIZE_CALLS.fetch_add(1, Ordering::SeqCst);
    let orig = COMMON_FINALIZE_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return;
    }
    let orig: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(orig) };
    unsafe { orig(ingame) };
}

/// Install the observe-only `_Common_Finalize` teardown-oracle detour. Idempotent; a pure
/// pass-through, installed unconditionally at attach.
pub(crate) fn install_common_finalize_hook() -> bool {
    if er_telemetry_core::counters::COMMON_FINALIZE_HOOK_INSTALLED.load(Ordering::SeqCst)
        == OWN_STEPPER_CALL_INC
    {
        return true;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "common-finalize: MH_Initialize failed: {status:?}"
            ));
            return false;
        }
    }
    let Ok(addr) = game_rva_for_hook(COMMON_FINALIZE_RVA as u32) else {
        append_autoload_debug(format_args!(
            "common-finalize: failed to resolve 0x{COMMON_FINALIZE_RVA:x} rva"
        ));
        return false;
    };
    match unsafe { MhHook::new(addr as *mut c_void, common_finalize_hook as *mut c_void) } {
        Ok(hook) => {
            COMMON_FINALIZE_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "common-finalize: queue_enable failed: {status:?}"
                ));
                return false;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    er_telemetry_core::counters::COMMON_FINALIZE_HOOK_INSTALLED
                        .store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "common-finalize: hooked 0x{addr:x} (OBSERVE-ONLY teardown oracle; pure pass-through)"
                    ));
                    true
                }
                status => {
                    append_autoload_debug(format_args!(
                        "common-finalize: MH_ApplyQueued failed: {status:?}"
                    ));
                    false
                }
            }
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "common-finalize: MhHook::new failed: {status:?}"
            ));
            false
        }
    }
}

// ===== RequestMoveMap BlockId fix ==========
//
// Our in-memory load reaches STEP_PlayGame with a stale/`-1` target BlockId (GameMan+0xc30 was set
// too late for the Continue-confirm capture into TitleStep.field10_0xbc), so
// `InGameStep::RequestMoveMap` skips the `FormatV` that builds the world-res loadlist path: the
// WorldBlockRes is never created and STEP_WorldResWait (mms_step 3) stalls forever. When armed by our
// load trigger and `*param_2` is invalid, the hook substitutes the saved-map BlockId from
// GameMan+0xc30 (same encoding, area byte = c30>>24); the game's FormatV -> LoadlistInit ->
// ProcessMsbLoadLists -> STEP_Finish chain then runs natively.
/// Trampoline to the original `InGameStep::RequestMoveMap` (set on hook install).
static REQUEST_MOVE_MAP_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
/// Arm countdown, set to `REQUEST_MOVE_MAP_ARM_WINDOW` before SetState5/PlayGame. The fixup fires on
/// the first call with an invalid BlockId and disarms; a valid call only decrements. A window, not a
/// one-shot: a benign early call precedes the load's stale `-1` call (run boot-fix-validate-155035:
/// calls=2 fixups=0 under a one-shot).
pub(crate) use er_telemetry_core::counters::REQUEST_MOVE_MAP_ARM_COUNTDOWN;
/// One-shot install guard.
pub(crate) use er_telemetry_core::counters::REQUEST_MOVE_MAP_HOOK_INSTALLED;
#[cfg(feature = "quit-rows")]
/// RequestMoveMap calls after a load trigger that stay eligible for the fixup.
const REQUEST_MOVE_MAP_ARM_WINDOW: usize = 8;
/// Times we substituted a valid c30 BlockId into an invalid `*param_2`
/// (telemetry oracle_request_move_map_hook_fixups). >=1 == the fix fired.
pub(crate) use er_telemetry_core::counters::REQUEST_MOVE_MAP_FIXUPS;
/// Total RequestMoveMap calls seen (telemetry oracle_request_move_map_hook_calls).
pub(crate) use er_telemetry_core::counters::REQUEST_MOVE_MAP_HOOK_CALLS;
/// Last (param_2-before, c30-substituted) pair, for telemetry/diagnosis.
pub(crate) use er_telemetry_core::counters::REQUEST_MOVE_MAP_LAST_BEFORE;
pub(crate) use er_telemetry_core::counters::REQUEST_MOVE_MAP_LAST_C30;

#[cfg(feature = "quit-rows")]
/// Arm the RequestMoveMap BlockId fixup at a load trigger, after the saved map is deserialized into
/// GameMan+0xc30.
pub(crate) fn arm_request_move_map_fixup() {
    REQUEST_MOVE_MAP_ARM_COUNTDOWN.store(REQUEST_MOVE_MAP_ARM_WINDOW, Ordering::SeqCst);
}

/// `__fastcall InGameStep::RequestMoveMap(rcx=InGameStep*, rdx=BlockId* param_2, r8d, r9)` fix detour.
/// When armed, corrects an invalid target BlockId so FormatV builds the loadlist path. `param_2` points
/// to a writable caller-stack int in every caller (RE-verified), so `*param_2` is safe to write.
pub(crate) unsafe extern "system" fn request_move_map_fix_hook(
    ingame: usize,
    param2: usize,
    arg3: usize,
    arg4: usize,
) -> usize {
    REQUEST_MOVE_MAP_HOOK_CALLS.fetch_add(1, Ordering::SeqCst);
    let armed = REQUEST_MOVE_MAP_ARM_COUNTDOWN.load(Ordering::SeqCst);
    if armed > 0
        && param2 != TITLE_OWNER_SCAN_START_ADDRESS
        && let Some(before) = unsafe { safe_read_i32(param2) }
    {
        let before_u = before as u32;
        let before_area = (before_u >> 24) & 0xff;
        let invalid = before_u == u32::MAX || before_area >= REQUEST_MOVE_MAP_NONDEBUG_AREA_CEIL;
        let gm = game_man_ptr_or_null();
        let c30 = if gm != TITLE_OWNER_SCAN_START_ADDRESS {
            unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }.unwrap_or(-1)
        } else {
            -1
        };
        let c30_u = c30 as u32;
        let c30_area = (c30_u >> 24) & 0xff;
        let c30_valid =
            c30_u != u32::MAX && c30 != 0 && c30_area < REQUEST_MOVE_MAP_NONDEBUG_AREA_CEIL;
        if invalid && c30_valid {
            unsafe {
                *(param2 as *mut i32) = c30;
            }
            REQUEST_MOVE_MAP_ARM_COUNTDOWN.store(0, Ordering::SeqCst);
            REQUEST_MOVE_MAP_FIXUPS.fetch_add(1, Ordering::SeqCst);
            REQUEST_MOVE_MAP_LAST_BEFORE.store(u64::from(before_u), Ordering::SeqCst);
            REQUEST_MOVE_MAP_LAST_C30.store(u64::from(c30_u), Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "request-move-map-fix: FIXED *param_2 0x{before_u:x}(area=0x{before_area:x} invalid) -> c30 0x{c30_u:x}(area=0x{c30_area:x}) ingame=0x{ingame:x} armed_left={armed} -- FormatV will now build the loadlist path"
            ));
        } else {
            // Valid BlockId, or c30 not yet mounted: decrement the window, keep the arm.
            REQUEST_MOVE_MAP_ARM_COUNTDOWN.store(armed - 1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "request-move-map-fix: armed passthrough param_2=0x{before_u:x}(area=0x{before_area:x} invalid={invalid}) c30=0x{c30_u:x}(valid={c30_valid}) ingame=0x{ingame:x} armed_left={} -- window decremented, arm kept",
                armed - 1
            ));
        }
    }
    let orig = REQUEST_MOVE_MAP_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return TITLE_OWNER_SCAN_START_ADDRESS;
    }
    let orig: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig) };
    unsafe { orig(ingame, param2, arg3, arg4) }
}

/// Install the RequestMoveMap BlockId fix detour. Idempotent; a passthrough unless armed.
pub(crate) fn install_request_move_map_fix_hook() -> bool {
    if REQUEST_MOVE_MAP_HOOK_INSTALLED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC {
        return true;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "request-move-map-fix: MH_Initialize failed: {status:?}"
            ));
            return false;
        }
    }
    let Ok(addr) = game_rva_for_hook(REQUEST_MOVE_MAP_RVA as u32) else {
        append_autoload_debug(format_args!(
            "request-move-map-fix: failed to resolve 0x{REQUEST_MOVE_MAP_RVA:x} rva"
        ));
        return false;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            request_move_map_fix_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            REQUEST_MOVE_MAP_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "request-move-map-fix: queue_enable failed: {status:?}"
                ));
                return false;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    REQUEST_MOVE_MAP_HOOK_INSTALLED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "request-move-map-fix: hooked 0x{addr:x} (armed-only BlockId fixup; passthrough otherwise)"
                    ));
                    true
                }
                status => {
                    append_autoload_debug(format_args!(
                        "request-move-map-fix: MH_ApplyQueued failed: {status:?}"
                    ));
                    false
                }
            }
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "request-move-map-fix: MhHook::new failed: {status:?}"
            ));
            false
        }
    }
}

// ===== STEP_WorldResWait streaming-settle defer-release hook (armed switch-reload dip fix) ==========
//
// The armed in-place switch reload releases movability at CS::MoveMapStep::STEP_WorldResWait
// (2.7.2.0 0x140afb4d0) the instant the target WorldBlockRes reaches residency phase 0xa, without
// waiting on CS::CSWorldGeomMan geometry streaming (the lightweight return-title skips
// _Common_Finalize), so the player moves while geometry still streams: the ~20fps dip
// (stream_overlap oracle: epoch2 5/5 overlap @20fps).
//
// STEP_WorldResWait gates its whole ready branch (1.16.2: player warp FUN_140622d20 +0xb7b0/b7b8=pos
// +0xb7c0=1, step advance FUN_140af9d90 requestedState++) on the residency gate (2.7.2.0
// `FUN_140625ed0(fieldArea) != 0`, found by unique prologue byte-search), whose only caller is
// STEP_WorldResWait (xrefs: 1 code caller + 1 table ref). While armed and geometry has not settled the
// hook returns AL=0, so the step takes its native not-ready branch (_CheckEternityLoading pumps the
// cover), then AL=1 once CSWorldGeomMan settles for K frames.
//
// Why this hook point (not the inner residency predicate FUN_14066d3e0, which has 3 callers, nor
// STEP_WorldResWait itself, whose deobf entry the shift tool mis-resolves):
//   * WorldBlockRes phase/gate bytes (+0x35/+0x2f/+0x2d) are never written; only the step transition
//     is deferred.
//   * Before residency the original runs every frame, so residency is always reached.
//   * The original's ready path calls FUN_14066d610 (non-idempotent worldres pending-vector erase +
//     block+0x2c clear) once, on the first residency frame, so after that the original is not called.
//   * Scope, else pure passthrough: worldreswait_hold_enabled() (default-off marker, read at arm) &&
//     switch_reload_active() (phase >= RETURN_TITLE_REQUESTED) && SYSTEM_QUIT_ARM_PLAYER_WAS_ABSENT==0
//     && a per-switch arm latch set only from own_load_switch_reload_fire. Not keyed on
//     FRESH_DESER_COUNT, which fires on load1.
//   * Fail-soft: no settle within WORLDRESWAIT_HOLD_WAIT_MAX frames releases anyway and latches
//     RELEASED_ON_FAILSOFT.

/// `FUN_140625ed0` real entry -- STEP_WorldResWait's residency gate, 2.7.2.0 rva (base 0x140000000).
/// The prologue `48 89 5c 24 08 57 48 83 ec 30 48 8b d9 0f 29 74 24 20 48 8d 51 2c 0f 28 f1 48 8b 49 10`
/// has exactly 1 hit in `eldenring-deobf-1.17.2.bin`, at this rva, as it did in 1.16.2 (first insn
/// `mov %rbx,0x8(%rsp)` = a clean 5-byte MinHook boundary).
const WORLDRESWAIT_GATE_RVA: usize = WORLDRESWAIT_FIELDAREA_GATE_RVA;
/// Consecutive settled frames required before releasing the hold; filters a one-frame settle blip.
const WORLDRESWAIT_HOLD_SETTLE_FRAMES: usize = 12;
/// Fail-soft cap: max frames to hold for CSWorldGeomMan to settle before releasing anyway.
const WORLDRESWAIT_HOLD_WAIT_MAX: usize = 900;
/// Lowest plausible heap pointer -- filters null / freed CSWorldGeomMan singleton slots.
const WORLDRESWAIT_GEOM_HEAP_LO: usize = 0x10000;
/// CS::CSWorldGeomMan::Update field offsets (GHIDRA-confirmed @1.16.2 0x1406d31f0;
/// the exact fields crates/er-telemetry-core stream_overlap.rs samples). `+0xd0`(u8)=did-work-this-frame,
/// `+0xf0/0xf4/0xf8/0x100`(i32)=per-frame work accumulators, `+0x108/0x109`(u8)=all-blocks-ready flags.
/// (`+0x104` registered-block count is NONZERO at rest -- deliberately not gated on.)
const GEOM_DID_WORK_D0_OFFSET: usize = 0xd0;
const GEOM_WORK_ACC_F0_OFFSET: usize = 0xf0;
const GEOM_WORK_ACC_F4_OFFSET: usize = 0xf4;
const GEOM_WORK_ACC_F8_OFFSET: usize = 0xf8;
const GEOM_WORK_ACC_100_OFFSET: usize = 0x100;
const GEOM_ALL_READY_A_108_OFFSET: usize = 0x108;
const GEOM_ALL_READY_B_109_OFFSET: usize = 0x109;
/// Trampoline to the original `FUN_140625ed0` (set on hook install).
static WORLDRESWAIT_GATE_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);

/// True iff CS::CSWorldGeomMan reports geometry streaming settled this frame: no work done, both
/// all-blocks-ready flags set, all work accumulators zero. A faulted read or torn-down singleton is
/// false.
fn worldreswait_geom_settled_once() -> bool {
    let geom = eldenring::cs::CSWorldGeomMan::instance_ptr()
        .map(|p| p as usize)
        .unwrap_or(0);
    if geom < WORLDRESWAIT_GEOM_HEAP_LO {
        return false;
    }
    let did_work = unsafe { safe_read_u8(geom + GEOM_DID_WORK_D0_OFFSET) };
    let ready_a = unsafe { safe_read_u8(geom + GEOM_ALL_READY_A_108_OFFSET) };
    let ready_b = unsafe { safe_read_u8(geom + GEOM_ALL_READY_B_109_OFFSET) };
    let f0 = unsafe { safe_read_i32(geom + GEOM_WORK_ACC_F0_OFFSET) };
    let f4 = unsafe { safe_read_i32(geom + GEOM_WORK_ACC_F4_OFFSET) };
    let f8 = unsafe { safe_read_i32(geom + GEOM_WORK_ACC_F8_OFFSET) };
    let f100 = unsafe { safe_read_i32(geom + GEOM_WORK_ACC_100_OFFSET) };
    matches!(did_work, Some(0))
        && matches!(ready_a, Some(1))
        && matches!(ready_b, Some(1))
        && matches!(f0, Some(0))
        && matches!(f4, Some(0))
        && matches!(f8, Some(0))
        && matches!(f100, Some(0))
}

/// The WorldResWait hold scope: armed, and inside an in-world System->Quit switch reload (false on
/// boot/load1 and on a title-phase self-reload).
fn worldreswait_hold_armed_and_scoped() -> bool {
    er_telemetry_core::counters::WORLDRESWAIT_HOLD_ARMED.load(Ordering::SeqCst)
        == OWN_STEPPER_CALL_INC
        && crate::gating::switch_reload_active()
        && er_telemetry_core::counters::SYSTEM_QUIT_ARM_PLAYER_WAS_ABSENT.load(Ordering::SeqCst)
            == 0
}

/// Call the original `FUN_140625ed0(rcx=FieldArea*, xmm1=f32) -> AL` (residency gate); 0 if the
/// trampoline is unset. The second argument is the xmm1 float STEP_WorldResWait passes
/// (`MOVSS XMM1,[param2+8]`), which the gate saves to xmm6 and forwards to 1.16.2 FUN_14066da60;
/// declared `f32` so the Win64 ABI keeps it in xmm1. rdx is unused (the gate recomputes
/// `&currentBlockId` = fieldArea+0x2c).
unsafe fn worldreswait_gate_call_orig(field_area: usize, load_delta: f32) -> u8 {
    let orig = WORLDRESWAIT_GATE_ORIG.load(Ordering::SeqCst);
    if orig == HOOK_ORIGINAL_UNSET {
        return 0;
    }
    let orig: unsafe extern "system" fn(usize, f32) -> u8 = unsafe { std::mem::transmute(orig) };
    unsafe { orig(field_area, load_delta) }
}

/// `__fastcall FUN_140625ed0(rcx=FieldArea*, xmm1=f32 load_delta) -> AL` defer-release detour; see
/// the section header.
pub(crate) unsafe extern "system" fn worldreswait_gate_hook(
    field_area: usize,
    load_delta: f32,
) -> u8 {
    er_telemetry_core::counters::WORLDRESWAIT_GATE_HOOK_CALLS.fetch_add(1, Ordering::SeqCst);
    if !worldreswait_hold_armed_and_scoped() {
        return unsafe { worldreswait_gate_call_orig(field_area, load_delta) };
    }
    // Until residency, run the real gate every frame; its one-shot residency pop (1.16.2
    // FUN_14066d610) fires on the first resident frame.
    if er_telemetry_core::counters::WORLDRESWAIT_RESIDENCY_SEEN.load(Ordering::SeqCst) == 0 {
        let real = unsafe { worldreswait_gate_call_orig(field_area, load_delta) };
        if real == 0 {
            return 0;
        }
        // Begin the hold; the original is not called again (its pop is non-idempotent).
        er_telemetry_core::counters::WORLDRESWAIT_RESIDENCY_SEEN.store(1, Ordering::SeqCst);
        er_telemetry_core::counters::WORLDRESWAIT_HOLD_ENGAGED.store(1, Ordering::SeqCst);
        er_telemetry_core::counters::WORLDRESWAIT_HOLD_WAIT_TICKS.store(0, Ordering::SeqCst);
        er_telemetry_core::counters::WORLDRESWAIT_SETTLE_STREAK.store(0, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "worldreswait-hold: RESIDENCY reached while armed -- deferring STEP_WorldResWait warp+advance until CSWorldGeomMan settles (fieldArea=0x{field_area:x}); loading cover held (native _CheckEternityLoading pumps)"
        ));
    }
    let waited = er_telemetry_core::counters::WORLDRESWAIT_HOLD_WAIT_TICKS
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    if worldreswait_geom_settled_once() {
        let streak = er_telemetry_core::counters::WORLDRESWAIT_SETTLE_STREAK
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        if streak >= WORLDRESWAIT_HOLD_SETTLE_FRAMES {
            er_telemetry_core::counters::WORLDRESWAIT_HOLD_ARMED.store(0, Ordering::SeqCst);
            er_telemetry_core::counters::WORLDRESWAIT_RELEASED_ON_SETTLE.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "worldreswait-hold: RELEASE on settle (streak={streak} held_frames_total={} waited={waited}) -- CSWorldGeomMan settled; STEP_WorldResWait warps+advances now (movability begins at genuine world-stable)",
                er_telemetry_core::counters::WORLDRESWAIT_HELD_FRAMES.load(Ordering::SeqCst)
            ));
            return 1;
        }
    } else {
        er_telemetry_core::counters::WORLDRESWAIT_SETTLE_STREAK.store(0, Ordering::SeqCst);
    }
    if waited >= WORLDRESWAIT_HOLD_WAIT_MAX {
        er_telemetry_core::counters::WORLDRESWAIT_HOLD_ARMED.store(0, Ordering::SeqCst);
        er_telemetry_core::counters::WORLDRESWAIT_RELEASED_ON_FAILSOFT.store(1, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "worldreswait-hold: FAIL-SOFT release after {waited} frames without CSWorldGeomMan settle (held_frames_total={}) -- falling back to today's in-place release; no softlock, no regression",
            er_telemetry_core::counters::WORLDRESWAIT_HELD_FRAMES.load(Ordering::SeqCst)
        ));
        return 1;
    }
    er_telemetry_core::counters::WORLDRESWAIT_HELD_FRAMES.fetch_add(1, Ordering::SeqCst);
    0
}

/// Arm the WorldResWait defer-release hold for this switch reload, from `own_load_switch_reload_fire`
/// at the SetState5/continue point. A no-op without the opt-in marker or outside the switch scope.
pub(crate) fn arm_worldreswait_hold() {
    if !crate::gating::worldreswait_hold_enabled() {
        return;
    }
    if !crate::gating::switch_reload_active() {
        return;
    }
    if er_telemetry_core::counters::SYSTEM_QUIT_ARM_PLAYER_WAS_ABSENT.load(Ordering::SeqCst) != 0 {
        return;
    }
    er_telemetry_core::counters::WORLDRESWAIT_RESIDENCY_SEEN.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::WORLDRESWAIT_HOLD_WAIT_TICKS.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::WORLDRESWAIT_SETTLE_STREAK.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::WORLDRESWAIT_HOLD_ARMED
        .store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "worldreswait-hold: ARMED for switch reload (marker on, in-world switch) -- STEP_WorldResWait release will defer until CSWorldGeomMan settles (cap {WORLDRESWAIT_HOLD_WAIT_MAX} frames, K={WORLDRESWAIT_HOLD_SETTLE_FRAMES})"
    ));
}

#[cfg(feature = "quit-rows")]
/// Clear the per-switch WorldResWait hold latches (from `reset_switch_reload_latches`). The
/// run-cumulative outcome counters (engaged, HELD_FRAMES, RELEASED_ON_*) are kept.
pub(crate) fn reset_worldreswait_hold_latches() {
    er_telemetry_core::counters::WORLDRESWAIT_HOLD_ARMED.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::WORLDRESWAIT_RESIDENCY_SEEN.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::WORLDRESWAIT_HOLD_WAIT_TICKS.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::WORLDRESWAIT_SETTLE_STREAK.store(0, Ordering::SeqCst);
}

/// Install the STEP_WorldResWait gate defer-release detour. Idempotent; a pure passthrough unless a
/// switch reload is armed and scoped.
pub(crate) fn install_worldreswait_gate_hook() -> bool {
    if er_telemetry_core::counters::WORLDRESWAIT_GATE_HOOK_INSTALLED.load(Ordering::SeqCst)
        == OWN_STEPPER_CALL_INC
    {
        return true;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "worldreswait-gate: MH_Initialize failed: {status:?}"
            ));
            return false;
        }
    }
    let Ok(addr) = game_rva_for_hook(WORLDRESWAIT_GATE_RVA as u32) else {
        append_autoload_debug(format_args!(
            "worldreswait-gate: failed to resolve 0x{WORLDRESWAIT_GATE_RVA:x} rva"
        ));
        return false;
    };
    match unsafe { MhHook::new(addr as *mut c_void, worldreswait_gate_hook as *mut c_void) } {
        Ok(hook) => {
            WORLDRESWAIT_GATE_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "worldreswait-gate: queue_enable failed: {status:?}"
                ));
                return false;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    er_telemetry_core::counters::WORLDRESWAIT_GATE_HOOK_INSTALLED
                        .store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "worldreswait-gate: hooked 0x{addr:x} (armed-only STEP_WorldResWait defer-release; passthrough otherwise)"
                    ));
                    true
                }
                status => {
                    append_autoload_debug(format_args!(
                        "worldreswait-gate: MH_ApplyQueued failed: {status:?}"
                    ));
                    false
                }
            }
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "worldreswait-gate: MhHook::new failed: {status:?}"
            ));
            false
        }
    }
}

/// Locate the on-disk save file (`.../EldenRing/<steamid>/ER0000.sl2` or `.co2`) and read its bytes.
/// Configured or committed sources are read directly; otherwise the directory comes from the native
/// builder 0x140e11be0 (`SAVE_DIR_BUILDER_RVA`), the path the engine uses, and the container is
/// chosen from the active mode's candidate names.
pub(crate) unsafe fn own_load_read_sl2_bytes(base: usize) -> Option<Vec<u8>> {
    const REQ_DIR_SANE_MAX_CU: usize = 320;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    // A staged-source rejection is terminal (source and stage root are write-once). Callers check the
    // latch first, so reaching here is a caller regression: record the recurrence and do no work.
    if own_load_save_rejection_terminal() {
        let fingerprint = own_load_save_rejection_fingerprint();
        let observation = record_own_load_save_rejection(fingerprint);
        let repeats = own_load_save_repeated_identical_rejections();
        if repeats <= 8 || repeats.is_power_of_two() {
            append_autoload_debug(format_args!(
                "own-load: TERMINAL save rejection re-entered fingerprint=0x{fingerprint:016x} observation={observation:?} repeated_identical={repeats} -- fail-closed; resolver not retried"
            ));
        }
        return None;
    }
    // Runtime proof seam: reject this resolution once while the native load continues from the
    // populated private stage; no file is touched.
    if let Some(source) = configured_save_file() {
        let candidates = active_default_save_file_names();
        if let Some((fingerprint, observation)) = own_load_save_rejection_probe(&source, candidates)
        {
            append_autoload_debug(format_args!(
                "own-load: YK0J PROBE armed source='{}' candidates={:?} fingerprint=0x{fingerprint:016x}; forced one terminal unresolvable-save verdict observation={observation:?} (native staged load remains intact)",
                source.display(),
                candidates
            ));
            return None;
        }
    }
    // Sources, in order. The full multi-slot save is returned; the caller slices the picked slot.
    //   * A foreign slot committed by "Load Save Profiles" this switch:
    //     `system_quit_save_swap_prepare_selected_slot` already wrote it over the active
    //     `%APPDATA%/EldenRing/<steamid>/ER0000.{sl2,co2}`, and it outranks the configured
    //     `save_file` (only a cloned row's pick can commit one).
    //   * The configured or default save, read directly: it is the file the CreateFileW redirect
    //     maps the game's save I/O onto, and it exists before launch. The native builder's real
    //     `AppData\Roaming\EldenRing\<steamid>` dir is not covered by the redirect for `read_dir`
    //     enumeration, so walking it can see an empty dir.
    //   * The native builder's directory.
    #[cfg(feature = "quit-rows")]
    if let Some(committed_path) = system_quit_committed_foreign_save_path() {
        match std::fs::read(&committed_path) {
            Ok(mut bytes) if bytes.len() as u64 == crate::SAVE_OVERRIDE_EXPECTED_BYTES => {
                normalize_save_bytes_to_active_steam_id(
                    base,
                    &mut bytes,
                    "own-load-committed-foreign",
                );
                append_autoload_debug(format_args!(
                    "own-load: read COMMITTED FOREIGN save \"{}\" ({} bytes) for slicing (Load-Save-Profiles pick overrides configured save_file for this load)",
                    committed_path,
                    bytes.len()
                ));
                return Some(bytes);
            }
            Ok(bytes) => {
                append_autoload_debug(format_args!(
                    "own-load: committed foreign save \"{}\" wrong size ({} bytes != {}) -- falling back to configured/native save-dir",
                    committed_path,
                    bytes.len(),
                    crate::SAVE_OVERRIDE_EXPECTED_BYTES
                ));
            }
            Err(e) => {
                append_autoload_debug(format_args!(
                    "own-load: committed foreign save \"{}\" read failed ({e}) -- falling back to configured/native save-dir",
                    committed_path
                ));
            }
        }
    }
    if let Some(path) = configured_or_default_save_file() {
        match std::fs::read(&path) {
            Ok(mut bytes) if bytes.len() as u64 == crate::SAVE_OVERRIDE_EXPECTED_BYTES => {
                normalize_save_bytes_to_active_steam_id(base, &mut bytes, "own-load-staged-config");
                append_autoload_debug(format_args!(
                    "own-load: read STAGED save \"{}\" ({} bytes) for slicing (configured direct -- redirect-consistent, timing-independent)",
                    path.display(),
                    bytes.len()
                ));
                return Some(bytes);
            }
            Ok(bytes) => {
                append_autoload_debug(format_args!(
                    "own-load: staged configured save \"{}\" wrong size ({} bytes != {}) -- falling back to native save-dir builder",
                    path.display(),
                    bytes.len(),
                    crate::SAVE_OVERRIDE_EXPECTED_BYTES
                ));
            }
            Err(e) => {
                append_autoload_debug(format_args!(
                    "own-load: staged configured save \"{}\" read failed ({e}) -- falling back to native save-dir builder",
                    path.display()
                ));
            }
        }
    }
    // Build the save directory into a stack-resident MSVC stateful-allocator u16string wrapper
    // (allocator@+0, data@+0x08, size@+0x18, cap@+0x20).
    let mut wrapper = [0u64; 8];
    let wbase = wrapper.as_mut_ptr() as usize;
    let alloc_getter: unsafe extern "system" fn() -> usize = unsafe {
        std::mem::transmute(crate::gated_game_fn(
            SAVE_DIR_ALLOC_GETTER_RVA,
            "SAVE_DIR_ALLOC_GETTER_RVA",
        )?)
    };
    let allocator = unsafe { alloc_getter() };
    unsafe {
        *((wbase + U16STRING_ALLOC_OFFSET) as *mut usize) = allocator;
        *((wbase + U16STRING_CAP_OFFSET) as *mut usize) = U16STRING_SSO_CAP;
    }
    // Two frames down the builder calls through the qword at 2.7.2.0 0x143b50060 (1.16.2: 0x140e8d550 ->
    // 0x140e8d510 -> `MOV RAX,[0x143b48ff0]; CALL RAX`, its only reference in the image), so a
    // null there is `CALL 0`. Bail with a log rather than crash.
    let steam_id_call_slot = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            STEAM_ID_ACCESSOR_CALL_SLOT_RVA,
            "STEAM_ID_ACCESSOR_CALL_SLOT_RVA",
        ))
    }
    .unwrap_or(null);
    if steam_id_call_slot == null || allocator == null {
        append_autoload_debug(format_args!(
            "own-load: SAVE-DIR build skipped steam_id_call_slot=0x{steam_id_call_slot:x} allocator=0x{allocator:x} (need both non-null) -- cannot locate .sl2"
        ));
        return None;
    }
    let builder: unsafe extern "system" fn(usize) = unsafe {
        std::mem::transmute(crate::gated_game_fn(
            SAVE_DIR_BUILDER_RVA,
            "SAVE_DIR_BUILDER_RVA",
        )?)
    };
    unsafe { builder(wbase) };
    let dir_cap = unsafe { *((wbase + U16STRING_CAP_OFFSET) as *const usize) };
    let dir_size = unsafe { *((wbase + U16STRING_SIZE_OFFSET) as *const usize) };
    let dir_data = if dir_cap >= 8 {
        unsafe { *((wbase + U16STRING_DATA_OFFSET) as *const usize) }
    } else {
        wbase + U16STRING_DATA_OFFSET
    };
    let mut dir = String::new();
    if dir_data != null && dir_size != 0 && dir_size <= REQ_DIR_SANE_MAX_CU {
        let words = dir_size.div_ceil(4);
        'decode: for w in 0..words {
            let Some(word) = (unsafe { safe_read_usize(dir_data + w * 8) }) else {
                break;
            };
            for b in 0..4 {
                let cu = ((word >> (b * 16)) & 0xffff) as u16;
                if cu == 0 || w * 4 + b >= dir_size {
                    break 'decode;
                }
                dir.push(char::from_u32(cu as u32).unwrap_or('?'));
            }
        }
    }
    if dir.is_empty() {
        append_autoload_debug(format_args!(
            "own-load: SAVE-DIR builder returned empty (cap={dir_cap} size={dir_size}) -- cannot locate .sl2"
        ));
        return None;
    }
    // The native dir uses backslashes (Windows under Proton); normalise for std::fs lookup.
    let dir_path = PathBuf::from(dir.replace('\\', "/"));
    // Asymmetric container rule (see `active_default_save_file_names`); no candidate means "no save".
    let candidates = active_default_save_file_names();
    let Some(path) = candidates
        .iter()
        .map(|name| dir_path.join(name))
        .find(|path| {
            std::fs::metadata(path)
                .map(|meta| meta.is_file() && meta.len() == crate::SAVE_OVERRIDE_EXPECTED_BYTES)
                .unwrap_or(false)
        })
    else {
        if missing_save_selection_pending() {
            append_autoload_debug(format_args!(
                "own-load: no loadable save under dir=\"{}\" while the missing-save picker is pending -- deferred without consuming the terminal rejection",
                dir_path.display()
            ));
            return None;
        }
        if !direct_save_file_source_active() {
            append_autoload_debug(format_args!(
                "own-load: no loadable default-user save under dir=\"{}\" -- tried {:?}; no staged source is active, so this ordinary absence is not a terminal staged-source rejection",
                dir_path.display(),
                candidates
            ));
            return None;
        }
        let fingerprint = own_load_save_rejection_signature(&dir_path, candidates);
        let observation = record_own_load_save_rejection(fingerprint);
        append_autoload_debug(format_args!(
            "own-load: no loadable save under dir=\"{}\" -- tried {:?} for the active mode; TERMINAL fail-closed rejection fingerprint=0x{fingerprint:016x} observation={observation:?} (no retry; restart/picker-source replacement required)",
            dir_path.display(),
            candidates
        ));
        return None;
    };
    match std::fs::read(&path) {
        Ok(mut bytes) => {
            normalize_save_bytes_to_active_steam_id(base, &mut bytes, "own-load-native-dir");
            append_autoload_debug(format_args!(
                "own-load: read save file \"{}\" ({} bytes) for slicing",
                path.display(),
                bytes.len()
            ));
            Some(bytes)
        }
        Err(e) => {
            append_autoload_debug(format_args!(
                "own-load: failed to read save file \"{}\": {e}",
                path.display()
            ));
            None
        }
    }
}

pub(crate) use er_title_flow::OWN_LOAD_STREAM_LOG_INTERVAL;
/// MoveMapStep step-machine state field offset (mms_state). The step machine commits its current
/// step at +0x48 (same layout as the title owner committed_state); STEP_WorldResWait == 3 is the
/// observed stall floor. Read [[InGameStep(owner+0x2e8)+0xe8]+0x48].
pub(crate) const MOVEMAPSTEP_STATE_48_OFFSET: usize = TITLE_OWNER_STATE_COMMITTED_OFFSET;

/// Per-frame own-load world-stream stall telemetry (pure reads): walks the world-load pump chain and
/// publishes it to the OWN_LOAD_STREAM_* oracle atomics plus a throttled log line, so a probe sees
/// whether anything advances. Called only inside the `own_load_enabled()` branch.
///
/// Chain:
///   title_owner+0x48 = committed/live title state (5 == PlayGame after SetState5)
///   title_owner+0x4c = requested/next title state
///   InGameStep = [title_owner+0x2e8] (load_job); MoveMapStep = [InGameStep+0xe8]
///   mms_state   = [MoveMapStep+0x48]      (STEP_WorldResWait == 3 == the stall floor)
///   resmgr      = [[MoveMapStep+0xf0]+0x10]; block_count = [resmgr+0xb3140]
///   req_coord   = [[MoveMapStep+0xf0]+0x2c]
///   iodev       = [base+IODEV_GLOBAL_RVA]; inflight = [iodev+0x10]; reqhandle = [iodev+0x20]
///   c30         = [gm+0xc30]
pub(crate) unsafe fn own_load_stream_telemetry(base: usize, gm: usize, title_owner: usize, n: u64) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let deref = |addr: usize| -> Option<usize> {
        match unsafe { safe_read_usize(addr) } {
            Some(v) if v != null => Some(v),
            _ => None,
        }
    };
    let owner_state = if title_owner != null {
        unsafe { safe_read_i32(title_owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD)
    } else {
        OWN_LOAD_STREAM_FIELD_UNREAD
    };
    let owner_req_state = if title_owner != null {
        unsafe { safe_read_i32(title_owner + TITLE_OWNER_STATE_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD)
    } else {
        OWN_LOAD_STREAM_FIELD_UNREAD
    };
    let ingame = if title_owner != null {
        deref(title_owner + TITLE_OWNER_JOB_OFFSET)
    } else {
        None
    };
    let movemapstep = ingame.and_then(|ig| deref(ig + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET));
    let mms_state = match movemapstep {
        Some(mms) => unsafe { safe_read_i32(mms + MOVEMAPSTEP_STATE_48_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let resmgr = movemapstep
        .and_then(|mms| deref(mms + MOVEMAPSTEP_WORLDRES_F0_OFFSET))
        .and_then(|wrm| deref(wrm + WORLDRES_RESMGR_10_OFFSET));
    let block_count = match resmgr {
        Some(rm) => unsafe { safe_read_i32(rm + RESMGR_BLOCK_COUNT_B3140_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let req_coord = match movemapstep.and_then(|mms| deref(mms + MOVEMAPSTEP_WORLDRES_F0_OFFSET)) {
        Some(wrm) => unsafe { safe_read_usize(wrm + WORLDRES_COORD_2C_OFFSET) }
            .map(|v| v as i64)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    // IO device: a `.data` global (2.7.2.0 0x4590430). On any other build `game_data_addr` returns
    // 0, which `deref` answers `None` for.
    let iodev = deref(er_game_base::mem::game_data_addr(
        base,
        IODEV_GLOBAL_RVA,
        "IODEV_GLOBAL_RVA",
    ));
    let io_inflight = match iodev {
        Some(dev) => unsafe { safe_read_usize(dev + IODEV_INFLIGHT_10_OFFSET) }
            .map(|v| v as i64)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let io_reqhandle = match iodev {
        Some(dev) => unsafe { safe_read_usize(dev + IODEV_REQHANDLE_20_OFFSET) }
            .map(|v| v as i64)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let c30 = if gm != null {
        unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD)
    } else {
        OWN_LOAD_STREAM_FIELD_UNREAD
    };
    OWN_LOAD_STREAM_OWNER_STATE.store(owner_state, Ordering::SeqCst);
    OWN_LOAD_STREAM_OWNER_REQ_STATE.store(owner_req_state, Ordering::SeqCst);
    OWN_LOAD_STREAM_MMS_STATE.store(mms_state, Ordering::SeqCst);
    OWN_LOAD_STREAM_BLOCK_COUNT.store(block_count, Ordering::SeqCst);
    OWN_LOAD_STREAM_REQ_COORD.store(req_coord, Ordering::SeqCst);
    OWN_LOAD_STREAM_IO_INFLIGHT.store(io_inflight, Ordering::SeqCst);
    OWN_LOAD_STREAM_IO_REQHANDLE.store(io_reqhandle, Ordering::SeqCst);
    OWN_LOAD_STREAM_C30.store(c30, Ordering::SeqCst);
    let frames = OWN_LOAD_STREAM_FRAMES.fetch_add(1, Ordering::SeqCst);
    if frames.is_multiple_of(OWN_LOAD_STREAM_LOG_INTERVAL) {
        let ig = ingame.unwrap_or(null);
        let mms = movemapstep.unwrap_or(null);
        let rm = resmgr.unwrap_or(null);
        append_autoload_debug(format_args!(
            "own-load-stream: frame={frames} (n={n}) owner_state={owner_state} owner_req={owner_req_state} ingame=0x{ig:x} mms=0x{mms:x} mms_state={mms_state} resmgr=0x{rm:x} block_count={block_count} req_coord=0x{req_coord:x} io_inflight=0x{io_inflight:x} io_reqhandle=0x{io_reqhandle:x} c30=0x{c30:x}"
        ));
    }
}

/// Diagnostic throttle for `own_load_m28_dispatch`: log the first head entries, then every INTERVALth.
pub(crate) use er_telemetry_core::counters::OWN_LOAD_M28_DISPATCH_DIAG_CALLS;
const OWN_LOAD_M28_DISPATCH_DIAG_HEAD: usize = 8;
const OWN_LOAD_M28_DISPATCH_DIAG_INTERVAL: usize = 600;

/// Own-load m28 lever, read-only verify pass. `block` is the matched player-area (m28, 0x1c) resmgr
/// entry. The intended dispatch calls `FD4::FD4FileCap::AddDefaultFileLoadProcess(cap, lp)` per
/// FD4FileCap (+0x40, +0x48; skipping null, resident `loadState +0x88 == 4`, or already-dispatched
/// caps, with `lp` from +0x78), which self-enqueues world-asset IO (RequestDCX ->
/// RSResourceFileRequest -> GLOBAL_LoadManager) and never touches save IO.
unsafe fn own_load_m28_dispatch(
    base: usize,
    block: usize,
    deref: &impl Fn(usize) -> Option<usize>,
) {
    // Runs once per matched block per observer frame: log the first few calls, then every
    // OWN_LOAD_M28_DISPATCH_DIAG_INTERVAL-th. Any line proves the gate passed.
    let diag_n = OWN_LOAD_M28_DISPATCH_DIAG_CALLS.fetch_add(1, Ordering::SeqCst);
    let diag = diag_n < OWN_LOAD_M28_DISPATCH_DIAG_HEAD
        || diag_n.is_multiple_of(OWN_LOAD_M28_DISPATCH_DIAG_INTERVAL);
    // The resmgr 0xb3030 array entry is a wrapper (WorldBlockData), not the WorldBlockRes: its
    // +0x40/+0x48 are unrelated (null at runtime). The engine reaches the WorldBlockRes (caps at
    // +0x40/+0x48, phase at +0x35) via `block->vtable[+0x10](block)` (1.16.2: canonical scanner
    // 0x14066d3e0; phase handlers 0x1406157f0 / 0x140615340). Calling that getter from here
    // AV-faulted twice (process_exited_before_ready @ ~767 game-task ticks, no diag line), and an AV
    // is not a panic `catch_unwind` can contain, so this pass makes no native call: it records the
    // getter address and sweeps the wrapper's fields.
    let Some(vtbl) = deref(block) else {
        return;
    };
    let getter_addr = deref(vtbl + BLOCK_LOADSTATE_GETTER_VT_10_OFFSET).unwrap_or(0);
    if diag {
        let q = |off: usize| deref(block + off).unwrap_or(0);
        append_autoload_debug(format_args!(
            "own-load-m28-dispatch: VERIFY block=0x{block:x} vtbl=0x{vtbl:x} getter@vt+0x10=0x{getter_addr:x} base=0x{base:x} call#{diag_n}"
        ));
        append_autoload_debug(format_args!(
            "own-load-m28-dispatch: WRAP-SWEEP block=0x{block:x} +00=0x{:x} +08=0x{:x} +10=0x{:x} +18=0x{:x} +20=0x{:x} +28=0x{:x} +30=0x{:x} +38=0x{:x} +40=0x{:x} +48=0x{:x} +50=0x{:x} +58=0x{:x} +60=0x{:x} +68=0x{:x} +70=0x{:x} +78=0x{:x} +80=0x{:x} +88=0x{:x} +90=0x{:x} +98=0x{:x} +a0=0x{:x} +a8=0x{:x}",
            q(0x00),
            q(0x08),
            q(0x10),
            q(0x18),
            q(0x20),
            q(0x28),
            q(0x30),
            q(0x38),
            q(0x40),
            q(0x48),
            q(0x50),
            q(0x58),
            q(0x60),
            q(0x68),
            q(0x70),
            q(0x78),
            q(0x80),
            q(0x88),
            q(0x90),
            q(0x98),
            q(0xa0),
            q(0xa8)
        ));
        // Container layout (decoded from getter 2.7.2.0 0x140630770): WorldBlockRes elements in an
        // inline array at *(block+0xce0), count *(block+0xcd8), stride 0xb98; caps at
        // element+0x40/+0x48. Dumps element 0 and cap0's loadState(+0x88)/lp(+0x78).
        let count =
            unsafe { safe_read_i32(block + WORLDBLOCK_CONTAINER_COUNT_CD8_OFFSET) }.unwrap_or(-1);
        let arr = deref(block + WORLDBLOCK_CONTAINER_ARRAY_CE0_OFFSET).unwrap_or(0);
        let elem0 = arr; // element 0 = arr + 0*0xb98
        let e_phase =
            unsafe { safe_read_i32(elem0 + BLOCK_LOADSTATE_PHASE_35_OFFSET) }.unwrap_or(-1) & 0xff;
        let cap0 = deref(elem0 + WORLDBLOCKRES_FILECAP_40_OFFSET).unwrap_or(0);
        let cap1 = deref(elem0 + WORLDBLOCKRES_FILECAP2_48_OFFSET).unwrap_or(0);
        let c0_ls = unsafe { safe_read_i32(cap0 + FILECAP_LOADSTATE_88_OFFSET) }.unwrap_or(-1);
        let c0_lp = deref(cap0 + FILECAP_LOAD_PROCESS_78_OFFSET).unwrap_or(0);
        let c0_90 = deref(cap0 + 0x90).unwrap_or(0);
        append_autoload_debug(format_args!(
            "own-load-m28-dispatch: CONTAINER block=0x{block:x} count={count} arr=0x{arr:x} stride=0x{stride:x} elem0=0x{elem0:x} elem0_phase=0x{e_phase:x} cap0(+0x40)=0x{cap0:x} cap1(+0x48)=0x{cap1:x} | cap0+0x78(lp)=0x{c0_lp:x} cap0+0x88(loadState)={c0_ls} cap0+0x90=0x{c0_90:x}",
            stride = WORLDBLOCKRES_ELEM_STRIDE_B98
        ));
    }
}

/// Recurring world-stream observer (pure reads), called from the per-frame game task, since the
/// title-phase own_stepper_idx10 stops ticking once SetState5 starts. Runs only once
/// `OWN_LOAD_CONTINUE_FIRED` is set.
///
/// Reads from the title owner + InGameStep cached at fire time, so it observes through the whole
/// loading screen:
///   owner       = OWN_LOAD_OWNER_CACHED              (cached at continue_confirm fire)
///   InGameStep  = OWN_LOAD_INGAMESTEP_CACHED         (== owner+0x2e8 at fire; non-null at frame 0)
///   MoveMapStep = [InGameStep+0xe8]                  (INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET)
///   mms_state   = [MoveMapStep+0x48]                 (MOVEMAPSTEP_STATE_48_OFFSET; 3 == WorldResWait)
///   resmgr      = [[MoveMapStep+0xf0]+0x10]          (MOVEMAPSTEP_WORLDRES_F0_OFFSET / WORLDRES_RESMGR_10_OFFSET)
///   block_count = [resmgr+0xb3140]                   (RESMGR_BLOCK_COUNT_B3140_OFFSET)
///   owner_state = [owner+0x48]                       (TITLE_OWNER_STATE_COMMITTED_OFFSET)
///   c30         = [gm+0xc30]                          (GAME_MAN_SAVED_MAP_C30_OFFSET)
///   player_present is resolved by the caller (WorldChrMan/PlayerIns) and passed in.
///
/// `frame=N` (OWN_LOAD_STREAM_RECUR_FRAMES) advances every active frame. Publishes the same
/// oracle_own_load_stream_* fields.
pub(crate) unsafe fn own_load_stream_observe_recurring(
    base: usize,
    gm: usize,
    player_present: bool,
) {
    if !OWN_LOAD_CONTINUE_FIRED.load(Ordering::SeqCst) {
        return;
    }
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let deref = |addr: usize| -> Option<usize> {
        match unsafe { safe_read_usize(addr) } {
            Some(v) if v != null && v != 0 => Some(v),
            _ => None,
        }
    };
    let owner = OWN_LOAD_OWNER_CACHED.load(Ordering::SeqCst);
    let ingame_cached = OWN_LOAD_INGAMESTEP_CACHED.load(Ordering::SeqCst);
    // owner+0x48 committed state (5 == PlayGame after SetState5).
    let owner_state = if owner != null && owner != 0 {
        unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD)
    } else {
        OWN_LOAD_STREAM_FIELD_UNREAD
    };
    let owner_req_state = if owner != null && owner != 0 {
        unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD)
    } else {
        OWN_LOAD_STREAM_FIELD_UNREAD
    };
    // Prefer the cached InGameStep; if that snapshot is null/0, re-derive from the cached owner.
    let ingame = if ingame_cached != null && ingame_cached != 0 {
        Some(ingame_cached)
    } else if owner != null && owner != 0 {
        deref(owner + TITLE_OWNER_JOB_OFFSET)
    } else {
        None
    };
    let movemapstep = ingame.and_then(|ig| deref(ig + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET));
    let mms_state = match movemapstep {
        Some(mms) => unsafe { safe_read_i32(mms + MOVEMAPSTEP_STATE_48_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let resmgr = movemapstep
        .and_then(|mms| deref(mms + MOVEMAPSTEP_WORLDRES_F0_OFFSET))
        .and_then(|wrm| deref(wrm + WORLDRES_RESMGR_10_OFFSET));
    let block_count = match resmgr {
        Some(rm) => unsafe { safe_read_i32(rm + RESMGR_BLOCK_COUNT_B3140_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let req_coord = match movemapstep.and_then(|mms| deref(mms + MOVEMAPSTEP_WORLDRES_F0_OFFSET)) {
        Some(wrm) => unsafe { safe_read_usize(wrm + WORLDRES_COORD_2C_OFFSET) }
            .map(|v| v as i64)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    // Same `.data` global as in `own_load_stream_telemetry`.
    let iodev = deref(er_game_base::mem::game_data_addr(
        base,
        IODEV_GLOBAL_RVA,
        "IODEV_GLOBAL_RVA",
    ));
    let io_inflight = match iodev {
        Some(dev) => unsafe { safe_read_usize(dev + IODEV_INFLIGHT_10_OFFSET) }
            .map(|v| v as i64)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let io_reqhandle = match iodev {
        Some(dev) => unsafe { safe_read_usize(dev + IODEV_REQHANDLE_20_OFFSET) }
            .map(|v| v as i64)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let c30 = if gm != null && gm != 0 {
        unsafe { safe_read_i32(gm + GAME_MAN_SAVED_MAP_C30_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD)
    } else {
        OWN_LOAD_STREAM_FIELD_UNREAD
    };
    let player_present_i64 = i64::from(player_present);
    // play_game_submit handoff: InGameStep+0xd8 = pending phase, InGameStep+0x100 = requested
    // BlockId (== saved BlockId means play_game_submit ran).
    let ingame_phase = match ingame {
        Some(ig) => unsafe { safe_read_i32(ig + INGAMESTEP_PHASE_D8_OFFSET) }
            .map(i64::from)
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    let req_blockid = match ingame {
        Some(ig) => unsafe { safe_read_usize(ig + INGAMESTEP_REQ_BLOCKID_100_OFFSET) }
            .map(|v| i64::from(v as u32))
            .unwrap_or(OWN_LOAD_STREAM_FIELD_UNREAD),
        None => OWN_LOAD_STREAM_FIELD_UNREAD,
    };
    // resmgr block-array scan (pure reads): count registered blocks whose areaId matches the one in
    // req_coord (low dword's high byte), separating a registration gap from a streaming stall, and
    // sample distinct areaIds. Clamped to OBSERVER_BLOCK_SCAN_CAP.
    let target_area: u8 = if req_coord != OWN_LOAD_STREAM_FIELD_UNREAD {
        (((req_coord as u32) >> TARGET_AREA_FROM_COORD_SHIFT) & TARGET_AREA_FROM_COORD_MASK) as u8
    } else {
        0
    };
    let mut target_block_count: i64 = 0;
    let mut distinct_areaids: Vec<u8> = Vec::with_capacity(OBSERVER_AREAID_SAMPLE_MAX);
    let mut scan_chain_ok = false;
    if let (Some(rm), true) = (resmgr, block_count != OWN_LOAD_STREAM_FIELD_UNREAD)
        && block_count > 0
    {
        scan_chain_ok = true;
        let base_arr = rm + RESMGR_BLOCK_ARRAY_B3030_OFFSET;
        let n = block_count.min(OBSERVER_BLOCK_SCAN_CAP);
        let mut i: i64 = 0;
        while i < n {
            let slot = base_arr + (i as usize) * BLOCK_ENTRY_STRIDE;
            if let Some(block) = deref(slot)
                && let Some(inner) = deref(block + BLOCK_INNER_8_OFFSET)
                && let Some(area_u8) = unsafe { safe_read_usize(inner + BLOCK_AREA_C_OFFSET) }
                    .map(|v| (v as u32 & TARGET_AREA_FROM_COORD_MASK) as u8)
            {
                if area_u8 == target_area {
                    target_block_count += 1;
                    if own_dispatch_enabled() && OWN_LOAD_CONTINUE_FIRED.load(Ordering::SeqCst) {
                        unsafe {
                            own_load_m28_dispatch(base, block, &deref);
                        }
                    }
                }
                if distinct_areaids.len() < OBSERVER_AREAID_SAMPLE_MAX
                    && !distinct_areaids.contains(&area_u8)
                {
                    distinct_areaids.push(area_u8);
                }
            }
            i += 1;
        }
    }
    let target_block_present: i64 = if scan_chain_ok {
        i64::from(target_block_count > 0)
    } else {
        OWN_LOAD_STREAM_FIELD_UNREAD
    };
    OWN_LOAD_STREAM_OWNER_STATE.store(owner_state, Ordering::SeqCst);
    OWN_LOAD_STREAM_OWNER_REQ_STATE.store(owner_req_state, Ordering::SeqCst);
    OWN_LOAD_STREAM_MMS_STATE.store(mms_state, Ordering::SeqCst);
    OWN_LOAD_STREAM_BLOCK_COUNT.store(block_count, Ordering::SeqCst);
    OWN_LOAD_STREAM_REQ_COORD.store(req_coord, Ordering::SeqCst);
    OWN_LOAD_STREAM_IO_INFLIGHT.store(io_inflight, Ordering::SeqCst);
    OWN_LOAD_STREAM_IO_REQHANDLE.store(io_reqhandle, Ordering::SeqCst);
    OWN_LOAD_STREAM_C30.store(c30, Ordering::SeqCst);
    OWN_LOAD_STREAM_PLAYER_PRESENT.store(player_present_i64, Ordering::SeqCst);
    OWN_LOAD_STREAM_INGAME_PHASE.store(ingame_phase, Ordering::SeqCst);
    OWN_LOAD_STREAM_REQ_BLOCKID.store(req_blockid, Ordering::SeqCst);
    OWN_LOAD_STREAM_TARGET_BLOCK_PRESENT.store(target_block_present, Ordering::SeqCst);
    // From `wbr_update_hook`; see the WorldBlockRes::Update section for how to read them.
    let wbr_calls = OWN_LOAD_WBR_UPDATE_CALLS.load(Ordering::SeqCst);
    let wbr_max_phase = OWN_LOAD_WBR_MAX_PHASE.load(Ordering::SeqCst);
    let wbr_any_gate_set = OWN_LOAD_WBR_ANY_GATE_SET.load(Ordering::SeqCst);
    let frames = OWN_LOAD_STREAM_RECUR_FRAMES.fetch_add(1, Ordering::SeqCst);
    if frames.is_multiple_of(OWN_LOAD_STREAM_LOG_INTERVAL) {
        let ig = ingame.unwrap_or(null);
        let mms = movemapstep.unwrap_or(null);
        let rm = resmgr.unwrap_or(null);
        append_autoload_debug(format_args!(
            "own-load-stream: frame={frames} (recurring) owner=0x{owner:x} owner_state={owner_state} owner_req={owner_req_state} ingame=0x{ig:x} mms=0x{mms:x} mms_state={mms_state} resmgr=0x{rm:x} block_count={block_count} req_coord=0x{req_coord:x} io_inflight=0x{io_inflight:x} io_reqhandle=0x{io_reqhandle:x} c30=0x{c30:x} player_present={player_present} wbr_update_calls={wbr_calls} wbr_max_phase=0x{wbr_max_phase:x} wbr_any_gate_set={wbr_any_gate_set}"
        ));
        // MenuJob slot: the native Continue installs the deser->map-load CS::MenuJob at owner+0x130,
        // which STEP_MenuJobWait ticks via ExecuteMenuJob.
        let menujob = if owner != null {
            deref(owner + 0x130).unwrap_or(0)
        } else {
            0
        };
        let menujob_vt = if menujob != 0 {
            deref(menujob).unwrap_or(0)
        } else {
            0
        };
        // owner+0x130 is non-null on our path (the job is pre-built); the question is whether it was
        // started. The state field is ~+0x10 (1.16.1 FUN_1407915b0 dispatches on *(this+0x10));
        // natively it advances 0->1->2->3->5->6. Neighbors are swept too.
        let js = |off: usize| {
            if menujob != 0 {
                unsafe { safe_read_i32(menujob + off) }.unwrap_or(-1)
            } else {
                -1
            }
        };
        append_autoload_debug(format_args!(
            "own-load-menujob: frame={frames} owner=0x{owner:x} owner+0x130=0x{menujob:x} vt=0x{menujob_vt:x} state[+08]={} [+10]={} [+14]={} [+18]={} [+20]={} (job pre-built; watching if it ever STARTS)",
            js(0x08),
            js(0x10),
            js(0x14),
            js(0x18),
            js(0x20)
        ));
        // Absent target block => registration gap; present but stuck => streaming.
        let present = target_block_present == i64::from(true);
        append_autoload_debug(format_args!(
            "own-load-blocks: frame={frames} ingame_phase={ingame_phase} req_blockid=0x{req_blockid:x} target_area=0x{target_area:x} target_block_present={present} target_block_count={target_block_count} areaids={distinct_areaids:02x?}"
        ));
    }
}
