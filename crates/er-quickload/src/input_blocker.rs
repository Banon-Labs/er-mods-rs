use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

use bitflags::bitflags;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::core::{GUID, s};

use crate::mh::{MH_STATUS, UnionFn, register_union_hook};

static INPUT_BLOCKER: OnceLock<&'static InputBlocker> = OnceLock::new();
pub use er_telemetry_core::counters::DINPUT_INJECTED_KEY_STAMPS;
/// DIAGNOSTIC: calls the game makes to the DInput keyboard `GetDeviceState`. The game does read it:
/// run br-20260916-074718-82a9 (native Steam) ended with `oracle_dinput_kb_hook_fires = 17118` and
/// `oracle_dinput_injected_key_stamps = 32`. A held `DIK_W` still moved the player 0.000 there, so a
/// dead keypress is downstream of the stamp; check these counters before suspecting the channel.
pub use er_telemetry_core::counters::DINPUT_KB_HOOK_FIRES;
pub(crate) use er_telemetry_core::counters::DINPUT_SUPPRESSED_ARROW_KEYS;
pub(crate) use er_telemetry_core::counters::INJECTED_KEY;
pub(crate) use er_telemetry_core::counters::SUPPRESS_ARROW_KEYS;
pub use er_telemetry_core::counters::{
    INJECTED_PAD_BUTTONS, INJECTED_PAD_THUMB_LX, INJECTED_PAD_THUMB_LY, XINPUT_HOOK_FIRES,
    XINPUT_INJECTED_PAD_STAMPS,
};

#[derive(Default)]
pub struct InputBlocker {
    flags: AtomicU8,
    hooks_installed: AtomicBool,
}

impl InputBlocker {
    pub const fn new() -> Self {
        Self {
            flags: AtomicU8::new(0),
            hooks_installed: AtomicBool::new(false),
        }
    }

    pub fn get_instance() -> &'static InputBlocker {
        INPUT_BLOCKER.get_or_init(|| {
            static INSTANCE: InputBlocker = InputBlocker::new();
            &INSTANCE
        })
    }

    /// Receives the context from the pre-reload DLL.
    #[allow(dead_code)] // InputBlocker API surface, retained: no in-crate caller today.
    pub fn forward_instance(instance: &'static InputBlocker) {
        if INPUT_BLOCKER.set(instance).is_ok() {
            instance.hooks_installed.store(true, Ordering::Relaxed);
        }
    }

    /// # Safety
    ///
    /// Installs DirectInput hooks; must run in the target process after dinput8.dll is loaded.
    pub unsafe fn install_hooks(&self) -> Result<(), MH_STATUS> {
        if self.hooks_installed.load(Ordering::Relaxed) {
            return Ok(());
        }
        unsafe { install_dinput_hooks()? };
        // Not fatal: a machine with no pad never loads the module.
        unsafe { install_xinput_hook() };
        self.hooks_installed.store(true, Ordering::Relaxed);
        Ok(())
    }

    #[allow(dead_code)] // InputBlocker API surface, retained: no in-crate caller today.
    pub fn block(&self, inputs: InputFlags) {
        self.flags.fetch_or(inputs.bits(), Ordering::Relaxed);
    }

    pub fn block_only(&self, inputs: InputFlags) {
        self.flags.store(inputs.bits(), Ordering::Relaxed);
    }

    #[allow(dead_code)] // InputBlocker API surface, retained: no in-crate caller today.
    pub fn unblock(&self, inputs: InputFlags) {
        self.flags
            .fetch_and(inputs.complement().bits(), Ordering::Relaxed);
    }

    /// Hold a pad state for the game's next `XInputGetState`, or clear it with all zeroes.
    pub fn set_injected_pad(&self, buttons: u16, thumb_lx: i16, thumb_ly: i16) {
        // Here as well as in `install_hooks`: the game loads its XInput module long after the
        // blocker's hooks go in (br-20260916-081331-8453). Idempotent.
        // SAFETY: resolves a loaded module by name and fails closed when it is absent.
        unsafe { install_xinput_hook() };
        INJECTED_PAD_BUTTONS.store(u32::from(buttons), Ordering::Relaxed);
        INJECTED_PAD_THUMB_LX.store(i32::from(thumb_lx), Ordering::Relaxed);
        INJECTED_PAD_THUMB_LY.store(i32::from(thumb_ly), Ordering::Relaxed);
    }

    /// Hold a DInput DIK scancode in the keyboard buffer on every poll until cleared (0 = none).
    pub fn set_injected_key(&self, dik: u8) {
        INJECTED_KEY.store(dik, Ordering::Relaxed);
    }

    /// Suppress only the DInput arrow-key state while leaving the rest of the keyboard live.
    #[allow(dead_code)] // InputBlocker API surface, retained: no in-crate caller today.
    pub fn set_arrow_key_suppression(&self, enabled: bool) {
        SUPPRESS_ARROW_KEYS.store(enabled, Ordering::Relaxed);
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy)]
    pub struct InputFlags: u8 {
        const GamePad  = 0b001;
        const Keyboard = 0b010;
    }
}

