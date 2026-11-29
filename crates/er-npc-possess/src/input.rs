//! Reading the two hotkeys, and the edge state that turns "held" into "pressed once".
//!
//! This DLL suppresses nothing, so it polls `GetAsyncKeyState` and `XInputGetState` from the
//! FrameBegin task (as `er-refill-all` does) instead of joining the three DLLs that detour
//! `IDirectInputDevice8::GetDeviceState`. Stealing an input would need
//! `er_hook::register_shared_hook` and a `[[shared]]` row in `scripts/me3-dll-conflicts.toml`.
//!
//! `GetAsyncKeyState`'s low bit is "pressed since the previous call on this thread", and under
//! Wine/Proton it reports reliably only from the thread the game polls on, which FrameBegin is.

// The edge state is pure logic, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use er_hotkey_config::{
    keys::Chord,
    pad::{PadChord, PadEdge},
};

use crate::config::LiveBindings;

/// What one poll of the devices found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct InputSample {
    /// The possess hotkey went down this poll, on the keyboard.
    pub(crate) keyboard_pressed: bool,
    /// ...or on the pad.
    pub(crate) gamepad_pressed: bool,
    /// The radial chord is held right now. A level, not an edge: it opens a wheel while held.
    pub(crate) radial_held: bool,
    /// The radial hold started or stopped on this poll.
    pub(crate) radial_changed: bool,
}

impl InputSample {
    /// Which device fired the possess hotkey, for the log line; keyboard wins a tie.
    pub(crate) const fn possess_source(self) -> Option<&'static str> {
        if self.keyboard_pressed {
            Some("keyboard")
        } else if self.gamepad_pressed {
            Some("gamepad")
        } else {
            None
        }
    }
}

/// The latches, one per binding.
#[derive(Debug)]
pub(crate) struct Edges {
    /// The chord the keyboard latch is about, so only a keyboard rebind clears it.
    keyboard: Option<Chord>,
    keyboard_was_down: bool,
    gamepad: PadEdge,
    radial: PadChord,
    radial_held: bool,
}

impl Edges {
    /// Seed from the bindings in force; the pad edges start un-held.
    pub(crate) fn new(bindings: &LiveBindings) -> Self {
        Self {
            keyboard: bindings.keyboard,
            keyboard_was_down: false,
            gamepad: PadEdge::new(bindings.gamepad),
            radial: bindings.radial,
            radial_held: false,
        }
    }

    /// Move onto new bindings, seeding from the pad sample taken this frame.
    ///
    /// Seeding from `buttons` makes a chord held at rebind an ongoing hold, not a press. The
    /// keyboard latch is cleared rather than seeded, and only when the keyboard binding moved:
    /// sampling `GetAsyncKeyState` here would consume its pressed-since-last-call bit. Each binding
    /// is compared separately. Called every tick.
    pub(crate) fn rebind(&mut self, bindings: &LiveBindings, buttons: u16) -> bool {
        let mut moved = self.gamepad.rebind(bindings.gamepad, buttons);
        if bindings.radial != self.radial {
            self.radial = bindings.radial;
            self.radial_held = self.radial.held_in(buttons);
            moved = true;
        }
        if bindings.keyboard != self.keyboard {
            self.keyboard = bindings.keyboard;
            self.keyboard_was_down = false;
            moved = true;
        }
        moved
    }

    /// Feed one pad sample plus the keyboard's already-computed edge.
    ///
    /// The keyboard edge is passed in so this is testable on the host.
    pub(crate) fn feed(&mut self, buttons: u16, keyboard_pressed: bool) -> InputSample {
        let radial_held = self.radial.held_in(buttons);
        let radial_changed = radial_held != self.radial_held;
        self.radial_held = radial_held;
        InputSample {
            keyboard_pressed,
            gamepad_pressed: self.gamepad.feed(buttons),
            radial_held,
            radial_changed,
        }
    }

    /// The keyboard latch, for [`keyboard_edge`] to advance.
    pub(crate) const fn keyboard_latch(&mut self) -> &mut bool {
        &mut self.keyboard_was_down
    }

