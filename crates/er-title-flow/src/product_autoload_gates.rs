use std::{
    ffi::c_void,
    fmt::Write as _,
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex, Once, OnceLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use std::os::windows::ffi::OsStrExt as _;

use eldenring::{
    cs::{CSTaskGroupIndex, CSTaskImp, ChrInsExt, GameMan, PlayerIns},
    fd4::FD4TaskData,
};
use er_hook::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook};
use er_save_loader::{GameManTelemetry, SaveLoadContext, SaveLoadMethod, SaveLoader};
use er_tpf::{DdsHeaderMode, DdsImage, Tpf};
use fromsoftware_shared::{FromStatic, InstanceError, SharedTaskImpExt};
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, RECT, WPARAM},
        System::{
            LibraryLoader::{GetModuleHandleA, GetProcAddress},
            Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery},
            SystemServices::DLL_PROCESS_ATTACH,
            Threading::GetCurrentProcessId,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_KEYDOWN,
            WM_KEYUP,
        },
    },
    core::{BOOL, PCSTR},
};

#[allow(unused_imports)]
use crate::compat::*;
#[allow(unused_imports)]
use crate::compat::*;

pub fn arm_product_autoload_from_request(request: &SaveLoader) {
    // Product autoload is the release/default behavior. Do not make it depend on smoke-only env
    // variables, `er-quickload-autoload.txt`, or the experimental DirectMenuLoad method: the title/menu
    // visual suppression is also default-on for real runs, so leaving the load driver unarmed creates
    // a release soft lock (hidden native menu with no product-core load tick). Explicit no-autoload,
    // telemetry-only, and native-profile-capture runs remain opt-out/diagnostic paths.
    //
    // Product autoload stays armed even during a missing-save boot: this arm runs once at DllMain,
    // and gating it on the (then-pending) missing-save latch would leave it unarmed forever, so the
    // load never resumes after the pick. The world-load drive is instead gated dynamically in
    // `own_stepper_enabled()` on `missing_save_selection_pending()`, which re-enables the frame the
    // pick clears the latch. The loading bar advances normally and sticks at the save-check (the
    // ShowProgressJob continue-loop) with the overlay picker on top; the pick resumes it.
    if !autoload_disabled() && !save_override_telemetry_only() && !native_profile_capture_enabled()
    {
        PRODUCT_AUTOLOAD_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }

    // Arm additional menu-free path flags from the reliable autoload-file channel, independent of slot
    // and method, so own_stepper_enabled()/cold_char_mount_enabled() do not depend on env-var
    // propagation through Proton or game_directory_path() trigger-file resolution.
    if request.own_stepper() {
        OWN_STEPPER_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    if request.cold_char_mount() {
        COLD_CHAR_MOUNT_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    if request.own_load() {
        // own_load drives through the idx10 detour (own_stepper_idx10), so arm the own_stepper file
        // flag too -- that is what makes own_stepper_patch_once install the detour so our handler
        // runs each frame. own_load takes precedence inside the handler (like cold_char_mount).
        OWN_LOAD_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_STEPPER_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    if request.own_load_continue() {
        // The final guarded world-stream step rides on the same own_load probe (own_load_drive runs
        // the proven verify-only parse, then fires the guarded continue). Arm own_load too so the
        // probe actually runs even if only own_load_continue was set in the autoload file.
        OWN_LOAD_CONTINUE_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_LOAD_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_STEPPER_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    if request.own_dispatch() {
        // The m28 direct-enqueue lever rides the same own-load path: it only fires after our
        // continue_confirm sets OWN_LOAD_CONTINUE_FIRED. Arm own_load + own_load_continue too so the
        // path that sets that flag actually runs when only own_dispatch was set in the autoload file.
        OWN_DISPATCH_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_LOAD_CONTINUE_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_LOAD_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_STEPPER_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    if request.own_load_install_job() {
        // The LoadGame-job install lever rides the same own-load path: it runs instead of the
        // continue_confirm/SetState5 step at the end of own_load_drive. Arm own_load (+ own_stepper,
        // which installs the idx10 detour that runs own_load_drive) so the probe actually runs even if
        // only own_load_install_job was set in the autoload file. Deliberately does not arm
        // own_load_continue (the save-writing SetState5 lever): this is the non-SetState5 alternative.
        OWN_LOAD_INSTALL_JOB_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_LOAD_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_STEPPER_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    if request.own_load_pump() {
        // Path B private-pump lever ("own the load"): builds the LoadGame job with real mss-derived ctx
        // then ticks its Run privately each frame to completion + drives the transition on Success. Rides
        // the same own-load path: it runs instead of the install/continue step at the end of
        // own_load_drive. Arm own_load (+ own_stepper, which installs the idx10 detour that runs
        // own_load_drive) so the probe actually runs even if only own_load_pump was set in the autoload
        // file. Does not arm own_load_continue here -- the pump fires the guarded SetState5 transition
        // itself only after the pumped job reaches Success.
        OWN_LOAD_PUMP_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_LOAD_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
        OWN_STEPPER_FILE_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
    if let Some(slot) = request.slot() {
        if slot < OWN_STEPPER_SLOT_ZERO {
            return;
        }

        // OWN_STEPPER_SLOT is the shared target slot for the menu-free own_stepper /
        // native_fullread / cold_char_mount / native-continue paths and the experimental menu-driven
        // product_core path. Set it whenever a valid slot is configured, regardless of method, so the
        // known-good zero-input smoke path does not depend on a fragile env-method side effect.
        OWN_STEPPER_SLOT.store(slot, Ordering::SeqCst);
    }
    if request.method() == SaveLoadMethod::DirectMenuLoad && experimental_direct_menu_load_enabled()
    {
        // Kept as an explicit diagnostic/direct-menu compatibility path. The release/default arm above
        // is what makes a plain ME3-loaded DLL work without hidden env vars.
        PRODUCT_AUTOLOAD_ARMED.store(OWN_STEPPER_CALL_INC, Ordering::SeqCst);
    }
}
pub fn product_core_ready_blocker_label(blocker: usize) -> &'static str {
    match blocker {
        PRODUCT_CORE_BLOCKER_UNSEEN => "unseen",
        PRODUCT_CORE_BLOCKER_READY => "ready",
        PRODUCT_CORE_BLOCKER_NO_TITLE_OWNER => "no_title_owner",
        PRODUCT_CORE_BLOCKER_TITLE_OWNER_STATE => "title_owner_state",
        PRODUCT_CORE_BLOCKER_TITLE_TABLE => "title_table",
        PRODUCT_CORE_BLOCKER_SESSION => "session",
        PRODUCT_CORE_BLOCKER_GAME_DATA_MAN => "game_data_man",
        PRODUCT_CORE_BLOCKER_PROFILE_SUMMARY => "profile_summary",
        PRODUCT_CORE_BLOCKER_IODEV => "iodev",
        PRODUCT_CORE_BLOCKER_HEAP_ALLOCATOR => "heap_allocator",
        PRODUCT_CORE_BLOCKER_TITLE_DIALOG => "title_dialog",
        PRODUCT_CORE_BLOCKER_PRESS_START => "press_start",
        PRODUCT_CORE_BLOCKER_TITLE_STATE => "title_state",
        _ => "unknown",
    }
}
/// Read-only runtime validation for the SelectBot selection-injection lane.
///
/// Static RE (runs 300/301) decoded the pump's selection path but the SelectBot
/// registry is FromSoftware's internal test-automation channel, so it may be
/// empty/inactive in the retail build. Before reversing the registry write API
/// and attempting an injection, this samples the live state each frame: the
/// SimpleTitleStep owner state (+0x4c), title queue (+0x128), parsed selection
/// (+0x130), the registry root pointer ([0x143d8e400]) and the load-active gate
/// byte ([0x143d8c740]). It never writes game memory. A non-null registry with
/// an idle pump (state stable, queue/selection empty, gate 0) confirms the
/// injection target is real and reachable; a null registry means the SelectBot
/// harness is not initialized and the lane needs a different entry.
pub unsafe fn selectbot_probe_once(module_base: usize, tick: u64) {
    if tick % TITLE_JOB_OBSERVE_TICK_INTERVAL != TITLE_OWNER_SCAN_START_ADDRESS as u64 {
        return;
    }
    // Owner-independent module globals: sample these always. After the latch
    // advances the inner TitleStep to Finish (state 11 -> -1) the inner owner is
    // torn down, but `pump_ran` (does the outer MenuLoop spin up?) and the latch
    // byte live in module globals, so we must still capture them post-cascade.
    // Each is a build-checked address read through a fault-tolerant reader: `game_data_addr`
    // answers 0 on any other build, and a raw read of 0 would crash the boot being observed.
    let registry = read_global_ptr(
        module_base,
        SELECTBOT_REGISTRY_GLOBAL_RVA,
        "SELECTBOT_REGISTRY_GLOBAL_RVA",
    );
    let load_gate = read_global_u8(
        module_base,
        SELECTBOT_LOAD_GATE_RVA,
        "SELECTBOT_LOAD_GATE_RVA",
    );
    let input_manager = read_global_ptr(
        module_base,
        SELECTBOT_INPUT_MANAGER_GLOBAL_RVA,
        "SELECTBOT_INPUT_MANAGER_GLOBAL_RVA",
    );
    let pump_ran = if input_manager != TITLE_OWNER_SCAN_START_ADDRESS {
        unsafe { *((input_manager + SELECTBOT_PUMP_RAN_FLAG_OFFSET) as *const u8) }
    } else {
        DIRECT_INPUT_FAILURE_HRESULT as u8
    };
    let Some(owner) = (unsafe { title_owner(module_base) }) else {
        append_autoload_debug(format_args!(
            "selectbot_probe: owner not resolved registry={registry:#x} load_gate={load_gate} input_mgr={input_manager:#x} pump_ran={pump_ran} tick={tick}"
        ));
        return;
    };
    let state = unsafe { *(owner.add(TITLE_OWNER_STATE_OFFSET) as *const i32) };
    let queue128 = unsafe { *(owner.add(SELECTBOT_OWNER_TITLE_QUEUE_128_OFFSET) as *const usize) };
    let selection130 =
        unsafe { *(owner.add(SELECTBOT_OWNER_PARSED_SELECTION_130_OFFSET) as *const i32) };
    append_autoload_debug(format_args!(
        "selectbot_probe: state={state} queue128={queue128:#x} selection130={selection130} registry={registry:#x} load_gate={load_gate} input_mgr={input_manager:#x} pump_ran={pump_ran} tick={tick}"
    ));
    // Title-accept experiment: set the proceed latch [0x143d8c740]=1 once,
    // only while the inner owner is confirmed at MenuJobWait (state 10), so the
    // native MenuJobWait handler advances itself to state 11 (Finish) on its next
    // tick. Sampling continues above so the cascade (state, pump_ran, registry) is
    // observed after the write. Gated separately from the read-only probe.
    if title_proceed_gate_enabled()
        && state == TITLE_STEP_MENU_JOB_WAIT_STATE
        && !TITLE_PROCEED_GATE_FIRED.swap(true, Ordering::SeqCst)
    {
        let stored = unsafe {
            write_global_u8(
                module_base,
                SELECTBOT_LOAD_GATE_RVA,
                "SELECTBOT_LOAD_GATE_RVA",
                TITLE_PROCEED_GATE_SET_VALUE,
            )
        };
        let after = read_global_u8(
            module_base,
            SELECTBOT_LOAD_GATE_RVA,
            "SELECTBOT_LOAD_GATE_RVA",
        );
        append_autoload_debug(format_args!(
            "title_proceed_gate: stored={stored} value={after} at state {state} tick={tick}"
        ));
    }
    // Satisfy the global menu-accept side-effect zero-input. At the parked
    // press-any-button title (state 10), set the global accept byte 0x144590c7c=1 once so the
    // native TitleTopDialog::update runs the open-menu registrar on its own next tick -- the
    // natural advance (builds Continue/Load + transfers focus -> select-layer/router_this), which
    // a direct registrar self-fire could not do without spawning a competing dialog that reverted.
    // Not an input event (this is the decoded accept flag, like the ToS-accepted flag). Gated off
    // by default. Sampling above continues so the cascade (menu_opened, router_this) is observed.
    if title_accept_byte_gate_enabled()
        && state == TITLE_STEP_MENU_JOB_WAIT_STATE
        && !TITLE_ACCEPT_BYTE_GATE_FIRED.swap(true, Ordering::SeqCst)
    {
        let stored = unsafe {
            write_global_u8(
                module_base,
                TITLE_GLOBAL_ACCEPT_BYTE_RVA,
                "TITLE_GLOBAL_ACCEPT_BYTE_RVA",
                TITLE_PROCEED_GATE_SET_VALUE,
            )
        };
        let after = read_global_u8(
            module_base,
            TITLE_GLOBAL_ACCEPT_BYTE_RVA,
            "TITLE_GLOBAL_ACCEPT_BYTE_RVA",
        );
        append_autoload_debug(format_args!(
            "title_accept_byte_gate: stored={stored} value={after} at state {state} tick={tick} -- zero-input natural menu-open"
        ));
    }
}
/// Recipe A: arm the game's own built-in title autoload with zero input.
///
/// The save-manager per-frame update (1.16.2 `0x14067f5d0`) performs an autoload when the
/// save slot (`GameMan+0xac0`) is set and the force flag `0x143d8c740` is non-zero
/// — it primes the world/streaming subsystems through the game's own state
/// machine (which `force_play_game` bypassed). So we set the slot via the native
/// setter `0x67bb10` and raise the force flag once, then let the engine load.
/// The slot must be armed first: raising the flag with the slot at -1 is a Finish teardown with
/// no load armed, which crashes.
pub unsafe fn native_autoload_once(module_base: usize, slot: i32, tick: u64) {
    if tick < TITLE_NATIVE_JOB_MIN_TICK {
        return;
    }
    let game_man = game_man_ptr_or_null();
    if game_man == TITLE_OWNER_SCAN_START_ADDRESS {
        return;
    }
    let save_state =
        unsafe { *((game_man + GAME_MAN_SAVE_STATE_B80_OFFSET) as *const u8) };
    if NATIVE_AUTOLOAD_ARMED.load(Ordering::SeqCst) {
        // Observe the load cascade after arming.
        if tick % TITLE_JOB_OBSERVE_TICK_INTERVAL == TITLE_OWNER_SCAN_START_ADDRESS as u64 {
            let slot_now =
                unsafe { *((game_man + FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET) as *const i32) };
            let load14 =
                unsafe { *((game_man + FORCE_PLAY_GAME_GM_LOAD_VALUE_14_OFFSET) as *const i32) };
            let latch = read_global_u8(
                module_base,
                SELECTBOT_LOAD_GATE_RVA,
                "SELECTBOT_LOAD_GATE_RVA",
            );
            let b72 = unsafe { *((game_man + GAME_MAN_ARM_FLAG_B72_OFFSET) as *const u8) };
            let csfeman = unsafe {
                *((er_game_base::mem::game_data_addr(
                    module_base,
                    CSFEMAN_SINGLETON_RVA,
                    "CSFEMAN_SINGLETON_RVA",
                )) as *const usize)
            };
            append_autoload_debug(format_args!(
                "native_autoload: observe slot={slot_now} b80={save_state} load14={load14} latch={latch} b72={b72} csfeman=0x{csfeman:x} tick={tick}"
            ));
        }
        return;
    }
    if save_state != TITLE_NATIVE_JOB_TASK_DATA_ZERO {
        append_autoload_debug(format_args!(
            "native_autoload: SL device busy (saveState b80={save_state}) before arm; skipping tick={tick}"
        ));
        return;
    }
    // The latch 0x143d8c740 must stay clear (setting it aborts the load, per disasm); the arm flag
    // is [GameMan+0xb72]=1.
    let latch_before = read_global_u8(
        module_base,
        SELECTBOT_LOAD_GATE_RVA,
        "SELECTBOT_LOAD_GATE_RVA",
    );
    let set_save_slot: unsafe extern "system" fn(i32) = unsafe {
        std::mem::transmute(
            match title_fn(
                FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
                "FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    unsafe { set_save_slot(slot) };
    let slot_after = unsafe { *((game_man + FORCE_PLAY_GAME_GM_SLOT_AC0_OFFSET) as *const i32) };
    unsafe {
        *((game_man + GAME_MAN_ARM_FLAG_B72_OFFSET) as *mut u8) = TITLE_PROCEED_GATE_SET_VALUE;
    }
    NATIVE_AUTOLOAD_ARMED.store(true, Ordering::SeqCst);
    let csfeman = unsafe {
        *((er_game_base::mem::game_data_addr(
            module_base,
            CSFEMAN_SINGLETON_RVA,
            "CSFEMAN_SINGLETON_RVA",
        )) as *const usize)
    };
    append_autoload_debug(format_args!(
        "native_autoload: armed slot={slot_after} b72=1 latch_left={latch_before} b80={save_state} csfeman=0x{csfeman:x} tick={tick}"
    ));
}
/// Report the title dialog a switch left standing over the world, and leave it alone.
///
/// Neither engine call closes it. `TITLE_TOP_DIALOG_CLEANUP_RVA` (1.16.2 `0x1409a8890`) is
/// `CS::TitleTopDialog::~TitleTopDialog`: it restores the vtable, frees the +0xd60 allocation,
/// destroys six `CSScaleformValue`s and chains to `~MenuWindow` (1.16.2 `FUN_1407430c0`), but
/// deregisters nothing, so the object stays in owner+0xe0's `DLFixedVector<MenuWindow*>` and keeps
/// being pumped (live 1.17.1 process 2026-09-11: owner+0x128 still 1, the `MenuWindow::Close`
/// latch at +0x3b0 still 0, six minutes later). `CloseAsFailed(MenuWindow*)` sets a terminal
/// result and calls `MenuWindow::Close`, but the deregistration lives in
/// `MENU_WINDOW_JOB_FINALIZE_RVA` (`0x1407aed70`; 1.16.2 `FUN_1407ada40`), which runs only when the
/// window's `MenuWindowJob` runs, and after a switch commits it does not; tried live, it left a
/// registered, undrawn window holding the player's input (`owner_window_count 1->1`).
///
/// The dialog is built during the switch, which drops to the title on its way through
/// (`oracle_world_lost_to_title`); that is the defect to fix. The count printed is the field
/// `oracle_title_owner_menu_window_count` samples.
pub unsafe fn cleanup_title_dialog_after_world_once(module_base: usize, frame: u64) {
    static CLOSE_REQUESTED_FOR_DIALOG: AtomicUsize =
        AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
    static NO_OWNER_LOGGED: AtomicUsize = AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
    static WRONG_VTABLE_LOGGED: AtomicUsize = AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
    if !cleanup_title_dialog_after_world_enabled() {
        return;
    }
    let Some(owner_ptr) = (unsafe { title_owner(module_base) }) else {
        // Once, not every frame: this runs on the game task and the old body could only ever log
        // here a single time because its own latch had already burned.
        if NO_OWNER_LOGGED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
            == TITLE_OWNER_SCAN_START_ADDRESS
        {
            append_autoload_debug(format_args!(
                "title-dialog-close: skipped frame={frame} no title owner"
            ));
        }
        return;
    };
    let owner_addr = owner_ptr as usize;
    let dialog = unsafe { safe_read_usize(owner_addr + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }
        .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    if dialog == TITLE_OWNER_SCAN_START_ADDRESS {
        return;
    }
    if CLOSE_REQUESTED_FOR_DIALOG.load(Ordering::SeqCst) == dialog {
        return;
    }
    let dialog_vt = unsafe { safe_read_usize(dialog) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    let expected_vt = er_game_base::mem::game_data_addr(
        module_base,
        TITLE_TOP_DIALOG_VTABLE_RVA,
        "TITLE_TOP_DIALOG_VTABLE_RVA",
    );
    if dialog_vt != expected_vt {
        if WRONG_VTABLE_LOGGED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
            == TITLE_OWNER_SCAN_START_ADDRESS
        {
            append_autoload_debug(format_args!(
                "title-dialog-close: skipped frame={frame} dialog=0x{dialog:x} vt=0x{dialog_vt:x} expected=0x{expected_vt:x}"
            ));
        }
        return;
    }
    let window_count = unsafe {
        safe_read_usize(owner_addr + TITLE_OWNER_MENU_WINDOW_COUNT_128_OFFSET)
    }
    .unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
    CLOSE_REQUESTED_FOR_DIALOG.store(dialog, Ordering::SeqCst);
    let mut remaining_slots = TITLE_OWNER_SCAN_START_ADDRESS;
    let mut idx = PROFILE_MODEL_REND_SLOT_START;
    while idx < PROFILE_MODEL_REND_TABLE_SLOTS {
        let slot = er_game_base::mem::game_data_addr_offset(
            module_base,
            PROFILE_MODEL_REND_TABLE_RVA,
            "PROFILE_MODEL_REND_TABLE_RVA",
            idx * PROFILE_MODEL_REND_TABLE_STRIDE,
        );
        let ptr = unsafe { safe_read_usize(slot) }.unwrap_or(TITLE_OWNER_SCAN_START_ADDRESS);
        if ptr != TITLE_OWNER_SCAN_START_ADDRESS {
            remaining_slots += PROFILE_MODEL_REND_SLOT_STEP;
        }
        idx += PROFILE_MODEL_REND_SLOT_STEP;
    }
    append_autoload_debug(format_args!(
        "title-dialog-orphan: observed frame={frame} owner=0x{owner_addr:x} dialog=0x{dialog:x} owner_window_count={window_count} remaining_profile_rend_slots={remaining_slots} -- left alone on purpose; a close with no reaper is worse than the orphan"
    ));
}
/// Autonomous press-any-button -> open-menu (zero-input): drive the title to the open main menu
/// ourselves so a run needs no real button press. When the live TitleTopDialog (owner+0xe0) is settled
/// in the FD4 `Loop` state with the menu-opened latch (dialog+0xa40) still 0, call the native open-menu
/// registrar `0x1409b3be0(rcx=dialog)` -- the exact action a button press triggers -- to open the menu
/// (sets a40=1). Requires online-disable (`er-quickload-offline.txt`) so the connection modal is skipped
/// and the SM reaches Loop. One-shot. Then `maybe_fire_tfc_continue` (gated a40==1) fires Continue. No
/// input.
pub unsafe fn maybe_auto_open_menu(base: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if TFC_AUTO_MENU_OPENED.load(Ordering::SeqCst) != 0 {
        return;
    }
    let Some(owner_ptr) = (unsafe { title_owner(base) }) else {
        return;
    };
    let owner = owner_ptr as usize;
    let dialog = unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }.unwrap_or(0);
    let dialog_vt = if dialog != 0 {
        unsafe { safe_read_usize(dialog) }.unwrap_or(0)
    } else {
        0
    };
    if dialog == 0
        || dialog_vt
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_TOP_DIALOG_VTABLE_RVA,
                "TITLE_TOP_DIALOG_VTABLE_RVA",
            )
    {
        return;
    }
    let a40 = unsafe { safe_read_usize(dialog + TITLE_TOP_DIALOG_MENU_OPENED_A40_OFFSET) }
        .map(|v| v & TITLE_TOP_DIALOG_LATCH_BYTE_MASK)
        .unwrap_or(1);
    if a40 != OWN_STEPPER_MENU_OPENED_NO {
        // Menu already open (a real press or a prior call) -> nothing to do.
        TFC_AUTO_MENU_OPENED.store(1, Ordering::SeqCst);
        return;
    }
    // Require the dialog settled in Loop: the registrar internally set_state(TextFadeOut) re-checks
    // node flags&0x8f>=2 and bails if not settled (FadeIn would no-op / corrupt). Read-only probe.
    let sm = dialog + TITLE_TOP_DIALOG_STATE_MACHINE_A60_OFFSET;
    let is_in_state: unsafe extern "system" fn(usize, usize) -> u8 = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_TOP_DIALOG_IS_IN_STATE_RVA,
                "TITLE_TOP_DIALOG_IS_IN_STATE_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    let in_loop = unsafe {
        is_in_state(
            sm,
            er_game_base::mem::game_data_addr(
                base,
                TITLE_STATE_DESC_LOOP_RVA,
                "TITLE_STATE_DESC_LOOP_RVA",
            ),
        )
    } != OWN_STEPPER_FALSE;
    if !in_loop {
        return;
    }
    // Route the registrar in-place (zero-input): the native open-menu call sites write a "mode" byte at
    // [*(base+TITLE_MENU_TRANSITION_SINGLETON_RVA)]+0 before jumping to the registrar -- press-accept
    // (1.16.2 0x1409b1260) sets it =1 (open main menu in place), pump/back paths set it =0. A bare
    // open_menu with
    // the byte left stale may route the registrar into an error-modal branch. Replicate the press-accept
    // set (static RE: native-open with this byte set reached the menu with 0 msgbox).
    // Null-/readability-guarded; no save write, no input.
    let transition_singleton = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            TITLE_MENU_TRANSITION_SINGLETON_RVA,
            "TITLE_MENU_TRANSITION_SINGLETON_RVA",
        ))
    }
    .unwrap_or(null);
    if transition_singleton != null && unsafe { safe_read_usize(transition_singleton) }.is_some() {
        unsafe { *(transition_singleton as *mut u8) = TITLE_MENU_TRANSITION_FLAG_SET_VALUE };
        append_autoload_debug(format_args!(
            "tfc-auto-open: set menu-transition mode byte [*(0x{:x})]+0=1 before open-menu (route registrar in-place)",
            er_game_base::mem::game_data_addr(
                base,
                TITLE_MENU_TRANSITION_SINGLETON_RVA,
                "TITLE_MENU_TRANSITION_SINGLETON_RVA"
            )
        ));
    }
    let open_menu: unsafe extern "system" fn(usize) = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_TOP_DIALOG_OPEN_MENU_RVA,
                "TITLE_TOP_DIALOG_OPEN_MENU_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        open_menu(dialog)
    }));
    TFC_AUTO_MENU_OPENED.store(1, Ordering::SeqCst);
    let _ = null;
    append_autoload_debug(format_args!(
        "tfc-auto-open: fired open-menu registrar 0x{:x}(dialog=0x{dialog:x}) on Loop+a40==0 (panicked={}) -- autonomous press-any-button equivalent, NO input",
        er_game_base::mem::game_data_addr(
            base,
            TITLE_TOP_DIALOG_OPEN_MENU_RVA,
            "TITLE_TOP_DIALOG_OPEN_MENU_RVA"
        ),
        r.is_err()
    ));
}
/// Zero-input natural menu-open (the row-building path). At the parked press-any-button title
/// (TitleTopDialog settled in "Loop", menu not yet open a40==0), set the decoded global menu-accept
/// byte 0x144590c7c=1 once so the game's own `TitleTopDialog::update` accept-gate runs the open-menu
/// registrar in its native frame -- which posts the Continue/Load/NewGame MenuJob chain and drains it
/// (MenuWindow::Update, 1.16.1 dump 0x140745520) in the same native flow, so the rows actually
/// build. A direct registrar self-fire (`maybe_auto_open_menu`) only posts the chain; the native
/// update does not drain a chain it did not open itself, so the rows never build. This is the
/// decoded accept flag the input pipeline sets on press, not a synthesized DInput/keystate/XInput
/// event, so `simulated_button_presses_total == 0`. Save-safe (menu-UI build, no save write). The
/// offline-mode + Menu_IsEnableOnlineMode patches stop it over-triggering the ToS/language build.
/// One-shot via TITLE_ACCEPT_BYTE_GATE_FIRED, latched only after the gating passes so a
/// not-yet-settled title does not consume the shot.
/// Accept the title command list's default row once it is up, using the same decoded byte that
/// opened the menu.
///
/// The menu-open write above is one press; this is the second. `CS::TitleTopDialog`'s command-list
/// builder (1.16.2 `FUN_1409abc30`) appends Continue first when the `ProfileSummary` gate passes, so
/// the list comes up with the cursor already on it, and the row's own action
/// (`_Func_impl` vtable [`TITLE_COMMAND_LIST_CONTINUE_FUNCTOR_VTABLE_RVA`]) is the function that
/// builds the load job through `0x1408279b0` (1.16.2 `FUN_140826510`). Delivering the accept is
/// the whole remaining step: the game selects, builds, chains and submits its own job.
///
/// The gates below make the first row the intended one, each a read of the game's own state
/// (without a populated summary the list has no Continue row, run br-20260913-040031-43e2):
///
///   * the menu-open one-shot has fired and the `a40` latch says the menu is genuinely open;
///   * `GameMan+0xac0` carries a slot the summary has a record for -- the same pair
///     `0x140876bf0` (1.16.2 `FUN_140875750`) asks about before it will add the row;
///   * no missing-save selection is pending, so the redirect this run will load through is live.
///
/// One-shot via [`TITLE_COMMAND_LIST_ACCEPT_FIRED`]: a per-frame repeat would keep accepting rows
/// on whatever menu came next.
pub unsafe fn maybe_accept_title_command_list(base: usize) {
    if TITLE_COMMAND_LIST_ACCEPT_FIRED.load(Ordering::SeqCst) {
        return;
    }
    if missing_save_selection_pending() || !TITLE_ACCEPT_BYTE_GATE_FIRED.load(Ordering::SeqCst) {
        return;
    }
    let Some(owner_ptr) = (unsafe { title_owner(base) }) else {
        return;
    };
    let dialog = unsafe { safe_read_usize(owner_ptr as usize + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }
        .unwrap_or(0);
    if dialog == 0
        || unsafe { safe_read_usize(dialog) }.unwrap_or(0)
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_TOP_DIALOG_VTABLE_RVA,
                "TITLE_TOP_DIALOG_VTABLE_RVA",
            )
    {
        return;
    }
    let a40 = unsafe { safe_read_usize(dialog + TITLE_TOP_DIALOG_MENU_OPENED_A40_OFFSET) }
        .map(|v| v & TITLE_TOP_DIALOG_LATCH_BYTE_MASK)
        .unwrap_or(0);
    if a40 == OWN_STEPPER_MENU_OPENED_NO {
        return; // the list is not up yet -- keep the shot
    }
    // The row's own precondition, read the way the builder reads it. Accepting a list built without
    // a Continue row would fire whatever came first instead.
    if !direct_source_slot_summary_real() {
        return;
    }
    let want_slot = OWN_STEPPER_SLOT.load(Ordering::SeqCst);
    if want_slot < OWN_STEPPER_SLOT_ZERO {
        return;
    }
    if !TITLE_COMMAND_LIST_ACCEPT_FIRED.swap(true, Ordering::SeqCst) {
        let stored = unsafe {
            write_global_u8(
                base,
                TITLE_GLOBAL_ACCEPT_BYTE_RVA,
                "TITLE_GLOBAL_ACCEPT_BYTE_RVA",
                TITLE_PROCEED_GATE_SET_VALUE,
            )
        };
        append_autoload_debug(format_args!(
            "title-command-list-accept: delivered the native accept on the open title command list (dialog=0x{dialog:x} slot={want_slot} stored={stored}) -- the Continue row's own action builds and submits the load job"
        ));
    }
}

pub unsafe fn maybe_set_title_accept_byte(base: usize) {
    // Missing-save picker gate: do not arm the zero-input menu-open while the user still has not
    // chosen a save. This accept byte makes the native registrar build the Continue/Load/NewGame
    // rows in its own update frame; if that happens before the pick installs the save redirect, the
    // game's save-check finds no loadable save and constructs the Continue row through the disabled
    // MenuWindowJob ctor (idle accept predicate 0x1407af0a0) instead of the native-accept ctor
    // (0x1407aeb40). product_continue then refuses that idle Continue forever ("ignoring diagnostic
    // Continue candidate ... waiting for semantic native-accept MENU_CONTINUE_ITEM") and the row is
    // never rebuilt -> soft-lock at the title right after the pick. Deferring the arm until the pick
    // clears `missing_save_selection_pending()` (redirect active, save-check hold released) makes the
    // menu build once with the save present (see `arm_product_autoload_from_request`). Returns before
    // the one-shot latch so the shot is preserved; the per-frame tick re-calls this.
    if missing_save_selection_pending() {
        return;
    }
    // Do not gate this on the picked slot appearing in ProfileSummary: opening the menu is what
    // makes the game read the picked save into ProfileSummary (runtime 2026-07-07), so waiting for it
    // deadlocks. The summary is populated before the open instead (below).
    if TITLE_ACCEPT_BYTE_GATE_FIRED.load(Ordering::SeqCst) {
        return;
    }
    let Some(owner_ptr) = (unsafe { title_owner(base) }) else {
        return;
    };
    let owner = owner_ptr as usize;
    let dialog = unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }.unwrap_or(0);
    let dialog_vt = if dialog != 0 {
        unsafe { safe_read_usize(dialog) }.unwrap_or(0)
    } else {
        0
    };
    if dialog == 0
        || dialog_vt
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_TOP_DIALOG_VTABLE_RVA,
                "TITLE_TOP_DIALOG_VTABLE_RVA",
            )
    {
        return;
    }
    // Require the dialog settled in Loop first (read-only probe of the live state by name, no side
    // effects). This must precede the a40 "already open" shortcut below: on a 2nd-switch return-title
    // teardown the a40 latch is transiently != 0 while the dialog is not yet in Loop, and taking the
    // shortcut there would consume the TITLE_ACCEPT_BYTE_GATE_FIRED one-shot before the title ever parks
    // at press-any-button, so the menu never opens and the consecutive switch soft-locks at the
    // covered title. Returning here while not-in-Loop preserves the one-shot.
    let sm = dialog + TITLE_TOP_DIALOG_STATE_MACHINE_A60_OFFSET;
    let is_in_state: unsafe extern "system" fn(usize, usize) -> u8 = unsafe {
        std::mem::transmute(
            match title_fn(
                TITLE_TOP_DIALOG_IS_IN_STATE_RVA,
                "TITLE_TOP_DIALOG_IS_IN_STATE_RVA",
            ) {
                Some(address) => address,
                None => return,
            },
        )
    };
    let in_loop = unsafe {
        is_in_state(
            sm,
            er_game_base::mem::game_data_addr(
                base,
                TITLE_STATE_DESC_LOOP_RVA,
                "TITLE_STATE_DESC_LOOP_RVA",
            ),
        )
    } != OWN_STEPPER_FALSE;
    if !in_loop {
        return; // not settled (e.g. return-title teardown) -> wait; do not consume the one-shot
    }
    // Only at the parked press-any-button (menu not yet open): a40 latch == 0.
    let a40 = unsafe { safe_read_usize(dialog + TITLE_TOP_DIALOG_MENU_OPENED_A40_OFFSET) }
        .map(|v| v & TITLE_TOP_DIALOG_LATCH_BYTE_MASK)
        .unwrap_or(1);
    if a40 != OWN_STEPPER_MENU_OPENED_NO {
        TITLE_ACCEPT_BYTE_GATE_FIRED.store(true, Ordering::SeqCst); // genuinely open in Loop -> nothing to do
        return;
    }
    let first_arm = !TITLE_ACCEPT_BYTE_GATE_FIRED.swap(true, Ordering::SeqCst);
    let press_start_proxy = dialog + TITLE_PRESS_START_SCENE_PROXY_B78_OFFSET;
    let press_start_vt = unsafe { safe_read_usize(press_start_proxy) }.unwrap_or(0);
    let press_start_context = if press_start_vt
        == er_game_base::mem::game_data_addr(
            base,
            SCENE_OBJ_PROXY_VTABLE_RVA,
            "SCENE_OBJ_PROXY_VTABLE_RVA",
        ) {
        unsafe { safe_read_usize(press_start_proxy + SCENE_OBJ_PROXY_CONTEXT_20_OFFSET) }
            .unwrap_or(0)
    } else {
        0
    };
    if press_start_vt
        == er_game_base::mem::game_data_addr(
            base,
            SCENE_OBJ_PROXY_VTABLE_RVA,
            "SCENE_OBJ_PROXY_VTABLE_RVA",
        )
    {
        unsafe {
            hide_title_press_start_proxy(base, dialog, press_start_proxy, press_start_context)
        };
    }
    if native_profile_capture_enabled() {
        const TITLE_CURSOR_LOAD_GAME: i32 = 1;
        let before = unsafe { safe_read_i32(dialog + DIALOG_SLOT_CURSOR_B0C_OFFSET) }.unwrap_or(-1);
        unsafe { *((dialog + DIALOG_SLOT_CURSOR_B0C_OFFSET) as *mut i32) = TITLE_CURSOR_LOAD_GAME };
        append_autoload_debug(format_args!(
            "title-accept-byte: native-profile-capture set TitleTopDialog cursor [dialog+0xb0c] {before}->1 before native accept byte"
        ));
    }
    // Fill the records the command list reads, before the command list is built.
    //
    // `CS::TitleTopDialog`'s command-list builder (1.16.2 `FUN_1409abc30`, the one that binds
    // `01_070_CommandList`; the names below are the 1.16.2 decompile's) adds the Continue row only
    // inside
    // `if (IsAnySavedCharacterPresent()) { if (FUN_140875750(GetMenuSystemSaveLoad()->saveSlot)) ... }`,
    // and both predicates read `CS::GameDataMan::GetProfileSummary()`:
    // `IsAnySavedCharacterPresent` walks slots 0..9 asking `FUN_140261cd0(summary, i)`, and
    // `FUN_140875750` answers false for any negative slot and otherwise asks the same question of
    // that one slot. A false answer does not build a disabled row -- it builds no row, so there is
    // no node for anything downstream to find. Without this the list is built before the boot's own
    // summary read (run br-20260913-040031-43e2: byte set at +14594ms, summary read at +15409ms).
    //
    // Nothing is waited on: the records are rewritten from the container this run already staged,
    // and the slot is handed to the game's own `set_save_slot`.
    let summary_ready = refresh_direct_source_profile_summary() || direct_source_slot_summary_real();
    let want_slot = OWN_STEPPER_SLOT.load(Ordering::SeqCst);
    if summary_ready
        && want_slot >= OWN_STEPPER_SLOT_ZERO
        && let Some(address) = title_fn(
            FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA,
            "FORCE_PLAY_GAME_SET_SAVE_SLOT_RVA",
        )
    {
        // The game's own setter, and only it. The arm flag, the load gate and `GameMan+0xb72` are
        // the force-play-game path's business; all that is wanted here is the slot the command list
        // is about to ask about.
        let set_save_slot: unsafe extern "system" fn(i32) =
            unsafe { std::mem::transmute(address) };
        unsafe { set_save_slot(want_slot) };
    }
    if first_arm {
        append_autoload_debug(format_args!(
            "title-accept-byte: command-list inputs before the open -- summary_ready={summary_ready} slot={want_slot} (the native Continue row is built only when the ProfileSummary record for this slot exists)"
        ));
    }
    // This byte is the whole zero-input menu-open: the game's own `TitleTopDialog::update` reads it
    // and runs the open-menu registrar in its native frame, which builds and drains the
    // Continue/Load/NewGame rows. The global moves between builds (1.16.2 0x4589bdc, 1.17
    // 0x458dc5c), and a store through an unresolved address corrupts whatever lives there now.
    let stored = unsafe {
        write_global_u8(
            base,
            TITLE_GLOBAL_ACCEPT_BYTE_RVA,
            "TITLE_GLOBAL_ACCEPT_BYTE_RVA",
            TITLE_PROCEED_GATE_SET_VALUE,
        )
    };
    if !stored {
        // Refused: say so once rather than arming a lever that cannot fire. The one-shot latch is
        // already taken, so this reports the arm that will not happen instead of retrying forever.
        if first_arm {
            append_autoload_debug(format_args!(
                "title-accept-byte: REFUSED -- TITLE_GLOBAL_ACCEPT_BYTE_RVA has no verified address for this build; the zero-input menu-open cannot be armed"
            ));
        }
        return;
    }
    if first_arm {
        append_autoload_debug(format_args!(
            "title-accept-byte: set TITLE_GLOBAL_ACCEPT_BYTE_RVA=1 on settled TitleTopDialog (Loop, a40==0) -- zero-input NATURAL menu-open (registrar runs in native update frame -> Continue/Load/NewGame rows build + drain); will retry until native a40/menu-open latch flips"
        ));
    }
}
/// Connection-state offline lever (zero-input, save-safe). The title's
/// network/session event handlers (`CSLuaEventScriptImitation::On{LanCutError,DisconnectGameServer,
/// FailedGetBlockNum,NpServerSignOut,DisconnectEOSServer,...}`) build the "Cannot connect to network /
/// connection lost / network error" `GR_System_Message` MessageBoxDialogs that our offline pab boot
/// raises at menu-open. Each handler is guarded by `if (IsInOnlineMode()) { if
/// (IsServerConnectionEnabled() && ...) { build popup } }`, which reduces to two `GameMan` bytes:
/// `isInOnlineMode = [GameMan+0xBC8]`, `serverConnectionEnabled = [GameMan+0xBC9]`
/// (`GameMan = *(base+GAME_SAVE_SLOT_SINGLETON_RVA)`; getter `0x14067b330` is `mov rax,[GameMan];
/// movzx eax,[rax+0xBC8]; ret` -- verified by deobf disasm). The online-disable patches that
/// getter's return value, but the handlers consult the bytes (directly / via getters the patch
/// does not cover), so the patch alone does not gate them. Forcing both bytes to 0 each title frame
/// short-circuits the whole connection-loss family at the source (no popup is ever enqueued). Pure
/// offline state, no save write, no input. Readable-guarded so a not-yet-initialized GameMan can
/// never fault the game thread.
pub unsafe fn force_offline_connection_bytes(base: usize) {
    const IS_IN_ONLINE_MODE_BC8_OFFSET: usize = 0xBC8;
    const SERVER_CONNECTION_ENABLED_BC9_OFFSET: usize = 0xBC9;
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    let game_man = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GAME_SAVE_SLOT_SINGLETON_RVA,
            "GAME_SAVE_SLOT_SINGLETON_RVA",
        ))
    }
    .unwrap_or(null);
    if game_man == null {
        return;
    }
    let (Some(online), Some(server)) = (
        unsafe { safe_read_u8(game_man + IS_IN_ONLINE_MODE_BC8_OFFSET) },
        unsafe { safe_read_u8(game_man + SERVER_CONNECTION_ENABLED_BC9_OFFSET) },
    ) else {
        return;
    };
    if online == 0 && server == 0 {
        return;
    }
    unsafe {
        *((game_man + IS_IN_ONLINE_MODE_BC8_OFFSET) as *mut u8) = 0;
        *((game_man + SERVER_CONNECTION_ENABLED_BC9_OFFSET) as *mut u8) = 0;
    }
    if FORCE_OFFLINE_BYTES_CLEARED.fetch_add(1, Ordering::SeqCst) == 0 {
        append_autoload_debug(format_args!(
            "force-offline: cleared GameMan+0xBC8 (isInOnlineMode {online}->0) +0xBC9 (serverConnectionEnabled {server}->0) gm=0x{game_man:x} -- gate connection-loss GR_System_Message popups at source"
        ));
    }
}
/// See `fire_tfc_continue_enabled`. Runs from the recurring game task; self-gates and fires once.
/// Pure in-process field writes (no input, no native call) -- the native menu pump's selector
/// (`0x1409aa500`, `TITLE_CONTINUE_SELECTOR_RVA`) picks up `tfc+0x14c==1` on its next tick and dispatches the load through the
/// engine's own job pump (the proven user-Continue path, which avoids the FixOrderJobSequence
/// overflow that killed the factory-direct `own_load_pump`). Logs before/after so a probe sees the
/// exact write.
pub unsafe fn maybe_fire_tfc_continue(base: usize) {
    let null = TITLE_OWNER_SCAN_START_ADDRESS;
    if !fire_tfc_continue_enabled() {
        return;
    }
    if TFC_CONTINUE_FIRED.load(Ordering::SeqCst) != 0 {
        return;
    }
    // Resolve+cache the SimpleTitleStep owner (throttled full scan); bail until it exists.
    let Some(owner_ptr) = (unsafe { title_owner(base) }) else {
        return;
    };
    let owner = owner_ptr as usize;
    // Require the settled main-menu state (STEP_MenuJobWait), i.e. press-any-button -> BeginLogo done.
    let committed = unsafe { safe_read_i32(owner + TITLE_OWNER_STATE_COMMITTED_OFFSET) }
        .unwrap_or(TITLE_STATE_OWNER_GONE);
    if committed != TITLE_STEP_MENU_JOB_WAIT {
        return;
    }
    // Require "the rest of GameMan is set up": the GetSaveSlot singleton (*(base+0x3d709a8)) non-null.
    let gm_singleton = unsafe {
        safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            GAME_SAVE_SLOT_SINGLETON_RVA,
            "GAME_SAVE_SLOT_SINGLETON_RVA",
        ))
    }
    .unwrap_or(0);
    if gm_singleton == null || gm_singleton == 0 {
        return;
    }
    // Live TitleTopDialog (owner+0xe0, vtable-gated) -> CS::TitleFlowContext at +0xa38.
    let dialog = unsafe { safe_read_usize(owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET) }.unwrap_or(0);
    let dialog_vt = if dialog != 0 {
        unsafe { safe_read_usize(dialog) }.unwrap_or(0)
    } else {
        0
    };
    if dialog == 0
        || dialog_vt
            != er_game_base::mem::game_data_addr(
                base,
                TITLE_TOP_DIALOG_VTABLE_RVA,
                "TITLE_TOP_DIALOG_VTABLE_RVA",
            )
    {
        return;
    }
    // Require the main menu to be open, not the bare press-any-button screen. State 10
    // (MenuJobWait) occurs at both; the open-menu registrar 0x1409b3be0 sets the menu-opened latch
    // [dialog+0xa40]=1. Firing the bit at the closed press-any-button screen is dormant (the selector
    // that consumes tfc+0x14c is a Continue-item funclet not pumped until the menu is open).
    let menu_opened = unsafe {
        safe_read_usize(dialog + TITLE_TOP_DIALOG_MENU_OPENED_A40_OFFSET)
            .map(|v| v & TITLE_TOP_DIALOG_LATCH_BYTE_MASK)
            .unwrap_or(0)
    };
    if menu_opened != OWN_STEPPER_CALL_INC {
        return;
    }
    // NOTE: this function is not the active load-commit path in the product autoload (the native
    // accept-byte drain is). The real portrait render window is implemented in product_core_autoload_tick.
    let tfc = unsafe { safe_read_usize(dialog + DIALOG_OWNER_CTX_A38_OFFSET) }.unwrap_or(0);
    if !(tfc > OWNER_CTX_MIN_PLAUSIBLE_PTR && tfc < OWNER_CTX_MAX_PLAUSIBLE_PTR) {
        return;
    }
    // Readiness gate on dialog+0x50 (the load MenuWindowJob's push target -- selector sets r8=dialog+
    // 0x50). A run showed its count field (dialog+0x50+0x48 = dialog+0x98) can hold garbage (a pointer
    // ~0x7fff..., not a small count) -> dialog+0x50 is not yet a valid/ready vector in our self-opened
    // flow, and firing then crashes (insert reads garbage count -> 'out of memory'). Fire only when the
    // count is a plausible small value with room (< 8); else wait (do not consume the one-shot) and
    // retry next frame. If it never becomes valid we simply never fire (no crash).
    let load_vec_count = unsafe {
        safe_read_usize(dialog + DIALOG_MENUWINDOW_VEC_50_OFFSET + DLFIXEDVECTOR_COUNT_48_OFFSET)
    }
    .unwrap_or(usize::MAX);
    if load_vec_count >= 8 {
        let waits = TFC_LOAD_VEC_WAIT_TICKS.fetch_add(1, Ordering::SeqCst);
        if waits.is_multiple_of(120) {
            append_autoload_debug(format_args!(
                "fire-tfc-continue: WAIT -- dialog+0x50 load vector not ready (count@dialog+0x98=0x{load_vec_count:x} >= 8, likely uninitialized/garbage) dialog=0x{dialog:x} waits={waits}; not firing"
            ));
        }
        return;
    }
    append_autoload_debug(format_args!(
        "fire-tfc-continue: dialog+0x50 load vector READY (count={load_vec_count} < 8) -- proceeding to fire (dialog=0x{dialog:x})"
    ));
    let before = unsafe { safe_read_i32(tfc + TFC_DISPATCH_STATE_14C_OFFSET) }.unwrap_or(-1);
    // Set the save slot on mss first (builder reads mss+0x1200 as the factory r8), then the dispatch
    // bit -- mirroring the native confirm handler's two key writes (1.16.2 0x1409a9250).
    // Guard (load an active slot, never a slot when none is active): resolve the active
    // slot holding a real character instead of blindly loading the configured slot. The gold save's
    // configured slot 0 is a NULL slot -> loading it spawns the new-game intro cutscene + a null character.
    // resolve_active_load_slot() validates via the contamination-free record fingerprint and falls back to
    // the best active slot; OWN_STEPPER_SLOT_NONE means nothing loadable (or profile records not ready).
    let configured = OWN_STEPPER_SLOT.load(Ordering::SeqCst);
    let want_slot = unsafe { resolve_active_load_slot(configured) };
    if want_slot < OWN_STEPPER_SLOT_ZERO {
        let waits = TFC_LOAD_VEC_WAIT_TICKS.fetch_add(1, Ordering::SeqCst);
        if waits.is_multiple_of(120) {
            append_autoload_debug(format_args!(
                "fire-tfc-continue: REFUSE to fire -- no ACTIVE save slot (configured={configured}; profile records not real/ready). Never loading a null slot (would spawn the new-game intro). waits={waits}"
            ));
        }
        return;
    }
    if want_slot != configured {
        append_autoload_debug(format_args!(
            "fire-tfc-continue: configured slot {configured} is null/inactive -> loading best ACTIVE slot {want_slot} instead (user guard: load an active slot, never a null one)"
        ));
    }
    let mss = unsafe { resolve_menu_system_save_load(base) };
    if let Some(mss) = mss {
        unsafe { *((mss + MSS_SAVE_SLOT_1200_OFFSET) as *mut i32) = want_slot };
    }
    unsafe { *((tfc + TFC_DISPATCH_STATE_14C_OFFSET) as *mut i32) = TFC_DISPATCH_STATE_LOAD };
    // Force the dispatcher's build branch: clear tfc+0x18c (IsNotReleaseFlag55, 1.16.2 0x14082cd60
    // `cmpb $0,0x18c(rcx)`). The open-menu path sets this nonzero after press-any-button, which
    // makes the load dispatcher 0x1409b4770 take its abort branch (empty job, no load -- the
    // builder 0x9ade60 never fired). Clearing it guarantees the real LoadGame build.
    let nrf_before = unsafe { safe_read_usize(tfc + TFC_NOT_RELEASE_FLAG_18C_OFFSET) }
        .map(|v| (v & 0xff) as u8)
        .unwrap_or(0xff);
    unsafe { *((tfc + TFC_NOT_RELEASE_FLAG_18C_OFFSET) as *mut u8) = TFC_NOT_RELEASE_FLAG_CLEAR };
    mark_tfc_forced_continue_handoff();
    // Let the recurring world-stream observer log through the loading screen.
    append_autoload_debug(format_args!(
        "fire-tfc-continue: SET *(tfc+0x{:x})=1 (was {before}) + mss+0x{:x}=slot {want_slot} (tfc=0x{tfc:x} dialog=0x{dialog:x} owner=0x{owner:x} mss={mss:?} gm_singleton=0x{gm_singleton:x}) -- now INVOKING selector 0x{:x} (NO input)",
        TFC_DISPATCH_STATE_14C_OFFSET,
        MSS_SAVE_SLOT_1200_OFFSET,
        er_game_base::mem::game_data_addr(
            base,
            TITLE_CONTINUE_SELECTOR_RVA,
            "TITLE_CONTINUE_SELECTOR_RVA"
        )
    ));
    // Invoke the Continue-item selector that consumes tfc+0x14c (it is not pumped from the idle menu).
    // Selector 0x1409aa500(rcx = &dialog_slot = owner+0xe0, rdx = out MenuJobResult*): reads
    // *(rcx)->dialog, *(dialog+0xa38)->tfc, *(tfc+0x14c)==1 -> load branch -> sets r8=dialog+0x50 +
    // calls the load dispatcher 0x1409b4770 (proper ChainMenuJobs enqueue). Wrapped in catch_unwind
    // (a Rust panic is caught; a hardware AV is not). Keeps simulated_button_presses_total = 0.
    let dialog_slot = owner + TITLE_OWNER_MENU_HOLDER_E0_OFFSET;
    let mut out_job: [usize; 4] = [0; 4];
    let out_ptr = out_job.as_mut_ptr() as usize;
    let selector: unsafe extern "system" fn(usize, usize) -> usize = unsafe {
        std::mem::transmute(
            match title_fn(TITLE_CONTINUE_SELECTOR_RVA, "TITLE_CONTINUE_SELECTOR_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let sel_ret = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        selector(dialog_slot, out_ptr)
    }));
    if sel_ret.is_err() {
        append_autoload_debug(format_args!(
            "fire-tfc-continue: selector call PANICKED (caught) rcx=owner+0xe0=0x{dialog_slot:x} -- no dispatch (investigate ABI)"
        ));
        return;
    }
    append_autoload_debug(format_args!(
        "fire-tfc-continue: selector returned 0x{:x} out=[0x{:x},0x{:x},0x{:x},0x{:x}] -- LOAD branch dispatched 0x{:x}; now POSTING the built job",
        sel_ret.unwrap_or(0),
        out_job[0],
        out_job[1],
        out_job[2],
        out_job[3],
        er_game_base::mem::game_data_addr(
            base,
            TITLE_CONTINUE_LOAD_DISPATCHER_RVA,
            "TITLE_CONTINUE_LOAD_DISPATCHER_RVA"
        )
    ));
    // Install the built job as currentTopMenuJob (CSPopupMenu+0xB0) via CS::MenuJob::Assign, so the
    // native per-frame menu pump runs its Run in context (pumping it ourselves via
    // ExecuteMenuJob/drain-wrapper runs it out of context and it never deserializes). The
    // selector/dispatcher only build + return the job (out_job[0]); the native flow normally installs
    // it into a pump-drained slot. We replicate that install. No input.
    let job = out_job[0];
    if !(job > OWNER_CTX_MIN_PLAUSIBLE_PTR && job < OWNER_CTX_MAX_PLAUSIBLE_PTR) {
        append_autoload_debug(format_args!(
            "fire-tfc-continue: selector out[0]=0x{job:x} is not a plausible built MenuJob -> nothing to install (dispatcher took the abort/noop branch?)"
        ));
        return;
    }
    let _ = MENU_PUMP_KICK_PTR_RVA;
    let _ = TITLE_OWNER_MENU_LIST_130_OFFSET;
    let _ = DIALOG_MENU_QUEUE_10_OFFSET;
    let _ = MENUJOB_PUSHBACK_RVA;
    let _ = MENU_DRAIN_WRAPPER_RVA;
    let _ = EXECUTE_MENU_JOB_RVA;
    // Never reset the dialog+0x50 count: a live TitleTopDialog's +0x98 count is always 0..8, so
    // garbage there means a non-live object, and zeroing it would corrupt a valid dialog's window
    // list. The count<8 + vtable/a40 gates above are the fail-closed guard.
    let _ = DIALOG_MENUWINDOW_VEC_50_OFFSET;
    let _ = DLFIXEDVECTOR_COUNT_48_OFFSET;
    // Target = owner+0x130, the title flow's active MenuJob slot that STEP_MenuJobWait runs
    // ExecuteMenuJob(&owner+0x130) on every frame (the title's own per-frame pump, definitely live at
    // the title menu -- unlike currentTopMenuJob+0xB0 which a run showed is EMPTY/unused by the title).
    // owner+0x130 is a MenuJob* slot (PushBackJob AVs there because it is not a FixOrderJobSequence;
    // Assign -- a slot replace -- is the right primitive).
    let _ = GLOBAL_CSMENUMAN_RVA;
    let _ = CSMENUMAN_POPUP_80_OFFSET;
    let _ = CSPOPUP_TOP_JOB_B0_OFFSET;
    let dest = owner + TITLE_OWNER_MENU_LIST_130_OFFSET;
    let old_top = unsafe { safe_read_usize(dest) }.unwrap_or(0);
    // Pre-bump the job refcount (+0x8) so it survives the Assign regardless of the wrap's count.
    if let Some(rc) = unsafe { safe_read_usize(job + MENU_JOB_REFCOUNT_8_OFFSET) } {
        unsafe { *((job + MENU_JOB_REFCOUNT_8_OFFSET) as *mut usize) = rc.wrapping_add(1) };
    }
    // Assign(rcx = dest=&owner+0x130 active slot, rdx = &scratch, r8 = &src): unref old, install ours.
    let mut scratch: usize = 0;
    let mut src: usize = job;
    let assign: unsafe extern "system" fn(usize, usize, usize) = unsafe {
        std::mem::transmute(
            match title_fn(MENU_JOB_ASSIGN3_RVA, "MENU_JOB_ASSIGN3_RVA") {
                Some(address) => address,
                None => return,
            },
        )
    };
    let scratch_ptr = (&raw mut scratch) as usize;
    let src_ptr = (&raw mut src) as usize;
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        assign(dest, scratch_ptr, src_ptr)
    }));
    let new_top = unsafe { safe_read_usize(dest) }.unwrap_or(0);
    append_autoload_debug(format_args!(
        "fire-tfc-continue: *** INSTALLED job=0x{job:x} into owner+0x130 (STEP_MenuJobWait active slot) via Assign 0x{:x} (tfc+0x18c was {nrf_before}->0; owner=0x{owner:x} dest=0x{dest:x} old_top=0x{old_top:x} new_top=0x{new_top:x} panicked={}) -- STEP_MenuJobWait should pump it IN CONTEXT. Watch oracle: c30 real, player present, now_loading ***",
        er_game_base::mem::game_data_addr(base, MENU_JOB_ASSIGN3_RVA, "MENU_JOB_ASSIGN3_RVA"),
        r.is_err()
    ));
}
/// Install the `TitleTopDialog::update` hook once so the Continue build runs in the pump's live
/// frame. Gated by `fire_tfc_continue_enabled` at the call site.
///
/// # A bare detour, because argument 2 is a float
///
/// `update(this /*rcx*/, float delta /*xmm1*/, const u8* input /*r8*/)`, read out of the image
/// (entry `0x1409ac260`): `0x1409ac27a` spills `xmm6`, `0x1409ac290` does `movaps xmm6, xmm1`
/// before anything writes that register, and the value goes back out as argument 2 at
/// `0x1409ac471` and `0x1409ac47c`. It is single precision -- one callee stores it
/// `movss [rbp-0x20], xmm6` (`0x140746aec`) and the other accumulates it
/// `addss xmm6, [rdi+0x188]` (`0x14082ec3f`). Argument 3 is a pointer, dereferenced at
/// `0x1409ac29e` (`movzx eax, byte ptr [r8]`) before any write. (Read first on 1.16.2, entry
/// `0x1409aac10`; every offset from the entry is the same on 2.7.2.0.) There is no
/// argument 4: its home slot holds a spilled `rbx`.
///
/// The hook union dispatcher forwards integer registers only, so it cannot carry `xmm1`; this
/// installs its own [`MhHook`] with the true signature. `scripts/check-union-hook-abi.py` keeps a
/// float handler off the union.
pub unsafe fn install_title_update_hook(base: usize) {
    if TITLE_UPDATE_HOOK_INSTALLED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        != TITLE_OWNER_SCAN_START_ADDRESS
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "title-update-hook: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    // Unresolved on purpose: `MhHook::new` owns the 2.7.2.0 build/allowlist check, which is why
    // this is `game_rva_for_hook` and not `game_data_addr`; the hook API reports the refusal.
    let Ok(address) = er_game_base::mem::game_rva_for_hook(TITLE_TOP_DIALOG_UPDATE_RVA as u32)
    else {
        append_autoload_debug(format_args!(
            "title-update-hook: no game module base; TitleTopDialog::update is not hooked"
        ));
        return;
    };
    let hook = match unsafe {
        MhHook::new(
            address as *mut c_void,
            title_update_detour as *mut c_void,
        )
    } {
        Ok(hook) => hook,
        Err(status) => {
            append_autoload_debug(format_args!(
                "title-update-hook: MhHook::new on TitleTopDialog::update failed: {status:?}"
            ));
            return;
        }
    };
    TITLE_UPDATE_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
    if let Err(status) = unsafe { hook.queue_enable() } {
        TITLE_UPDATE_ORIG.store(0, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "title-update-hook: queue_enable failed: {status:?}"
        ));
        return;
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => append_autoload_debug(format_args!(
            "title-update-hook: INSTALLED on TitleTopDialog::update 0x{:x} -- in-context Continue build armed; bare detour, not the union, because argument 2 is a float in xmm1",
            er_game_base::mem::game_data_addr(
                base,
                TITLE_TOP_DIALOG_UPDATE_RVA,
                "TITLE_TOP_DIALOG_UPDATE_RVA"
            )
        )),
        status => {
            TITLE_UPDATE_ORIG.store(0, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "title-update-hook: MH_ApplyQueued failed: {status:?}"
            ));
        }
    }
    // `MhHook` has no `Drop` and MinHook owns the installed detour, so the handle going out of
    // scope does not uninstall the hook.
}
/// Gated, fail-closed, one-shot readiness advance past press-any-button. Reads the built job at
/// `[step+0x130]`; once it is a valid in-image job (we are at press-any-button) and has settled, sets
/// `[job+0x1e8]=2` so the job's own predicate (1.16.2 0x1407a9200) completes it through the native
/// path. Logs
/// the job struct on first sighting so the run self-confirms the offsets. Zero input.
pub unsafe fn pab_advance_try(step: usize) {
    if !pab_advance_enabled() || PAB_ADVANCE_FIRED.load(Ordering::SeqCst) != 0 {
        return;
    }
    // A press-any-button screen and a local player cannot coexist: the title tears the world down
    // before it builds that job. `system_quit_repro_guards` clears the one-shot above when a switch
    // arms, and this detour is also the menu pump (`PAB_NODE_UPDATE_RVA` is
    // `MENU_WINDOW_JOB_RUN_RVA`), which hands it a different menu job every pass, so without this
    // check a loaded world restarts the settle window forever (run br-20260917-183537-0445: 21,824
    // restarts in four minutes).
    if unsafe { PlayerIns::local_player_mut() }.is_ok() {
        return;
    }
    if step <= PAB_MIN_HEAP_PTR {
        return;
    }
    let Ok(base) = game_module_base() else {
        return;
    };
    // The press-any-button job the native node-update builds/holds.
    let job = unsafe { safe_read_usize(step + PAB_JOB_SLOT_130_OFFSET) }.unwrap_or(0);
    if job <= PAB_MIN_HEAP_PTR || (job & (core::mem::size_of::<usize>() - 1)) != 0 {
        return; // job not built yet (pre-press-any-button) -> wait
    }
    // Identity: a valid in-image vtable (fail closed -> never write a wrong/garbage object).
    let vt = unsafe { safe_read_usize(job) }.unwrap_or(0);
    if !vtable_in_game_image(vt, base) {
        return;
    }
    let count = unsafe { safe_read_i32(job + PAB_JOB_PRESS_COUNT_1E8_OFFSET) }.unwrap_or(-1) as u32;
    let keycode = unsafe { safe_read_i32(job + PAB_JOB_KEYCODE_180_OFFSET) }.unwrap_or(-1) as u32;
    // The settle window belongs to one job. Opening it on job A and firing into job B is not a
    // settle at all -- nothing watched B for a single frame -- and the vtable check above cannot
    // catch it, because both are real in-image menu jobs. Restart the count whenever the job under
    // `step+0x130` changes, so the frames always describe the object the write will land in.
    let settle_job = PAB_ADVANCE_SETTLE_JOB.swap(job, Ordering::SeqCst);
    let moved = settle_job != 0 && settle_job != job;
    let settle = if settle_job == job {
        PAB_ADVANCE_SETTLE.fetch_add(1, Ordering::SeqCst) + 1
    } else {
        PAB_ADVANCE_SETTLE.store(1, Ordering::SeqCst);
        1
    };
    if settle == 1 {
        // Bounded like `reload-drain-b80`: a window that re-opens once per pump pass would log a
        // line per pass. `PAB_ADVANCE_ARMS` keeps counting after the printing stops.
        let arms = PAB_ADVANCE_ARMS.fetch_add(1, Ordering::SeqCst) + 1;
        if pab_advance_arm_should_log(arms) {
            if moved {
                append_autoload_debug(format_args!(
                    "pab-advance: the settle window moved to another job, restarting it -- was 0x{settle_job:x}, now 0x{job:x} at step=0x{step:x} [+0x180]keycode=0x{keycode:x}. The old count described an object this write would not have touched"
                ));
            }
            append_autoload_debug(format_args!(
                "pab-advance: press-any-button job READY step=0x{step:x} job=0x{job:x} vt=0x{vt:x} [+0x1e8]count={count} [+0x180]keycode=0x{keycode:x} -- settling {PAB_ADVANCE_SETTLE_FRAMES} frames, arm #{arms}"
            ));
        }
    }
    if settle < PAB_ADVANCE_SETTLE_FRAMES {
        return;
    }
    if count > PAB_COUNT_SANITY_MAX {
        return; // unreadable/garbage press-count -> do not write or latch; keep waiting
    }
    if count >= PAB_PRESS_COUNT_SATISFIED {
        // Already satisfied (a real press or prior advance) -> latch, nothing to do.
        PAB_ADVANCE_FIRED.store(1, Ordering::SeqCst);
        return;
    }
    // Readiness advance (zero-input): satisfy the job's own completion predicate.
    unsafe {
        *((job + PAB_JOB_PRESS_COUNT_1E8_OFFSET) as *mut u32) = PAB_PRESS_COUNT_SATISFIED;
    }
    PAB_ADVANCE_FIRED.store(1, Ordering::SeqCst);
    let after = unsafe { safe_read_i32(job + PAB_JOB_PRESS_COUNT_1E8_OFFSET) }.unwrap_or(-1) as u32;
    append_autoload_debug(format_args!(
        "pab-advance: *** SET [job+0x1e8]={PAB_PRESS_COUNT_SATISFIED} (was {count}, now {after}) job=0x{job:x} keycode=0x{keycode:x} settle={settle} -- readiness-gated press-any-button advance, ZERO input ***"
    ));
}
/// Install the press-any-button node-update hook once (minhook, mirroring `install_title_update_hook`).
///
/// The address is `PAB_NODE_UPDATE_RVA`, which is also `MENU_WINDOW_JOB_RUN_RVA`, so the detour
/// this installs is the host's menu pump as well as its press-any-button advance. The host decides
/// when it wants that pass -- `er-quickload` asks `menu_window_run_gate`, one term per consumer --
/// and every consumer inside the detour self-gates, `pab_advance_try` included, which is what lets
/// a host install it for the menu pump without advancing anyone past press-any-button.
pub unsafe fn install_pab_advance_hook(base: usize) {
    if PAB_ADVANCE_HOOK_INSTALLED.swap(OWN_STEPPER_CALL_INC, Ordering::SeqCst)
        != TITLE_OWNER_SCAN_START_ADDRESS
    {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "pab-advance-hook: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let mut hooks = Vec::new();
    unsafe {
        create_continue_trace_hook(
            &mut hooks,
            "pab_node_update_7ae4f0",
            PAB_NODE_UPDATE_RVA,
            pab_node_update_detour as *mut c_void,
            &PAB_ADVANCE_ORIG,
        );
    }
    match unsafe { MH_ApplyQueued() } {
        MH_STATUS::MH_OK => append_autoload_debug(format_args!(
            "pab-advance-hook: INSTALLED on PAB node-update 0x{:x} -- readiness press-any-button advance armed (zero-input)",
            er_game_base::mem::game_data_addr(
                base,
                PAB_NODE_UPDATE_RVA as usize,
                "PAB_NODE_UPDATE_RVA"
            )
        )),
        status => append_autoload_debug(format_args!(
            "pab-advance-hook: MH_ApplyQueued failed: {status:?}"
        )),
    }
    std::mem::forget(hooks);
}
