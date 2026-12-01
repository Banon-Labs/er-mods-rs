//! Detects a Seamless connection that has stopped progressing, so the reject loop can recover
//! (Seamless does not auto-cancel its own connections in these edge cases). A stall detector, never
//! a cap: it counts no attempts and never ends the loop; its one action is the cancel the player
//! could press, after which the auto-search rearm carries on.
//!
//! # Which states are timed
//!
//! Observed session walk for an invader, in Seamless Co-op v1.9.9 numbering (the build every
//! timing measurement here was taken against):
//!
//! ```text
//!   0x00 idle -> 0x0d searching -> 0x0e -> 0x12 -> 0x13 -> 0x15 (join data)
//!             -> 0x22 cancelling -> 0x23 -> 0x00 idle -> restart
//! ```
//!
//! Searching is unbounded (a quiet bracket can sit there for minutes; 2026-08-06: three filtered
//! queries returned 0, 0, then 1 lobby), and idle is a resting state, so neither is timed. The
//! handshake steps are brief: `0x0d -> 0x15` under 1s (n=10), `0x22 -> 0x00` in 2s or less (n=8),
//! one outlier where cancelling hung for 30s.
//!
//! # The v2.0.x renumber
//!
//! v2.0.x renumbered the enum `+1`. Carried unshifted, the v1.9.9 timed set put `0x0e` (now
//! `state_searching`) under the clock, so every hunt cancelled itself five seconds in, and `0x13`
//! (now `state_offer_received`, the backoff's progress marker) too. The codes cannot be shifted on
//! faith: the enum is statically recoverable only where a plaintext instruction stores a literal
//! into the state field (`scripts/ersc-disas.py states`). Measured 2026-09-13:
//!
//! ```text
//!   v1.9.9 at +0x110   0x1, 0x3, 0x6, 0x9, 0xd, 0x22 (x7), 0x23
//!   v2.0.1 at +0x150   0x2, 0x4, 0x5, 0x7, 0xa, 0xe,  0x23 (x7), 0x24
//! ```
//!
//! The same seven values under a uniform `+1`, site counts included, plus a new `0x5`. `0x11`,
//! `0x12`, `0x13` and `0x14` appear in neither set, so they are not statically recoverable.
//! [`TIMED_STATES`] is therefore empty and the detector does nothing; the mechanism stays tested
//! through [`StallWatchdog::with_timed_states`] for the first state measured on the supported build.

/// Session states of the supported build, mirroring `local_invasion_filter::ersc` (this module is
/// pure, for host tests). `the_state_codes_match_the_supported_abi` reads the real `Abi` table and
/// fails on drift.
pub mod state {
    /// `ersc::Abi::state_idle`.
    pub const IDLE: u32 = 0x01;
    /// `ersc::Abi::state_searching`. The state `local_invasion_filter` arms the reject loop on, so
    /// timing it cancels the hunt the player just started.
    pub const SEARCHING: u32 = 0x0e;
    /// `ersc::Abi::state_offer_received` -- the restart backoff's "this attempt is a real search"
    /// marker, reached within ~150 ms on a healthy attempt.
    pub const OFFER_RECEIVED: u32 = 0x13;
    /// `ersc::Abi::state_cancelling`.
    pub const CANCELLING: u32 = 0x23;
    /// The state a driven cancel settles through on its way back to idle. `INFERRED`: the `Abi`
    /// does not name it; it is v1.9.9's `0x23` carried across the `+1`, supported by the store
    /// scan (one site writing `0x23` on v1.9.9, one writing `0x24` on the supported build).
    pub const CANCEL_SETTLING: u32 = 0x24;
}

