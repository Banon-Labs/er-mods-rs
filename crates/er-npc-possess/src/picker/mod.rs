//! The picker: an on-screen list of the 408 creatures the moveset table covers, by name, driven
//! by the keyboard, staging what the `chr_id` key in `er-npc-possess.toml` would stage.
//!
//! # Not on the game's `05_010_ProfileSelect` list
//!
//! 1. `er-quickload` detours its list builder (2.7.2.0 `0x876a30`), row-populate (`0x876c80`),
//!    row-model build (`0x876760`), `MenuItemList::SetCursor` (`0x73cf10`) and pointer hit test
//!    (`0x737f90`) through a private `MhHook::new`, not the `er-hook` union, so a second claim
//!    silently overwrites a trampoline (measured 2026-08-23: `file_open_hits = 0` for a whole
//!    session).
//! 2. The ten-row list is `er_gfx::title_05_010::stats_panel`, a runtime edit `er-quickload`
//!    serves in place of `05_010_profileselect.gfx` (pinned length and FNV); one URL takes one
//!    substitute.
//! 3. It is reached from a cloned System>Quit row needing a live `PropertyEditDialog`, not from
//!    gameplay with a hotkey.
//!
//! It draws on `er_build_watermark_core::overlay_host`, the process's single imgui context
//! (shared with `er-invasion-path` and `er-net-effects`), hosting it or registering as a guest.
//! No game address, no prologue. [`model`] makes left/right jump between initials.
//!
//! # Limits
//!
//! * It does not take input away from the game: that needs the DirectInput `GetDeviceState`
//!   prologue other shells share (see `scripts/me3-dll-conflicts.toml`). Defaults are F10 plus the
//!   arrows, pad bindings empty; see [`crate::settings::PickerSettings`].
//! * Choosing writes `[target] mode = "chr_id"`, which searches characters already loaded
//!   (`possess::game` reports `no loaded enemy matches chr_id`), a smaller set than the list.
//! * The catalogue, navigation and staging are host-tested; the draw is not runtime-proven.
//!
//! Parts: [`catalog`] (the rows, built on first open), [`model`] (cursor, pure), [`render`] (the
//! imgui panel, Windows only), and this file (latches, open state, and the confirm seam).

// Pure apart from `render`, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

pub(crate) mod catalog;
pub(crate) mod model;
#[cfg(windows)]
pub(crate) mod render;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use er_hotkey_config::keys::Chord;
use er_hotkey_config::pad::PadChord;

use crate::log::possess_log;
use crate::picker::catalog::Creature;
use crate::picker::model::{Nav, PickerModel};
use crate::settings::PickerSettings;

/// Frames a direction must be held before it repeats (a third of a second at 60fps).
const REPEAT_DELAY_TICKS: u32 = 20;
/// Frames between repeats (20 rows a second at 60fps).
const REPEAT_INTERVAL_TICKS: u32 = 3;

/// One held/released input turned into presses, with auto-repeat, driven by caller ticks so it
/// tests without a clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RepeatLatch {
    held: bool,
    ticks_held: u32,
}

impl RepeatLatch {
    /// Advance one frame. Returns true on the frame the input should act -- once on the press,
    /// then every [`REPEAT_INTERVAL_TICKS`] after [`REPEAT_DELAY_TICKS`] of holding.
    pub(crate) const fn feed(&mut self, down: bool) -> bool {
        if !down {
            self.held = false;
            self.ticks_held = 0;
            return false;
        }
        if !self.held {
            self.held = true;
            self.ticks_held = 0;
            return true;
        }
        self.ticks_held += 1;
        if self.ticks_held < REPEAT_DELAY_TICKS {
            return false;
        }
        (self.ticks_held - REPEAT_DELAY_TICKS).is_multiple_of(REPEAT_INTERVAL_TICKS)
    }

