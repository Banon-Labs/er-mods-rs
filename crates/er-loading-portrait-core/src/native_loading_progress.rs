//! Is the game's own loading screen still making progress, or is it frozen?
//!
//! Is the game's own loading screen still making progress, or frozen? Pure functions over the
//! Gauge_3 samples [`crate::dlstring_lookat_math::sample_loading_screen_bar`] takes each tick, so
//! the cover's composite cap can tell a frozen load (gauge stopped) from a slow one (gauge still
//! advancing) instead of reading a clock.
//!
//! Run br-20260831-160354-2513: the own-menu epoch's 20 s cap fired 501 ms before the native
//! screen's own finish, while the gauge was advancing (19/500 -> 435/500 -> 500/500).
//!
//! `BOOT_VIEW_NATIVE_LOADING_QUIET_HOLD_MS` (900 ms) is left alone: `CS::LoadingScreen::Update`
//! ticks while the screen loads, and fading over it is the vanilla flash-through. A stuck gauge
//! sets [`CapDecision::bar_stalled`] and the cap fires as before.

/// The native Gauge_3 frame must be frozen this long before an expired composite cap may fire.
/// ~12 native update ticks per second were measured in that run, so ~24 ticks without movement.
/// It exceeds `LOADWIN_QUIET_CLOSE_MS` (1500 ms, [`crate::portrait_load_windows`]), which already
/// declares a native window closed.
pub const NATIVE_BAR_STALL_MS: u64 = 2_000;

/// Bound on the cap's deferral, so a screen nudging its gauge forever cannot hold the cover open.
/// 30x the measured 501 ms shortfall; worst case cap + this = 35 s, inside
/// `BOOT_VIEW_BACKSTOP_LIFETIME_MS` (120 s).
pub const COMPOSITE_CAP_MAX_DEFER_MS: u64 = 15_000;

/// Permille at which the native bar counts as complete. The gauge reports 998, 999, then 1000 over
/// consecutive samples (run br-20260831-160354-2513).
pub const NATIVE_BAR_TERMINAL_PERMILLE: usize = 998;

/// Has the native Gauge_3 movieclip finished, i.e. is its playhead at or past its last frame?
///
/// `max_frame == 0` (no gauge on this screen) counts as done, or a gauge-less load could never
/// release. The one definition shared by the entering-world phase predicate and the release
/// predicate.
pub fn gauge_done(cur_frame: usize, max_frame: usize) -> bool {
    max_frame == 0 || cur_frame >= max_frame
}

/// Is the gauge at its terminal frame -- Completed rather than merely absent?
///
/// Stricter than [`gauge_done`]: a screen with no gauge tells us nothing and stays subject to the
/// composite cap.
pub fn gauge_terminal(cur_frame: usize, max_frame: usize) -> bool {
    max_frame != 0 && cur_frame >= max_frame
}

/// Completed native loading-screen plates a switch's cover must see before it may let go.
///
/// One: the character load's own plate (see `BOOT_VIEW_SWITCH_COMPLETED_NATIVE_SCREENS`).
pub const SWITCH_COMPLETED_PLATES_TO_RELEASE: usize = 1;

/// Fold one native loading-screen finish into this cover window's completed-plate count.
///
/// A finish whose gauge is at its terminal frame is a world having loaded; a finish at frame 1 of
/// 500 is a screen going away (the switch's return-to-title teardown). A plate with no gauge is not
/// counted (`gauge_terminal`, not `gauge_done`).
pub fn count_completed_close(completed_so_far: usize, cur_frame: usize, max_frame: usize) -> usize {
    completed_so_far + usize::from(gauge_terminal(cur_frame, max_frame))
}

/// May the switch cover release yet, given the completed plates counted so far this window?
pub fn switch_cover_may_release(completed_closes: usize) -> bool {
    completed_closes >= SWITCH_COMPLETED_PLATES_TO_RELEASE
}

