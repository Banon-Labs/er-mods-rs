//! Input hooks: XInput/DInput/RawInput/USER32 detours, the harness injection stages, and the
//! save-picker navigation latch.

use std::{
    ffi::c_void,
    sync::atomic::{AtomicIsize, AtomicUsize, Ordering},
};

use crate::input_blocker::{InputBlocker, InputFlags};
use crate::mh::{MH_ApplyQueued, MH_Initialize, MH_STATUS, MhHook, UnionFn, register_union_hook};
use eldenring::cs::GameMan;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        System::{
            LibraryLoader::{GetModuleHandleA, GetProcAddress},
            Threading::GetCurrentProcessId,
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
                SendInput, VIRTUAL_KEY,
            },
            WindowsAndMessaging::{
                EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowTextW,
                GetWindowThreadProcessId, IsWindowVisible,
            },
        },
    },
    core::{BOOL, PCSTR, s},
};

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{crashlog::*, ffi::*, hooks::*, telemetry::*};

#[allow(dead_code)]
/// While set, DInput8 keyboard and XInput gamepad state are zeroed at the API layer. The mouse is
/// never blocked and the cursor never confined.
pub(crate) use er_telemetry_core::counters::BLOCK_INPUT_ACTIVE;
const BLOCK_INPUT_ON: usize = 1;
/// Cached ER main window HWND (0 = not found yet).
pub(crate) use er_telemetry_core::counters::SQ_REPRO_ER_HWND;
/// The VK currently held by the key driver (0 = none), so one KEYDOWN/KEYUP pair is sent per press.
pub(crate) use er_telemetry_core::counters::SQ_REPRO_HELD_VK;
pub(crate) use er_telemetry_core::counters::XINPUT_BLOCK_INSTALL_CLAIMED;
pub(crate) use er_telemetry_core::counters::XINPUT_BLOCK_INSTALL_RETRIES;
/// Original `XInputGetCapabilities` (0 until hooked). The game enumerates pad slots with it; with no
/// controller it returns DEVICE_NOT_CONNECTED and the game never polls `XInputGetState(0)`.
pub(crate) use er_telemetry_core::counters::XINPUT_GET_CAPABILITIES_ORIG;
pub(crate) use er_telemetry_core::counters::XINPUT_GET_STATE_EX_ORIG;
/// Original `XInputGetState` (0 until hooked).
pub(crate) use er_telemetry_core::counters::XINPUT_GET_STATE_ORIG;
/// `dwPacketNumber` for the slot-0 "connected idle pad" keepalive; separate from `INJECT_NAV_FRAME`
/// so the keepalive never perturbs the probe's cadence.
pub(crate) use er_telemetry_core::counters::XINPUT_KEEPALIVE_PACKET;
/// DIAGNOSTIC: `XInputGetCapabilities(0)` calls. Non-zero means the game re-enumerated slot 0 after
/// the hook installed; 0 means it enumerated once at startup and cached the result.
pub(crate) use er_telemetry_core::counters::XINPUT_SLOT0_CAPS_QUERIES;
/// DIAGNOSTIC: `XInputGetState(0)` calls. 0 means the game cached "no controller" from a pre-hook
/// enumeration and nothing written to slot 0 can land.
pub(crate) use er_telemetry_core::counters::XINPUT_SLOT0_POLLS;

pub(crate) use er_telemetry_core::counters::SQ_REPRO_BEST_AREA;
/// Largest candidate window seen so far by the EnumWindows callback.
pub(crate) use er_telemetry_core::counters::SQ_REPRO_BEST_HWND;

pub(crate) const SAVE_PICKER_NAV_LEFT_MASK: usize = 1 << 0;
pub(crate) const SAVE_PICKER_NAV_RIGHT_MASK: usize = 1 << 1;
/// Up/down let a list longer than the ten native rows scroll on an explicit press at the edge row.
pub(crate) const SAVE_PICKER_NAV_UP_MASK: usize = 1 << 2;
pub(crate) const SAVE_PICKER_NAV_DOWN_MASK: usize = 1 << 3;
/// Wheel detents get their own masks: a key or pad press at an extreme row makes the native list
/// wrap, and the picker uses that wrap as the step signal, but a wheel detent there moves nothing,
/// so a wheel edge waiting for a wrap would wait forever.
pub(crate) const SAVE_PICKER_NAV_WHEEL_UP_MASK: usize = 1 << 4;
pub(crate) const SAVE_PICKER_NAV_WHEEL_DOWN_MASK: usize = 1 << 5;
const SAVE_PICKER_NAV_ALL_MASK: usize = SAVE_PICKER_NAV_LEFT_MASK
    | SAVE_PICKER_NAV_RIGHT_MASK
    | SAVE_PICKER_NAV_UP_MASK
    | SAVE_PICKER_NAV_DOWN_MASK
    | SAVE_PICKER_NAV_WHEEL_UP_MASK
    | SAVE_PICKER_NAV_WHEEL_DOWN_MASK;
const VK_LEFT: u16 = 0x25;
const VK_RIGHT: u16 = 0x27;
const VK_UP: u16 = 0x26;
const VK_DOWN: u16 = 0x28;
static SAVE_PICKER_USER_NAV_LATCH: AtomicUsize = AtomicUsize::new(0);
static SAVE_PICKER_XINPUT_NAV_DOWN_MASK: AtomicUsize = AtomicUsize::new(0);
static SAVE_PICKER_DINPUT_ARROW_DOWN_MASK: AtomicUsize = AtomicUsize::new(0);

/// Directions currently held on a real device (DInput/XInput state the game polls), without
/// consuming anything.
///
/// Separate from the edge latch because the game's menus auto-repeat while a direction is held and
/// each repeat moves the native cursor, but only the first press is an edge; an edge-only consumer
/// would let a held press wrap the list from the last row to the top.
pub(crate) fn save_picker_user_nav_held() -> usize {
    (SAVE_PICKER_DINPUT_ARROW_DOWN_MASK.load(Ordering::SeqCst)
        | SAVE_PICKER_XINPUT_NAV_DOWN_MASK.load(Ordering::SeqCst))
        & SAVE_PICKER_NAV_ALL_MASK
}

/// Drain only the requested directions, leaving the others latched for their own consumer.
///
/// Left/right (drive strip) and up/down (edge scroll) are drained by two pumps in the same tick; a
/// take-everything drain would let whichever ran first swallow the other's edges.
pub(crate) fn save_picker_take_user_nav_edges_for(mask: usize) -> usize {
    let mask = mask & SAVE_PICKER_NAV_ALL_MASK;
    SAVE_PICKER_USER_NAV_LATCH.fetch_and(!mask, Ordering::SeqCst) & mask
}

fn save_picker_latch_keyboard_nav(vkey: u16) {
    match vkey {
        VK_LEFT => {
            SAVE_PICKER_USER_NAV_LATCH.fetch_or(SAVE_PICKER_NAV_LEFT_MASK, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "save-picker-nav: rawinput arrow left edge vkey=0x{vkey:x}"
            ));
        }
        VK_RIGHT => {
            SAVE_PICKER_USER_NAV_LATCH.fetch_or(SAVE_PICKER_NAV_RIGHT_MASK, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "save-picker-nav: rawinput arrow right edge vkey=0x{vkey:x}"
            ));
        }
        VK_UP => {
            SAVE_PICKER_USER_NAV_LATCH.fetch_or(SAVE_PICKER_NAV_UP_MASK, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "save-picker-nav: rawinput arrow up edge vkey=0x{vkey:x}"
            ));
        }
        VK_DOWN => {
            SAVE_PICKER_USER_NAV_LATCH.fetch_or(SAVE_PICKER_NAV_DOWN_MASK, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "save-picker-nav: rawinput arrow down edge vkey=0x{vkey:x}"
            ));
        }
        _ => {}
    }
}