fn is_blocked(flags: InputFlags) -> bool {
    INPUT_BLOCKER.get().is_some_and(|b| {
        InputFlags::from_bits_retain(b.flags.load(Ordering::Relaxed)).intersects(flags)
    })
}

const DIRECTINPUT_VERSION: u32 = 0x0800;
const IID_IDIRECTINPUT8W: GUID = GUID::from_values(
    0xbf798031,
    0x483a,
    0x4da2,
    [0xaa, 0x99, 0x5d, 0x64, 0xed, 0x36, 0x97, 0x00],
);
const GUID_SYS_KEYBOARD: GUID = GUID::from_values(
    0x6F1D2B61,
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

unsafe fn vtable_fn<F: Copy>(obj: RawObj, slot: usize) -> F {
    unsafe { std::mem::transmute_copy(&*(*obj).add(slot)) }
}

unsafe fn with_probe_device(
    di8_create: DInput8CreateFn,
    hinstance: usize,
    guid: &GUID,
    f: impl FnOnce(usize),
) {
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
    assert_eq!(hr, 0, "DirectInput8Create failed: {hr:#010x}");

    let create_device: CreateDeviceFn = unsafe { vtable_fn(di8, VTBL_CREATE_DEVICE) };
    let mut device: RawObj = std::ptr::null_mut();
    let hr = unsafe { create_device(di8, guid, &mut device, 0) };
    assert_eq!(
        hr, 0,
        "IDirectInput8::CreateDevice({guid:?}) failed: {hr:#010x}"
    );

    let get_state_addr = unsafe { *(*device).add(VTBL_GET_DEVICE_STATE) as usize };
    f(get_state_addr);

    let release_device: ReleaseFn = unsafe { vtable_fn(device, VTBL_RELEASE) };
    let release_di8: ReleaseFn = unsafe { vtable_fn(di8, VTBL_RELEASE) };
    unsafe { release_device(device) };
    unsafe { release_di8(di8) };
}

pub(crate) use er_telemetry_core::counters::DINPUT_KB_GET_STATE_ORIG;

/// The keyboard detour, in the hook union's four-`usize` shape.
///
/// `DINPUT_KB_GET_STATE_ORIG` may hold the next handler in the chain, so it is called through
/// [`UnionFn`]. The `HRESULT` is in the low 32 bits of the `usize` return, passed straight back.
unsafe extern "system" fn dinput_kb_get_state_hook(
    device: usize,
    size: usize,
    data: usize,
    unused: usize,
) -> usize {
    DINPUT_KB_HOOK_FIRES.fetch_add(1, Ordering::Relaxed);
    let next = DINPUT_KB_GET_STATE_ORIG.load(Ordering::Relaxed);
    if next == 0 {
        return 0;
    }
    let call: UnionFn = unsafe { std::mem::transmute::<usize, UnionFn>(next) };
    let raw = unsafe { call(device, size, data, unused) };
    let (hr, size, data) = (raw as i32, size as u32, data as *mut u8);
    // The stamp (inside `zero_blocked_dinput_state`) must precede the picker's latch, which copies
    // the buffer here; latched first, the picker never saw an injected key (br-20260905-181031-f1a0).
    zero_blocked_dinput_state(hr, size, data, InputFlags::Keyboard);
    if hr == 0 && !data.is_null() {
        crate::save_picker_latch_dinput_keyboard_state(data as *const u8, size as usize);
    }
    raw
}

fn zero_blocked_dinput_state(hr: i32, size: u32, data: *mut u8, flags: InputFlags) {
    if hr != 0 || data.is_null() || size == 0 {
        return;
    }

    let size = size as usize;
    if flags.contains(InputFlags::Keyboard)
        && SUPPRESS_ARROW_KEYS.load(Ordering::Relaxed)
        && size >= DINPUT_KEYBOARD_BUFFER_LEN
    {
        zero_dinput_arrow_keys(data);
    }

    if is_blocked(flags) {
        unsafe { std::ptr::write_bytes(data, 0, size) };
    }

    // Outside the `is_blocked` branch, so injection works with the block released, and after DInput
    // has filled (or, unfocused, zeroed) the buffer, so it is focus-independent. The 4325
    // `GetRawInputData` calls our counter saw on br-20260905-031610-5406 were the overlay's; the
    // game imports no RawInput API.
    stamp_injected_dinput_key(size, data, flags);
}

/// Write the injected DirectInput scancode into the keyboard buffer the game is about to read.
/// Inert while `INJECTED_KEY` is 0.
fn stamp_injected_dinput_key(size: usize, data: *mut u8, flags: InputFlags) {
    if !flags.contains(InputFlags::Keyboard) || size < DINPUT_KEYBOARD_BUFFER_LEN {
        return;
    }
    const DIK_PRESSED: u8 = 0x80;
    let dik = INJECTED_KEY.load(Ordering::Relaxed);
    if dik == 0 || (dik as usize) >= DINPUT_KEYBOARD_BUFFER_LEN {
        return;
    }
    unsafe { *data.add(dik as usize) = DIK_PRESSED };
    DINPUT_INJECTED_KEY_STAMPS.fetch_add(1, Ordering::Relaxed);
}

fn zero_dinput_arrow_keys(data: *mut u8) {
    const DIK_LEFT: usize = 0xcb;
    const DIK_RIGHT: usize = 0xcd;
    const DIK_UP: usize = 0xc8;
    const DIK_DOWN: usize = 0xd0;
    let mut cleared = 0usize;
    for offset in [DIK_LEFT, DIK_RIGHT, DIK_UP, DIK_DOWN] {
        let slot = unsafe { data.add(offset) };
        let was_pressed = unsafe { *slot } != 0;
        unsafe { *slot = 0 };
        if was_pressed {
            cleared = cleared.saturating_add(1);
        }
    }
    if cleared != 0 {
        DINPUT_SUPPRESSED_ARROW_KEYS.fetch_add(cleared, Ordering::SeqCst);
    }
}

const DINPUT_KEYBOARD_BUFFER_LEN: usize = 256;

unsafe fn install_dinput_hooks() -> Result<(), MH_STATUS> {
    let dinput8 = unsafe { GetModuleHandleA(s!("dinput8.dll")).expect("dinput8.dll not loaded") };
    let di8_create: DInput8CreateFn = unsafe {
        std::mem::transmute(
            GetProcAddress(dinput8, s!("DirectInput8Create"))
                .expect("DirectInput8Create not found"),
        )
    };
    let hinstance = unsafe { GetModuleHandleA(None).expect("GetModuleHandle failed").0 as usize };

    let mut keyboard_addr = 0usize;

    unsafe {
        with_probe_device(di8_create, hinstance, &GUID_SYS_KEYBOARD, |a| {
            keyboard_addr = a
        })
    };

    // Through the union, never a bare `MhHook`: `er-net-effects` and `er-enemynpc-effects` detour
    // this slot too and chain in through `er_effects_union_register_2720` (the [[shared]] rows in
    // scripts/me3-dll-conflicts.toml).
    unsafe {
        register_union_hook(
            keyboard_addr,
            dinput_kb_get_state_hook,
            &DINPUT_KB_GET_STATE_ORIG,
        )?
    };
    Ok(())
}

// ----- XInput -------------------------------------------------------------------------------

/// Field offsets in the 16-byte `XINPUT_STATE`: packet number, then `XINPUT_GAMEPAD` (button mask,
/// two trigger bytes, `sThumbLX`, `sThumbLY`, `sThumbRX`, `sThumbRY` as i16).
const XINPUT_STATE_PACKET_OFFSET: usize = 0x00;
const XINPUT_STATE_BUTTONS_OFFSET: usize = 0x04;
const XINPUT_STATE_THUMB_LX_OFFSET: usize = 0x08;
const XINPUT_STATE_THUMB_LY_OFFSET: usize = 0x0a;

static ORIG_XINPUT_GET_STATE: AtomicUsize = AtomicUsize::new(0);

/// Merge the harness's pad state into what the real pad reported (see `er_quickload_hold_xinput_pad`
/// for why the keyboard stamp alone is not enough). The packet number is bumped when anything was
/// added, since a consumer may skip unchanged packets. In the union's four-argument shape:
/// `er-npc-summons` chains a pad handler onto the same address.
unsafe extern "system" fn xinput_get_state_detour(
    user_index: usize,
    state_ptr: usize,
    c: usize,
    d: usize,
) -> usize {
    let orig = ORIG_XINPUT_GET_STATE.load(Ordering::Relaxed);
    if orig == 0 {
        return 0x48f; // ERROR_DEVICE_NOT_CONNECTED
    }
    let state = state_ptr as *mut u8;
    // SAFETY: the next handler or the trampoline, both `UnionFn`, with the arguments untouched.
    let result =
        unsafe { core::mem::transmute::<usize, UnionFn>(orig)(user_index, state_ptr, c, d) as u32 };
    XINPUT_HOOK_FIRES.fetch_add(1, Ordering::Relaxed);
    if result != 0 || state.is_null() {
        return result as usize;
    }
    let buttons = INJECTED_PAD_BUTTONS.load(Ordering::Relaxed) as u16;
    let thumb_lx = INJECTED_PAD_THUMB_LX.load(Ordering::Relaxed) as i16;
    let thumb_ly = INJECTED_PAD_THUMB_LY.load(Ordering::Relaxed) as i16;
    if buttons == 0 && thumb_lx == 0 && thumb_ly == 0 {
        return result as usize;
    }
    // SAFETY: the 16-byte structure the caller passed and the original just filled.
    unsafe {
        let reported = state.add(XINPUT_STATE_BUTTONS_OFFSET).cast::<u16>();
        reported.write_unaligned(reported.read_unaligned() | buttons);
        if thumb_lx != 0 {
            state
                .add(XINPUT_STATE_THUMB_LX_OFFSET)
                .cast::<i16>()
                .write_unaligned(thumb_lx);
        }
        if thumb_ly != 0 {
            state
                .add(XINPUT_STATE_THUMB_LY_OFFSET)
                .cast::<i16>()
                .write_unaligned(thumb_ly);
        }
        let packet = state.add(XINPUT_STATE_PACKET_OFFSET).cast::<u32>();
        packet.write_unaligned(packet.read_unaligned().wrapping_add(1));
    }
    XINPUT_INJECTED_PAD_STAMPS.fetch_add(1, Ordering::Relaxed);
    result as usize
}

/// Detour `XInputGetState` in whichever XInput module the game loaded.
///
/// # Safety
///
/// Runs in the target process. A missing module is not an error (no pad, no module).
unsafe fn install_xinput_hook() {
    if ORIG_XINPUT_GET_STATE.load(Ordering::Relaxed) != 0 {
        return;
    }
    for name in [
        s!("xinput1_4.dll"),
        s!("xinput1_3.dll"),
        s!("xinput9_1_0.dll"),
    ] {
        let Ok(module) = (unsafe { GetModuleHandleA(name) }) else {
            continue;
        };
        let Some(exported) = (unsafe { GetProcAddress(module, s!("XInputGetState")) }) else {
            continue;
        };
        // Follow a Wine forwarding thunk (`e9 d1 ec 74 02`) to the real implementation: detouring
        // the jump itself silently never fired (br-20260916-081922-9b62).
        const JMP_REL32: u8 = 0xe9;
        const JMP_REL32_LEN: usize = 5;
        let mut target = exported as usize;
        // SAFETY: reading the first bytes of a resolved export in a loaded module.
        if unsafe { *(target as *const u8) } == JMP_REL32 {
            // SAFETY: as above; the displacement is the four bytes after the opcode.
            let displacement = unsafe { *((target + 1) as *const i32) };
            target = (target + JMP_REL32_LEN).wrapping_add_signed(displacement as isize);
        }
        // Through the union (the `[[shared]]` row in scripts/me3-dll-conflicts.toml).
        // SAFETY: the handler has the union's four-`usize` shape and calls its slot through it.
        if unsafe { register_union_hook(target, xinput_get_state_detour, &ORIG_XINPUT_GET_STATE) }
            .is_err()
        {
            ORIG_XINPUT_GET_STATE.store(0, Ordering::Relaxed);
            continue;
        }
        // No logger here: a zero `XINPUT_HOOK_FIRES` beside a loaded xinput DLL means it failed.
        return;
    }
}
