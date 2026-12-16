//! Can-move probe: proves injected input moves the character, which render-readiness and a ticking
//! `play_time` do not (both hold during the freeze). Once per load epoch, from the game thread, it
//! injects forward input for one on/off interval and judges the havok-position delta; a frozen
//! character repeats its position exactly. Runs only with the input-harness DLL loaded.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::constants::{
    CAN_MOVE_CONFIRMED, DID_MOVE_FRAMES, DIK_NONE, DIK_W, HARNESS_MOVE_VERDICT,
    IN_GAME_STEP_REQUEST_CODE_D8_OFFSET, INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET,
    INGAMESTEP_REQUEST_CODE_MOVEMAP_PENDING, INGAMESTEP_REQUEST_CODE_STABLE_IN_WORLD,
    MOVE_PROBE_ACTIVE, MOVE_PROBE_EPOCH, MOVE_PROBE_MOVED_FRAMES, MOVE_PROBE_PER_FRAME_THRESHOLD,
    MOVEMAPSTEP_CONTROL_ENABLE_4BA_OFFSET, MOVEMAPSTEP_COUNTDOWN_100_OFFSET,
    MOVEMAPSTEP_FINALIZE_SUBSTATE_12A_OFFSET, MOVEMAPSTEP_RESIDENT_UPDATE_STATE,
    MOVEMAPSTEP_STATE_48_RE_OFFSET, MOVEMAPSTEP_TASK_REGISTRATION_4B8_OFFSET,
    ORACLE_RELIABLE_INGAME_PTR, SUPPLIED_MOVEMENT_INPUT_FRAMES,
    SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT, VK_W,
};

/// DLUID (input-device manager) singleton RVA (2.7.2.0) and its input-accept-while-unfocused flag.
/// Holding `[DLUID+0x88d]=1` every probe frame makes the game apply the injected stick while the
/// window is unfocused (bd breakthrough-pad-boundary-injection-moves-char-needs-focus).
const DLUID_SINGLETON_RVA: u32 = er_game_base::rva::DLUID_SINGLETON_RVA as u32;
const DLUID_INPUT_ACTIVE_FLAG_OFFSET: usize = 0x88d;
const HEAP_LO: usize = 0x1_0000;

fn movement_input_ready() -> bool {
    let ingame = ORACLE_RELIABLE_INGAME_PTR.load(Ordering::SeqCst);
    if ingame < HEAP_LO {
        return false;
    }
    let request_code =
        unsafe { crate::safe_read_i32(ingame + IN_GAME_STEP_REQUEST_CODE_D8_OFFSET) };
    let move_map = unsafe { crate::safe_read_usize(ingame + INGAMESTEP_MOVEMAPSTEP_PTR_OFFSET) };

    // The game stays at requestCode=1 / STEP_MoveMap=18 while the resident world is playable;
    // requestCode=2 with a null MoveMap child is ending/Cleanup/Finish teardown.
    if request_code == Some(INGAMESTEP_REQUEST_CODE_STABLE_IN_WORLD) && move_map == Some(0) {
        return true;
    }
    let Some(mms) = move_map.filter(|m| *m >= HEAP_LO) else {
        return false;
    };
    request_code == Some(INGAMESTEP_REQUEST_CODE_MOVEMAP_PENDING)
        && unsafe {
            crate::safe_read_i32(mms + MOVEMAPSTEP_STATE_48_RE_OFFSET)
                == Some(MOVEMAPSTEP_RESIDENT_UPDATE_STATE)
                && crate::safe_read_u8(mms + MOVEMAPSTEP_FINALIZE_SUBSTATE_12A_OFFSET) == Some(0)
                && crate::safe_read_i32(mms + MOVEMAPSTEP_COUNTDOWN_100_OFFSET) == Some(0)
                && crate::safe_read_u8(mms + MOVEMAPSTEP_TASK_REGISTRATION_4B8_OFFSET) == Some(1)
                && crate::safe_read_u8(mms + MOVEMAPSTEP_CONTROL_ENABLE_4BA_OFFSET) == Some(1)
        }
}