pub(crate) fn save_picker_latch_dinput_keyboard_state(data: *const u8, size: usize) {
    const DIK_UP: usize = 0xc8;
    const DIK_LEFT: usize = 0xcb;
    const DIK_RIGHT: usize = 0xcd;
    const DIK_DOWN: usize = 0xd0;
    const DIK_PRESSED: u8 = 0x80;
    // DIK_DOWN is the highest scancode read here, so it sets the buffer-length floor.
    if data.is_null() || size <= DIK_DOWN {
        return;
    }
    let mut down = 0usize;
    if unsafe { *data.add(DIK_LEFT) } & DIK_PRESSED != 0 {
        down |= SAVE_PICKER_NAV_LEFT_MASK;
    }
    if unsafe { *data.add(DIK_RIGHT) } & DIK_PRESSED != 0 {
        down |= SAVE_PICKER_NAV_RIGHT_MASK;
    }
    if unsafe { *data.add(DIK_UP) } & DIK_PRESSED != 0 {
        down |= SAVE_PICKER_NAV_UP_MASK;
    }
    if unsafe { *data.add(DIK_DOWN) } & DIK_PRESSED != 0 {
        down |= SAVE_PICKER_NAV_DOWN_MASK;
    }
    let prev = SAVE_PICKER_DINPUT_ARROW_DOWN_MASK.swap(down, Ordering::SeqCst);
    let edges = down & !prev;
    if edges != 0 {
        SAVE_PICKER_USER_NAV_LATCH.fetch_or(edges, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "save-picker-nav: dinput arrow edge mask=0x{edges:x} down=0x{down:x}"
        ));
    }
}

/// Left-stick press threshold (~50% deflection, well above XInput's 7849 rest deadzone) and the
/// lower release threshold. Two values so a stick resting near one threshold cannot jitter out a
/// stream of edges.
const XINPUT_STICK_NAV_PRESS: i32 = 16384;
const XINPUT_STICK_NAV_RELEASE: i32 = 8192;

/// Directions the left stick is pushed, with hysteresis against the previously-held mask.
fn xinput_stick_nav_mask(prev: usize, thumb_lx: i16, thumb_ly: i16) -> usize {
    let mut down = 0usize;
    for (mask, value) in [
        (SAVE_PICKER_NAV_LEFT_MASK, -i32::from(thumb_lx)),
        (SAVE_PICKER_NAV_RIGHT_MASK, i32::from(thumb_lx)),
        // XInput reports +Y as up, which is the opposite of the list's row order.
        (SAVE_PICKER_NAV_UP_MASK, i32::from(thumb_ly)),
        (SAVE_PICKER_NAV_DOWN_MASK, -i32::from(thumb_ly)),
    ] {
        let held = prev & mask != 0;
        let threshold = if held {
            XINPUT_STICK_NAV_RELEASE
        } else {
            XINPUT_STICK_NAV_PRESS
        };
        if value >= threshold {
            down |= mask;
        }
    }
    down
}

/// `RAWMOUSE.usButtonFlags` bit set when this event carries a wheel delta.
const RI_MOUSE_WHEEL: u16 = 0x0400;
/// Wheel units per detent. One detent is one row.
const WHEEL_DELTA: i32 = 120;
/// Sub-detent wheel motion carried between events, so a high-resolution wheel steps whole rows.
static SAVE_PICKER_WHEEL_ACCUM: AtomicIsize = AtomicIsize::new(0);

/// Fold one raw wheel delta into the accumulator: returns the nav mask to latch (0 when no detent
/// completed) and the remainder to carry forward. Pure so tests need not share the process latch.
fn wheel_nav_step(accum: isize, delta: i16) -> (usize, isize) {
    let total = accum + isize::from(delta);
    let detents = total / WHEEL_DELTA as isize;
    if detents == 0 {
        return (0, total);
    }
    let mask = if detents > 0 {
        SAVE_PICKER_NAV_WHEEL_UP_MASK
    } else {
        SAVE_PICKER_NAV_WHEEL_DOWN_MASK
    };
    (mask, total - detents * WHEEL_DELTA as isize)
}

/// `HRAWINPUT` of the last WM_INPUT message a wheel detent was taken from, and how many repeat
/// reads of that same message were ignored.
static SAVE_PICKER_WHEEL_LAST_MESSAGE: AtomicIsize = AtomicIsize::new(0);
static SAVE_PICKER_WHEEL_DUPLICATE_READS: AtomicUsize = AtomicUsize::new(0);

/// Latch a wheel detent once per WM_INPUT message.
///
/// The same `HRAWINPUT` can be read more than once (size-then-data, or a second consumer in the
/// chain); counting reads moved one notch two rows (live log: five `delta=120` reads in 10ms).
fn save_picker_latch_wheel_nav_for_message(message: isize, delta: i16) {
    if delta == 0 {
        return;
    }
    if SAVE_PICKER_WHEEL_LAST_MESSAGE.swap(message, Ordering::SeqCst) == message {
        let n = SAVE_PICKER_WHEEL_DUPLICATE_READS.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 || n.is_multiple_of(50) {
            append_autoload_debug(format_args!(
                "save-picker-nav: ignored repeat read #{n} of wheel message 0x{message:x} delta={delta}"
            ));
        }
        return;
    }
    save_picker_latch_wheel_nav(delta);
}

/// Latch nav edges from mouse-wheel detents. Wheel up is toward the top of the list.
pub(crate) fn save_picker_latch_wheel_nav(delta: i16) {
    if delta == 0 {
        return;
    }
    let (mask, remainder) = wheel_nav_step(SAVE_PICKER_WHEEL_ACCUM.load(Ordering::SeqCst), delta);
    SAVE_PICKER_WHEEL_ACCUM.store(remainder, Ordering::SeqCst);
    if mask == 0 {
        return;
    }
    SAVE_PICKER_USER_NAV_LATCH.fetch_or(mask, Ordering::SeqCst);
    let dups = SAVE_PICKER_WHEEL_DUPLICATE_READS.load(Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "save-picker-nav: wheel edge mask=0x{mask:x} delta={delta} duplicate_reads_so_far={dups}"
    ));
}

/// Latch nav edges from the real slot-0 pad: D-pad buttons and the left stick. The game navigates
/// menus with either, so both must latch or the picker's edge handling never runs for the stick.
fn save_picker_latch_xinput_nav_state(buttons: u16, thumb_lx: i16, thumb_ly: i16) {
    let mut down = 0usize;
    if buttons & XINPUT_GAMEPAD_DPAD_LEFT != 0 {
        down |= SAVE_PICKER_NAV_LEFT_MASK;
    }
    if buttons & XINPUT_GAMEPAD_DPAD_RIGHT != 0 {
        down |= SAVE_PICKER_NAV_RIGHT_MASK;
    }
    if buttons & XINPUT_GAMEPAD_DPAD_UP != 0 {
        down |= SAVE_PICKER_NAV_UP_MASK;
    }
    if buttons & XINPUT_GAMEPAD_DPAD_DOWN != 0 {
        down |= SAVE_PICKER_NAV_DOWN_MASK;
    }
    let prev = SAVE_PICKER_XINPUT_NAV_DOWN_MASK.load(Ordering::SeqCst);
    down |= xinput_stick_nav_mask(prev, thumb_lx, thumb_ly);
    SAVE_PICKER_XINPUT_NAV_DOWN_MASK.store(down, Ordering::SeqCst);
    let edges = down & !prev;
    if edges != 0 {
        SAVE_PICKER_USER_NAV_LATCH.fetch_or(edges, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "save-picker-nav: xinput pad edge mask=0x{edges:x} buttons=0x{buttons:x} lx={thumb_lx} ly={thumb_ly}"
        ));
    }
}

pub(crate) fn ensure_save_picker_user_nav_input_hooks_installed() {
    ensure_xinput_hook_installed_for_trace();
    let _ = std::panic::catch_unwind(|| unsafe {
        if let Err(status) = InputBlocker::get_instance().install_hooks() {
            append_autoload_debug(format_args!(
                "save-picker-nav: passive dinput hook install failed: {status:?}"
            ));
        }
    });
}

unsafe extern "system" fn sq_repro_find_hwnd_cb(hwnd: HWND, _l: LPARAM) -> BOOL {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != unsafe { GetCurrentProcessId() } || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return BOOL(1);
    }
    // Skip our own windows: the fullscreen present overlay (`ErEffectsLoadingOverlay`) is the
    // largest visible window this process owns and would otherwise be picked.
    let mut cls = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut cls) }.max(0) as usize;
    let cls_s = String::from_utf16_lossy(&cls[..n.min(cls.len())]);
    if cls_s.contains("ErEffects") || cls_s.contains("er-quickload") {
        return BOOL(1);
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
        let w = (rect.right - rect.left).max(0) as usize;
        let h = (rect.bottom - rect.top).max(0) as usize;
        let area = w * h;
        if area > SQ_REPRO_BEST_AREA.load(Ordering::SeqCst) {
            SQ_REPRO_BEST_AREA.store(area, Ordering::SeqCst);
            SQ_REPRO_BEST_HWND.store(hwnd.0 as usize, Ordering::SeqCst);
        }
    }
    BOOL(1)
}