    /// Re-seat the latch from the current input state without producing a press.
    ///
    /// Called when a binding moves under a held key, so it is not read as a fresh press (as
    /// `er_hotkey_config::pad::PadEdge` does for pad chords).
    pub(crate) const fn reseat(&mut self, down: bool) {
        self.held = down;
        self.ticks_held = 0;
    }
}

/// Every latch the picker owns. One per binding, so a rebind of one cannot disturb another.
#[derive(Clone, Copy, Debug, Default)]
struct Latches {
    toggle: RepeatLatch,
    up: RepeatLatch,
    down: RepeatLatch,
    prev_group: RepeatLatch,
    next_group: RepeatLatch,
}

/// The picker's whole state. `None` for the model means closed.
#[derive(Debug, Default)]
struct State {
    open: Option<PickerModel>,
    latches: Latches,
    /// The bindings the latches were seated against, so a rebind can be noticed.
    seated: Option<PickerSettings>,
    /// Rebuilt each frame while open and read by the render thread.
    view: Option<View>,
    /// Frames the list has been open with no navigation key having fired, and whether the
    /// resulting complaint has already been made. See [`DEAD_NAV_TICKS`].
    idle_ticks: u32,
    warned_about_dead_nav: bool,
    /// Where the cursor was when the list last closed, for any reason. Process-lifetime only; a
    /// restart opens at whatever `[target]` names.
    last_cursor: Option<usize>,
}

/// How long an open list may go without a navigation press before it logs the bindings in force
/// (once per opening): ten seconds at 60fps. A dead binding looks like the feature working; e.g.
/// `KP_8` is `VK_NUMPAD8`, which the numpad does not send with NumLock off.
const DEAD_NAV_TICKS: u32 = 600;

/// Lazily built, so a session that never presses the picker key allocates nothing.
static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Is the list up? A lock-free mirror of `State::open` for the render thread, which runs on every
/// `Present` once the overlay is installed.
static OPEN: AtomicBool = AtomicBool::new(false);

/// One row as the panel draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ViewRow {
    pub(crate) creature: Creature,
    pub(crate) selected: bool,
}

/// Everything the draw needs, published by the game thread once per frame while the picker is up,
/// as a snapshot so the renderer never sees a torn frame or blocks the game thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) rows: Vec<ViewRow>,
    /// 1-based position of the cursor in the whole catalogue, for the `12 / 408` readout.
    pub(crate) position: usize,
    pub(crate) total: usize,
    /// What a confirm would stage right now.
    pub(crate) selected: Option<Creature>,
}

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    // A poisoned lock means a previous tick panicked (already logged by `report_panics_to`).
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Is the list up? Read by the status line and by the confirm path.
pub(crate) fn is_open() -> bool {
    state().as_ref().is_some_and(|state| state.open.is_some())
}

/// The current frame's rows, for the renderer. `None` when the picker is closed. Check
/// [`is_drawing`] first, which needs no lock.
pub(crate) fn view() -> Option<View> {
    state().as_ref().and_then(|state| state.view.clone())
}

/// Lock-free "is there anything to draw". False negatives are impossible; a false positive can
/// last one frame after a close, and costs one lock that finds `None`.
pub(crate) fn is_drawing() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// One frame of the picker: sample its bindings, move the cursor, republish the view.
///
/// `pad_buttons` is the raw XInput `wButtons` word the caller already sampled this frame.
///
/// Call after the possess hotkey's edge is sampled: both read `GetAsyncKeyState`, whose low bit
/// ("pressed since the previous call on this thread") is cleared by whichever reads first.
///
/// Call unconditionally, folding the master switch into `settings.enabled`: a skipped frame leaves
/// the last snapshot on screen with no key able to close it.
///
/// Returns whether this frame opened the list, the cue to install the overlay outside this
/// module's lock (see [`crate::overlay::install_once`]).
#[must_use]
pub(crate) fn tick(settings: PickerSettings, pad_buttons: u16) -> bool {
    // Read before the lock, so no function holds two locks at once.
    let staged = crate::config::staged_chr_id();
    let possessing = crate::engine::snapshot().0 == crate::engine::PossessionState::Active;
    let mut guard = state();
    let state = guard.get_or_insert_with(State::default);
    let opened = drive(
        state,
        settings,
        pad_buttons,
        staged,
        possessing,
        crate::input::chord_held,
        possess_log,
    );
    // Set here, not in `drive`, so `drive` stays free of globals for the tests.
    OPEN.store(state.open.is_some(), Ordering::Relaxed);
    // Released before the caller installs: `install_once` can end in `Hudhook::apply()`, which
    // suspends every thread to write detours, and the render thread takes this mutex once live.
    drop(guard);
    opened
}