fn hold_input_active() {
    let Ok(slot) = crate::game_rva(DLUID_SINGLETON_RVA) else {
        return;
    };
    // The slot is module memory, always mapped.
    let dluid = unsafe { std::ptr::read_volatile(slot as *const usize) };
    if dluid < HEAP_LO {
        return;
    }
    // SAFETY: dluid is a live heap object once non-null; +0x88d is a byte the game itself writes.
    unsafe { std::ptr::write_volatile((dluid + DLUID_INPUT_ACTIVE_FLAG_OFFSET) as *mut u8, 1u8) };
}
use crate::mh::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook};
use crate::telemetry::append_autoload_debug;
use windows::Win32::System::LibraryLoader::GetModuleHandleA;
use windows::core::s;

/// Pad device poll (2.7.2.0 `0x141f6f030`, RE `er-movement-input-stick-boundary-2026-07-18`): where
/// XInput / DirectInput / ScePad all deposit the normalized analog stick into `this`, below Steam
/// Input and before deadzone -> mapping -> locomotion. A synthetic `XInputGetState(0)` never moved
/// the character because Steam Input routes the pad through ScePad/DirectInput.
const FD4_PAD_DEVICE_POLL_RVA: u32 = 0x1f6f030;
const PAD_STICK_LX_OFFSET: usize = 0x89c; // f32 in [-1.0, 1.0]
const PAD_STICK_LY_OFFSET: usize = 0x8a0; // f32 in [-1.0, 1.0]; +1.0 = full forward
pub(crate) use er_telemetry_core::counters::ORIG_PAD_POLL;

/// The vtable of the object the game's own poll wrote the stick into, latched from the hook's
/// `this`. `inject_all_pad_devices` writes only into objects with this vtable, which keeps its
/// writes in bounds.
///
/// The hooked function is a vtable slot of `DLUID::PadDevice` (`0x1430c9f08` -> `0x1430cd048`, its
/// only reference in either image) and stores `+0x89c`/`+0x8a0` on its own `this` in all three
/// source branches (DirectInput, XInput, ScePad). Two classes end in "PadDevice":
///
/// ```text
/// FD4::FD4PadDevice          HeapAlloc(0x3c0) = 960    vftable 0x143295998, ctor 0x142663880
///   +0x08 -> DLUID::VirtualMultiDevice   HeapAlloc(0x7f8)     (device factory type 7)
///   +0x10 -> DLUID::PadDevice[0..0x38]   HeapAlloc(0xa68)     (device factory types 3..6)
/// ```
///
/// The stick floats belong to the inner `DLUID::PadDevice` (2664 bytes). Its complete-object-locator
/// (1.16.2 `0x1433dba10`, 1.17 `0x1433decd0`) has `offset == 0`, so `this` is the allocation base,
/// and the type descriptor spells `.?AV?$PadDevice@VDLMultiThreadingPolicy@DLKR@@@DLUID@@`; the
/// constructor does `mov qword ptr [r14], rax` with `r14 = rcx`. All four sizes come from
/// `DLUserInputManagerImpl`'s device factory (1.16.2 `0x141f28a80` -> 1.17 `0x141f2a880`), with
/// `mov ecx, 0xa68` before each `DLUID::PadDevice::PadDevice` call. Pinned in
/// `scripts/check-object-field-offsets.py` (poll bodies align 616/616, highest offset `0xa60`).
static POLLED_DEVICE_VTABLE: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn pad_poll_hook(this: usize, a: usize, b: usize, c: usize) -> usize {
    let orig = ORIG_PAD_POLL.load(Ordering::SeqCst);
    let ret = if orig != 0 {
        let f: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
            unsafe { std::mem::transmute(orig) };
        unsafe { f(this, a, b, c) }
    } else {
        0
    };
    // After the real poll, full forward while probing; the active device is the one that moves.
    if this != 0 && MOVE_PROBE_ACTIVE.load(Ordering::SeqCst) {
        if let Some(vtable) = unsafe { crate::safe_read_usize(this) } {
            POLLED_DEVICE_VTABLE.store(vtable, Ordering::SeqCst);
        }
        unsafe {
            *((this + PAD_STICK_LX_OFFSET) as *mut f32) = 0.0;
            *((this + PAD_STICK_LY_OFFSET) as *mut f32) = 1.0;
        }
        // Supplied, as distinct from moved (DID_MOVE).
        SUPPLIED_MOVEMENT_INPUT_FRAMES.fetch_add(1, Ordering::Relaxed);
    }
    ret
}