/// Return (and cache) the ER main game window: the largest visible top-level window owned by this
/// process, excluding our own overlay/helper classes. Logs the choice once. `HWND(null)` when none.
///
/// Use this rather than `hooks::own_window()`, which returns the first visible window and does not
/// exclude our own overlay. Input targeting and common-dialog `hwndOwner` both need this one.
pub(crate) fn game_main_window() -> HWND {
    let cached = SQ_REPRO_ER_HWND.load(Ordering::SeqCst);
    if cached != 0 {
        return HWND(cached as *mut core::ffi::c_void);
    }
    SQ_REPRO_BEST_HWND.store(0, Ordering::SeqCst);
    SQ_REPRO_BEST_AREA.store(0, Ordering::SeqCst);
    let _ = unsafe { EnumWindows(Some(sq_repro_find_hwnd_cb), LPARAM(0)) };
    let best = SQ_REPRO_BEST_HWND.load(Ordering::SeqCst);
    if best != 0 {
        SQ_REPRO_ER_HWND.store(best, Ordering::SeqCst);
        let hwnd = HWND(best as *mut core::ffi::c_void);
        let mut cls = [0u16; 128];
        let mut title = [0u16; 128];
        let n = unsafe { GetClassNameW(hwnd, &mut cls) }.max(0) as usize;
        let m = unsafe { GetWindowTextW(hwnd, &mut title) }.max(0) as usize;
        let cls_s = String::from_utf16_lossy(&cls[..n.min(cls.len())]);
        let title_s = String::from_utf16_lossy(&title[..m.min(title.len())]);
        let area = SQ_REPRO_BEST_AREA.load(Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "sq-repro: ER window selected hwnd=0x{best:x} class='{cls_s}' title='{title_s}' area={area}px (SendInput/foreground target)"
        ));
    }
    HWND(SQ_REPRO_ER_HWND.load(Ordering::SeqCst) as *mut core::ffi::c_void)
}

/// Whether the OS foreground window is owned by this process (Wine's foreground under Proton).
/// Emitted as `oracle_window_foreground`.
pub(crate) fn game_window_is_foreground() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, Some(&mut pid as *mut u32));
        pid != 0 && pid == GetCurrentProcessId()
    }
}

/// SendInput one VK keyboard event (down or up) to whatever window has focus.
///
/// Cannot drive the game by itself: `eldenring.exe` 1.17 imports no RawInput API
/// (`GetRawInputData`, `GetRawInputBuffer`, `RegisterRawInputDevices` are absent) but does import
/// USER32 `GetKeyState`/`GetKeyboardState` and DINPUT8 `DirectInput8Create`. Run
/// br-20260905-031610-5406: 150 SendInput frames, 0 RawInput key events reached the game. Kept only
/// beside the DInput stamp that does land.
fn sq_repro_send_vk(vk: u32, keyup: bool) {
    let ki = KEYBDINPUT {
        wVk: VIRTUAL_KEY(vk as u16),
        wScan: 0,
        dwFlags: if keyup {
            KEYEVENTF_KEYUP
        } else {
            KEYBD_EVENT_FLAGS(0)
        },
        time: 0,
        dwExtraInfo: 0,
    };
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    };
    unsafe {
        SendInput(&[input], core::mem::size_of::<INPUT>() as i32);
    }
}

/// Hold `vk` via SendInput only while ER is already the foreground window; release the held key the
/// moment it is not. Never forces focus.
#[allow(dead_code)] // fallback OS-keyboard driver; the can-move probe uses the pad-poll hook
pub(crate) fn move_probe_drive_key_foreground_only(vk: u32) {
    let hwnd = game_main_window();
    if hwnd.0.is_null() {
        return;
    }
    let fg = unsafe { GetForegroundWindow() };
    if !std::ptr::eq(fg.0, hwnd.0) {
        let prev = SQ_REPRO_HELD_VK.swap(0, Ordering::SeqCst) as u32;
        if prev != 0 {
            sq_repro_send_vk(prev, true);
        }
        return;
    }
    let prev = SQ_REPRO_HELD_VK.swap(vk as usize, Ordering::SeqCst) as u32;
    if prev != 0 && prev != vk {
        sq_repro_send_vk(prev, true);
    }
    if vk != 0 {
        // Key-down every frame, not only on the transition, so one lost event cannot make the
        // per-frame movement proof report "no supplied input".
        sq_repro_send_vk(vk, false);
        crate::constants::SUPPLIED_MOVEMENT_INPUT_FRAMES.fetch_add(1, Ordering::Relaxed);
    }
}

/// True only during the can-move probe's on burst: the one window in which this crate may fabricate
/// a device or touch input state. Outside it the user's keyboard and mouse must be fully live.
pub(crate) fn harness_injection_active() -> bool {
    MOVE_PROBE_ACTIVE.load(Ordering::SeqCst)
}

fn native_loading_screen_started_recently() -> bool {
    const LOAD_STARTED_FRESH_MS: usize = 250;
    let last_ms = LOADING_SCREEN_UPDATE_LAST_MS.load(Ordering::SeqCst);
    if last_ms == 0 {
        return false;
    }
    let age_ms = (boot_view_epoch_ms() as usize).saturating_sub(last_ms);
    age_ms <= LOAD_STARTED_FRESH_MS
        && LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst) != 0
        && LOADING_SCREEN_BAR_ENABLED.load(Ordering::SeqCst) != 0
        && LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst) != 0
}

fn game_man_load_sequence_started() -> bool {
    const GAME_MAN_SAVE_STATE_IDLE: usize = 0;
    let gm = crate::game_man_ptr_or_null();
    if gm == 0 || gm == TITLE_OWNER_SCAN_START_ADDRESS {
        return false;
    }
    let save_state_offset = core::mem::offset_of!(GameMan, save_state);
    unsafe { safe_read_usize(gm + save_state_offset) }
        .map(|save_state| (save_state as u32 as usize) != GAME_MAN_SAVE_STATE_IDLE)
        .unwrap_or(false)
}

fn autoload_load_started() -> bool {
    if native_loading_screen_started_recently() || game_man_load_sequence_started() {
        return true;
    }
    if let Ok(base) = game_module_base() {
        // Not CSNowLoadingHelperImp::load_done: that latch means load-complete and lingers into play.
        return unsafe { fake_loading_screen_visible(base) };
    }
    false
}

// ENV-gate RATIONALE: ER_QUICKLOAD_BLOCK_INPUT is an explicit diagnostic/runtime probe switch; default behavior remains off unless the operator intentionally stages the gate.
pub(crate) fn block_input_enabled() -> bool {
    // Always off since 2026-09-13: loads are proven by RAM oracles, not by absent input, and a
    // suppressed keyboard stops the player answering prompts such as the Terms of Service dialog.
    // The unreachable predicate below records what each clause was for; a probe that needs the
    // block again should arm it at its own call site.
    if true {
        return false;
    }
    // Native Windows is user-interactive, so the zero-input block never applies there.
    if is_native_windows() {
        return false;
    }
    let autoload_armed = own_stepper_enabled()
        || own_load_enabled()
        || product_autoload_enabled()
        || native_continue_enabled()
        || pab_advance_enabled();
    if !autoload_armed || autoload_load_started() {
        return false;
    }
    // Block through the title/menu drive and release once the engine has committed the load
    // (LoadingScreen update/bar, FakeLoadingScreen cover, or GameMan.save_state leaving idle).
    let product_world_stream_pending = product_autoload_enabled()
        && OWN_STEPPER_CONFIRMED.load(Ordering::SeqCst) != TITLE_OWNER_SCAN_START_ADDRESS
        && IN_WORLD_REACHED.load(Ordering::SeqCst) != IN_WORLD_REACHED_YES;
    // With any load lever armed, block until load start so no run can ride on a foreign press (a
    // human Continue press once drove a 2026-06-24 gold-load run and hid that native_continue never
    // found the Continue node).
    IN_WORLD_REACHED.load(Ordering::SeqCst) != IN_WORLD_REACHED_YES
        && (OWN_STEPPER_PHASE.load(Ordering::SeqCst) != OWN_STEPPER_PHASE_DONE
            || product_world_stream_pending
            // native_continue/pab never advance the own_stepper phase, so gate them directly.
            || native_continue_enabled()
            || pab_advance_enabled())
}

