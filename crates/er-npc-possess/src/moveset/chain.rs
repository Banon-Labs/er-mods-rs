//! Cancel discipline: when a press may leave the animation that is already playing.
//!
//! # The request path has none
//!
//! Firing is a write to `CSChrEventModule+0x18 requestAnimationId`, and
//! `CS::CSChrEventModule::Update` (1.16.2 `0x14043a580`) gates it on five things, none of which is
//! the current animation:
//!
//! * `!CS::ChrIns::IsDead`;
//! * `componentContainer->actionFlag->actionAnimationFlags` bit 12 clear -- and that bit has three
//!   `or dword [rax+0x10], 0x1000` sites in the whole image, two of them inside `SetTextScale` /
//!   `SetFontSize` (debug text, a different structure at the same offset) and the third inside
//!   `HksAct` (1.16.2 `0x14040cbd0`), the Lua action-script host. It is script-driven state, not
//!   a per-swing marker;
//! * `!CS::CSChrThrowModule::IsInTrow`;
//! * 1.16.2 `FUN_14043acc0`, which is not a cancel check at all -- its whole body compares the
//!   requested id against `PlayerCommonParam::animeID_MaterialItemPick`, `animeID_DropItemPick`,
//!   `animeID_SleepCollectorItemPick` and two `GameSystemCommonParam` treasure pickup ids, and
//!   defers those five to `actionFlag->field_0x28` instead of playing them;
//! * `field_0x70 == 0`.
//!
//! Everything else goes to 1.16.2 `FUN_140c14400`, which formats `W_Event%04d` for the behaviour
//! graph, and the graph accepts it mid-swing. The rule has to live here.
//!
//! # The engine's own window
//!
//! TAE event type 0 (`ChrActionFlag`) with `FlagType` 86 sets bit 5 of
//! `CSChrActionRequestModule::taeCancels`, `CS::ChrIns::PreBehaviorSafe` clears it every frame, and
//! `CS::CSAiFunc::IsEnableCancelAttack` reads it to let a creature's AI chain out of a swing.
//! [`crate::possess::game::Chr::attack_cancel_allowed`] reads it with the same two tests (byte proof
//! in [`crate::possess::layout::chr_action_request_module`]).
//!
//! # The offline window: fallback and report
//!
//! The table carries the same event's start as [`crate::moveset::table::Move::chain_from_cs`],
//! compared against `CSChrTimeActModule::animQueue[readIdx].localTime`. It answers when the module
//! chain does not read, and lets `er-npc-possess.derived.toml` say per move whether a window
//! exists. A move with no window from either source is [`Availability::Committed`], waited out.
//!
//! Two bounds, from the 2026-09-02 run (a possessed c4604 held every press for five and a half
//! minutes):
//!
//! * `readIdx == writeIdx` means nothing was driven and the entry is a leftover;
//!   `Chr::current_anim_frame` answers `None`, which is [`Availability::Idle`].
//! * The clip's own `animLength` is checked first, so nothing holds a press past one clip.
//!
//! [`Source`] names which branch answered. The fallback carries the window's start, not its end,
//! so it treats the rest of the clip as chainable; measured on c4500, most windows run to within a
//! frame or two of the clip's end.
//!
//! # Coverage
//!
//! 5,086 of the 6,921 shipped moves carry a window: 4,576 of the 4,669 attacks (98.0%) against
//! 510 of the 2,252 movement moves (FlagType 86 is the attack-cancel flag).
//!
//! # One frame late
//!
//! The possession ticks in `CSTaskGroupIndex::FrameBegin`, before `PreBehaviorSafe` clears and the
//! TimeAct events re-set the bits, so every value read is the previous frame's (16 ms on a median
//! window of 800 ms).

// Pure state machine, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::moveset::dispatch::Input;

/// What the creature says it is doing this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Playing {
    /// `animQueue[readIdx].animId`.
    pub(crate) animation: i32,
    /// `animQueue[readIdx].localTime`, seconds into the clip; `None` when it did not read.
    pub(crate) elapsed_s: Option<f32>,
    /// `animQueue[readIdx].animLength`; nothing holds a press past it.
    pub(crate) length_s: Option<f32>,
    /// Is the animation one of this creature's shipped moves? Not an id threshold: raw TimeAct
    /// ids are per-creature and often five or seven digits (a possessed Battlemage idles in 43000
    /// and spawns through 3009000/3009500).
    pub(crate) is_known_move: bool,
    /// `CSChrActionRequestModule::taeCancels`, through the engine's own predicate; `None` is "did
    /// not read".
    pub(crate) cancel_allowed: Option<bool>,
}