    /// Is the latch set? Only the tests ask; the game path hands the `&mut` to `keyboard_edge`.
    #[cfg(test)]
    const fn keyboard_was_down(&self) -> bool {
        self.keyboard_was_down
    }
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct XInputGamepadRaw {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct XInputStateRaw {
    packet: u32,
    gamepad: XInputGamepadRaw,
}

/// Sample controller 0 and hand the state to `use_state`, or do nothing when there is no pad.
/// `XInputGetState` is resolved once per process.
#[cfg(windows)]
fn with_pad_state(use_state: impl FnOnce(&XInputStateRaw)) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows::{
        Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress},
        core::PCSTR,
    };

    static XINPUT_GET_STATE: AtomicUsize = AtomicUsize::new(0);
    const PROC_ABSENT: usize = usize::MAX;

    type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputStateRaw) -> u32;

    let cached = XINPUT_GET_STATE.load(Ordering::SeqCst);
    if cached == PROC_ABSENT {
        return;
    }
    let proc: XInputGetStateFn = if cached == 0 {
        let mut found = 0usize;
        for dll in [c"xinput1_4.dll", c"xinput1_3.dll", c"xinput9_1_0.dll"] {
            let Ok(module) = (unsafe { GetModuleHandleA(PCSTR(dll.as_ptr().cast::<u8>())) }) else {
                continue;
            };
            if let Some(address) =
                unsafe { GetProcAddress(module, PCSTR(c"XInputGetState".as_ptr().cast::<u8>())) }
            {
                found = address as usize;
                break;
            }
        }
        if found == 0 {
            XINPUT_GET_STATE.store(PROC_ABSENT, Ordering::SeqCst);
            return;
        }
        XINPUT_GET_STATE.store(found, Ordering::SeqCst);
        unsafe { std::mem::transmute::<usize, XInputGetStateFn>(found) }
    } else {
        unsafe { std::mem::transmute::<usize, XInputGetStateFn>(cached) }
    };

    let mut state = XInputStateRaw::default();
    // ERROR_SUCCESS(0) == connected. Any other result means no pad in slot 0.
    if unsafe { proc(0, &raw mut state) } == 0 {
        use_state(&state);
    }
}

/// Read controller 0's `wButtons`. Zero when no pad is connected or XInput is absent.
///
/// Resolved through `GetModuleHandle`, never `LoadLibrary`: the game loads XInput itself, so none
/// present means a keyboard-only session.
#[cfg(windows)]
pub(crate) fn read_pad_buttons() -> u16 {
    let mut buttons = 0;
    with_pad_state(|state| buttons = state.gamepad.buttons);
    buttons
}

#[cfg(not(windows))]
pub(crate) const fn read_pad_buttons() -> u16 {
    0
}

/// Controller 0's left thumbstick, raw. `None` when no pad is connected.
///
/// A separate read from [`read_pad_buttons`], which runs before the config reload; this runs later,
/// only while possessing. Deadzone and normalisation are in [`crate::possess::intent::Stick`].
#[cfg(windows)]
pub(crate) fn read_left_stick() -> Option<(i16, i16)> {
    let mut out = None;
    with_pad_state(|state| out = Some((state.gamepad.thumb_lx, state.gamepad.thumb_ly)));
    out
}

#[cfg(not(windows))]
pub(crate) const fn read_left_stick() -> Option<(i16, i16)> {
    None
}

/// The keyboard standing in for the left stick: four held keys as one unit-scaled axis pair.
///
/// `None` when nothing is held, as for a resting stick. A diagonal (1, 1) is clamped to unit length
/// by `Stick::from_axes`.
pub(crate) fn read_move_keys(
    forward: Option<Chord>,
    back: Option<Chord>,
    left: Option<Chord>,
    right: Option<Chord>,
) -> Option<(f32, f32)> {
    let axis = |positive: Option<Chord>, negative: Option<Chord>| {
        let held = |chord: Option<Chord>| chord.is_some_and(chord_held);
        f32::from(i8::from(held(positive)) - i8::from(held(negative)))
    };
    let x = axis(right, left);
    let y = axis(forward, back);
    if x == 0.0 && y == 0.0 {
        return None;
    }
    Some((x, y))
}