/// Release the input block on its on->off transition. The hooks stay installed and pass input
/// through; the DInput blocker's own flags are cleared too.
pub(crate) fn release_input_block_now() {
    if BLOCK_INPUT_ACTIVE.swap(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst) == BLOCK_INPUT_ON {
        InputBlocker::get_instance().block_only(InputFlags::empty());
        append_autoload_debug(format_args!(
            "input-block: RELEASED (load-start / in-world / abort) -- keyboard + gamepad live (mouse + cursor never touched)"
        ));
    }
}

/// `XInputGetState(user_index, *mut XINPUT_STATE)` detour body. Calls the real function, then:
/// - during the can-move probe, presents slot 0 as a pad with only the left stick set;
/// - records the real slot-0 state for the nav latch and input trace;
/// - during harness injection with no physical pad, reports slot 0 as a connected idle pad, since
///   the game stops polling a slot it believes disconnected;
/// - while the block is active, zeroes the gamepad sub-struct (connected but idle, so no
///   "controller disconnected" popup). A genuinely absent pad still reads absent.
unsafe fn xinput_get_state_common(
    user_index: u32,
    state: *mut u8,
    orig_slot: &'static AtomicUsize,
) -> u32 {
    const XINPUT_SUCCESS: u32 = 0;
    const XINPUT_ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
    // XINPUT_STATE = { DWORD dwPacketNumber; XINPUT_GAMEPAD Gamepad; }; the gamepad sub-struct
    // (wButtons,bLeftTrigger,bRightTrigger,sThumbLX/LY/RX/RY) starts at +4 and is 12 bytes.
    const XINPUT_GAMEPAD_OFFSET: usize = 4;
    const XINPUT_GAMEPAD_SIZE: usize = 12;
    const ZERO_FILL_BYTE: u8 = 0;
    const XINPUT_PRIMARY_USER_INDEX: u32 = 0;
    if user_index == XINPUT_PRIMARY_USER_INDEX {
        XINPUT_SLOT0_POLLS.fetch_add(1, Ordering::Relaxed);
    }
    let orig = orig_slot.load(Ordering::SeqCst);
    let mut hr = if orig != TITLE_OWNER_SCAN_START_ADDRESS {
        // Four-argument `UnionFn` call: the slot may hold the next handler in the union chain, and
        // `register_shared_hook`'s safety contract requires it. The real export ignores the extras.
        let f: UnionFn = unsafe { std::mem::transmute::<usize, UnionFn>(orig) };
        unsafe { f(user_index as usize, state as usize, 0, 0) as u32 }
    } else {
        XINPUT_ERROR_DEVICE_NOT_CONNECTED
    };
    const XINPUT_PACKET_OFFSET: usize = 0;
    const WBUTTONS_OFFSET_IN_GAMEPAD: usize = 0;
    // XINPUT_GAMEPAD: wButtons(u16)@0, bLeftTrigger@2, bRightTrigger@3, sThumbLX@4, sThumbLY@6.
    const XINPUT_THUMB_LX_OFFSET_IN_GAMEPAD: usize = 4;
    const XINPUT_THUMB_LY_OFFSET_IN_GAMEPAD: usize = 6;
    // Can-move probe: the probe owns slot 0 regardless of block state, left stick only.
    if !state.is_null()
        && user_index == XINPUT_PRIMARY_USER_INDEX
        && MOVE_PROBE_ACTIVE.load(Ordering::SeqCst)
    {
        let ly = MOVE_PROBE_STICK_LY.load(Ordering::SeqCst) as i16;
        let pkt = INJECT_NAV_FRAME.fetch_add(1, Ordering::SeqCst) as u32;
        unsafe {
            std::ptr::write_bytes(
                state.add(XINPUT_GAMEPAD_OFFSET),
                ZERO_FILL_BYTE,
                XINPUT_GAMEPAD_SIZE,
            );
            *(state.add(XINPUT_PACKET_OFFSET) as *mut u32) = pkt;
            *(state.add(XINPUT_GAMEPAD_OFFSET + XINPUT_THUMB_LY_OFFSET_IN_GAMEPAD) as *mut i16) =
                ly;
        }
        return XINPUT_SUCCESS;
    }
    // Record the real slot-0 state (input trace + picker nav) before the branches below overwrite
    // the caller's buffer. Read-only.
    if user_index == XINPUT_PRIMARY_USER_INDEX && hr == XINPUT_SUCCESS && !state.is_null() {
        let buttons = unsafe {
            *(state.add(XINPUT_GAMEPAD_OFFSET + WBUTTONS_OFFSET_IN_GAMEPAD) as *const u16)
        };
        let thumb_lx = unsafe {
            *(state.add(XINPUT_GAMEPAD_OFFSET + XINPUT_THUMB_LX_OFFSET_IN_GAMEPAD) as *const i16)
        };
        let thumb_ly = unsafe {
            *(state.add(XINPUT_GAMEPAD_OFFSET + XINPUT_THUMB_LY_OFFSET_IN_GAMEPAD) as *const i16)
        };
        save_picker_latch_xinput_nav_state(buttons, thumb_lx, thumb_ly);
        input_trace_record_real_poll(state as *const u8);
    } else if user_index == XINPUT_PRIMARY_USER_INDEX {
        save_picker_latch_xinput_nav_state(0, 0, 0);
    }
    // Connected idle pad on slot 0 only while injecting. Presented for a whole run, the game's
    // active-device arbitration picks the ever-changing phantom pad and ignores mouse-click attacks.
    if user_index == XINPUT_PRIMARY_USER_INDEX
        && hr == XINPUT_ERROR_DEVICE_NOT_CONNECTED
        && !state.is_null()
        && harness_injection_active()
    {
        let pkt = XINPUT_KEEPALIVE_PACKET.fetch_add(1, Ordering::SeqCst) as u32;
        unsafe {
            std::ptr::write_bytes(
                state.add(XINPUT_GAMEPAD_OFFSET),
                ZERO_FILL_BYTE,
                XINPUT_GAMEPAD_SIZE,
            );
            *(state.add(XINPUT_PACKET_OFFSET) as *mut u32) = pkt;
        }
        hr = XINPUT_SUCCESS;
    }
    if !state.is_null() && BLOCK_INPUT_ACTIVE.load(Ordering::SeqCst) == BLOCK_INPUT_ON {
        // A blocked pad reads as idle, never as a synthesized one.
        if hr == XINPUT_SUCCESS {
            unsafe {
                std::ptr::write_bytes(
                    state.add(XINPUT_GAMEPAD_OFFSET),
                    ZERO_FILL_BYTE,
                    XINPUT_GAMEPAD_SIZE,
                )
            };
        }
    }
    hr
}

/// `XInputGetCapabilities(user_index, flags, *mut XINPUT_CAPABILITIES)` detour. The game enumerates
/// pads with it and stops polling a slot reported DEVICE_NOT_CONNECTED, so while a harness is armed
/// slot 0 reports a connected standard gamepad. Other slots and unarmed runs pass through.
pub(crate) unsafe extern "system" fn xinput_get_capabilities_hook(
    user_index: u32,
    flags: u32,
    caps: *mut u8,
) -> u32 {
    const XINPUT_SUCCESS: u32 = 0;
    const XINPUT_ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
    const XINPUT_PRIMARY_USER_INDEX: u32 = 0;
    // XINPUT_CAPABILITIES = { byte Type; Byte SubType; Word Flags; XINPUT_GAMEPAD Gamepad;
    //                         XINPUT_VIBRATION Vibration; } == 20 bytes.
    const XINPUT_CAPABILITIES_SIZE: usize = 20;
    const XINPUT_DEVTYPE_GAMEPAD: u8 = 1;
    const XINPUT_DEVSUBTYPE_GAMEPAD: u8 = 1;
    const CAPS_TYPE_OFFSET: usize = 0;
    const CAPS_SUBTYPE_OFFSET: usize = 1;
    if user_index == XINPUT_PRIMARY_USER_INDEX {
        XINPUT_SLOT0_CAPS_QUERIES.fetch_add(1, Ordering::Relaxed);
    }
    let orig = XINPUT_GET_CAPABILITIES_ORIG.load(Ordering::SeqCst);
    let hr = if orig != TITLE_OWNER_SCAN_START_ADDRESS {
        // Four-argument call for the same reason as `xinput_get_state_hook`; see there.
        let f: UnionFn = unsafe { std::mem::transmute::<usize, UnionFn>(orig) };
        unsafe { f(user_index as usize, flags as usize, caps as usize, 0) as u32 }
    } else {
        XINPUT_ERROR_DEVICE_NOT_CONNECTED
    };
    if user_index == XINPUT_PRIMARY_USER_INDEX
        && hr == XINPUT_ERROR_DEVICE_NOT_CONNECTED
        && !caps.is_null()
        && (system_quit_repro_enabled() || prove_movement_enabled())
    {
        unsafe {
            std::ptr::write_bytes(caps, 0, XINPUT_CAPABILITIES_SIZE);
            *caps.add(CAPS_TYPE_OFFSET) = XINPUT_DEVTYPE_GAMEPAD;
            *caps.add(CAPS_SUBTYPE_OFFSET) = XINPUT_DEVSUBTYPE_GAMEPAD;
        }
        return XINPUT_SUCCESS;
    }
    hr
}