/// The only states this detector times, each measured to be brief on the supported build. Empty
/// since 2026-09-13 (see the module docs). An allowlist: a blocklist timed every unmeasured state,
/// and on 2026-08-06, one run:
///
/// ```text
///   0x11 -> 0x0d     0 times   <- Seamless's own retry, extinct
///   0x11 -> 0x22    33 times   <- this detector cancelling it instead
///   "connection stalled at state 0x11 for 5000ms"  x31
/// ```
///
/// `0x11` is Seamless's own no-match retry (`0x0e -> 0x11 -> 0x0d`, 12 times in a healthy capture);
/// cancelling it killed every retry for the session.
///
/// Also excluded, all v1.9.9 numbering: `0x22`/`0x23`, the unwind of a cancel already in flight
/// (run br-20260909-020749-0a75: six times, each holding `0x23` for 30,307ms after the watchdog's
/// second cancel); and `0x15`, which a reject leaves in zero ticks, so a dwell there is a kept match
/// loading in (2026-08-06: an accepted invasion cancelled five seconds in). The caller's arming gate
/// keeps the watchdog off once a match is kept.
const TIMED_STATES: &[u32] = &[];

/// How long a transient handshake state may sit without progressing before it counts as stalled:
/// above every healthy sample by more than 2x (connect under 1s, n=10; cancel under 2s, n=8) and
/// far below the observed 30s stall.
pub const STALL_THRESHOLD_MS: u64 = 5_000;

/// What the watchdog wants done: the one action a player could perform by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StallAction {
    /// Drive ERSC's "Cancel search". The session walks back to idle, the existing auto-search
    /// rearm restarts the hunt, and the loop continues as though the stall had never happened.
    CancelAndResearch,
}

/// Watches session-state observations (from the existing poll) and reports a state that has
/// stopped progressing. Holds only "which state, and since when".
#[derive(Debug)]
pub struct StallWatchdog {
    /// Which states this instance may time: [`TIMED_STATES`] in the product.
    timed: &'static [u32],
    /// The state currently being timed, and when it was entered. `None` while resting.
    timing: Option<(u32, u64)>,
    /// Set once a stall has been reported for the current entry, so one stall is one cancel;
    /// cleared by any state change.
    reported: bool,
}

