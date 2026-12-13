//! Resolving the mouse's `GetDeviceState` and chaining one handler onto it.
//!
//! Everything here is the install; the blanking itself is in the crate root and is callable
//! without it, because a module that already owns a detour on the same entry should run the
//! blanking rather than register a second handler.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use er_hook::{MH_STATUS, UnionFn, register_shared_hook_with_budget};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::core::{GUID, s};

/// A single non-blocking probe for the union export. The install is driven from a game frame, and
/// by the time one runs every native in the profile is loaded, so there is nothing left to poll
/// for -- and polling on the game thread would be a visible stall.
const FRAME_DRIVEN_RESOLVE_TRIES: u32 = 1;
const FRAME_DRIVEN_RESOLVE_SLEEP_MS: u32 = 0;

const DIRECTINPUT_VERSION: u32 = 0x0800;

const IID_IDIRECTINPUT8W: GUID = GUID::from_values(
    0xbf798031,
    0x483a,
    0x4da2,
    [0xaa, 0x99, 0x5d, 0x64, 0xed, 0x36, 0x97, 0x00],
);
/// `GUID_SysMouse`, the device class [`get_device_state_address`] probes for the mouse.
pub const GUID_SYS_MOUSE: GUID = GUID::from_values(
    0x6F1D2B60,
    0xD5A0,
    0x11CF,
    [0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00],
);

const VTBL_RELEASE: usize = 2;
const VTBL_CREATE_DEVICE: usize = 3;
const VTBL_GET_DEVICE_STATE: usize = 9;

type RawObj = *mut *const usize;
type DInput8CreateFn =
    unsafe extern "system" fn(usize, u32, *const GUID, *mut RawObj, usize) -> i32;
type CreateDeviceFn = unsafe extern "system" fn(RawObj, *const GUID, *mut RawObj, usize) -> i32;
type ReleaseFn = unsafe extern "system" fn(RawObj) -> u32;

/// `GUID_SysKeyboard`, the device class [`get_device_state_address`] probes for the keyboard.
pub const GUID_SYS_KEYBOARD: GUID = GUID::from_values(
    0x6F1D2B61,
    0xD5A0,
    0x11CF,
    [0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00],
);

static INSTALLED: AtomicBool = AtomicBool::new(false);
static ORIG: AtomicUsize = AtomicUsize::new(0);
static HOOK_FIRES: AtomicUsize = AtomicUsize::new(0);

static KEYBOARD_INSTALLED: AtomicBool = AtomicBool::new(false);
static KEYBOARD_ORIG: AtomicUsize = AtomicUsize::new(0);
static KEYBOARD_HOOK_FIRES: AtomicUsize = AtomicUsize::new(0);

/// Install the keyboard blanking detour ([`crate::set_keys_taken`]), idempotently. The keyboard
/// half of [`install_mouse_suppression`], with the same contract: drive it from a game-frame tick
/// until it reports `Ok`, and it registers through `er-hook`'s union because `er-quickload`,
/// `er-net-effects`, `er-enemynpc-effects` and `er-hotkey-conflicts` all detour this slot (see the
/// `[[shared]]` rows in `scripts/me3-dll-conflicts.toml`). When the keyboard and the mouse resolve
/// to one `GetDeviceState`, both handlers chain on it and each checks the buffer's size.
///
/// # Safety
///
/// Call from a game thread, after the process has run at least one frame.
pub unsafe fn install_keyboard_suppression() -> Result<usize, MH_STATUS> {
    if KEYBOARD_INSTALLED.load(Ordering::Relaxed) {
        return Ok(0);
    }
    let keyboard_addr = unsafe { get_device_state_address(&GUID_SYS_KEYBOARD) }?;
    unsafe {
        register_shared_hook_with_budget(
            keyboard_addr,
            keyboard_get_state_hook,
            &KEYBOARD_ORIG,
            FRAME_DRIVEN_RESOLVE_TRIES,
            FRAME_DRIVEN_RESOLVE_SLEEP_MS,
        )?;
    }
    KEYBOARD_INSTALLED.store(true, Ordering::Relaxed);
    Ok(keyboard_addr)
}

/// How many times the keyboard detour has run; zero after an install means it lost its prologue.
#[must_use]
pub fn keyboard_hook_fires() -> usize {
    KEYBOARD_HOOK_FIRES.load(Ordering::Relaxed)
}