/// Install the XInput hooks once: `XInputGetState`, ordinal-100 `XInputGetStateEx` (Steam Input)
/// and `XInputGetCapabilities`, in whichever xinput runtime DLL is loaded, through the union.
///
/// The claim is released only when no xinput module is mapped yet (a pad plugged in mid-session
/// loads one late). A failed registration cannot change between frames, so it is not retried:
/// measured 2026-09-05 with er-hotkey-conflicts co-loaded (it claims the same export via
/// `register_shared_hook_with_budget`), a bare `MhHook::new` here got MH_ERROR_ALREADY_CREATED
/// every frame -- 22,952 retries at 54.6/s and 164 KB/s of logging on the game thread.
unsafe fn install_xinput_block() {
    if XINPUT_BLOCK_INSTALL_CLAIMED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    const XINPUT_DLLS: [&[u8]; 5] = [
        b"xinput1_4.dll\0",
        b"xinput1_3.dll\0",
        b"xinput9_1_0.dll\0",
        b"xinput1_2.dll\0",
        b"xinput1_1.dll\0",
    ];
    const XINPUT_GET_STATE_EX_ORDINAL: usize = 100;
    let mut module_found = false;
    for name in XINPUT_DLLS {
        let hmod = match unsafe { GetModuleHandleA(PCSTR(name.as_ptr())) } {
            Ok(h) if !h.is_invalid() => h,
            _ => continue,
        };
        let proc = unsafe { GetProcAddress(hmod, s!("XInputGetState")) };
        let Some(addr) = proc else { continue };
        let addr = addr as usize;
        module_found = true;
        // SAFETY: the shim has the union's four-`usize` shape and the slot is its own static.
        match unsafe { register_union_hook(addr, xinput_get_state_union, &XINPUT_GET_STATE_ORIG) } {
            Ok(()) => append_autoload_debug(format_args!(
                "xinput-block: hooked XInputGetState at 0x{addr:x} (union)"
            )),
            Err(status) => append_autoload_debug(format_args!(
                "xinput-block: register_union_hook XInputGetState failed: {status:?}"
            )),
        }
        // Same handler, its own chain slot: sharing one cell would misroute the chain.
        let ex = unsafe { GetProcAddress(hmod, PCSTR(XINPUT_GET_STATE_EX_ORDINAL as *const u8)) };
        if let Some(ex_addr) = ex {
            let ex_addr = ex_addr as usize;
            if ex_addr != addr {
                // SAFETY: as above, with the Ex slot.
                match unsafe {
                    register_union_hook(
                        ex_addr,
                        xinput_get_state_ex_union,
                        &XINPUT_GET_STATE_EX_ORIG,
                    )
                } {
                    Ok(()) => append_autoload_debug(format_args!(
                        "xinput-block: hooked XInputGetStateEx(ord 100) at 0x{ex_addr:x} (union)"
                    )),
                    Err(status) => append_autoload_debug(format_args!(
                        "xinput-block: register_union_hook XInputGetStateEx failed: {status:?}"
                    )),
                }
            }
        }
        let caps = unsafe { GetProcAddress(hmod, s!("XInputGetCapabilities")) };
        if let Some(caps_addr) = caps {
            let caps_addr = caps_addr as usize;
            // SAFETY: as above, with the capabilities shim and its own slot.
            match unsafe {
                register_union_hook(
                    caps_addr,
                    xinput_get_capabilities_union,
                    &XINPUT_GET_CAPABILITIES_ORIG,
                )
            } {
                Ok(()) => append_autoload_debug(format_args!(
                    "xinput-block: hooked XInputGetCapabilities at 0x{caps_addr:x} (union)"
                )),
                Err(status) => append_autoload_debug(format_args!(
                    "xinput-block: register_union_hook XInputGetCapabilities failed: {status:?}"
                )),
            }
        }
        break;
    }
    if !module_found {
        XINPUT_BLOCK_INSTALL_CLAIMED.store(0, Ordering::SeqCst);
        let n = XINPUT_BLOCK_INSTALL_RETRIES.fetch_add(1, Ordering::SeqCst) + 1;
        append_autoload_debug(format_args!(
            "xinput-block: no xinput DLL with XInputGetState found yet (retry #{n}; claim released)"
        ));
    }
}

/// `UnionFn` shim for `XInputGetState(DWORD, XINPUT_STATE*)`: two arguments, so the trailing pair is
/// unread by every element of the chain.
unsafe extern "system" fn xinput_get_state_union(
    a: usize,
    b: usize,
    _c: usize,
    _d: usize,
) -> usize {
    unsafe { xinput_get_state_common(a as u32, b as *mut u8, &XINPUT_GET_STATE_ORIG) as usize }
}

/// `UnionFn` shim for ordinal-100 `XInputGetStateEx`: same signature and same treatment as
/// `XInputGetState`, chained through its own slot.
unsafe extern "system" fn xinput_get_state_ex_union(
    a: usize,
    b: usize,
    _c: usize,
    _d: usize,
) -> usize {
    unsafe { xinput_get_state_common(a as u32, b as *mut u8, &XINPUT_GET_STATE_EX_ORIG) as usize }
}

/// `UnionFn` shim for `XInputGetCapabilities(DWORD, DWORD, XINPUT_CAPABILITIES*)`: three arguments,
/// so only the fourth is unread.
unsafe extern "system" fn xinput_get_capabilities_union(
    a: usize,
    b: usize,
    c: usize,
    _d: usize,
) -> usize {
    unsafe { xinput_get_capabilities_hook(a as u32, b as u32, c as *mut u8) as usize }
}

/// Install the XInput hooks (and the RawInput/USER32 hooks) without engaging any block. With no
/// block and no harness armed the XInput detour is a pure pass-through.
pub(crate) fn ensure_xinput_hook_installed_for_trace() {
    if XINPUT_GET_STATE_ORIG.load(Ordering::SeqCst) == TITLE_OWNER_SCAN_START_ADDRESS {
        unsafe { install_xinput_block() };
    }
    ensure_rawinput_counter_installed();
}

/// Install the RawInput reception counter and the USER32 keyboard getters once. Called every frame
/// on every run, so the getters are live before any injection window opens.
pub(crate) fn ensure_rawinput_counter_installed() {
    if GET_RAW_INPUT_DATA_ORIG.load(Ordering::SeqCst) == TITLE_OWNER_SCAN_START_ADDRESS {
        unsafe { install_rawinput_counter() };
    }
    ensure_user32_keyboard_injection_installed();
}

/// Kept for the oracle schema (write_oracle reads it); never incremented, because the RawInput hook
/// no longer drops the user's keyboard.
pub(crate) use er_telemetry_core::counters::RAWINPUT_BLOCKED_UNFOCUSED_EVENTS;
/// Total GetRawInputData calls (any command). 0 means the reception counters below are blind; >0
/// makes a 0 event count a genuine "no user input this run".
pub(crate) use er_telemetry_core::counters::RAWINPUT_HOOK_CALLS;
pub(crate) use er_telemetry_core::counters::RAWINPUT_KEY_EVENTS;
pub(crate) use er_telemetry_core::counters::RAWINPUT_MOUSE_BUTTON_EVENTS;
/// RawInput reception counters, emitted as `oracle_rawinput_*`: user input the game received at the
/// OS boundary (the harness injects elsewhere), i.e. contamination of an agent-owned run.
pub(crate) use er_telemetry_core::counters::RAWINPUT_MOUSE_MOVE_EVENTS;
static GET_RAW_INPUT_DATA_ORIG: AtomicUsize = AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);

