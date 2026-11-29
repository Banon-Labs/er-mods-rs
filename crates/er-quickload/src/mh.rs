//! MinHook FFI and hook union (re-exported from the shared `er-hook` crate) plus this DLL's C
//! exports for companions.
//!
//! The `er_effects_union_register_2720` export is defined here, via `er_hook::export_union_registrar!`,
//! not in `er-hook`: a `no_mangle` body in an rlib is kept by every cdylib linking it, which would make
//! every companion advertise itself as a hub. The only other invoker is `er-quit-menu`.
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::append_autoload_debug;

pub use er_hook::*;

/// Hand an installed detour over to MinHook and stop tracking its handle. `MhHook` has no `Drop`
/// (MinHook owns the detour after `MH_ApplyQueued`), so this only states the intent. Takes `MhHook`
/// rather than a generic so a type with a real `Drop` cannot be passed.
pub fn leak_installed_hook(_hook: MhHook) {}

// The registrar exports. A companion in the same process (e.g. `er-reload-trace`, which hooks ~40
// load and menu functions overlapping ours, such as `0xb0fd50` continue-confirm) registers through
// them instead of its own MinHook, since two instances on one prologue corrupt each other's
// trampolines. The five-argument export is for companions; this DLL calls `register_union_hook5`
// directly. Both land in one slot table, so each address has one dispatcher at one arity.
er_hook::export_union_registrar!();

/// C-ABI export: hold (or release, with 0) a DirectInput keyboard scancode. This DLL's DInput8
/// keyboard `GetDeviceState` detour stamps it into the 256-byte buffer after DInput fills it, so it
/// applies unfocused (it carried the in-world displacement on br-20260905-161450-ec54; the game
/// imports no RawInput API, so `SendInput` cannot reach it).
///
/// An export rather than a companion's own hook: three DLLs detour that vtable slot, and separate
/// MinHook instances overwrite each other's trampolines (`scripts/me3-dll-conflicts.toml`). Inert
/// while the held code is 0.
#[unsafe(no_mangle)]
pub extern "system" fn er_quickload_hold_dinput_key(dik: u8) {
    crate::input_blocker::InputBlocker::get_instance().set_injected_key(dik);
}

/// C-ABI export: hold (or release, with all zeroes) an XInput pad state.
///
/// The game acts on whichever device is live: on br-20260916-074718-82a9 (a pad connected, slot 0
/// polled ~98 times a second) a held `DIK_W` moved the character 0.000 while every link of the
/// keyboard stamp was confirmed working.
///
/// `buttons` is the `XINPUT_GAMEPAD.wButtons` mask, ORed onto the real pad's state. The thumb
/// values are the left stick, written only when nonzero.
#[unsafe(no_mangle)]
pub extern "system" fn er_quickload_hold_xinput_pad(buttons: u16, thumb_lx: i16, thumb_ly: i16) {
    crate::input_blocker::InputBlocker::get_instance()
        .set_injected_pad(buttons, thumb_lx, thumb_ly);
}

/// C-ABI export: the live `05_010_ProfileSelect` dialog our save-file picker runs on
/// (`SYSTEM_QUIT_PROFILE_SELECT_WINDOW`), or 0 while it is not up.
///
/// The picker's cursor is the `CS::GridControl` at `dialog + 0xa38`, selected cell at `+0xd4`
/// (`DIALOG_SLOT_CURSOR_B0C_OFFSET`, `0xa38 + 0xd4 == 0xb0c`). A vtable scan finds thirteen other
/// live grids as well, indistinguishable by address.
#[unsafe(no_mangle)]
pub extern "system" fn er_quickload_save_picker_dialog() -> usize {
    er_telemetry_core::counters::SYSTEM_QUIT_PROFILE_SELECT_WINDOW
        .load(std::sync::atomic::Ordering::SeqCst)
}

/// C-ABI export: hold (or release, with 0) a Win32 virtual key, mouse buttons included
/// (`VK_LBUTTON` = 0x01). Answered from this DLL's USER32 `GetKeyState`/`GetKeyboardState`
/// detours, focus-independent. A different stage from `er_quickload_hold_dinput_key`'s DirectInput
/// scancode.
#[unsafe(no_mangle)]
pub extern "system" fn er_quickload_hold_vk(vk: u8) {
    crate::input_block::set_injected_vk_public(vk);
}

/// C-ABI export: tell the game the cursor is at `(x, y)`. Pass `u64::MAX` as `packed` to stop.
///
/// `packed` is `(x << 32) | y`, so the pair is never read half-updated. Authors the game's
/// `GetCursorPos` answer; the real pointer does not move.
///
/// The pause menu is a pointer hit-test: a real mouse moved one `CS::GridControl`'s hovered cell
/// while no pad write ever did, and writing the menu's own pointer pair is overwritten each frame
/// (br-20260905-175511-72a6). An export so `er-input-harness` need not own the USER32 prologue.
#[unsafe(no_mangle)]
pub extern "system" fn er_quickload_hold_cursor_pos(packed: u64) {
    crate::input_block::set_injected_cursor_pos(packed);
}

/// C-ABI export: the live `CS::LoadingScreenData*`, or 0 when no loading screen is up.
///
/// For the `er-crash-logging` hang watchdog: frames keep advancing through a stuck loading screen
/// (a Seamless invasion-load softlock, 2026-08-15, sat at 12% for eleven minutes), so it needs this
/// object. Recorded by this DLL's loading-screen update detour (`er-loading-portrait-core`, RVA
/// 0x90bd00); exported so the companion need not hook that prologue too. 0 means no data.
#[unsafe(no_mangle)]
pub extern "system" fn er_quickload_loading_screen_data() -> usize {
    er_loading_portrait_core::layout::LOADING_SCREEN_LAST_DATA
        .load(std::sync::atomic::Ordering::SeqCst)
}

/// Install a detour exactly once, for installs retried per game tick: an atomic once-claim on `flag`
/// (a reentrant second install raced MinHook's shared queue and the handler sometimes never fired),
/// registration through the hook union, and `flag` rolled back to `not_installed` only on a real
/// failure so a later tick retries. `addr` is the resolved target VA. Logs its own outcome.
#[allow(dead_code)] // The save-flow boxes that retried through it moved to `er-quit-menu-core`.
pub(crate) fn mh_install_hook_once(
    flag: &AtomicUsize,
    not_installed: usize,
    installed_yes: usize,
    addr: usize,
    handler: *mut c_void,
    orig: &'static AtomicUsize,
    name: &str,
) -> bool {
    if flag
        .compare_exchange(
            not_installed,
            installed_yes,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
        .is_err()
    {
        return flag.load(Ordering::SeqCst) == installed_yes;
    }
    // Through the union: an existing hook on this address is chained onto rather than lost. `orig`
    // gets the next handler (or the real trampoline).
    let handler_fn: crate::mh::UnionFn =
        unsafe { std::mem::transmute::<*mut c_void, crate::mh::UnionFn>(handler) };
    match unsafe { crate::mh::register_union_hook(addr, handler_fn, orig) } {
        Ok(()) => {
            append_autoload_debug(format_args!(
                "mh-install: {name} registered on union 0x{addr:x}"
            ));
            true
        }
        Err(status) => {
            append_autoload_debug(format_args!(
                "mh-install: register_union_hook {name} failed: {status:?}"
            ));
            flag.store(not_installed, Ordering::SeqCst);
            false
        }
    }
}