/// XInput `wButtons` masks for the two shoulder buttons.
const PAD_LEFT_SHOULDER: u16 = 0x0100;
const PAD_RIGHT_SHOULDER: u16 = 0x0200;

/// How far a trigger must travel to count as pressed.
///
/// `r2`/`l2` are analog on an XInput pad, not in `wButtons`. Above Microsoft's documented 30/255
/// dead zone, so a resting finger does not fire a heavy attack.
const TRIGGER_PRESSED: u8 = 96;

/// Everything the moveset layer reads in one frame, from one pad read.
///
/// Returns `(face, page)`, both held/not-held bitfields:
///
/// * `face` is the four attack inputs in [`Input::index`] order -- bit 0 `r1`, bit 1 `r2`,
///   bit 2 `l1`, bit 3 `l2`;
/// * `page` is the two attack-set page keys in [`crate::moveset::dispatch::Hand::index`] order --
///   bit 0 the right hand's, bit 1 the left hand's.
///
/// Levels; [`FaceEdges`] turns both into presses. One `XInputGetState` (`INFERRED`: on the order of
/// a millisecond with no controller attached), so the two bitfields cannot disagree.
#[cfg(windows)]
pub(crate) fn read_moveset_inputs(buttons: crate::settings::ButtonSettings) -> (u8, u8) {
    let mut face = 0u8;
    let mut pad_buttons = 0u16;
    with_pad_state(|state| {
        let pad = &state.gamepad;
        pad_buttons = pad.buttons;
        face = u8::from(pad.buttons & PAD_RIGHT_SHOULDER != 0)
            | (u8::from(pad.right_trigger >= TRIGGER_PRESSED) << 1)
            | (u8::from(pad.buttons & PAD_LEFT_SHOULDER != 0) << 2)
            | (u8::from(pad.left_trigger >= TRIGGER_PRESSED) << 3);
    });
    let down = |chord: Option<Chord>, pad_chord: PadChord| -> bool {
        chord.is_some_and(chord_held) || pad_chord.held_in(pad_buttons)
    };
    // The held bit only: `crate::picker` polls the same arrow keys and consumes the
    // pressed-since-last-call bit.
    let page = u8::from(down(buttons.page_right, buttons.pad_page_right))
        | (u8::from(down(buttons.page_left, buttons.pad_page_left)) << 1);
    (face | read_mouse_face_inputs(), page)
}

#[cfg(not(windows))]
pub(crate) const fn read_moveset_inputs(_buttons: crate::settings::ButtonSettings) -> (u8, u8) {
    (0, 0)
}

/// The mouse half of the same four inputs, matching the game's own default keyboard layout:
/// `r1` left click, `r2` shift + left click, `l1` right click, `l2` shift + right click.
///
/// A shifted click reports only the shifted input.
#[cfg(windows)]
fn read_mouse_face_inputs() -> u8 {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    const HELD: u16 = 0x8000;
    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const VK_SHIFT: i32 = 0x10;

    let held = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & HELD != 0;
    let shift = held(VK_SHIFT);
    let mut out = 0u8;
    if held(VK_LBUTTON) {
        out |= if shift { 1 << 1 } else { 1 };
    }
    if held(VK_RBUTTON) {
        out |= if shift { 1 << 3 } else { 1 << 2 };
    }
    out
}

/// Rising edges over a held bitfield, for the four moveset inputs and the two page keys.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FaceEdges {
    held: u8,
}

impl FaceEdges {
    /// Feed one frame's levels, get back the bits that went down this frame.
    pub(crate) const fn feed(&mut self, held: u8) -> u8 {
        let pressed = held & !self.held;
        self.held = held;
        pressed
    }
}