/// GetRawInputData(hRawInput, uiCommand, pData, pcbSize, cbSizeHeader) pass-through detour: classify
/// RID_INPUT records and count them. Never drops input. RAWINPUTHEADER is 0x18 bytes on x64;
/// RAWMOUSE.usButtonFlags @ +0x04, lLastX @ +0x0C, lLastY @ +0x10; RAWKEYBOARD Message @ +0x08.
unsafe extern "system" fn get_raw_input_data_hook(
    h_raw_input: isize,
    ui_command: u32,
    p_data: *mut c_void,
    pcb_size: *mut u32,
    cb_size_header: u32,
) -> u32 {
    RAWINPUT_HOOK_CALLS.fetch_add(1, Ordering::Relaxed);
    let orig_addr = GET_RAW_INPUT_DATA_ORIG.load(Ordering::SeqCst);
    let orig: unsafe extern "system" fn(isize, u32, *mut c_void, *mut u32, u32) -> u32 =
        unsafe { std::mem::transmute(orig_addr) };
    let ret = unsafe { orig(h_raw_input, ui_command, p_data, pcb_size, cb_size_header) };
    const RID_INPUT: u32 = 0x1000_0003;
    if !p_data.is_null() && ui_command == RID_INPUT && ret != u32::MAX && ret >= 0x30 {
        // Count only. A drop here cannot tell user input from SendInput injection (RawInput carries
        // no injected flag), so it would also drop the harness's own keys.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let base = p_data as usize;
            let dwtype = unsafe { (base as *const u32).read_unaligned() };
            let d = base + 0x18; // past RAWINPUTHEADER
            if dwtype == 0 {
                // RIM_TYPEMOUSE.
                let btn = unsafe { ((d + 0x04) as *const u16).read_unaligned() };
                let lx = unsafe { ((d + 0x0C) as *const i32).read_unaligned() };
                let ly = unsafe { ((d + 0x10) as *const i32).read_unaligned() };
                if lx != 0 || ly != 0 {
                    RAWINPUT_MOUSE_MOVE_EVENTS.fetch_add(1, Ordering::Relaxed);
                }
                if btn != 0 {
                    RAWINPUT_MOUSE_BUTTON_EVENTS.fetch_add(1, Ordering::Relaxed);
                }
                // RI_MOUSE_WHEEL: usButtonData @ +0x06 is the signed notch delta, latched through
                // the same nav path as the arrow keys.
                if btn & RI_MOUSE_WHEEL != 0 {
                    let delta = unsafe { ((d + 0x06) as *const i16).read_unaligned() };
                    save_picker_latch_wheel_nav_for_message(h_raw_input, delta);
                }
            } else if dwtype == 1 {
                // RIM_TYPEKEYBOARD: MakeCode @ +0x00, VKey @ +0x06, Message @ +0x08
                // (WM_KEYDOWN 0x100 / WM_SYSKEYDOWN 0x104).
                let msg = unsafe { ((d + 0x08) as *const u32).read_unaligned() };
                if msg == 0x100 || msg == 0x104 {
                    RAWINPUT_KEY_EVENTS.fetch_add(1, Ordering::Relaxed);
                    let vkey = unsafe { ((d + 0x06) as *const u16).read_unaligned() };
                    save_picker_latch_keyboard_nav(vkey);
                }
            }
        }));
    }
    ret
}

use er_telemetry_core::counters::INJECTED_CURSOR_POS;
/// USER32 keyboard injection: the second focus-independent stage beside the DInput `GetDeviceState`
/// stamp. `eldenring.exe` 1.17 imports `GetKeyState`, `GetKeyboardState` and `ToAscii` and no
/// RawInput API. Both getters return the thread's key table, which Windows fills only while the
/// thread has keyboard focus, so writing the result after the original call is focus-independent.
/// Inert while `INJECTED_VK` is 0.
pub use er_telemetry_core::counters::INJECTED_VK;
pub use er_telemetry_core::counters::USER32_GET_CURSOR_POS_FIRES;
pub use er_telemetry_core::counters::USER32_GET_KEY_STATE_FIRES;
pub use er_telemetry_core::counters::USER32_GET_KEYBOARD_STATE_FIRES;
pub use er_telemetry_core::counters::USER32_INJECTED_CURSOR_STAMPS;
pub use er_telemetry_core::counters::USER32_INJECTED_VK_STAMPS;
static GET_KEYBOARD_STATE_ORIG: AtomicUsize = AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
static GET_KEY_STATE_ORIG: AtomicUsize = AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
static GET_CURSOR_POS_ORIG: AtomicUsize = AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);

/// Set (or clear, with 0) the virtual key held at the USER32 layer. Called by `mh.rs`'s C export.
pub(crate) fn set_injected_vk_public(vk: u8) {
    set_injected_vk(vk);
}

pub(crate) fn set_injected_vk(vk: u8) {
    INJECTED_VK.store(vk, Ordering::Relaxed);
}