/// FD4PadManager singleton RVA (GLOBAL_FD4PadManager, 2.7.2.0 0x144864d50 == DLUID+0x8). Its
/// `padDevices` is a `DLFixedVector<FD4PadDevice*,4>`: inline entries at +0x18, count at +0x40.
const FD4_PAD_MANAGER_RVA: u32 = er_game_base::rva::FD4_PAD_MANAGER_RVA as u32;
const PAD_MGR_DEVICES_OFFSET: usize = 0x18;
const PAD_MGR_DEVICE_COUNT_OFFSET: usize = 0x40;

/// `FD4PadDevice`'s own `DLFixedVector<DLUID::device*,4>` of per-pad `DLUID::PadDevice`s (factory
/// types 3..6): entries at +0x10 + i*8, count at +0x38, bounded by the constructor's
/// `if (4 < count + 1) DLPanic("out of memory")`.
///
/// Not `FD4PadDevice + 0x8`: `FD4::FD4PadDevice::FD4PadDevice` (1.16.2 `0x142663880`) fills it from
/// the factory with type 7, which is always `HeapAlloc(0x7f8)` + `DLUID::VirtualMultiDevice` (the
/// GUID lookup `0x141f286c0` returns null outside 1, 2 and 3..6); a float at `+0x8a0` lands past
/// its end.
const FD4PADDEVICE_DEVICES_OFFSET: usize = 0x10;
const FD4PADDEVICE_DEVICE_COUNT_OFFSET: usize = 0x38;
const FD4PADDEVICE_DEVICES_CAPACITY: usize = 4;

/// `FD4PadManager` inactive-window request byte, raised by `CS::CSPadStep::STEP_Update` on an
/// unfocused frame.
const PAD_MGR_INACTIVE_REQUEST_2F8_OFFSET: usize = 0x2f8;
/// `FD4PadManager` inactive-window latch, written forward from `+0x2f8` by `FD4PadManager::Update`
/// (1.16.2 `0x142667c70`). Every `CSInGamePad` query short-circuits while this is set, so an injected stick
/// or DIK is read by nothing at all on a frame where it is true.
const PAD_MGR_INACTIVE_LATCH_2F9_OFFSET: usize = 0x2f9;
/// 2.7.2.0 RVA of the `.data` byte `Game.Debug.IsEnableControlOnDisactiveWindow` reads -- the single
/// instruction `movzx eax, byte ptr [0x14458fb91]`. Same constant as
/// `er-focus-input`'s `GAME_DEBUG_ENABLE_CONTROL_ON_DISACTIVE_WINDOW_DATA_RVA`; read here, never written,
/// so the two DLLs keep exactly one writer.
const GAME_DEBUG_ENABLE_CONTROL_ON_DISACTIVE_DATA_RVA: u32 =
    er_game_base::rva::GAME_DEBUG_ENABLE_CONTROL_ON_DISACTIVE_WINDOW_DATA_RVA as u32;