/// One keyboard edge for the optional chord.
///
/// Both bits of `GetAsyncKeyState`: the low one catches a tap released between two frames.
#[cfg(windows)]
pub(crate) fn keyboard_edge(chord: Chord, was_down: &mut bool) -> bool {
    use er_hotkey_config::keys::{MODIFIER_CTRL, MODIFIER_SHIFT};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    const HELD: u16 = 0x8000;
    const PRESSED_SINCE_LAST_CALL: u16 = 0x0001;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12;
    const VK_SHIFT: i32 = 0x10;

    let held = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & HELD != 0;
    if (chord.modifiers & MODIFIER_CTRL != 0 && !held(VK_CONTROL))
        || (chord.needs_alt() && !held(VK_MENU))
        || (chord.modifiers & MODIFIER_SHIFT != 0 && !held(VK_SHIFT))
    {
        // A modifier is up. Drop the latch so releasing the trigger later is not read as a press.
        *was_down = false;
        return false;
    }
    let state = unsafe { GetAsyncKeyState(chord.vk as i32) } as u16;
    let down = state & HELD != 0;
    let edge = (down && !*was_down) || state & PRESSED_SINCE_LAST_CALL != 0;
    *was_down = down;
    edge
}

#[cfg(not(windows))]
pub(crate) const fn keyboard_edge(_chord: Chord, _was_down: &mut bool) -> bool {
    false
}

/// Is this chord held right now? A level read, not an edge.
///
/// For [`crate::picker::RepeatLatch`], which auto-repeats. The call still clears the key's
/// pressed-since-last-call bit, which is why `crate::picker::tick` runs after the possess edge is
/// sampled.
#[cfg(windows)]
pub(crate) fn chord_held(chord: Chord) -> bool {
    use er_hotkey_config::keys::{MODIFIER_CTRL, MODIFIER_SHIFT};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    const HELD: u16 = 0x8000;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12;
    const VK_SHIFT: i32 = 0x10;

    // SAFETY: `GetAsyncKeyState` reads this thread's keyboard state and takes no pointer.
    let held = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & HELD != 0;
    if (chord.modifiers & MODIFIER_CTRL != 0 && !held(VK_CONTROL))
        || (chord.needs_alt() && !held(VK_MENU))
        || (chord.modifiers & MODIFIER_SHIFT != 0 && !held(VK_SHIFT))
    {
        return false;
    }
    held(chord.vk as i32)
}