/// Has the game's own loading screen finished -- the release predicate's "native done" half.
///
/// A close needs `gauge_done`: a reload's transient screen sends its finish at frame 1 of 500, and
/// latching on it released the cover 17 s early (run br-20260831-160354-2513). A premature latch
/// also disarms `boot_view_absolute_backstop`'s 120 s bound. The permille arm reads the gauge's own
/// fill and stands alone; it released that run's healthy boot window before its close.
pub fn release_native_done(
    close_hits: usize,
    permille: usize,
    cur_frame: usize,
    max_frame: usize,
) -> bool {
    permille >= NATIVE_BAR_TERMINAL_PERMILLE
        || (close_hits != 0 && gauge_done(cur_frame, max_frame))
}

/// The cap's answer for one frame, with the numbers that justify it so the caller's log line can
/// state which arm fired instead of asserting a cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapDecision {
    /// Stop the cover now.
    pub fire: bool,
    /// The native gauge has not moved for at least [`NATIVE_BAR_STALL_MS`] (or has never moved).
    pub bar_stalled: bool,
    /// How long the cap has already been deferred past its nominal expiry.
    pub deferred_ms: u64,
    /// How long since the gauge last moved.
    pub bar_stall_ms: u64,
    /// The gauge is at its last frame: stopped at 500/500 is finished, stopped at 3/500 is frozen.
    pub bar_terminal: bool,
    /// The gauge frame this decision saw. Filled by [`observe_and_decide`]; 0 from the pure form.
    pub bar_frame: usize,
}

/// Decide whether an expired composite cap may fire this frame.
///
/// `last_progress_ms` is the epoch-ms at which the native gauge frame last changed, or 0 if it has
/// not changed once in this window -- which is a stall by any reading and never a reason to defer.
pub fn composite_cap_decision(
    composite_ms: u64,
    cap_ms: u64,
    now_ms: u64,
    last_progress_ms: u64,
    bar_terminal: bool,
) -> CapDecision {
    let bar_stall_ms = if last_progress_ms == 0 {
        u64::MAX
    } else {
        now_ms.saturating_sub(last_progress_ms)
    };
    // A gauge parked on its last frame is done, however long it sits: the release fade lands
    // ~3.6 s after the final frame (Update ticks ~1.6 s past the close, then the 900 ms quiet hold
    // and a 640 ms ramp), past `NATIVE_BAR_STALL_MS`.
    let bar_stalled = !bar_terminal && bar_stall_ms >= NATIVE_BAR_STALL_MS;
    let deferred_ms = composite_ms.saturating_sub(cap_ms);
    // Defer only while the gauge moves or has finished, and only up to the bound.
    let defer = !bar_stalled && deferred_ms < COMPOSITE_CAP_MAX_DEFER_MS;
    CapDecision {
        fire: composite_ms >= cap_ms && !defer,
        bar_stalled,
        deferred_ms,
        bar_stall_ms: if last_progress_ms == 0 {
            0
        } else {
            bar_stall_ms
        },
        bar_terminal,
        bar_frame: 0,
    }
}

/// Sample the live native gauge (`LOADING_SCREEN_BAR_CURRENT_FRAME`, written by this crate's
/// detour) and get the cap's answer; the DLL's seam over [`composite_cap_decision`]. A change of
/// `epoch` resets the per-window gauge state. Returns `Some` only when the cap should fire.
#[cfg(windows)]
pub fn cap_fired(epoch: usize, now_ms: u64, composite_ms: u64, cap_ms: u64) -> Option<CapDecision> {
    use core::sync::atomic::Ordering;
    if tracker::EPOCH.swap(epoch, Ordering::SeqCst) != epoch {
        tracker::reset();
    }
    let bar_frame =
        er_telemetry_core::counters::LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst);
    let bar_max = er_telemetry_core::counters::LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst);
    tracker::note_frame(now_ms, bar_frame);
    let mut d = composite_cap_decision(
        composite_ms,
        cap_ms,
        now_ms,
        tracker::progress_ms(),
        gauge_terminal(bar_frame, bar_max),
    );
    d.bar_frame = bar_frame;
    d.fire.then_some(d)
}

/// The save picker the cover draws, as far as a stop decision cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverPicker {
    /// No picker is armed.
    None,
    /// A picker is armed and lists something to choose.
    Presentable,
    /// A picker is armed with nothing listed. It holds world entry and offers nothing a press can
    /// act on.
    Empty,
}