/// Sample, on inject-on frames, the three bytes that decide whether the game reads any input. A
/// stamp in a device buffer proves nothing alone: `br-20260905-034630-8c7f` stamped DIK_W on 30 of
/// 30 frames and moved 0.343 units, identical to the run before, the signature of a shut gate.
unsafe fn sample_pad_gate() {
    use er_telemetry_core::counters::{
        PAD_GATE_DEBUG_BYTE, PAD_GATE_MGR_2F8, PAD_GATE_MGR_2F9, PAD_GATE_SHUT_ON_INJECT_FRAMES,
    };
    if let Ok(mgr_ptr) = crate::game_rva(FD4_PAD_MANAGER_RVA) {
        let mgr = unsafe { *(mgr_ptr as *const usize) };
        if mgr >= 0x10000 {
            let req = unsafe { *((mgr + PAD_MGR_INACTIVE_REQUEST_2F8_OFFSET) as *const u8) };
            let latch = unsafe { *((mgr + PAD_MGR_INACTIVE_LATCH_2F9_OFFSET) as *const u8) };
            PAD_GATE_MGR_2F8.store(req as usize, Ordering::Relaxed);
            PAD_GATE_MGR_2F9.store(latch as usize, Ordering::Relaxed);
            if latch != 0 {
                PAD_GATE_SHUT_ON_INJECT_FRAMES.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    if let Ok(addr) = crate::game_rva(GAME_DEBUG_ENABLE_CONTROL_ON_DISACTIVE_DATA_RVA) {
        PAD_GATE_DEBUG_BYTE.store(unsafe { *(addr as *const u8) } as usize, Ordering::Relaxed);
    }
}

/// Write full-forward LY (neutral LX) into every registered pad device whose vtable matches
/// [`POLLED_DEVICE_VTABLE`], not only the one the poll hook fired for. The same factory also makes
/// `KeyboardDevice` (0x8f0), a 0x810 device and the 0x7f8 `VirtualMultiDevice`; a write ending at
/// `0x8a4` fits only two of the four. Called only while injecting.
unsafe fn inject_all_pad_devices() {
    // No polled device yet: no class to compare against, so write nothing.
    let want_vtable = POLLED_DEVICE_VTABLE.load(Ordering::SeqCst);
    if want_vtable == 0 {
        return;
    }
    let Ok(mgr_ptr) = crate::game_rva(FD4_PAD_MANAGER_RVA) else {
        return;
    };
    let mgr = unsafe { *(mgr_ptr as *const usize) };
    if mgr < 0x10000 {
        return;
    }
    let count = (unsafe { *((mgr + PAD_MGR_DEVICE_COUNT_OFFSET) as *const u32) } as usize).min(4);
    for i in 0..count {
        let pad = unsafe { *((mgr + PAD_MGR_DEVICES_OFFSET + i * 8) as *const usize) };
        if pad < 0x10000 {
            continue;
        }
        let devices = (unsafe { *((pad + FD4PADDEVICE_DEVICE_COUNT_OFFSET) as *const u32) }
            as usize)
            .min(FD4PADDEVICE_DEVICES_CAPACITY);
        for slot in 0..devices {
            let device =
                unsafe { *((pad + FD4PADDEVICE_DEVICES_OFFSET + slot * 8) as *const usize) };
            if device < 0x10000 {
                continue;
            }
            if unsafe { *(device as *const usize) } != want_vtable {
                continue;
            }
            unsafe {
                *((device + PAD_STICK_LX_OFFSET) as *mut f32) = 0.0;
                *((device + PAD_STICK_LY_OFFSET) as *mut f32) = 1.0;
            }
        }
    }
}

/// `Game.Debug::IsEnableControlOnDisactiveWindow` (2.7.2.0 `0x140e56780`): false in retail. Cached to
/// `CSPadStep+0xba` each frame; unfocused with that byte 0, `CSPadStep::STEP_Update` takes the
/// inactive path, whose latch makes locomotion discard the injected stick (menus still work via
/// DLUID+0x88d). Returning 1 makes the unfocused path match the focused one.
const IS_ENABLE_CONTROL_ON_DISACTIVE_RVA: u32 = 0xe56780;

/// Original `IsEnableControlOnDisactiveWindow` (trampoline; 0 until hooked).
static ORIG_IS_ENABLE_CONTROL_ON_DISACTIVE: AtomicUsize = AtomicUsize::new(0);

/// 1 only while the harness injects; otherwise the game's real value. Held at 1 for a whole run, the
/// game processed the user's input while unfocused (run bonky-bean-2: ~5717 mouse-move events with
/// `oracle_window_foreground=False` for 459/480 samples).
unsafe extern "system" fn is_enable_control_on_disactive_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    if crate::harness_injection_active() {
        return 1;
    }
    let orig = ORIG_IS_ENABLE_CONTROL_ON_DISACTIVE.load(Ordering::SeqCst);
    if orig != 0 {
        let f: unsafe extern "system" fn(usize, usize, usize, usize) -> usize =
            unsafe { std::mem::transmute(orig) };
        unsafe { f(a, b, c, d) }
    } else {
        0 // retail value
    }
}

/// Install the focus override once (proof runs only), keeping the trampoline for the real value.
fn install_focus_override_hook() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        // `er-focus-input` holds the `.data` byte (2.7.2.0 0x14458fb91) at 1 every frame, and the game
        // reads it only through this accessor, so a detour here would make the gate flicker through
        // CSPadStep::STEP_Update -> +0xba -> FD4PadManager+0x2f8 -> +0x2f9
        // (br-20260905-034225-3115: carried on 5 of 29 frames). With that DLL loaded, stand down.
        if unsafe { GetModuleHandleA(s!("er_focus_input.dll")) }.is_ok_and(|h| !h.is_invalid()) {
            append_autoload_debug(format_args!(
                "can-move: focus-override NOT installed -- er_focus_input.dll owns IsEnableControlOnDisactiveWindow and holds it every frame; a detour here would override that write with the game's real value on every non-injecting frame"
            ));
            return;
        }
        match unsafe { MH_Initialize() } {
            MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
            status => {
                append_autoload_debug(format_args!(
                    "can-move: focus-override MH_Initialize failed: {status:?}"
                ));
                return;
            }
        }
        let Ok(addr) = crate::game_rva_for_hook(IS_ENABLE_CONTROL_ON_DISACTIVE_RVA) else {
            append_autoload_debug(format_args!("can-move: focus-override game_rva failed"));
            return;
        };
        match unsafe {
            MhHook::new(
                addr as *mut c_void,
                is_enable_control_on_disactive_hook as *mut c_void,
            )
        } {
            Ok(hook) => {
                // Trampoline before enabling, so the detour never sees the unset sentinel.
                ORIG_IS_ENABLE_CONTROL_ON_DISACTIVE
                    .store(hook.trampoline() as usize, Ordering::SeqCst);
                if unsafe { hook.queue_enable() }.is_ok()
                    && matches!(unsafe { MH_ApplyQueued() }, MH_STATUS::MH_OK)
                {
                    crate::mh::leak_installed_hook(hook);
                    append_autoload_debug(format_args!(
                        "can-move: focus-override installed at 0x{addr:x} (IsEnableControlOnDisactiveWindow->1 ONLY while harness injecting; real value otherwise -- user input never reaches ER while unfocused)"
                    ));
                } else {
                    append_autoload_debug(format_args!("can-move: focus-override enable failed"));
                }
            }
            Err(status) => append_autoload_debug(format_args!(
                "can-move: focus-override MhHook::new failed: {status:?}"
            )),
        }
    });
}

