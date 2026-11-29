//! The fall bookkeeping of a body that is being carried, and the clamp that makes it safe at
//! every subject size.
//!
//! # The engine's arithmetic
//!
//! An address without a build label is a 1.16.2 one.
//!
//! `CS::CSChrFallModule::GetFallDeathTime` (2.7.2.0 `0x14044e320`, the `SUBSS` at `0x14044e382`;
//! 1.16.2 `0x14044dce0` and `0x14044dd42`) is one subtraction:
//!
//! ```text
//! fallHeight = physics->lastGroundedPosition.y - CSChrPhysicsModule::GetPosition(physics).y
//! ```
//!
//! and its caller `CSChrFallModule::Update` (2.7.2.0 `0x14044e540`, 1.16.2 `0x14044df00`)
//! evaluates it only on a frame where
//! `physics->standingOnSolidGround` is set and `IsSliding` is false -- i.e. on the frame the body
//! lands -- then charges `hpMax * ratio(fallHeight)` through `CSChrDataModule::ChangeHP` and
//! stamps `serverLogDataTracker->deathType = Fall`.
//!
//! The invincibility bit covers it: the damage block is gated on 1.16.2 `FUN_14044e730` (2.7.2.0
//! `0x14044ed70`), whose tail is byte-read (`0x14044e79a` is `XOR EAX,EAX; RET`, `0x14044e8f1` is
//! `MOV AL,1; RET`; each site sits `+0x640` later on 2.7.2.0):
//!
//! ```text
//! 14044e866  MOV RCX,RAX ; MOV R9,[RAX] ; CALL [R9+0x1d8]   ; ChrIns::IsImmuneToAttack
//! 14044e873  TEST AL,AL ; JNZ 14044e79a                     ; immune -> return FALSE
//! 14044e88d  CMPL $0x0,0x138(RAX) ; JLE 14044e79a           ; hp <= 0 -> return FALSE
//! 14044e8a5  CALL 0x1403f4510 ; TEST AL,AL ; JNZ 14044e79a  ; IsDead -> return FALSE
//! 14044e8e4  CALL 0x140454be0 ; TEST AL,AL ; JZ  14044e79a  ; material+0x1B clear -> return FALSE
//! ```
//!
//! So a body carrying `chrFlags1c5 & 0x10` cannot be charged for a fall. (`0x140454be0` is
//! `MOVZBL 0x1b(RCX),EAX; RET` and `0x140454c00` is `MOV DL -> 0x1b(RCX); RET`: the byte at
//! `CSChrMaterialModule+0x1B` must be set for fall damage to apply.)
//!
//! The exposure is after release, when the bit is off and `lastGroundedPosition` is what the
//! possession left. The body can end up below the co-location target: it keeps its full-size proxy
//! and `ChrCtrl::updatePos` runs `CSChrPhysicsModule::doUpdates` right after draining our teleport.
//!
//! # The clamp
//!
//! [`grounded_pin`] writes `lastGroundedPosition` at the co-location target but never above the
//! body, so `lastGroundedPosition.y - position.y` is non-positive at any subject size, on any
//! release path (including a failed final `request_move`). A body pushed below the creature is
//! standing lower than it.
//!
//! # The alarm threshold
//!
//! [`drift_alarm_m`] uses the body's `CSChrPhysicsModule+0x104 maxStepHeight`, else the `0.3` at
//! `0x14329e658` that `CSChrFallModule::Update` compares `fallHeight` against before notifying the
//! manipulator of a landing (`COMISS XMM6,[0x14329e658]` at `0x14044e11b`).

// Pure arithmetic; ungated so its tests run on the host with no game running.
#![cfg_attr(not(windows), allow(dead_code))]

use core::sync::atomic::{AtomicU64, Ordering};

/// The engine's own "that was a landing rather than a step" height, in metres.
///
/// `DAT_14329e658`, read out of `eldenring-deobf.bin` at file offset `0x329e658` as `9a 99 99 3e`
/// = `0.30000001f`. `CSChrFallModule::Update` compares the fall height against it at
/// `0x14044e11b` and, above it, calls manipulator vtable slot `+0x80` (the landing notification).
/// The fallback alarm threshold.
pub(crate) const ENGINE_LANDING_STEP_M: f32 = 0.3;