/// Call the next element of a union chain from one of this module's USER32 detours.
///
/// Calls through [`UnionFn`], as `register_union_hook`'s safety contract requires (the slot may
/// hold the next handler, whose `r8`/`r9` a narrow call would leave unset). Returns `None` for the
/// install-time sentinel: `chain_append` publishes the previous handler's forward pointer before
/// the new handler's `orig`, so a call in that window reads a zero slot. Callers answer `None` with
/// zero, as `er-hotkey-conflicts` does on this chain.
unsafe fn chain_user32(
    orig_slot: &AtomicUsize,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> Option<usize> {
    let next = orig_slot.load(Ordering::SeqCst);
    if next == TITLE_OWNER_SCAN_START_ADDRESS {
        return None;
    }
    // SAFETY: the slot holds either the game trampoline or the next handler in the union chain,
    // both `UnionFn`-shaped by the registrar's contract.
    let call: UnionFn = unsafe { std::mem::transmute::<usize, UnionFn>(next) };
    Some(unsafe { call(a, b, c, d) })
}

/// `GetKeyboardState(lpKeyState)` detour: run the original, then mark `INJECTED_VK` held in the
/// 256-byte table the game is about to read. High bit set = key down, per the Win32 contract.
///
/// `rest` is the caller's `rdx`/`r8`/`r9`, carried through so a later handler in the chain sees
/// the caller's registers (`er-hook`: "a handler is the dispatcher's arity exactly").
unsafe fn get_keyboard_state_hook(key_state: *mut u8, rest: [usize; 3]) -> BOOL {
    USER32_GET_KEYBOARD_STATE_FIRES.fetch_add(1, Ordering::Relaxed);
    let chained = unsafe {
        chain_user32(
            &GET_KEYBOARD_STATE_ORIG,
            key_state as usize,
            rest[0],
            rest[1],
            rest[2],
        )
    };
    let Some(ret) = chained else {
        return BOOL(0);
    };
    let ret = BOOL(ret as i32);
    let vk = INJECTED_VK.load(Ordering::Relaxed);
    if vk != 0 && !key_state.is_null() {
        unsafe { *key_state.add(vk as usize) |= 0x80 };
        USER32_INJECTED_VK_STAMPS.fetch_add(1, Ordering::Relaxed);
    }
    ret
}

/// `GetKeyState(nVirtKey)` detour: run the original, then force the down bit (0x8000) when the query
/// is for the key the harness is holding. Every other key answers exactly as the OS said.
///
/// `rest` is carried through for the reason `get_keyboard_state_hook` records.
unsafe fn get_key_state_hook(virt_key: i32, rest: [usize; 3]) -> i16 {
    USER32_GET_KEY_STATE_FIRES.fetch_add(1, Ordering::Relaxed);
    let chained = unsafe {
        chain_user32(
            &GET_KEY_STATE_ORIG,
            virt_key as usize,
            rest[0],
            rest[1],
            rest[2],
        )
    };
    let Some(ret) = chained else {
        return 0;
    };
    let ret = ret as u16 as i16;
    let vk = INJECTED_VK.load(Ordering::Relaxed);
    if vk != 0 && virt_key == vk as i32 {
        USER32_INJECTED_VK_STAMPS.fetch_add(1, Ordering::Relaxed);
        return ret | (0x8000u16 as i16);
    }
    ret
}

/// `GetCursorPos(lpPoint)` detour: counts calls and, when `INJECTED_CURSOR_POS` is set, reports that
/// position to the game. Never moves the real pointer. Exists for the OptionSetting Game/Quit-Game
/// tab switch, which has no keyboard bind.
///
/// `rest` is carried through for the reason `get_keyboard_state_hook` records.
unsafe fn get_cursor_pos_hook(point: *mut c_void, rest: [usize; 3]) -> BOOL {
    USER32_GET_CURSOR_POS_FIRES.fetch_add(1, Ordering::Relaxed);
    let chained = unsafe {
        chain_user32(
            &GET_CURSOR_POS_ORIG,
            point as usize,
            rest[0],
            rest[1],
            rest[2],
        )
    };
    let Some(ret) = chained else {
        return BOOL(0);
    };
    let ret = BOOL(ret as i32);
    // Rewrite only what the game is told (`SetCursorPos` would move the user's pointer). Why this
    // layer, br-20260905-175511-72a6: writing the menu's pointer pair `*(FD4PadDevice+0x78)+0x20/
    // +0x24` never moved the hovered cell, because the game refreshes it from the cursor every
    // frame; a real mouse did move it, and the game calls USER32 for the cursor thousands of times.
    let packed = INJECTED_CURSOR_POS.load(Ordering::Relaxed);
    if packed != CURSOR_POS_NONE && !point.is_null() {
        let coords = point.cast::<i32>();
        unsafe {
            *coords = (packed >> 32) as i32;
            *coords.add(1) = (packed & 0xffff_ffff) as i32;
        }
        USER32_INJECTED_CURSOR_STAMPS.fetch_add(1, Ordering::Relaxed);
    }
    ret
}

/// Resting value of [`INJECTED_CURSOR_POS`]; not 0, because (0, 0) is a real coordinate.
pub(crate) const CURSOR_POS_NONE: u64 = u64::MAX;

/// Set (or clear, with `CURSOR_POS_NONE`) the cursor position the game is told. Packed as
/// `(x << 32) | y` so the pair is never read half-updated.
pub(crate) fn set_injected_cursor_pos(packed: u64) {
    INJECTED_CURSOR_POS.store(packed, Ordering::Relaxed);
}

/// `UnionFn` shim for `GetKeyboardState(BYTE*)`. The export reads one argument; the other three
/// are the caller's own registers and are handed straight to the chain.
unsafe extern "system" fn get_keyboard_state_union(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    unsafe { get_keyboard_state_hook(a as *mut u8, [b, c, d]).0 as usize }
}

/// `UnionFn` shim for `GetKeyState(int)`: same treatment as `GetKeyboardState`. The return is a
/// `SHORT`, so only the low 16 bits of the chain's `usize` carry it.
unsafe extern "system" fn get_key_state_union(a: usize, b: usize, c: usize, d: usize) -> usize {
    unsafe { get_key_state_hook(a as i32, [b, c, d]) as u16 as usize }
}

/// `UnionFn` shim for `GetCursorPos(POINT*)`: same treatment as `GetKeyboardState`.
unsafe extern "system" fn get_cursor_pos_union(a: usize, b: usize, c: usize, d: usize) -> usize {
    unsafe { get_cursor_pos_hook(a as *mut c_void, [b, c, d]).0 as usize }
}

/// Whether the USER32 getter install has been attempted. Separate from the `_ORIG` slots, which
/// record whether each surface armed; a failed registration must not make the body rerun.
static USER32_INJECT_INSTALL_CLAIMED: AtomicUsize = AtomicUsize::new(0);

/// Install the three USER32 getter detours once, through the union.
///
/// `er-hotkey-conflicts` owns the `GetKeyState`/`GetKeyboardState` prologues before the first game
/// frame (via `register_shared_hook_with_budget` into this DLL's MinHook). On the union its census
/// handler stays outermost and these run inside it. Run `br-20260911-015630-4de9`, with a bare
/// `MhHook::new`: `MH_ERROR_ALREADY_CREATED` on both, 3,756 retry passes, keyboard injection dead.
/// The claim is released only while USER32 is not yet mapped.
pub(crate) fn ensure_user32_keyboard_injection_installed() {
    if USER32_INJECT_INSTALL_CLAIMED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    let hmod = match unsafe { GetModuleHandleA(s!("user32.dll")) } {
        Ok(h) if !h.is_invalid() => h,
        _ => {
            USER32_INJECT_INSTALL_CLAIMED.store(0, Ordering::SeqCst);
            return;
        }
    };
    let mut armed = 0usize;
    // Rows spelled inline: `check-union-hook-abi.py` reads loop-bound handlers from the array.
    for (label, name, handler, slot) in [
        (
            "GetKeyboardState",
            s!("GetKeyboardState"),
            get_keyboard_state_union as UnionFn,
            &GET_KEYBOARD_STATE_ORIG,
        ),
        (
            "GetKeyState",
            s!("GetKeyState"),
            get_key_state_union as UnionFn,
            &GET_KEY_STATE_ORIG,
        ),
        (
            "GetCursorPos",
            s!("GetCursorPos"),
            get_cursor_pos_union as UnionFn,
            &GET_CURSOR_POS_ORIG,
        ),
    ] {
        let Some(addr) = (unsafe { GetProcAddress(hmod, name) }) else {
            append_autoload_debug(format_args!(
                "input-inject: user32!{label} is not exported -- this surface stays unhooked for the session"
            ));
            continue;
        };
        let addr = addr as usize;
        // SAFETY: each shim has the union's four-`usize` shape and each slot is the static its
        // own detour reads to reach the rest of the chain.
        match unsafe { register_union_hook(addr, handler, slot) } {
            Ok(()) => armed += 1,
            Err(status) => append_autoload_debug(format_args!(
                "input-inject: register_union_hook user32!{label} at 0x{addr:x} failed: {status:?} -- this surface stays unhooked for the session, and is not retried because that outcome cannot change between frames"
            )),
        }
    }
    append_autoload_debug(format_args!(
        "input-inject: hooked USER32 GetKeyboardState+GetKeyState+GetCursorPos ({armed} of 3, union) -- focus-independent keyboard injection (the cursor hook counts only); ER 1.17 imports these and no RawInput API at all"
    ));
}

/// Install the GetRawInputData reception counter. Recording only. Retried each frame until
/// user32 `GetRawInputData` resolves.
unsafe fn install_rawinput_counter() {
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "rawinput-counter: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let hmod = match unsafe { GetModuleHandleA(s!("user32.dll")) } {
        Ok(h) if !h.is_invalid() => h,
        _ => return,
    };
    let Some(addr) = (unsafe { GetProcAddress(hmod, s!("GetRawInputData")) }) else {
        return;
    };
    let addr = addr as usize;
    match unsafe { MhHook::new(addr as *mut c_void, get_raw_input_data_hook as *mut c_void) } {
        Ok(hook) => {
            // Store the trampoline before enabling so the detour never transmutes the unset sentinel.
            GET_RAW_INPUT_DATA_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "rawinput-counter: queue_enable failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    append_autoload_debug(format_args!(
                        "rawinput-counter: hooked GetRawInputData at 0x{addr:x} -- records user mouse/kb input the game receives (contamination oracle)"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "rawinput-counter: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "rawinput-counter: MhHook::new GetRawInputData failed: {status:?}"
        )),
    }
}

/// Tracks whether the DInput keyboard+mouse `install_hooks` has succeeded.
pub(crate) use er_telemetry_core::counters::DINPUT_BLOCK_INSTALLED;

/// Install the DInput8 keyboard `GetDeviceState` detour without engaging any block. It is the
/// focus-independent keyboard-injection stage (`stamp_injected_dinput_key`), needed in-world where
/// the block is released. Idempotent.
pub(crate) fn ensure_dinput_keyboard_hook_installed() {
    if DINPUT_BLOCK_INSTALLED.load(Ordering::SeqCst) != TITLE_OWNER_SCAN_START_ADDRESS {
        return;
    }
    let blocker = InputBlocker::get_instance();
    let res = std::panic::catch_unwind(|| unsafe { blocker.install_hooks() });
    match res {
        Ok(Ok(())) => {
            DINPUT_BLOCK_INSTALLED.store(BLOCK_INPUT_ON, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "input-inject: DInput8 GetDeviceState hooks INSTALLED passively (no block engaged) -- focus-independent keyboard injection stage is live"
            ));
        }
        Ok(Err(status)) => append_autoload_debug(format_args!(
            "input-inject: passive DInput8 hook install failed: {status:?}"
        )),
        Err(_) => append_autoload_debug(format_args!(
            "input-inject: passive DInput8 hook install PANICKED (contained)"
        )),
    }
}
pub(crate) use er_telemetry_core::counters::MISSING_SAVE_INPUT_RELEASE_LOGGED;