#[cfg(not(windows))]
pub(crate) const fn chord_held(_chord: Chord) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use er_hotkey_config::pad::parse_pad_chord;

    use super::*;

    const PAD_BACK: u16 = 0x0020;
    const PAD_START: u16 = 0x0010;
    const PAD_DPAD_DOWN: u16 = 0x0002;
    const PAD_A: u16 = 0x1000;

    fn bindings(gamepad: &str, radial: &str) -> LiveBindings {
        LiveBindings {
            enabled: true,
            keyboard: None,
            gamepad: parse_pad_chord(gamepad).expect("gamepad chord"),
            radial: parse_pad_chord(radial).expect("radial chord"),
        }
    }

    /// Nothing held reads as a resting stick (on the host `chord_held` is `false`).
    #[test]
    fn no_movement_key_held_is_the_same_answer_a_resting_stick_gives() {
        let chord = |s: &str| er_hotkey_config::keys::parse_chord(s).ok();
        assert_eq!(
            read_move_keys(chord("W"), chord("S"), chord("A"), chord("D")),
            None
        );
        assert_eq!(read_move_keys(None, None, None, None), None);
    }

    #[test]
    fn the_possess_chord_fires_once_per_press_however_long_it_is_held() {
        let live = bindings("select+start", "dpad_down");
        let mut edges = Edges::new(&live);
        let both = PAD_BACK | PAD_START;
        assert!(edges.feed(both, false).gamepad_pressed, "the press");
        assert!(!edges.feed(both, false).gamepad_pressed, "still held");
        assert!(!edges.feed(0, false).gamepad_pressed, "released");
        assert!(edges.feed(both, false).gamepad_pressed, "pressed again");
    }

    /// The radial is a level, with its transitions flagged.
    #[test]
    fn the_radial_reports_a_level_and_flags_only_the_transitions() {
        let live = bindings("select+start", "dpad_down");
        let mut edges = Edges::new(&live);

        let sample = edges.feed(PAD_DPAD_DOWN, false);
        assert!(sample.radial_held);
        assert!(sample.radial_changed, "the hold started");
        let sample = edges.feed(PAD_DPAD_DOWN, false);
        assert!(sample.radial_held, "STILL held -- not a one-shot");
        assert!(!sample.radial_changed);
        let sample = edges.feed(0, false);
        assert!(!sample.radial_held);
        assert!(sample.radial_changed, "the hold ended");
    }

    /// Saving the config while holding the chord it binds does not fire.
    #[test]
    fn rebinding_onto_an_already_held_chord_does_not_fire() {
        let mut edges = Edges::new(&bindings("a", "dpad_down"));
        assert!(edges.feed(PAD_A, false).gamepad_pressed);

        let both = PAD_BACK | PAD_START;
        assert!(edges.rebind(&bindings("select+start", "dpad_down"), both));
        assert!(!edges.feed(both, false).gamepad_pressed, "an ongoing hold");
        assert!(!edges.feed(0, false).gamepad_pressed, "released");
        assert!(
            edges.feed(both, false).gamepad_pressed,
            "the first real press"
        );
    }

    /// Same for the radial.
    #[test]
    fn rebinding_the_radial_onto_a_held_chord_is_not_a_transition() {
        let mut edges = Edges::new(&bindings("select+start", "a"));
        edges.feed(PAD_DPAD_DOWN, false);
        assert!(edges.rebind(&bindings("select+start", "dpad_down"), PAD_DPAD_DOWN));
        let sample = edges.feed(PAD_DPAD_DOWN, false);
        assert!(sample.radial_held);
        assert!(!sample.radial_changed, "already held when it was bound");
    }

    /// A pad rebind leaves the keyboard latch alone.
    #[test]
    fn a_pad_rebind_leaves_the_keyboard_latch_alone() {
        let mut edges = Edges::new(&bindings("a", "dpad_down"));
        *edges.keyboard_latch() = true;
        assert!(edges.rebind(&bindings("select+start", "dpad_down"), 0));
        assert!(
            edges.keyboard_was_down(),
            "the keyboard binding did not move, so its latch must not have been touched"
        );

        // Moving the keyboard binding clears it.
        let mut moved = bindings("select+start", "dpad_down");
        moved.keyboard = Some(er_hotkey_config::keys::parse_chord("F9").expect("F9"));
        assert!(edges.rebind(&moved, 0));
        assert!(!edges.keyboard_was_down());
    }

    /// Rebinding onto the same bindings is not a move.
    #[test]
    fn rebinding_onto_the_same_bindings_is_not_a_move() {
        let live = bindings("select+start", "dpad_down");
        let mut edges = Edges::new(&live);
        let both = PAD_BACK | PAD_START;
        assert!(edges.feed(both, false).gamepad_pressed);
        assert!(!edges.rebind(&live, both));
        assert!(!edges.feed(both, false).gamepad_pressed, "the same hold");
    }

    /// An unbound device never fires, and does not stop the other one working.
    #[test]
    fn an_unbound_pad_never_fires_but_the_keyboard_still_does() {
        let live = LiveBindings {
            enabled: true,
            keyboard: None,
            gamepad: PadChord::default(),
            radial: PadChord::default(),
        };
        let mut edges = Edges::new(&live);
        let sample = edges.feed(0xffff, false);
        assert!(!sample.gamepad_pressed);
        assert!(!sample.radial_held);
        assert!(edges.feed(0, true).keyboard_pressed);
    }

    /// A press on both devices in one poll is one intent, and the log line names one source.
    #[test]
    fn a_simultaneous_press_reports_a_single_source() {
        let mut edges = Edges::new(&bindings("select+start", "dpad_down"));
        let sample = edges.feed(PAD_BACK | PAD_START, true);
        assert!(sample.keyboard_pressed && sample.gamepad_pressed);
        assert_eq!(sample.possess_source(), Some("keyboard"));
        assert_eq!(InputSample::default().possess_source(), None);
        assert_eq!(
            InputSample {
                gamepad_pressed: true,
                ..InputSample::default()
            }
            .possess_source(),
            Some("gamepad")
        );
    }

    /// Off the game, both device reads are inert rather than absent.
    #[cfg(not(windows))]
    #[test]
    fn the_device_reads_are_inert_on_the_host() {
        assert_eq!(read_pad_buttons(), 0);
        let mut latch = false;
        assert!(!keyboard_edge(
            er_hotkey_config::keys::parse_chord("F9").expect("F9"),
            &mut latch
        ));
    }
}