/// The largest step height believed, in metres: an uninitialised physics module reads as a float,
/// and garbage would silence the alarm.
const MAX_BELIEVABLE_STEP_M: f32 = 5.0;

/// Where `lastGroundedPosition` must be written: `X`/`Z` from the target, `Y` the lower of target
/// and body (module docs). An unreadable `body_y` (possible mid-teardown) uses the target
/// unclamped.
#[must_use]
pub(crate) fn grounded_pin(target: [f32; 3], body_y: Option<f32>) -> [f32; 3] {
    let clamped = match body_y {
        Some(body_y) if body_y.is_finite() && body_y < target[1] => body_y,
        _ => target[1],
    };
    [target[0], clamped, target[2]]
}

/// What `CS::CSChrFallModule::GetFallDeathTime` would answer for these two fields, in metres.
///
/// Positive is a fall the engine charges on landing; zero or negative charges nothing.
#[must_use]
pub(crate) fn fall_charge_m(last_grounded_y: f32, position_y: f32) -> f32 {
    last_grounded_y - position_y
}

/// How far below the co-location target the body has to be before it is worth a log line.
///
/// The body's own `maxStepHeight` when believable, else the engine's landing constant.
#[must_use]
pub(crate) fn drift_alarm_m(max_step_height: Option<f32>) -> f32 {
    match max_step_height {
        Some(step) if step.is_finite() && step > 0.0 && step <= MAX_BELIEVABLE_STEP_M => step,
        _ => ENGINE_LANDING_STEP_M,
    }
}

/// How far below the co-location target the body is, when that is worth saying, in metres.
///
/// `None` when the body is not below the target by more than `alarm_m`, or either number is
/// unreadable.
#[must_use]
pub(crate) fn drift_below_m(target_y: f32, body_y: Option<f32>, alarm_m: f32) -> Option<f32> {
    let body_y = body_y?;
    if !body_y.is_finite() || !target_y.is_finite() {
        return None;
    }
    let below = target_y - body_y;
    (below > alarm_m).then_some(below)
}

/// One frame's worth of the body's fall bookkeeping, for the log line.
///
/// Every field is a separate live read that can fail mid-teardown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FallState {
    /// `CSChrPhysicsModule+0x70 position` -- where the body actually is.
    pub(crate) position: Option<[f32; 3]>,
    /// `+0x150 lastGroundedPosition`, as it reads before this frame's pin.
    pub(crate) last_grounded: Option<[f32; 3]>,
    /// `+0x92 standingOnSolidGround` -- the gate on the engine evaluating a fall at all.
    pub(crate) on_ground: Option<bool>,
    /// `+0x1d0 falling`.
    pub(crate) falling: Option<bool>,
    /// `+0x1d1 isTouchingGround`.
    pub(crate) touching_ground: Option<bool>,
    /// `+0x104 maxStepHeight`, the character's own step height in metres.
    pub(crate) max_step_height: Option<f32>,
    /// `+0x110 capsuleHalfHeight`; render scale does not touch it (`ChrCtrl::SetScaleSize` writes
    /// only `ChrCtrl+0x2d4/+0x2dc` and `CSChrDataModule+0x54/+0x5c`).
    pub(crate) capsule_half_height: Option<f32>,
}

impl FallState {
    /// The engine's own fall charge for this frame, or `None` when either half did not read.
    #[must_use]
    pub(crate) fn charge_m(&self) -> Option<f32> {
        Some(fall_charge_m(self.last_grounded?[1], self.position?[1]))
    }

    /// The body's `Y`, for [`grounded_pin`] and [`drift_below_m`].
    #[must_use]
    pub(crate) fn body_y(&self) -> Option<f32> {
        self.position.map(|position| position[1])
    }
}

/// Rate limiter for the co-location line, counted in calls (once per frame) because
/// `scripts/check-no-timeouts.py` bans `elapsed()` gates. Module state: one possession at a time.
static COLOCATION_TICKS: AtomicU64 = AtomicU64::new(0);