/// What the cover does about one of its exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverVerdict {
    /// Keep drawing the cover.
    Keep,
    /// Stop the cover and let the game's own frame show.
    Stop,
    /// The load cannot finish: draw the load-error screen.
    LoadError,
}

/// Which exit is asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverExit {
    /// The world says it is ready: the release handoff, or the backstop's world-live arm.
    WorldReady,
    /// Only a clock has run out: the backstop's lifetime arm.
    ClockOnly,
}

/// What the cover does when one of its exits asks to stop it.
///
/// A picker the cover draws is never hidden (a hidden armed picker keeps taking presses over a
/// black screen). A clock alone never reveals the game: the load did not finish, so the load-error
/// screen says so.
pub fn cover_exit_verdict(exit: CoverExit, picker: CoverPicker) -> CoverVerdict {
    match (picker, exit) {
        (CoverPicker::Presentable, _) => CoverVerdict::Keep,
        (CoverPicker::Empty, _) | (CoverPicker::None, CoverExit::ClockOnly) => {
            CoverVerdict::LoadError
        }
        (CoverPicker::None, CoverExit::WorldReady) => CoverVerdict::Stop,
    }
}

/// What the cover does once the composite cap has fired.
///
/// A finished gauge, or a frozen one over a loaded character, has a world to reveal. A frozen
/// gauge with no character loaded is a load that cannot finish. A gauge still moving keeps the
/// cover. A picker the cover draws is never hidden, and an empty one is a load that cannot go on.
pub fn cap_verdict(d: &CapDecision, player_loaded: bool, picker: CoverPicker) -> CoverVerdict {
    let settled = d.bar_terminal || d.bar_stalled;
    match picker {
        CoverPicker::Presentable => CoverVerdict::Keep,
        CoverPicker::Empty if settled => CoverVerdict::LoadError,
        CoverPicker::None if d.bar_terminal || (d.bar_stalled && player_loaded) => {
            CoverVerdict::Stop
        }
        CoverPicker::None if d.bar_stalled => CoverVerdict::LoadError,
        CoverPicker::None | CoverPicker::Empty => CoverVerdict::Keep,
    }
}

/// The diagnostic tail of the bail's log line, derived from the decision so the wording follows
/// the data.
pub fn bail_detail(d: &CapDecision) -> String {
    format!(
        "deferred_ms={} native_bar_frame={} bar_stall_ms={} -- the native loading gauge is {}",
        d.deferred_ms,
        d.bar_frame,
        d.bar_stall_ms,
        if d.bar_stalled {
            "FROZEN (no Gauge_3 movement, short of its last frame), the frozen-load2 case this bail exists for"
        } else if d.bar_terminal {
            "FINISHED (parked on its last frame), but the deferral bound ran out before the release fade landed"
        } else {
            "still advancing, but the deferral bound ran out"
        }
    )
}

/// Per-window gauge-frame tracker. Window-scoped, so one window's progress never vouches for the
/// next one's.
pub mod tracker {
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// `usize::MAX` = no sample since the reset.
    static LAST_FRAME: AtomicUsize = AtomicUsize::new(usize::MAX);
    static PROGRESS_MS: AtomicUsize = AtomicUsize::new(0);
    /// Load epoch this window's state belongs to (`usize::MAX` forces the first reset). Windows-only,
    /// like its reader [`super::cap_fired`].
    #[cfg(windows)]
    pub(super) static EPOCH: AtomicUsize = AtomicUsize::new(usize::MAX);

    /// Start a new cover window. Call from the same place the composite clock is re-stamped.
    pub fn reset() {
        LAST_FRAME.store(usize::MAX, Ordering::SeqCst);
        PROGRESS_MS.store(0, Ordering::SeqCst);
    }