/// Install the pad-poll hook once (only when the movement proof is authorized).
fn install_pad_poll_hook() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        match unsafe { MH_Initialize() } {
            MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
            status => {
                append_autoload_debug(format_args!(
                    "can-move: pad-poll MH_Initialize failed: {status:?}"
                ));
                return;
            }
        }
        let Ok(addr) = crate::game_rva_for_hook(FD4_PAD_DEVICE_POLL_RVA) else {
            append_autoload_debug(format_args!("can-move: pad-poll game_rva failed"));
            return;
        };
        match unsafe { MhHook::new(addr as *mut c_void, pad_poll_hook as *mut c_void) } {
            Ok(hook) => {
                ORIG_PAD_POLL.store(hook.trampoline() as usize, Ordering::SeqCst);
                if unsafe { hook.queue_enable() }.is_ok()
                    && matches!(unsafe { MH_ApplyQueued() }, MH_STATUS::MH_OK)
                {
                    crate::mh::leak_installed_hook(hook);
                    append_autoload_debug(format_args!(
                        "can-move: pad-poll hook installed at 0x{addr:x} (faithful stick injection boundary)"
                    ));
                } else {
                    append_autoload_debug(format_args!("can-move: pad-poll enable failed"));
                }
            }
            Err(status) => append_autoload_debug(format_args!(
                "can-move: pad-poll MhHook::new failed: {status:?}"
            )),
        }
    });
}

/// Previous frame's world position while a probe is active (game thread only touches this).
static PREV_POS: Mutex<Option<(f32, f32, f32)>> = Mutex::new(None);

fn lock_prev() -> std::sync::MutexGuard<'static, Option<(f32, f32, f32)>> {
    PREV_POS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Drive one frame of the can-move probe: one inject-on window (forward input) then an inject-off