/// The keyboard detour, in the union's four-`usize` shape; see [`mouse_get_state_hook`].
unsafe extern "system" fn keyboard_get_state_hook(
    device: usize,
    size: usize,
    data: usize,
    unused: usize,
) -> usize {
    KEYBOARD_HOOK_FIRES.fetch_add(1, Ordering::Relaxed);
    let next = KEYBOARD_ORIG.load(Ordering::Relaxed);
    if next == 0 {
        return 0;
    }
    let call: UnionFn = unsafe { std::mem::transmute::<usize, UnionFn>(next) };
    let raw = unsafe { call(device, size, data, unused) };
    // Shape-checked inside: a mouse read through a shared vtable is left alone.
    unsafe { crate::blank_taken_keys(raw as i32, size as u32, data as *mut u8) };
    raw
}

/// Install the mouse-click suppression detour, idempotently.
///
/// Drive it from a game-frame tick and keep calling until it reports `Ok`: `dinput8.dll` may not
/// be loaded when a DLL attaches, and MinHook must not run under the loader lock.
///
/// The detour is registered through `er-hook`'s union, never as a bare `MhHook`. `er-net-effects`
/// (its selector), `er-quickload` (its input blocker) and `er-enemynpc-effects` (its hotkey) all
/// detour a `GetDeviceState` entry, and two separately linked MinHook instances on one prologue
/// overwrite each other's trampolines -- the loser reports installed and never runs. The union
/// chains them instead. See the `[[shared]]` row in `scripts/me3-dll-conflicts.toml`.
///
/// # Safety
///
/// Call from a game thread, after the process has run at least one frame.
pub unsafe fn install_mouse_suppression() -> Result<usize, MH_STATUS> {
    if INSTALLED.load(Ordering::Relaxed) {
        return Ok(0);
    }

    let mouse_addr = unsafe { get_device_state_address(&GUID_SYS_MOUSE) }?;

    unsafe {
        register_shared_hook_with_budget(
            mouse_addr,
            mouse_get_state_hook,
            &ORIG,
            FRAME_DRIVEN_RESOLVE_TRIES,
            FRAME_DRIVEN_RESOLVE_SLEEP_MS,
        )?;
    }

    publish_detour_addresses(mouse_addr);
    // The registrar owns the detour for the life of the process; nothing uninstalls it.
    INSTALLED.store(true, Ordering::Relaxed);
    Ok(mouse_addr)
}

/// How many times the installed detour has run. Zero after a successful install is the signature
/// of a detour that lost its prologue to another MinHook instance.
#[must_use]
pub fn mouse_hook_fires() -> usize {
    HOOK_FIRES.load(Ordering::Relaxed)
}

/// Record which detours resolved, for the product's runtime oracles.
fn publish_detour_addresses(mouse_addr: usize) {
    er_telemetry_core::counters::DINPUT_MOUSE_GET_STATE_ORIG.store(mouse_addr, Ordering::Relaxed);
}

/// How many clicks this module has kept out of the game.
#[must_use]
pub fn suppressed_mouse_clicks() -> usize {
    crate::suppressed_clicks()
}

/// The detour, in the hook union's four-`usize` shape.
///
/// `ORIG` may hold the next handler in the chain rather than the game trampoline, so it is called
/// through [`UnionFn`] and not through the narrower three-argument `GetDeviceState` signature.
/// The `usize` return carries the `HRESULT` in its low 32 bits, which is where the caller reads it
/// from, so it is passed straight back.
unsafe extern "system" fn mouse_get_state_hook(
    device: usize,
    size: usize,
    data: usize,
    unused: usize,
) -> usize {
    HOOK_FIRES.fetch_add(1, Ordering::Relaxed);
    // The same count, in the shared table the product's runtime oracles read. This module owns the
    // detour now, so it owns the counter's only write site: `er-net-effects` used to hold both and
    // moving one without the other leaves the oracle reading 0 forever, which reads as "the mouse
    // was never polled" rather than "nobody wrote this".
    er_telemetry_core::counters::DINPUT_MOUSE_HOOK_FIRES.fetch_add(1, Ordering::Relaxed);
    let next = ORIG.load(Ordering::Relaxed);
    if next == 0 {
        return 0;
    }
    let call: UnionFn = unsafe { std::mem::transmute::<usize, UnionFn>(next) };
    let raw = unsafe { call(device, size, data, unused) };
    // Shape-checked inside: the mouse and keyboard can share one vtable entry, so a 256-byte DIK
    // table can arrive here and must be left alone.
    unsafe { crate::blank_overlay_mouse_click(raw as i32, size as u32, data as *mut u8) };
    raw
}

unsafe fn vtable_fn<F: Copy>(obj: RawObj, slot: usize) -> F {
    unsafe { std::mem::transmute_copy(&*(*obj).add(slot)) }
}