    /// Feed this frame's native gauge frame. Records the time only when it actually changed.
    ///
    /// The first sample after a reset is the baseline, not progress, so a dead gauge reads as never
    /// having moved and the cap fires at once.
    pub fn note_frame(now_ms: u64, bar_frame: usize) {
        let prev = LAST_FRAME.swap(bar_frame, Ordering::SeqCst);
        if prev != usize::MAX && prev != bar_frame {
            PROGRESS_MS.store(now_ms as usize, Ordering::SeqCst);
        }
    }

    /// Epoch-ms the gauge last moved; 0 if it has not moved in this window.
    pub fn progress_ms() -> u64 {
        PROGRESS_MS.load(Ordering::SeqCst) as u64
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const CAP: u64 = 20_000;

    /// The tracker is process-global and tests run in parallel, so every test touching `tracker::`
    /// takes this lock. Poison is recovered.
    static TRACKER: Mutex<()> = Mutex::new(());

    /// Below the cap nothing fires, however the gauge behaves.
    #[test]
    fn under_cap_never_fires() {
        assert!(!composite_cap_decision(19_999, CAP, 100_000, 100_000, false).fire);
        assert!(!composite_cap_decision(19_999, CAP, 100_000, 0, false).fire);
        assert!(!composite_cap_decision(19_999, CAP, 100_000, 0, true).fire);
    }

    /// The measured bail: the gauge had moved within the last frame, so the cap defers.
    #[test]
    fn defers_while_the_native_gauge_is_still_advancing() {
        let d = composite_cap_decision(20_015, CAP, 239_858, 239_800, false);
        assert!(
            !d.fire,
            "a still-advancing loading screen must not be cut off"
        );
        assert!(!d.bar_stalled);
    }

    /// The release lands ~3.6 s after the gauge stops (run br-20260831-160354-2513's boot window:
    /// last frame 30124 ms, fade complete 33747 ms), past `NATIVE_BAR_STALL_MS`.
    #[test]
    fn a_terminal_gauge_is_finished_not_frozen() {
        // 3 s with no movement, i.e. past NATIVE_BAR_STALL_MS, on a gauge parked at its last frame.
        let d = composite_cap_decision(23_000, CAP, 243_100, 240_100, true);
        assert!(
            !d.fire,
            "a gauge parked on its final frame has FINISHED; the release tail must be allowed to land"
        );
        assert!(!d.bar_stalled);
        assert!(d.bar_terminal);
        // Same numbers, gauge short of its last frame: that is the frozen load2 and it fires.
        let d = composite_cap_decision(23_000, CAP, 243_100, 240_100, false);
        assert!(d.fire);
        assert!(d.bar_stalled);
    }

    /// A gauge stopped short of its last frame fires once the stall window passes.
    #[test]
    fn fires_once_a_mid_load_gauge_stops_moving() {
        // Gauge last moved at 240_358, still inside the stall window: hold.
        assert!(!composite_cap_decision(21_000, CAP, 241_000, 240_358, false).fire);
        // Past NATIVE_BAR_STALL_MS with no movement: fire, and name it a freeze.
        let d = composite_cap_decision(22_500, CAP, 242_358, 240_358, false);
        assert!(d.fire);
        assert!(d.bar_stalled);
    }

    /// A gauge that never moved fires the instant the cap expires (see
    /// `tracker_first_sample_is_a_baseline_not_progress`).
    #[test]
    fn a_gauge_that_never_moved_fires_immediately() {
        let d = composite_cap_decision(20_000, CAP, 100_000, 0, false);
        assert!(d.fire);
        assert!(d.bar_stalled);
        assert_eq!(
            d.bar_stall_ms, 0,
            "no movement means no meaningful stall clock"
        );
    }

    /// A screen that keeps nudging its gauge forever still cannot hold the cover open past the
    /// deferral bound...
    #[test]
    fn deferral_is_bounded() {
        let now = 300_000;
        // Gauge moved this very frame, but the cap has already been deferred to the bound.
        let d = composite_cap_decision(CAP + COMPOSITE_CAP_MAX_DEFER_MS, CAP, now, now, false);
        assert!(d.fire);
        assert!(!d.bar_stalled, "it fired on the bound, not on a freeze");
        assert_eq!(d.deferred_ms, COMPOSITE_CAP_MAX_DEFER_MS);
    }

    /// ...and neither can a terminal one. The finished-gauge arm must not become a new way to hold
    /// the cover open forever, so it rides the same bound.
    #[test]
    fn a_terminal_gauge_cannot_defer_past_the_bound() {
        let now = 300_000;
        let d = composite_cap_decision(
            CAP + COMPOSITE_CAP_MAX_DEFER_MS,
            CAP,
            now,
            now - 60_000,
            true,
        );
        assert!(d.fire, "worst case is cap + bound = 35 s, never unbounded");
        assert!(d.bar_terminal);
        assert!(!d.bar_stalled);
    }

    #[test]
    fn tracker_stamps_only_on_change() {
        let _serialised = TRACKER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tracker::reset();
        assert_eq!(tracker::progress_ms(), 0);
        tracker::note_frame(900, 5); // baseline
        tracker::note_frame(1_000, 6); // moved
        assert_eq!(tracker::progress_ms(), 1_000);
        tracker::note_frame(1_100, 6); // same frame: not progress
        assert_eq!(tracker::progress_ms(), 1_000);
        tracker::note_frame(1_200, 7); // moved
        assert_eq!(tracker::progress_ms(), 1_200);
        tracker::reset();
        assert_eq!(tracker::progress_ms(), 0);
    }

    /// The first sample after a reset is a baseline, not progress.
    #[test]
    fn tracker_first_sample_is_a_baseline_not_progress() {
        let _serialised = TRACKER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tracker::reset();
        tracker::note_frame(50_000, 3);
        assert_eq!(
            tracker::progress_ms(),
            0,
            "observing a frame once is not evidence it is changing"
        );
        // ...so the cap sees a gauge that has never moved and fires the moment it expires.
        assert!(composite_cap_decision(CAP, CAP, 70_000, tracker::progress_ms(), false).fire);
        tracker::reset();
    }

    // ---- the release predicate's native-done half ----

    /// Run br-20260831-160354-2513's reload: close #1 at frame 1 of 500 is a transient screen
    /// closing and must not latch the release.
    #[test]
    fn a_close_on_a_frame_1_of_500_gauge_is_not_native_done() {
        assert!(
            !release_native_done(1, 40, 1, 500),
            "close #1 at frame=1/500 latched the release 17 s early (er-effects-rs-t7q2)"
        );
        // The same close once the gauge has actually finished is the handoff.
        assert!(release_native_done(2, 996, 500, 500));
    }

    /// The permille arm stands alone: it released that run's boot window before its close.
    #[test]
    fn the_permille_arm_still_stands_alone() {
        assert!(release_native_done(
            0,
            NATIVE_BAR_TERMINAL_PERMILLE,
            499,
            500
        ));
        assert!(!release_native_done(0, 997, 499, 500));
    }

    /// `max_frame == 0` must not make the release unsatisfiable.
    #[test]
    fn a_gauge_less_screen_can_still_finish() {
        assert!(gauge_done(0, 0));
        assert!(release_native_done(1, 0, 0, 0));
        // But "no gauge" is not "gauge finished" when the question is whether it froze.
        assert!(!gauge_terminal(0, 0));
        assert!(gauge_terminal(500, 500));
        assert!(!gauge_terminal(499, 500));
    }

    // ---- the switch cover's release gate: completed plates ----

    /// Two-plate switch (br-20260905-235624-a149): the unload finishes at `frame=1/500`, the load
    /// at `frame=500/500`. The gate opens on the second.
    #[test]
    fn a_two_plate_switch_releases_on_the_load_plate_not_the_teardown() {
        let mut completed = 0;
        completed = count_completed_close(completed, 1, 500); // the unload
        assert!(
            !switch_cover_may_release(completed),
            "the teardown plate released the cover 12.9 s early"
        );
        completed = count_completed_close(completed, 500, 500); // the character load
        assert!(switch_cover_may_release(completed));
    }

    /// A ProfileSelect switch shows one plate, the character load's (2026-09-06 run: one
    /// `finish/result sent` per window, at `frame=500/500`).
    #[test]
    fn a_one_plate_switch_releases_on_its_only_plate() {
        let completed = count_completed_close(0, 500, 500);
        assert!(
            switch_cover_may_release(completed),
            "the single character-load plate left the gate shut; the cover rides the 35 s FPS bail"
        );
    }

    /// A window that has only seen teardown plates stays covered.
    #[test]
    fn teardown_plates_alone_never_open_the_gate() {
        let mut completed = 0;
        for _ in 0..3 {
            completed = count_completed_close(completed, 1, 500);
        }
        assert_eq!(completed, 0);
        assert!(!switch_cover_may_release(completed));
        // A gauge-less plate reports nothing and must not count either.
        assert!(!switch_cover_may_release(count_completed_close(0, 0, 0)));
    }

    fn decision(bar_stalled: bool, bar_terminal: bool) -> CapDecision {
        CapDecision {
            fire: true,
            bar_stalled,
            deferred_ms: 0,
            bar_stall_ms: 0,
            bar_terminal,
            bar_frame: 0,
        }
    }

    const PICKERS: [CoverPicker; 3] = [
        CoverPicker::None,
        CoverPicker::Presentable,
        CoverPicker::Empty,
    ];

    /// No exit stops the cover while a picker it draws is armed: a presentable one keeps the
    /// cover, an empty one is a load that cannot go on.
    #[test]
    fn no_exit_hides_an_armed_picker() {
        for exit in [CoverExit::WorldReady, CoverExit::ClockOnly] {
            assert_eq!(
                cover_exit_verdict(exit, CoverPicker::Presentable),
                CoverVerdict::Keep
            );
            assert_eq!(
                cover_exit_verdict(exit, CoverPicker::Empty),
                CoverVerdict::LoadError
            );
        }
        for (stalled, terminal) in [(true, false), (false, true), (false, false)] {
            for player_loaded in [false, true] {
                let d = decision(stalled, terminal);
                assert_ne!(
                    cap_verdict(&d, player_loaded, CoverPicker::Presentable),
                    CoverVerdict::Stop
                );
                assert_ne!(
                    cap_verdict(&d, player_loaded, CoverPicker::Empty),
                    CoverVerdict::Stop
                );
            }
        }
    }

    /// Time running out never reveals the game: only the world saying it is ready does.
    #[test]
    fn a_clock_alone_never_stops_the_cover() {
        for picker in PICKERS {
            assert_ne!(
                cover_exit_verdict(CoverExit::ClockOnly, picker),
                CoverVerdict::Stop
            );
        }
        assert_eq!(
            cover_exit_verdict(CoverExit::WorldReady, CoverPicker::None),
            CoverVerdict::Stop
        );
    }

    /// The cap with no picker up: a world to reveal stops it, a frozen load with nothing loaded is
    /// the load-error screen, and a moving gauge keeps covering.
    #[test]
    fn the_cap_stops_only_onto_a_world() {
        let none = CoverPicker::None;
        assert_eq!(
            cap_verdict(&decision(false, true), false, none),
            CoverVerdict::Stop
        );
        assert_eq!(
            cap_verdict(&decision(true, false), true, none),
            CoverVerdict::Stop
        );
        assert_eq!(
            cap_verdict(&decision(true, false), false, none),
            CoverVerdict::LoadError,
            "the 2026-10-13 freeze: gauge at frame 1, no character"
        );
        assert_eq!(
            cap_verdict(&decision(false, false), false, none),
            CoverVerdict::Keep
        );
        assert_eq!(
            cap_verdict(&decision(false, false), false, CoverPicker::Empty),
            CoverVerdict::Keep,
            "a gauge still moving is a load still going, even behind an empty picker"
        );
    }

    /// `gauge_done` is the form `boot_world_phase_reached(EnteringWorld)` uses.
    #[test]
    fn gauge_done_matches_the_entering_world_form() {
        for (cur, max) in [
            (0usize, 0usize),
            (1, 500),
            (499, 500),
            (500, 500),
            (501, 500),
        ] {
            assert_eq!(
                gauge_done(cur, max),
                max == 0 || cur >= max,
                "cur={cur} max={max}"
            );
        }
    }
}