/// window. Sets HARNESS_MOVE_VERDICT (0 pending / 1 proven / 2 disproven / 3 contaminated) as soon as
/// the interval ends, so the watcher can tear down at once.
pub(crate) fn tick(pos: (f32, f32, f32)) {
    // OFF_TAIL: the last off frames, after the character has decelerated.
    const ON_FRAMES: usize = 30;
    const OFF_FRAMES: usize = 20;
    const CYCLE: usize = ON_FRAMES + OFF_FRAMES;
    const OFF_TAIL: usize = 8;

    static PROOF_GATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    pub(crate) use er_telemetry_core::counters::OFF_TAIL_DISP_MILLI;
    pub(crate) use er_telemetry_core::counters::OFF_TAIL_MOVED;
    pub(crate) use er_telemetry_core::counters::OFF_TAIL_TOTAL;
    pub(crate) use er_telemetry_core::counters::ON_DISP_MILLI;
    pub(crate) use er_telemetry_core::counters::ON_MOVED;
    pub(crate) use er_telemetry_core::counters::ON_TOTAL;
    pub(crate) use er_telemetry_core::counters::PHASE_FRAME;

    let gate = PROOF_GATE.load(Ordering::Relaxed);
    let enabled = if gate == 0 {
        let on = crate::prove_movement_enabled();
        PROOF_GATE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
        on
    } else {
        gate == 1
    };
    if !enabled {
        return;
    }
    install_pad_poll_hook();
    install_focus_override_hook();
    crate::input_block::ensure_dinput_keyboard_hook_installed();

    let epoch = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
    // Each load epoch re-proves movement.
    if MOVE_PROBE_EPOCH.swap(epoch, Ordering::SeqCst) != epoch {
        CAN_MOVE_CONFIRMED.store(false, Ordering::SeqCst);
        HARNESS_MOVE_VERDICT.store(0, Ordering::SeqCst);
        MOVE_PROBE_MOVED_FRAMES.store(0, Ordering::SeqCst);
        DID_MOVE_FRAMES.store(0, Ordering::Relaxed);
        SUPPLIED_MOVEMENT_INPUT_FRAMES.store(0, Ordering::Relaxed);
        PHASE_FRAME.store(0, Ordering::Relaxed);
        ON_TOTAL.store(0, Ordering::Relaxed);
        ON_MOVED.store(0, Ordering::Relaxed);
        OFF_TAIL_TOTAL.store(0, Ordering::Relaxed);
        OFF_TAIL_MOVED.store(0, Ordering::Relaxed);
        er_telemetry_core::counters::ON_DISP_MILLI.store(0, Ordering::Relaxed);
        er_telemetry_core::counters::OFF_TAIL_DISP_MILLI.store(0, Ordering::Relaxed);
        er_telemetry_core::counters::PAD_GATE_SHUT_ON_INJECT_FRAMES.store(0, Ordering::Relaxed);
        MOVE_PROBE_ACTIVE.store(false, Ordering::SeqCst);
        *lock_prev() = None;
    }

    // Not during the rendered-but-not-controllable ramp: wait for STEP_MoveMap's resident path to
    // enable its task group and control bit.
    if !movement_input_ready() {
        MOVE_PROBE_ACTIVE.store(false, Ordering::SeqCst);
        crate::move_probe_drive_key_foreground_only(0);
        crate::input_blocker::InputBlocker::get_instance().set_injected_key(DIK_NONE);
        crate::input_block::set_injected_vk(0);
        *lock_prev() = None;
        return;
    }

    if HARNESS_MOVE_VERDICT.load(Ordering::SeqCst) != 0 {
        MOVE_PROBE_ACTIVE.store(false, Ordering::SeqCst);
        crate::move_probe_drive_key_foreground_only(0);
        crate::input_blocker::InputBlocker::get_instance().set_injected_key(DIK_NONE);
        crate::input_block::set_injected_vk(0);
        return;
    }

    // Applies the injected stick while unfocused; never forces foreground.
    hold_input_active();

    let pf = PHASE_FRAME.load(Ordering::Relaxed);
    let is_on = pf < ON_FRAMES;
    // Off frames let the real stick through, so the off tail measures movement we did not cause.
    MOVE_PROBE_ACTIVE.store(is_on, Ordering::SeqCst);
    if is_on {
        unsafe { inject_all_pad_devices() };
        unsafe { sample_pad_gate() };
    }
    // SendInput 'W' (VK 0x57), only while the game is foreground. Cannot move the character by itself
    // (the game reads no RawInput; see `sq_repro_send_vk`).
    crate::move_probe_drive_key_foreground_only(if is_on { 0x57 } else { 0 });
    // The path the game reads: `stamp_injected_dinput_key` writes DIK_W into the DirectInput keyboard
    // buffer after the game's own `GetDeviceState` fills it, so it applies unfocused.
    crate::input_blocker::InputBlocker::get_instance().set_injected_key(if is_on {
        DIK_W
    } else {
        DIK_NONE
    });
    // Second focus-independent stage (USER32 getters), with its own counter, so the run says which
    // stage the game consulted.
    crate::input_block::set_injected_vk(if is_on { VK_W } else { 0 });

    let mut prev = lock_prev();
    if let Some((px, _py, pz)) = *prev {
        let dx = pos.0 - px;
        let dz = pos.2 - pz;
        let step = (dx * dx + dz * dz).sqrt();
        let moved = step >= MOVE_PROBE_PER_FRAME_THRESHOLD;
        // Distance, not only frame count: walking into geometry and never getting the key both give
        // a low moved-frame ratio.
        let step_milli = (step * 1000.0).clamp(0.0, 1_000_000.0) as usize;
        if is_on {
            ON_DISP_MILLI.fetch_add(step_milli, Ordering::Relaxed);
            ON_TOTAL.fetch_add(1, Ordering::Relaxed);
            if moved {
                ON_MOVED.fetch_add(1, Ordering::Relaxed);
                DID_MOVE_FRAMES.fetch_add(1, Ordering::Relaxed);
                MOVE_PROBE_MOVED_FRAMES.fetch_add(1, Ordering::SeqCst);
            }
        } else if pf >= CYCLE - OFF_TAIL {
            OFF_TAIL_DISP_MILLI.fetch_add(step_milli, Ordering::Relaxed);
            OFF_TAIL_TOTAL.fetch_add(1, Ordering::Relaxed);
            if moved {
                OFF_TAIL_MOVED.fetch_add(1, Ordering::Relaxed);
            }
        }

        // One interval per load: a verdict always latches at the end of the first cycle, so the
        // driver (gated on it) advances whatever the result.
        let ot = ON_TOTAL.load(Ordering::Relaxed);
        let om = ON_MOVED.load(Ordering::Relaxed);
        let ft = OFF_TAIL_TOTAL.load(Ordering::Relaxed);
        let fm = OFF_TAIL_MOVED.load(Ordering::Relaxed);
        let on_mm = ON_DISP_MILLI.load(Ordering::Relaxed);
        let off_mm = OFF_TAIL_DISP_MILLI.load(Ordering::Relaxed);
        let interval_done = pf + 1 >= CYCLE;
        let verdict = if interval_done {
            // Attribution, not distance: any nonzero inject-on displacement, with an off-tail rate at
            // most a quarter of the on rate (so momentum alone cannot score). A magnitude floor (500
            // milli) failed a working path that measured 343 on four runs. Off-tail movement is not
            // treated as foreign input; the replay gate checks the suppression oracle for that.
            let on_rate = on_mm.checked_div(ot).unwrap_or(0);
            let off_rate = off_mm.checked_div(ft).unwrap_or(0);
            let carried = on_mm > 0;
            let stopped_on_release = off_rate * 4 <= on_rate;
            if carried && stopped_on_release {
                1 // proven
            } else {
                2 // disproven
            }
        } else {
            0
        };
        if verdict != 0 {
            HARNESS_MOVE_VERDICT.store(verdict, Ordering::SeqCst);
            if verdict == 1 {
                CAN_MOVE_CONFIRMED.store(true, Ordering::SeqCst);
            }
            MOVE_PROBE_ACTIVE.store(false, Ordering::SeqCst);
            crate::input_blocker::InputBlocker::get_instance().set_injected_key(DIK_NONE);
            crate::input_block::set_injected_vk(0);
            crate::input_block::set_injected_vk(0);
            let label = match verdict {
                1 => "PROVEN(harness moved char)",
                2 => "DISPROVEN(injection ineffective)",
                _ => "CONTAMINATED(external input)",
            };
            append_autoload_debug(format_args!(
                "can-move: HARNESS_MOVE_VERDICT={verdict} {label} epoch={epoch} on_moved={om}/{ot} off_tail_moved={fm}/{ft} on_disp={on_mm}milli off_tail_disp={off_mm}milli (any nonzero on_disp attributes the move to us) padgate 2f8={} 2f9={} debug_byte={} shut_on_inject={}/{ot}",
                er_telemetry_core::counters::PAD_GATE_MGR_2F8.load(Ordering::Relaxed),
                er_telemetry_core::counters::PAD_GATE_MGR_2F9.load(Ordering::Relaxed),
                er_telemetry_core::counters::PAD_GATE_DEBUG_BYTE.load(Ordering::Relaxed),
                er_telemetry_core::counters::PAD_GATE_SHUT_ON_INJECT_FRAMES.load(Ordering::Relaxed)
            ));
        }
    }
    PHASE_FRAME.store((pf + 1) % CYCLE, Ordering::Relaxed);
    *prev = Some(pos);
}