impl Default for StallWatchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl StallWatchdog {
    /// `const` so it can initialise a `static Mutex<StallWatchdog>` directly.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_timed_states(TIMED_STATES)
    }

    /// The same detector over a membership list of the caller's choosing, for tests while
    /// [`TIMED_STATES`] is empty.
    #[must_use]
    pub const fn with_timed_states(timed: &'static [u32]) -> Self {
        Self {
            timed,
            timing: None,
            reported: false,
        }
    }

    /// Whether a state is one we have measured to be brief (anything unrecognised is not timed).
    fn is_transient(&self, state: u32) -> bool {
        self.timed.contains(&state)
    }

    /// Feed one observation. `now_ms` is any monotonic millisecond clock. Returns `Some(action)`
    /// exactly once per stalled state entry; re-entering the state later can stall again.
    pub fn observe(&mut self, state: u32, now_ms: u64) -> Option<StallAction> {
        match self.timing {
            // A different state than we were timing: progress. Start over.
            Some((timed, _)) if timed != state => {
                let transient = self.is_transient(state);
                self.timing = transient.then_some((state, now_ms));
                self.reported = false;
                None
            }
            // Still in the same transient state -- the only case that can stall.
            Some((_, entered)) => {
                if self.reported {
                    return None;
                }
                // Saturating: a clock going backwards yields 0 elapsed, never a false stall.
                if now_ms.saturating_sub(entered) >= STALL_THRESHOLD_MS {
                    self.reported = true;
                    return Some(StallAction::CancelAndResearch);
                }
                None
            }
            // Was resting; begin timing if this state is one that should be brief.
            None => {
                if self.is_transient(state) {
                    self.timing = Some((state, now_ms));
                    self.reported = false;
                }
                None
            }
        }
    }

    /// How long the current transient state has been held, for the trace line. `None` while resting.
    pub fn held_ms(&self, now_ms: u64) -> Option<u64> {
        self.timing
            .map(|(_, entered)| now_ms.saturating_sub(entered))
    }

    /// The state being timed, if any.
    pub fn timing_state(&self) -> Option<u32> {
        self.timing.map(|(s, _)| s)
    }

    /// Forget what is being timed, when the hunt stops, so elapsed time does not carry over.
    pub fn stand_down(&mut self) {
        self.timing = None;
        self.reported = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The supported build's ABI table, read as text (`local_invasion_filter::ersc` is private).
    const ERSC_SOURCE: &str = include_str!("local_invasion_filter/ersc.rs");

    /// Every session state the supported build's `Abi` gives a name to. A code that has a name has
    /// a meaning, and none of those meanings is "a handshake step held briefly".
    const NAMED_SESSION_STATES: [&str; 4] = [
        "state_idle",
        "state_searching",
        "state_cancelling",
        "state_offer_received",
    ];

    /// Read one state code out of the supported build's `Abi` table.
    ///
    /// Panics rather than falling back if the table cannot be parsed, so a rename or a reformat
    /// fails these tests loudly instead of quietly returning a default that would pass everything.
    fn supported_abi_state(field: &str) -> u32 {
        let table = ERSC_SOURCE
            .split_once("pub const SUPPORTED: &[Abi] = &[Abi {")
            .expect("the supported-build Abi table")
            .1
            .split_once("}];")
            .expect("the end of the Abi table")
            .0;
        let value = table
            .split_once(&format!("{field}: "))
            .unwrap_or_else(|| panic!("`{field}` is a field of the supported Abi"))
            .1
            .split_once(',')
            .expect("a field assignment ends with a comma")
            .0
            .trim();
        let hex = value
            .strip_prefix("0x")
            .unwrap_or_else(|| panic!("`{field}` is written as a hex literal, found `{value}`"));
        u32::from_str_radix(hex, 16).expect("a hex state code")
    }

    /// A code no Seamless build has ever written, so it can only mean "the mechanism under test".
    /// Above `0xff` on purpose: [`every_state_outside_the_measured_set_is_left_alone`] sweeps the
    /// real range and must not collide with it.
    const MECHANISM_STATE: u32 = 0x1_0000;
    const MECHANISM_STATE_B: u32 = 0x1_0001;
    const MECHANISM_SET: &[u32] = &[MECHANISM_STATE, MECHANISM_STATE_B];

    /// A detector whose membership list is synthetic, for the tests that exercise the clock and the
    /// latch rather than which states are timed.
    fn mechanism_watchdog() -> StallWatchdog {
        StallWatchdog::with_timed_states(MECHANISM_SET)
    }

    /// The reject loop arms on `state_searching`, so timing it cancels every hunt five seconds in.
    #[test]
    fn the_searching_state_is_never_timed() {
        let searching = supported_abi_state("state_searching");
        assert!(
            !TIMED_STATES.contains(&searching),
            "`state_searching` is {searching:#04x} on the supported build, and timing it cancels \
             the hunt the player just started -- the state the reject loop arms on is the one \
             state that can never be timed",
        );
    }

    /// No code the `Abi` names is a brief handshake step, read from the supported build's table.
    #[test]
    fn no_timed_state_collides_with_a_named_session_state() {
        for field in NAMED_SESSION_STATES {
            let code = supported_abi_state(field);
            assert!(
                !TIMED_STATES.contains(&code),
                "`{field}` is {code:#04x} on the supported build; a named state is never a \
                 handshake step this detector may cancel. If a measurement says otherwise, record \
                 the measurement here rather than the number",
            );
        }
    }

    /// Keeps the codes in [`state`] on the build the game runs.
    #[test]
    fn the_state_codes_match_the_supported_abi() {
        assert_eq!(state::IDLE, supported_abi_state("state_idle"));
        assert_eq!(state::SEARCHING, supported_abi_state("state_searching"));
        assert_eq!(state::CANCELLING, supported_abi_state("state_cancelling"));
        assert_eq!(
            state::OFFER_RECEIVED,
            supported_abi_state("state_offer_received")
        );
    }

    /// A settling cancel is already the recovery; a second cancel held it 30,307ms on run
    /// br-20260909-020749-0a75.
    #[test]
    fn a_settling_cancel_is_never_a_stall() {
        for state in [state::CANCELLING, state::CANCEL_SETTLING] {
            let mut w = StallWatchdog::new();
            w.observe(state, 0);
            assert_eq!(
                w.observe(state, 3_600_000),
                None,
                "state {state:#04x} is a cancel already unwinding; driving another cancel into it \
                 is what wedged it for 30s",
            );
        }
    }

    /// Searching is unbounded (live queries returned 0, 0, 1 on 2026-08-06).
    #[test]
    fn a_long_search_is_never_a_stall() {
        let mut w = StallWatchdog::new();
        for minute in 0..30 {
            assert_eq!(
                w.observe(state::SEARCHING, minute * 60_000),
                None,
                "searching for {minute} minutes is normal, not a stall",
            );
        }
    }

    /// Seamless's own no-match retry (2026-08-06: cancelled 31 times in one session). Swept at
    /// v1.9.9's `0x11` and the `+1` candidate `0x12`, since neither is statically recoverable.
    #[test]
    fn the_retry_step_is_never_a_stall() {
        for retrying in [0x11_u32, 0x12] {
            let mut w = StallWatchdog::new();
            for second in 0..120 {
                assert_eq!(
                    w.observe(retrying, second * 1_000),
                    None,
                    "{retrying:#04x} is Seamless retrying by itself; cancelling it kills the search"
                );
            }
        }
    }

    /// Anything unmeasured fails closed, swept over the whole byte range so a renumber is covered.
    #[test]
    fn every_state_outside_the_measured_set_is_left_alone() {
        for state in 0..=0xffu32 {
            if TIMED_STATES.contains(&state) {
                continue;
            }
            let mut w = StallWatchdog::new();
            w.observe(state, 0);
            assert_eq!(
                w.observe(state, 3_600_000),
                None,
                "state {state:#04x} was never measured, so it must never be cancelled -- an \
                 unknown state is not evidence of a stall",
            );
        }
    }

    /// The measured ones still stall (vacuous while [`TIMED_STATES`] is empty).
    #[test]
    fn every_measured_state_still_stalls() {
        for state in TIMED_STATES {
            let mut w = StallWatchdog::new();
            w.observe(*state, 0);
            assert_eq!(
                w.observe(*state, STALL_THRESHOLD_MS),
                Some(StallAction::CancelAndResearch),
                "state {state:#04x} is in the measured set and must still be recoverable",
            );
        }
    }

    /// A kept match loading in (2026-08-06: cancelled 5s after being accepted). Swept at v1.9.9's
    /// `0x15` and the `+1` candidate `0x16`.
    #[test]
    fn the_join_state_is_never_a_stall() {
        for join in [0x15_u32, 0x16] {
            let mut w = StallWatchdog::new();
            for second in 0..90 {
                assert_eq!(
                    w.observe(join, second * 1_000),
                    None,
                    "{join:#04x} is a live invasion loading in, not a stuck handshake",
                );
            }
        }
    }

    #[test]
    fn standing_down_forgets_the_clock() {
        let mut w = mechanism_watchdog();
        w.observe(MECHANISM_STATE, 0);
        w.stand_down();
        assert!(w.timing_state().is_none());
        assert_eq!(
            w.observe(MECHANISM_STATE, 4_000),
            None,
            "after standing down the clock restarts; 4s must not read as 4s already elapsed",
        );
        assert_eq!(
            w.observe(MECHANISM_STATE, 9_000),
            Some(StallAction::CancelAndResearch),
            "and the fresh clock still reaches the threshold on its own terms",
        );
    }

    /// Idle is a resting state, not a handshake step.
    #[test]
    fn idle_is_never_a_stall() {
        let mut w = StallWatchdog::new();
        assert_eq!(w.observe(state::IDLE, 0), None);
        assert_eq!(w.observe(state::IDLE, 600_000), None);
        assert!(w.timing_state().is_none());
    }

    #[test]
    fn a_healthy_handshake_never_fires() {
        let mut w = mechanism_watchdog();
        let walk = [
            state::IDLE,
            state::SEARCHING,
            MECHANISM_STATE,
            MECHANISM_STATE_B,
            state::CANCELLING,
            state::IDLE,
        ];
        for (i, s) in walk.iter().enumerate() {
            // ~200ms per step: comfortably inside the measured sub-second connect.
            assert_eq!(w.observe(*s, i as u64 * 200), None, "state {s:#04x} fired");
        }
    }

    /// Only time in one state matters, never total elapsed: a stall detector, not a time cap.
    #[test]
    fn slow_but_progressing_is_not_a_stall() {
        let mut w = mechanism_watchdog();
        let mut t = 0;
        for s in [
            MECHANISM_STATE,
            MECHANISM_STATE_B,
            MECHANISM_STATE,
            MECHANISM_STATE_B,
        ] {
            t += 4_000; // 4s per step, 16s total -- far past the threshold in aggregate
            assert_eq!(w.observe(s, t), None, "progress must reset the clock");
        }
    }

    /// One stall produces one cancel, not one per frame's poll.
    #[test]
    fn a_stall_fires_once_per_entry() {
        let mut w = mechanism_watchdog();
        w.observe(MECHANISM_STATE, 0);
        assert!(w.observe(MECHANISM_STATE, 5_000).is_some());
        for t in 5..60 {
            assert_eq!(
                w.observe(MECHANISM_STATE, t * 1_000),
                None,
                "re-fired at {t}s"
            );
        }
    }

    /// A later entry into the same state is a new event and is recovered again.
    #[test]
    fn a_second_stall_in_a_later_entry_fires_again() {
        let mut w = mechanism_watchdog();
        w.observe(MECHANISM_STATE, 0);
        assert!(w.observe(MECHANISM_STATE, 5_000).is_some());
        // recovered: back to idle, then searching, then stuck again
        w.observe(state::IDLE, 6_000);
        w.observe(state::SEARCHING, 7_000);
        w.observe(MECHANISM_STATE, 8_000);
        assert!(
            w.observe(MECHANISM_STATE, 13_000).is_some(),
            "a repeat stall must be recovered again -- the loop never gives up",
        );
    }

    /// A clock that appears to move backwards must not synthesise an instant stall.
    #[test]
    fn a_backwards_clock_does_not_fire() {
        let mut w = mechanism_watchdog();
        w.observe(MECHANISM_STATE, 10_000);
        assert_eq!(w.observe(MECHANISM_STATE, 1_000), None);
    }

    /// Resting states report no held time rather than a misleading zero.
    #[test]
    fn held_time_is_reported_only_while_timing() {
        let mut w = mechanism_watchdog();
        w.observe(state::IDLE, 1_000);
        assert_eq!(w.held_ms(2_000), None);
        w.observe(MECHANISM_STATE, 3_000);
        assert_eq!(w.held_ms(4_500), Some(1_500));
        assert_eq!(w.timing_state(), Some(MECHANISM_STATE));
    }

    /// Until a state is measured on the supported build, the product detector is inert.
    #[test]
    fn the_product_detector_currently_reports_no_action() {
        for state in 0..=0xffu32 {
            let mut w = StallWatchdog::new();
            for tick in 0..4 {
                assert_eq!(
                    w.observe(state, tick * STALL_THRESHOLD_MS),
                    None,
                    "state {state:#04x} produced an action from an empty measured set",
                );
            }
            assert_eq!(w.held_ms(0), None, "state {state:#04x} started a clock");
        }
    }

    /// The threshold sits strictly between the healthy spread and the observed failure.
    #[test]
    fn threshold_sits_between_measured_healthy_and_measured_stall() {
        const {
            assert!(
                STALL_THRESHOLD_MS > 2_000,
                "must not fire on the slowest healthy cancel (2s, n=8)"
            )
        };
        const {
            assert!(
                STALL_THRESHOLD_MS < 30_000,
                "must notice the observed 30s stall well before it ends"
            )
        };
    }
}