/// May a press be honoured right now?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Availability {
    /// Nothing is playing that a press could cancel -- idle, locomotion, a turn.
    Idle,
    /// An attack is playing and has already done its work. A follow-up here is a chain.
    Chainable,
    /// An attack is playing and leaving it now would cancel a hit that has not landed.
    Committed,
}

impl Availability {
    /// Everything except [`Self::Committed`] lets a press through.
    pub(crate) const fn accepts_a_press(self) -> bool {
        !matches!(self, Self::Committed)
    }
}

/// Which source decided, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// The TimeAct queue held nothing driven this frame: the creature is animating nothing.
    NotAnimating,
    /// A fresh entry the shipped table does not know: an idle loop, locomotion, a hit reaction.
    NotOurMove,
    /// The playhead is at or past the clip's own length.
    ClipFinished,
    /// `CSChrActionRequestModule::taeCancels` answered.
    Engine,
    /// The engine did not answer; the shipped table's offline window did.
    Table,
    /// Neither answered: committed until the clip ends.
    Unmeasured,
}

impl Source {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::NotAnimating => "not-animating",
            Self::NotOurMove => "not-our-move",
            Self::ClipFinished => "clip-finished",
            Self::Engine => "engine-taecancels",
            Self::Table => "table-window",
            Self::Unmeasured => "unmeasured",
        }
    }
}

/// What the resolver decided and who decided it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) availability: Availability,
    pub(crate) source: Source,
}

/// Resolve what the creature will accept, from what the engine says and what the table measured.
///
/// The engine wins when it answers (it evaluates live the event the table read offline); the table
/// answers otherwise. `chain_from_s` is where the playing move's window opens, `None` if unmeasured.
///
/// `None` for `playing` fails open to [`Availability::Idle`]: buffering behind a reading that never
/// arrives would leave the buttons dead, and a stuck creature is [`crate::moveset::watchdog`]'s job.
pub(crate) fn resolve(playing: Option<Playing>, chain_from_s: Option<f32>) -> Reading {
    let read = |availability, source| Reading {
        availability,
        source,
    };
    let Some(playing) = playing else {
        return read(Availability::Idle, Source::NotAnimating);
    };
    if !playing.is_known_move {
        return read(Availability::Idle, Source::NotOurMove);
    }
    // The clip's own length bounds every `Committed` answer below.
    if let (Some(elapsed), Some(length)) = (playing.elapsed_s, playing.length_s)
        && elapsed.is_finite()
        && elapsed >= length
    {
        return read(Availability::Chainable, Source::ClipFinished);
    }
    if let Some(allowed) = playing.cancel_allowed {
        return read(
            if allowed {
                Availability::Chainable
            } else {
                Availability::Committed
            },
            Source::Engine,
        );
    }
    match (chain_from_s, playing.elapsed_s) {
        // Inclusive, like the combo window.
        (Some(from), Some(elapsed)) if elapsed.is_finite() && elapsed >= from => {
            read(Availability::Chainable, Source::Table)
        }
        (Some(_), Some(_)) => read(Availability::Committed, Source::Table),
        _ => read(Availability::Committed, Source::Unmeasured),
    }
}

/// What happened to a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Held {
    /// Nothing was waiting; this press is now.
    Queued,
    /// A press was already waiting and this one took its place.
    Replaced,
}

/// What the frame owes the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Release {
    Nothing,
    /// The buffered press may fire now.
    Fire(Input),
    /// The buffered press waited too long and is gone.
    Expired(Input),
}

/// One buffered press: a new press replaces it, and it is dropped `window_ms` after it landed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Buffer {
    held: Option<(Input, u64)>,
    window_ms: u32,
}

impl Buffer {
    pub(crate) const fn new(window_ms: u32) -> Self {
        Self {
            held: None,
            window_ms,
        }
    }

    pub(crate) const fn is_holding(&self) -> bool {
        self.held.is_some()
    }

    /// Take a press that cannot be honoured yet.
    pub(crate) const fn hold(&mut self, input: Input, now_ms: u64) -> Held {
        let outcome = if self.held.is_some() {
            Held::Replaced
        } else {
            Held::Queued
        };
        self.held = Some((input, now_ms));
        outcome
    }