/// Enforce the keyboard + gamepad block for this frame, from the game task (no render callback runs
/// at the title under the offline launcher). Installs the DInput8 hook once (panics contained so the
/// FD4 task never unwinds into C++), then asserts the block flag and retries the XInput hook until
/// an xinput DLL is present. Suppresses only; never synthesizes input or touches the mouse.
pub(crate) fn enforce_input_block_now() {
    let blocker = InputBlocker::get_instance();
    if missing_save_selection_pending() {
        BLOCK_INPUT_ACTIVE.store(TITLE_OWNER_SCAN_START_ADDRESS, Ordering::SeqCst);
        blocker.block_only(InputFlags::empty());
        if MISSING_SAVE_INPUT_RELEASE_LOGGED.swap(1, Ordering::SeqCst) == 0 {
            append_autoload_debug(format_args!(
                "input-block: BYPASSED/RELEASED while missing-save picker is pending -- user must be able to click OK and choose a file"
            ));
        }
        return;
    }
    let blocker = InputBlocker::get_instance();
    if DINPUT_BLOCK_INSTALLED.load(Ordering::SeqCst) == TITLE_OWNER_SCAN_START_ADDRESS {
        let res = std::panic::catch_unwind(|| unsafe { blocker.install_hooks() });
        match res {
            Ok(Ok(())) => {
                DINPUT_BLOCK_INSTALLED.store(BLOCK_INPUT_ON, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "input-block: DInput8 GetDeviceState hooks INSTALLED (minhook, no-hudhook)"
                ));
            }
            Ok(Err(status)) => append_autoload_debug(format_args!(
                "input-block: DInput8 GetDeviceState hook install failed: {status:?}; will retry"
            )),
            Err(_) => append_autoload_debug(format_args!(
                "input-block: DInput8 probe/hook install panicked (dinput8/device not ready?); will retry"
            )),
        }
    }
    BLOCK_INPUT_ACTIVE.store(BLOCK_INPUT_ON, Ordering::SeqCst);
    blocker.block_only(InputFlags::all());
    if XINPUT_GET_STATE_ORIG.load(Ordering::SeqCst) == TITLE_OWNER_SCAN_START_ADDRESS {
        unsafe { install_xinput_block() };
    }
}

#[cfg(test)]
mod save_picker_stick_nav_tests {
    use super::*;

    const AT_REST: i16 = 0;
    /// Inside XInput's 7849 rest deadzone: what a worn stick reports when nobody is touching it.
    const DRIFT: i16 = 6000;
    const FLICK: i16 = 20000;

    #[test]
    fn stick_drift_never_navigates() {
        assert_eq!(xinput_stick_nav_mask(0, DRIFT, DRIFT), 0);
        assert_eq!(xinput_stick_nav_mask(0, -DRIFT, -DRIFT), 0);
    }

    /// A deliberate push down registers, and -- the point of the two thresholds -- a stick relaxing
    /// through the press threshold does not re-register. One push must be one row, not a burst.
    #[test]
    fn one_push_is_one_edge_even_while_the_stick_relaxes() {
        let pushed = xinput_stick_nav_mask(0, AT_REST, -FLICK);
        assert_eq!(pushed, SAVE_PICKER_NAV_DOWN_MASK);

        // Still held past the release threshold: stays down, so `down & !prev` yields no new edge.
        let held = xinput_stick_nav_mask(pushed, AT_REST, -12000);
        assert_eq!(held, SAVE_PICKER_NAV_DOWN_MASK);
        assert_eq!(held & !pushed, 0, "a held stick must not re-edge");

        // Below release: clears, so the next push is a fresh edge.
        let released = xinput_stick_nav_mask(held, AT_REST, -4000);
        assert_eq!(released, 0);
        assert_eq!(
            xinput_stick_nav_mask(released, AT_REST, -FLICK),
            SAVE_PICKER_NAV_DOWN_MASK
        );
    }

    /// XInput reports +Y as up while list rows count downward; a sign slip here would scroll the
    /// list the wrong way on a pad and be invisible on a keyboard.
    #[test]
    fn stick_axes_map_to_the_directions_the_list_uses() {
        assert_eq!(
            xinput_stick_nav_mask(0, AT_REST, FLICK),
            SAVE_PICKER_NAV_UP_MASK
        );
        assert_eq!(
            xinput_stick_nav_mask(0, AT_REST, -FLICK),
            SAVE_PICKER_NAV_DOWN_MASK
        );
        assert_eq!(
            xinput_stick_nav_mask(0, -FLICK, AT_REST),
            SAVE_PICKER_NAV_LEFT_MASK
        );
        assert_eq!(
            xinput_stick_nav_mask(0, FLICK, AT_REST),
            SAVE_PICKER_NAV_RIGHT_MASK
        );
    }
}

#[cfg(test)]
mod save_picker_wheel_nav_tests {
    use super::*;

    /// Wheel detents latch their own masks, never the key/pad masks (see
    /// `SAVE_PICKER_NAV_WHEEL_UP_MASK`).
    #[test]
    fn a_detent_yields_the_wheel_mask_not_the_key_mask() {
        let (down, _) = wheel_nav_step(0, -(WHEEL_DELTA as i16));
        assert_eq!(down, SAVE_PICKER_NAV_WHEEL_DOWN_MASK);
        assert_eq!(down & SAVE_PICKER_NAV_DOWN_MASK, 0);

        let (up, _) = wheel_nav_step(0, WHEEL_DELTA as i16);
        assert_eq!(up, SAVE_PICKER_NAV_WHEEL_UP_MASK);
        assert_eq!(up & SAVE_PICKER_NAV_UP_MASK, 0);
    }

    /// Sub-detent motion accumulates into whole rows rather than being dropped or flooding the list:
    /// a high-resolution wheel reports many small deltas for one physical notch.
    #[test]
    fn partial_detents_accumulate_into_exactly_one_row() {
        let third = (WHEEL_DELTA / 3) as i16;
        let (first, accum) = wheel_nav_step(0, third);
        assert_eq!(first, 0, "a third of a detent is not a row");
        let (second, accum) = wheel_nav_step(accum, third);
        assert_eq!(second, 0, "two thirds of a detent is not a row");
        let (third_step, accum) = wheel_nav_step(accum, third);
        assert_eq!(third_step, SAVE_PICKER_NAV_WHEEL_UP_MASK);
        assert_eq!(accum, 0, "a completed detent leaves no remainder");
    }

    /// One spin must not be spent twice: the remainder carried forward is strictly sub-detent.
    #[test]
    fn a_completed_detent_is_not_left_in_the_accumulator() {
        let (mask, accum) = wheel_nav_step(0, (WHEEL_DELTA + WHEEL_DELTA / 2) as i16);
        assert_eq!(mask, SAVE_PICKER_NAV_WHEEL_UP_MASK);
        assert_eq!(accum, (WHEEL_DELTA / 2) as isize);
        assert!(accum.abs() < WHEEL_DELTA as isize);
    }
}

#[cfg(test)]
mod save_picker_wheel_message_tests {
    use super::*;

    /// A repeat read of the same WM_INPUT message is not a second detent; a different message is.
    #[test]
    fn a_repeat_read_of_one_message_is_not_a_second_detent() {
        const FIRST: isize = 0x1111;
        const SECOND: isize = 0x2222;
        let detent = WHEEL_DELTA as i16;

        SAVE_PICKER_WHEEL_LAST_MESSAGE.store(0, Ordering::SeqCst);
        let before = SAVE_PICKER_WHEEL_DUPLICATE_READS.load(Ordering::SeqCst);

        save_picker_latch_wheel_nav_for_message(FIRST, detent);
        save_picker_latch_wheel_nav_for_message(FIRST, detent);
        assert_eq!(
            SAVE_PICKER_WHEEL_DUPLICATE_READS.load(Ordering::SeqCst),
            before + 1,
            "the repeat read must be counted and dropped"
        );

        save_picker_latch_wheel_nav_for_message(SECOND, detent);
        assert_eq!(
            SAVE_PICKER_WHEEL_DUPLICATE_READS.load(Ordering::SeqCst),
            before + 1,
            "a different message is a real detent, not a duplicate"
        );
    }
}