/// The whole of [`tick`] over a caller-owned state, with the keyboard reader and the log sink
/// injected. Returns whether this call opened the list.
///
/// Split out so tests drive a local [`State`] in parallel; the log sink is injected because
/// `possess_log` appends to a CWD-relative `er-npc-possess.log`.
fn drive(
    state: &mut State,
    settings: PickerSettings,
    pad_buttons: u16,
    staged_chr_id: Option<u32>,
    possessing: bool,
    keyboard_down: impl Fn(Chord) -> bool,
    log: impl Fn(std::fmt::Arguments<'_>),
) -> bool {
    let mut opened = false;
    let down = |chord: Option<Chord>, pad: PadChord| -> bool {
        chord.is_some_and(&keyboard_down) || pad_held(pad, pad_buttons)
    };
    let toggle = down(settings.toggle, settings.pad_toggle);
    let up = down(settings.up, settings.pad_up);
    let step_down = down(settings.down, settings.pad_down);
    let prev = down(settings.prev_group, settings.pad_prev_group);
    let next = down(settings.next_group, settings.pad_next_group);

    // A rebind (and the first tick) re-seats every latch from the live input and presses nothing,
    // so a held key is not read as a fresh press.
    if state.seated != Some(settings) {
        state.seated = Some(settings);
        state.latches.toggle.reseat(toggle);
        state.latches.up.reseat(up);
        state.latches.down.reseat(step_down);
        state.latches.prev_group.reseat(prev);
        state.latches.next_group.reseat(next);
        return false;
    }

    // The toggle does not repeat.
    let toggle_fired = state.latches.toggle.feed(toggle);
    let toggle_pressed = toggle_fired && !state.latches.toggle.repeating();
    let presses = [
        (state.latches.up.feed(up), Nav::Up),
        (state.latches.down.feed(step_down), Nav::Down),
        (state.latches.prev_group.feed(prev), Nav::PrevGroup),
        (state.latches.next_group.feed(next), Nav::NextGroup),
    ];

    if !settings.enabled {
        // The latches still advanced above.
        if close_remembering(state) {
            log(format_args!(
                "picker: disabled while the list was up; list closed"
            ));
        }
        state.view = None;
        return false;
    }

    // Closed while possessing: the possess hotkey confirms while the list is up and releases while
    // possessing, so the two states must be exclusive.
    if possessing {
        if close_remembering(state) {
            log(format_args!(
                "picker: a possession started; list closed so the possess hotkey means RELEASE \
                 again"
            ));
        }
        state.view = None;
        return false;
    }

    if toggle_pressed {
        if close_remembering(state) {
            state.view = None;
            log(format_args!("picker: closed without choosing"));
            return false;
        }
        let creatures = catalog::creatures();
        // The last cursor beats the staged id; clamped to the (generated) catalogue's length.
        let start = state
            .last_cursor
            .filter(|cursor| *cursor < creatures.len())
            .or_else(|| staged_chr_id.and_then(catalog::index_of))
            .unwrap_or(0);
        state.open = Some(PickerModel::at(start, creatures.len()));
        state.idle_ticks = 0;
        state.warned_about_dead_nav = false;
        opened = true;
        log(format_args!(
            "picker: opened at {} of {} creatures -- move with the [picker] keys, then press the \
             possess hotkey to choose",
            start + 1,
            creatures.len()
        ));
    }

    let Some(model) = state.open.as_mut() else {
        return opened;
    };
    let groups = catalog::groups();
    let mut moved = false;
    for (fired, nav) in presses {
        if fired {
            model.nav(groups, nav);
            moved = true;
        }
    }
    let snapshot = *model;
    state.view = Some(build_view(snapshot, settings.visible_rows as usize));

    // The dead-binding complaint. See `DEAD_NAV_TICKS`.
    if moved {
        state.idle_ticks = 0;
    } else {
        state.idle_ticks = state.idle_ticks.saturating_add(1);
        if state.idle_ticks >= DEAD_NAV_TICKS && !state.warned_about_dead_nav {
            state.warned_about_dead_nav = true;
            log(format_args!(
                "picker: the list has been open {DEAD_NAV_TICKS} frames and not one navigation \
                 key has fired. The bindings in force are up={} down={} prev_group={} \
                 next_group={} -- if those are not the keys you are pressing, edit [picker] in \
                 the config; if they are, note that a KP_* binding needs NumLock ON, because \
                 without it the numpad sends the arrow-key codes instead",
                chord_text(settings.up),
                chord_text(settings.down),
                chord_text(settings.prev_group),
                chord_text(settings.next_group),
            ));
        }
    }
    opened
}

/// A binding's name for a log line, or `(none)` when it is unbound.
fn chord_text(chord: Option<Chord>) -> String {
    chord.map_or_else(|| "(none)".to_owned(), er_hotkey_config::keys::chord_name)
}

/// Take the picker's answer, if it has one.
///
/// Called from the possess hotkey's edge: while the list is up, that key confirms. Safe because
/// [`drive`] keeps the list closed while possessing.
///
/// Returns the chosen creature and closes the list; `None` when the picker is not open.
pub(crate) fn take_confirm() -> Option<Creature> {
    let mut guard = state();
    let chosen = take_confirm_from(guard.as_mut()?);
    OPEN.store(false, Ordering::Relaxed);
    chosen
}

/// Close the list, remembering where the cursor was. Every close goes through here.
///
/// Returns whether anything was open.
fn close_remembering(state: &mut State) -> bool {
    match state.open.take() {
        Some(model) => {
            state.last_cursor = Some(model.cursor());
            true
        }
        None => false,
    }
}

fn take_confirm_from(state: &mut State) -> Option<Creature> {
    let model = state.open.take()?;
    state.last_cursor = Some(model.cursor());
    state.view = None;
    let chosen = catalog::creatures().get(model.cursor()).copied();
    if chosen.is_none() {
        possess_log(format_args!(
            "picker: confirmed with an empty catalogue; nothing staged"
        ));
    }
    chosen
}

/// Build one frame's rows out of the cursor.
fn build_view(model: PickerModel, visible_rows: usize) -> View {
    let creatures = catalog::creatures();
    let window = model.window(creatures.len(), visible_rows);
    let cursor = model.cursor();
    View {
        rows: creatures[window.top..window.top + window.count]
            .iter()
            .enumerate()
            .map(|(offset, creature)| ViewRow {
                creature: *creature,
                selected: window.top + offset == cursor,
            })
            .collect(),
        position: if creatures.is_empty() { 0 } else { cursor + 1 },
        total: creatures.len(),
        selected: creatures.get(cursor).copied(),
    }
}

/// Is every button of `chord` down in this frame's `wButtons`? An empty chord is unbound and is
/// never held, which is what makes `PadChord::default()` a usable "no binding".
const fn pad_held(chord: PadChord, buttons: u16) -> bool {
    chord.0 != 0 && buttons & chord.0 == chord.0
}

impl RepeatLatch {
    /// True once the latch has begun auto-repeating, so a binding that must not repeat can say so.
    const fn repeating(self) -> bool {
        self.held && self.ticks_held >= REPEAT_DELAY_TICKS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_latch_fires_once_on_the_press_and_not_again_while_merely_held() {
        let mut latch = RepeatLatch::default();
        assert!(latch.feed(true), "the press itself");
        for tick in 0..REPEAT_DELAY_TICKS - 1 {
            assert!(!latch.feed(true), "still inside the delay at tick {tick}");
        }
    }

    #[test]
    fn a_held_latch_repeats_on_the_interval_after_the_delay() {
        let mut latch = RepeatLatch::default();
        assert!(latch.feed(true));
        let mut fired = 0;
        for _ in 0..REPEAT_DELAY_TICKS + REPEAT_INTERVAL_TICKS * 10 {
            if latch.feed(true) {
                fired += 1;
            }
        }
        assert!(fired >= 10, "{fired} repeats");
        assert!(
            fired <= 12,
            "{fired} repeats is faster than the declared interval"
        );
    }

    #[test]
    fn releasing_a_latch_re_arms_it() {
        let mut latch = RepeatLatch::default();
        assert!(latch.feed(true));
        assert!(!latch.feed(false));
        assert!(latch.feed(true), "a second press fires again");
    }

    /// The phantom press a rebind under a held key would otherwise produce.
    #[test]
    fn re_seating_under_a_held_key_produces_no_press() {
        let mut latch = RepeatLatch::default();
        latch.reseat(true);
        assert!(!latch.feed(true), "already held; not a new press");
        assert!(!latch.feed(false));
        assert!(
            latch.feed(true),
            "and a real press after a release still fires"
        );
    }

    #[test]
    fn a_pad_chord_needs_every_button_and_an_empty_one_is_never_held() {
        assert!(pad_held(PadChord(0x0021), 0x0021));
        assert!(pad_held(PadChord(0x0021), 0x00ff), "extra buttons are fine");
        assert!(
            !pad_held(PadChord(0x0021), 0x0020),
            "one of two is not held"
        );
        assert!(!pad_held(PadChord(0), 0xffff), "unbound is never held");
        assert!(!pad_held(PadChord(0), 0));
    }

    /// The view's rows are the catalogue's own values.
    #[test]
    fn the_view_window_carries_the_catalogue_rows_it_names() {
        let creatures = catalog::creatures();
        let model = PickerModel::at(200, creatures.len());
        let view = build_view(model, 15);
        assert_eq!(view.rows.len(), 15);
        assert_eq!(view.total, creatures.len());
        assert_eq!(view.position, 201);
        let selected = view.rows.iter().filter(|row| row.selected).count();
        assert_eq!(selected, 1, "exactly one row is highlighted");
        let highlighted = view.rows.iter().find(|row| row.selected).unwrap();
        assert_eq!(highlighted.creature, creatures[200]);
        assert_eq!(view.selected, Some(creatures[200]));
    }

    #[test]
    fn the_view_shows_the_whole_catalogue_when_it_is_shorter_than_the_viewport() {
        let view = build_view(PickerModel::at(0, 3), 5000);
        assert_eq!(view.rows.len(), catalog::creatures().len());
    }

    /// A local rig, so tests never touch the process-wide `STATE`.
    struct Rig {
        state: State,
        settings: PickerSettings,
        /// Injected: reading the real config would write `er-npc-possess.toml` into the CWD.
        staged: Option<u32>,
        possessing: bool,
        /// Whether the last tick opened the list.
        opened: bool,
        log: std::cell::RefCell<Vec<String>>,
    }

    impl Rig {
        fn new() -> Self {
            let mut rig = Self {
                state: State::default(),
                settings: PickerSettings::default(),
                staged: None,
                possessing: false,
                opened: false,
                log: std::cell::RefCell::new(Vec::new()),
            };
            // Seat the latches. The first tick after a (re)bind is deliberately inert.
            rig.tick(None);
            rig
        }

        /// One frame with `held` down and nothing else.
        fn tick(&mut self, held: Option<Chord>) {
            self.opened = drive(
                &mut self.state,
                self.settings,
                0,
                self.staged,
                self.possessing,
                |chord| held == Some(chord),
                |args| self.log.borrow_mut().push(args.to_string()),
            );
        }

        /// A press and its release, which is what a real tap is.
        fn tap(&mut self, chord: Option<Chord>) {
            self.tick(chord);
            self.tick(None);
        }

        fn toggle(&self) -> Option<Chord> {
            self.settings.toggle
        }

        fn is_open(&self) -> bool {
            self.state.open.is_some()
        }

        fn view(&self) -> Option<&View> {
            self.state.view.as_ref()
        }
    }

    /// Toggle opens, `down` moves one row, toggle closes.
    #[test]
    fn the_tick_opens_navigates_and_closes_without_a_game() {
        let mut rig = Rig::new();
        assert!(!rig.is_open(), "a bare tick opens nothing");
        let down = rig.settings.down.expect("the shipped down default parses");

        rig.tick(rig.toggle());
        assert!(rig.is_open(), "the toggle press opened it");
        let first = rig.view().expect("open means a view").position;

        rig.tick(None);
        rig.tick(Some(down));
        let second = rig.view().expect("still open").position;
        assert_eq!(second, first + 1, "one press moved one row");

        rig.tick(None);
        rig.tick(rig.toggle());
        assert!(!rig.is_open(), "the second toggle press closed it");
        assert!(rig.view().is_none());
    }

    /// Four presses of `next_group` land on four different initials.
    #[test]
    fn the_group_key_walks_initials_through_the_tick() {
        let mut rig = Rig::new();
        rig.tap(rig.toggle());
        let next = rig
            .settings
            .next_group
            .expect("the shipped next_group default parses");
        let mut initials = Vec::new();
        for _ in 0..4 {
            let creature = rig.view().and_then(|view| view.selected).expect("selected");
            initials.push(creature.group());
            rig.tap(Some(next));
        }
        initials.dedup();
        assert_eq!(initials.len(), 4, "each press moved to a new initial");
    }

    #[test]
    fn confirming_hands_back_the_highlighted_creature_and_closes_the_list() {
        let mut rig = Rig::new();
        assert_eq!(
            take_confirm_from(&mut rig.state),
            None,
            "closed: the possess key still possesses"
        );

        rig.tap(rig.toggle());
        assert!(rig.is_open());
        let showing = rig
            .view()
            .and_then(|view| view.selected)
            .expect("a selection");
        let confirmed = take_confirm_from(&mut rig.state).expect("open: the possess key confirms");
        assert_eq!(confirmed, showing);
        assert!(!rig.is_open(), "confirming closes the list");
        assert!(rig.view().is_none());
    }

    /// The master switch closes a list that is already up.
    #[test]
    fn disabling_the_picker_closes_an_open_list() {
        let mut rig = Rig::new();
        rig.tap(rig.toggle());
        assert!(rig.is_open());

        rig.settings.enabled = false;
        rig.tick(None); // re-seats under the new settings
        rig.tick(None);
        assert!(!rig.is_open());
        assert!(rig.view().is_none());
    }

    /// Holding the toggle does not flap the list.
    #[test]
    fn holding_the_toggle_opens_the_list_once_and_leaves_it_open() {
        let mut rig = Rig::new();
        let toggle = rig.toggle();
        for _ in 0..REPEAT_DELAY_TICKS + REPEAT_INTERVAL_TICKS * 20 {
            rig.tick(toggle);
        }
        assert!(rig.is_open(), "still open after a long hold");
    }

    /// The first open lands on whatever is staged.
    #[test]
    fn the_list_opens_on_whatever_is_already_staged() {
        let mut rig = Rig::new();
        rig.staged = Some(4630);
        rig.tap(rig.toggle());
        let selected = rig.view().and_then(|view| view.selected).expect("selected");
        assert_eq!(selected.chr_id, 4630);
        assert_eq!(selected.name, "Runebear");
    }

    /// ...and a staged id the catalogue lacks (`[target] chr_id` takes any integer) opens at the top.
    #[test]
    fn a_staged_id_the_catalogue_does_not_have_opens_at_the_top() {
        let mut rig = Rig::new();
        rig.staged = Some(999_999);
        rig.tap(rig.toggle());
        assert!(rig.is_open());
        assert_eq!(rig.view().expect("a view").position, 1);
    }

    /// No list while possessing, so the possess hotkey is confirm or release, never both.
    #[test]
    fn a_possession_closes_the_list_and_refuses_to_open_a_new_one() {
        let mut rig = Rig::new();
        rig.tap(rig.toggle());
        assert!(rig.is_open());

        rig.possessing = true;
        rig.tick(None);
        assert!(
            !rig.is_open(),
            "the list closed when the possession started"
        );
        assert!(rig.view().is_none());

        rig.tap(rig.toggle());
        assert!(
            !rig.is_open(),
            "and it will not open again while possessing"
        );

        rig.possessing = false;
        rig.tap(rig.toggle());
        assert!(rig.is_open(), "releasing gives the list back");
    }

    /// A binding that never fires is logged once, naming NumLock.
    #[test]
    fn an_open_list_that_never_moves_says_so_once() {
        let mut rig = Rig::new();
        rig.tap(rig.toggle());
        assert!(rig.is_open());
        rig.log.borrow_mut().clear();

        for _ in 0..DEAD_NAV_TICKS + 500 {
            rig.tick(None);
        }
        let complaints = rig
            .log
            .borrow()
            .iter()
            .filter(|line| line.contains("not one navigation key has fired"))
            .count();
        assert_eq!(complaints, 1, "once per opening, not once per frame");
        assert!(
            rig.log.borrow().iter().any(|line| line.contains("NumLock")),
            "the complaint has to name the cause a player can act on"
        );
    }

    /// ...and a list that is being driven never complains.
    #[test]
    fn a_list_being_navigated_never_complains() {
        let mut rig = Rig::new();
        rig.tap(rig.toggle());
        let down = rig.settings.down.expect("default down parses");
        rig.log.borrow_mut().clear();
        for _ in 0..DEAD_NAV_TICKS + 200 {
            rig.tap(Some(down));
        }
        assert!(
            !rig.log
                .borrow()
                .iter()
                .any(|line| line.contains("not one navigation key has fired"))
        );
    }

    /// The caller installs the overlay off this signal, so it has to be true exactly once.
    #[test]
    fn only_the_frame_that_opens_the_list_reports_opening_it() {
        let mut rig = Rig::new();
        assert!(!rig.opened, "a bare tick opens nothing");
        rig.tick(rig.toggle());
        assert!(rig.opened, "this frame opened it");
        rig.tick(None);
        assert!(!rig.opened, "and no later frame claims to have");
        assert!(rig.is_open());
    }

    /// Every close remembers the cursor, and a close with nothing open changes nothing.
    #[test]
    fn closing_the_list_remembers_where_the_cursor_was() {
        let mut state = State::default();
        assert!(!close_remembering(&mut state), "nothing was open");
        assert_eq!(state.last_cursor, None, "a no-op close invents no position");

        state.open = Some(PickerModel::at(37, 408));
        assert!(close_remembering(&mut state));
        assert_eq!(state.last_cursor, Some(37));
        assert!(state.open.is_none(), "and it really did close");

        assert!(!close_remembering(&mut state));
        assert_eq!(state.last_cursor, Some(37));
    }

    /// Confirming is a close too.
    #[test]
    fn confirming_also_remembers_the_position() {
        let mut state = State {
            open: Some(PickerModel::at(12, 408)),
            ..Default::default()
        };
        let _ = take_confirm_from(&mut state);
        assert_eq!(state.last_cursor, Some(12));
    }

    /// With no toggle bound, nothing opens the picker.
    #[test]
    fn an_unbound_toggle_cannot_open_the_list() {
        let mut rig = Rig::new();
        rig.settings.toggle = None;
        rig.settings.pad_toggle = PadChord::default();
        rig.tick(None);
        for _ in 0..10 {
            rig.tick(rig.settings.down);
        }
        assert!(!rig.is_open());
    }
}