    /// One frame. Expiry is checked before availability.
    pub(crate) fn release(&mut self, now_ms: u64, availability: Availability) -> Release {
        let Some((input, pressed_ms)) = self.held else {
            return Release::Nothing;
        };
        if now_ms.saturating_sub(pressed_ms) > u64::from(self.window_ms) {
            self.held = None;
            return Release::Expired(input);
        }
        if availability.accepts_a_press() {
            self.held = None;
            return Release::Fire(input);
        }
        Release::Nothing
    }

    /// Drop whatever is waiting, without firing it.
    pub(crate) const fn forget(&mut self) {
        self.held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A creature whose `taeCancels` did not read, with a clip too long for the length bound.
    const fn playing(animation: i32, elapsed_s: f32) -> Option<Playing> {
        Some(Playing {
            animation,
            elapsed_s: Some(elapsed_s),
            length_s: Some(9_999.0),
            is_known_move: animation >= 3000,
            cancel_allowed: None,
        })
    }

    /// A creature the engine answered for.
    const fn asked(animation: i32, elapsed_s: f32, allowed: bool) -> Option<Playing> {
        Some(Playing {
            animation,
            elapsed_s: Some(elapsed_s),
            length_s: Some(9_999.0),
            is_known_move: animation >= 3000,
            cancel_allowed: Some(allowed),
        })
    }

    #[test]
    fn the_engines_own_answer_beats_the_offline_window_in_both_directions() {
        // Table says "not yet" (0.4 of 0.5), engine says open.
        assert_eq!(
            resolve(asked(3000, 0.4, true), Some(0.5)).availability,
            Availability::Chainable
        );
        // ...and the other way. Table says open, engine says no.
        assert_eq!(
            resolve(asked(3000, 5.0, true), None).availability,
            Availability::Chainable
        );
        assert_eq!(
            resolve(asked(3000, 5.0, false), Some(0.5)).availability,
            Availability::Committed
        );
    }

    #[test]
    fn the_engine_cannot_make_a_neutral_animation_cancellable_because_there_is_nothing_to_cancel() {
        assert_eq!(
            resolve(asked(0, 0.0, true), None).availability,
            Availability::Idle
        );
    }

    #[test]
    fn a_neutral_animation_is_idle_however_the_window_reads() {
        // Below the attack band: idle, locomotion or a turn. Nothing to cancel.
        assert_eq!(
            resolve(playing(2999, 0.0), Some(9.0)).availability,
            Availability::Idle
        );
        assert_eq!(
            resolve(playing(0, 0.0), None).availability,
            Availability::Idle
        );
    }

    #[test]
    fn an_attack_is_committed_until_its_window_opens_and_chainable_after() {
        assert_eq!(
            resolve(playing(3000, 0.4), Some(0.5)).availability,
            Availability::Committed
        );
        assert_eq!(
            resolve(playing(3000, 0.5), Some(0.5)).availability,
            Availability::Chainable,
            "the window is inclusive on the frame it opens"
        );
        assert_eq!(
            resolve(playing(3000, 5.0), Some(0.5)).availability,
            Availability::Chainable
        );
    }

    #[test]
    fn a_move_with_no_measured_window_stays_committed_for_its_whole_length() {
        assert_eq!(
            resolve(playing(3000, 0.0), None).availability,
            Availability::Committed
        );
        assert_eq!(
            resolve(playing(3000, 600.0), None).availability,
            Availability::Committed
        );
    }

    #[test]
    fn an_unreadable_clock_fails_open_rather_than_deadening_every_button() {
        assert_eq!(resolve(None, Some(0.5)).availability, Availability::Idle);
        // The id read but the time did not: committed.
        assert_eq!(
            resolve(
                Some(Playing {
                    animation: 3000,
                    elapsed_s: None,
                    length_s: None,
                    is_known_move: true,
                    cancel_allowed: None,
                }),
                Some(0.5)
            )
            .availability,
            Availability::Committed
        );
    }

    #[test]
    fn a_nan_clock_is_treated_as_unmeasured() {
        assert_eq!(
            resolve(playing(3000, f32::NAN), Some(0.5)).availability,
            Availability::Committed
        );
        assert_eq!(
            resolve(playing(3000, f32::INFINITY), Some(0.5)).availability,
            Availability::Committed
        );
    }

    /// A creature animating nothing (or whose module did not read) resolves `Idle`.
    #[test]
    fn a_creature_animating_nothing_is_idle_and_says_which_of_the_two_reasons_it_was() {
        let reading = resolve(None, Some(0.5));
        assert_eq!(reading.availability, Availability::Idle);
        assert_eq!(reading.source, Source::NotAnimating);
    }

    /// Nothing holds a press past the end of the clip.
    #[test]
    fn nothing_can_hold_a_press_past_the_end_of_the_clip_it_is_protecting() {
        let past_the_end = |cancel_allowed| {
            Some(Playing {
                animation: 3000,
                elapsed_s: Some(4.0),
                length_s: Some(3.5),
                is_known_move: true,
                cancel_allowed,
            })
        };
        for cancel_allowed in [None, Some(false)] {
            let reading = resolve(past_the_end(cancel_allowed), None);
            assert_eq!(
                reading.availability,
                Availability::Chainable,
                "cancel_allowed={cancel_allowed:?}"
            );
            assert_eq!(reading.source, Source::ClipFinished);
        }
        // ...and inside the clip the same unmeasured creature is still protected.
        let inside = Some(Playing {
            animation: 3000,
            elapsed_s: Some(1.0),
            length_s: Some(3.5),
            is_known_move: true,
            cancel_allowed: None,
        });
        let reading = resolve(inside, None);
        assert_eq!(reading.availability, Availability::Committed);
        assert_eq!(reading.source, Source::Unmeasured);
    }

    /// Every branch names itself.
    #[test]
    fn every_branch_reports_the_source_that_decided_it() {
        assert_eq!(resolve(None, None).source, Source::NotAnimating);
        assert_eq!(resolve(playing(0, 0.0), None).source, Source::NotOurMove);
        assert_eq!(resolve(asked(3000, 0.1, true), None).source, Source::Engine);
        assert_eq!(resolve(playing(3000, 1.0), Some(0.5)).source, Source::Table);
        assert_eq!(resolve(playing(3000, 1.0), None).source, Source::Unmeasured);
    }

    #[test]
    fn a_press_that_cannot_be_honoured_waits_and_fires_when_the_animation_lets_go() {
        let mut buffer = Buffer::new(1000);
        assert_eq!(buffer.hold(Input::R1, 0), Held::Queued);
        assert_eq!(
            buffer.release(100, Availability::Committed),
            Release::Nothing,
            "still mid-swing"
        );
        assert_eq!(
            buffer.release(200, Availability::Chainable),
            Release::Fire(Input::R1)
        );
        assert_eq!(buffer.release(300, Availability::Idle), Release::Nothing);
        assert!(!buffer.is_holding());
    }

    #[test]
    fn the_animation_ending_releases_a_buffered_press_just_as_a_chain_window_does() {
        let mut buffer = Buffer::new(1000);
        buffer.hold(Input::R2, 0);
        assert_eq!(
            buffer.release(500, Availability::Idle),
            Release::Fire(Input::R2)
        );
    }

    #[test]
    fn mashing_six_times_leaves_one_press_waiting_and_not_six() {
        let mut buffer = Buffer::new(1000);
        assert_eq!(buffer.hold(Input::R1, 0), Held::Queued);
        for step in 1..6 {
            assert_eq!(buffer.hold(Input::R2, step * 10), Held::Replaced);
        }
        assert_eq!(
            buffer.release(100, Availability::Idle),
            Release::Fire(Input::R2),
            "the last press is the one that survives"
        );
        assert_eq!(buffer.release(110, Availability::Idle), Release::Nothing);
    }

    #[test]
    fn a_press_nobody_came_back_for_expires_instead_of_arriving_late() {
        let mut buffer = Buffer::new(1000);
        buffer.hold(Input::L1, 0);
        assert_eq!(
            buffer.release(1000, Availability::Committed),
            Release::Nothing,
            "the window is inclusive"
        );
        assert_eq!(
            buffer.release(1001, Availability::Committed),
            Release::Expired(Input::L1)
        );
        assert!(!buffer.is_holding());
    }

    #[test]
    fn expiry_beats_a_window_that_opens_on_the_same_frame() {
        let mut buffer = Buffer::new(100);
        buffer.hold(Input::L2, 0);
        assert_eq!(
            buffer.release(5_000, Availability::Idle),
            Release::Expired(Input::L2),
            "a ten-second clip must not deliver every press ever made during it"
        );
    }

    #[test]
    fn forgetting_drops_the_press_without_firing_it() {
        let mut buffer = Buffer::new(1000);
        buffer.hold(Input::R1, 0);
        buffer.forget();
        assert_eq!(buffer.release(10, Availability::Idle), Release::Nothing);
    }
}