/// Why [`get_device_state_address`] found no address: the step that failed, and the `HRESULT`
/// DirectInput returned when that step was one of its calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeError {
    /// `dinput8.dll` is not loaded yet; a later frame may find it.
    Dinput8NotLoaded,
    /// `dinput8.dll` is loaded but exports no `DirectInput8Create`.
    NoDirectInput8Create,
    /// `GetModuleHandleA(NULL)` gave no image base for the process.
    NoProcessModule,
    /// `DirectInput8Create` failed, or reported success with no interface.
    DirectInput8Create { hr: i32 },
    /// `IDirectInput8::CreateDevice` failed, or reported success with no device.
    CreateDevice { hr: i32 },
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dinput8NotLoaded => f.write_str("dinput8.dll not loaded"),
            Self::NoDirectInput8Create => f.write_str("DirectInput8Create not found"),
            Self::NoProcessModule => f.write_str("GetModuleHandle(NULL) failed"),
            Self::DirectInput8Create { hr } => write!(f, "DirectInput8Create failed: {hr:#010x}"),
            Self::CreateDevice { hr } => {
                write!(f, "IDirectInput8::CreateDevice failed: {hr:#010x}")
            }
        }
    }
}

/// The `MH_STATUS` each step returned before the probe was shared, so a caller that reports
/// `MH_STATUS` reports what it did before.
impl From<ProbeError> for MH_STATUS {
    fn from(error: ProbeError) -> Self {
        match error {
            ProbeError::Dinput8NotLoaded | ProbeError::NoProcessModule => {
                MH_STATUS::MH_ERROR_MODULE_NOT_FOUND
            }
            ProbeError::NoDirectInput8Create
            | ProbeError::DirectInput8Create { .. }
            | ProbeError::CreateDevice { .. } => MH_STATUS::MH_ERROR_FUNCTION_NOT_FOUND,
        }
    }
}

/// The address of `IDirectInputDevice8::GetDeviceState` (vtable slot 9) for devices of class
/// `device_class` ([`GUID_SYS_KEYBOARD`], [`GUID_SYS_MOUSE`]).
///
/// Creates an `IDirectInput8W` and a throwaway device of that class, reads the slot, then releases
/// the device and the `IDirectInput8W`. Every device of a class shares one vtable, so the probe's
/// slot is the one the game's own device calls. It loads nothing: before `dinput8.dll` is in the
/// process it returns [`ProbeError::Dinput8NotLoaded`].
///
/// # Safety
///
/// Call from a game thread, outside the loader lock.
pub unsafe fn get_device_state_address(device_class: &GUID) -> Result<usize, ProbeError> {
    let dinput8 =
        unsafe { GetModuleHandleA(s!("dinput8.dll")) }.map_err(|_| ProbeError::Dinput8NotLoaded)?;
    let di8_create: DInput8CreateFn = unsafe {
        std::mem::transmute(
            GetProcAddress(dinput8, s!("DirectInput8Create"))
                .ok_or(ProbeError::NoDirectInput8Create)?,
        )
    };
    let hinstance = unsafe { GetModuleHandleA(None) }
        .map_err(|_| ProbeError::NoProcessModule)?
        .0 as usize;

    let mut di8: RawObj = std::ptr::null_mut();
    let hr = unsafe {
        di8_create(
            hinstance,
            DIRECTINPUT_VERSION,
            &IID_IDIRECTINPUT8W,
            &mut di8,
            0,
        )
    };
    if hr != 0 || di8.is_null() {
        return Err(ProbeError::DirectInput8Create { hr });
    }

    let create_device: CreateDeviceFn = unsafe { vtable_fn(di8, VTBL_CREATE_DEVICE) };
    let mut device: RawObj = std::ptr::null_mut();
    let hr = unsafe { create_device(di8, device_class, &mut device, 0) };
    if hr != 0 || device.is_null() {
        let release_di8: ReleaseFn = unsafe { vtable_fn(di8, VTBL_RELEASE) };
        unsafe { release_di8(di8) };
        return Err(ProbeError::CreateDevice { hr });
    }

    let get_state_addr = unsafe { *(*device).add(VTBL_GET_DEVICE_STATE) as usize };

    let release_device: ReleaseFn = unsafe { vtable_fn(device, VTBL_RELEASE) };
    let release_di8: ReleaseFn = unsafe { vtable_fn(di8, VTBL_RELEASE) };
    unsafe { release_device(device) };
    unsafe { release_di8(di8) };
    Ok(get_state_addr)
}