/// One line per this many co-location writes. Sixty is one a second at sixty frames.
const COLOCATION_LOG_EVERY: u64 = 60;

/// Is this frame's co-location due a routine telemetry line?
///
/// An alarm (see [`drift_below_m`]) is not throttled by this.
pub(crate) fn colocation_line_due() -> bool {
    COLOCATION_TICKS
        .fetch_add(1, Ordering::Relaxed)
        .is_multiple_of(COLOCATION_LOG_EVERY)
}

/// Start a fresh throttle, so the first frame of every possession says something.
pub(crate) fn reset_colocation_throttle() {
    COLOCATION_TICKS.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tallest shipped subject is `c4450` at 59 m; the smallest in the reference log is
    /// `c6072` at 0.70 m.
    const TINY_SUBJECT_M: f32 = 0.70;
    const HUGE_SUBJECT_M: f32 = 59.0;

    /// Whatever is pinned, the engine's subtraction never comes out positive, over the full
    /// subject range.
    #[test]
    fn the_engine_can_never_be_told_the_body_fell() {
        for target_y in [-120.0_f32, 0.0, 4.81, 120.0] {
            for drop in [0.0_f32, 0.05, TINY_SUBJECT_M, HUGE_SUBJECT_M, 500.0] {
                let body_y = target_y - drop;
                let pinned = grounded_pin([1.0, target_y, 2.0], Some(body_y));
                let charge = fall_charge_m(pinned[1], body_y);
                assert!(
                    charge <= 0.0,
                    "target {target_y} drop {drop} pinned {} charge {charge}",
                    pinned[1],
                );
            }
        }
    }

    /// A body above the target (the uphill case: we pin before the engine drains the teleport) is
    /// pinned at the target.
    #[test]
    fn a_body_above_the_target_pins_at_the_target() {
        assert_eq!(grounded_pin([1.0, 4.0, 2.0], Some(9.0)), [1.0, 4.0, 2.0]);
        assert_eq!(fall_charge_m(4.0, 4.0), 0.0);
    }

    /// X and Z always come from the target.
    #[test]
    fn only_the_vertical_component_is_clamped() {
        let pinned = grounded_pin([12.5, 40.0, -7.25], Some(-30.0));
        assert_eq!(pinned[0], 12.5);
        assert_eq!(pinned[2], -7.25);
        assert_eq!(pinned[1], -30.0);
    }

    /// An unreadable body is not a zero: the pin falls back to the target (not writing would leave
    /// an older, higher point).
    #[test]
    fn an_unreadable_body_position_falls_back_to_the_target() {
        assert_eq!(grounded_pin([1.0, 4.0, 2.0], None), [1.0, 4.0, 2.0]);
        assert_eq!(
            grounded_pin([1.0, 4.0, 2.0], Some(f32::NAN)),
            [1.0, 4.0, 2.0]
        );
        assert_eq!(
            grounded_pin([1.0, 4.0, 2.0], Some(f32::NEG_INFINITY)),
            [1.0, 4.0, 2.0]
        );
    }

    /// The alarm is the body's step height, else the engine constant.
    #[test]
    fn the_alarm_threshold_is_the_bodys_own_step_height() {
        assert!((drift_alarm_m(Some(0.45)) - 0.45).abs() < f32::EPSILON);
        assert!((drift_alarm_m(None) - ENGINE_LANDING_STEP_M).abs() < f32::EPSILON);
        assert!((drift_alarm_m(Some(0.0)) - ENGINE_LANDING_STEP_M).abs() < f32::EPSILON);
        assert!((drift_alarm_m(Some(-1.0)) - ENGINE_LANDING_STEP_M).abs() < f32::EPSILON);
        assert!((drift_alarm_m(Some(f32::NAN)) - ENGINE_LANDING_STEP_M).abs() < f32::EPSILON);
        // A module that has not initialised reads as a float, not as a failure.
        assert!(
            (drift_alarm_m(Some(1.0e9)) - ENGINE_LANDING_STEP_M).abs() < f32::EPSILON,
            "an implausible step height must not silence the alarm"
        );
    }

    /// The alarm separates a floor from a step down, at both ends of the subject range.
    #[test]
    fn the_alarm_separates_a_step_from_a_floor() {
        let alarm = drift_alarm_m(Some(0.4));
        assert_eq!(drift_below_m(4.81, Some(4.81), alarm), None);
        assert_eq!(drift_below_m(4.81, Some(4.51), alarm), None, "a step down");
        assert_eq!(drift_below_m(4.81, Some(9.0), alarm), None, "above it");
        // Under the tiniest subject and under the tallest, the answer is about the body.
        let through_the_floor = drift_below_m(4.81, Some(4.81 - 30.0), alarm);
        assert!(through_the_floor.is_some_and(|m| (m - 30.0).abs() < 1e-3));
        let under_a_59m_subject = drift_below_m(HUGE_SUBJECT_M, Some(-1.0), alarm);
        assert!(under_a_59m_subject.is_some_and(|m| (m - 60.0).abs() < 1e-3));
        assert_eq!(drift_below_m(4.81, None, alarm), None);
        assert_eq!(drift_below_m(f32::NAN, Some(0.0), alarm), None);
    }

    /// The pin is independent of the body scale [`crate::possess::body_size::scale_for`] applies
    /// (0.47x to about 39x): `ChrCtrl::SetScaleSize` (`0x1403c8350`) touches no
    /// `CSChrPhysicsModule` field.
    #[test]
    fn the_pin_is_the_same_under_a_rat_and_under_a_fifty_nine_metre_subject() {
        use crate::camera::geometry::PLAYER_HIT_HEIGHT;
        use crate::possess::body_size;

        let mut seen_scales = Vec::new();
        for subject_height in [TINY_SUBJECT_M, 1.0, 1.9, 12.0, HUGE_SUBJECT_M] {
            let scale = body_size::scale_for(subject_height, PLAYER_HIT_HEIGHT)
                .expect("every one of these is a plausible height");
            seen_scales.push(scale);
            // The body is pushed 30 m below the subject, whatever the subject is.
            let target = [0.0, 10.0, 0.0];
            let pinned = grounded_pin(target, Some(target[1] - 30.0));
            assert_eq!(
                pinned,
                [0.0, -20.0, 0.0],
                "subject {subject_height} m (body worn at {scale:.2}x) must pin identically",
            );
            assert!(fall_charge_m(pinned[1], target[1] - 30.0) <= 0.0);
        }
        let smallest = seen_scales.iter().copied().fold(f32::MAX, f32::min);
        let largest = seen_scales.iter().copied().fold(f32::MIN, f32::max);
        assert!(smallest < 0.5, "{smallest}");
        assert!(largest > 38.0, "{largest}");
    }

    /// The charge helper is the engine's subtraction and nothing else, in both directions.
    #[test]
    fn the_charge_is_last_grounded_minus_position() {
        assert!((fall_charge_m(40.0, 4.0) - 36.0).abs() < 1e-4);
        assert!((fall_charge_m(4.0, 40.0) + 36.0).abs() < 1e-4);
    }

    /// [`FallState`] reports the same subtraction, and reports nothing when either half is missing.
    #[test]
    fn the_reported_state_carries_the_engines_own_number() {
        let state = FallState {
            position: Some([0.0, 4.0, 0.0]),
            last_grounded: Some([0.0, 40.0, 0.0]),
            ..FallState::default()
        };
        assert!(state.charge_m().is_some_and(|m| (m - 36.0).abs() < 1e-4));
        assert_eq!(state.body_y(), Some(4.0));
        assert_eq!(FallState::default().charge_m(), None);
        assert_eq!(FallState::default().body_y(), None);
    }

    /// The throttle opens on the first call after a reset.
    #[test]
    fn the_throttle_opens_on_the_first_frame_of_a_possession() {
        reset_colocation_throttle();
        assert!(colocation_line_due());
        for _ in 1..COLOCATION_LOG_EVERY {
            assert!(!colocation_line_due());
        }
        assert!(colocation_line_due(), "and again one second later");
        reset_colocation_throttle();
        assert!(colocation_line_due());
    }
}
