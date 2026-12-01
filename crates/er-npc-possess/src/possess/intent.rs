//! Where the possessed creature is told to go, and the four fields that takes.
//!
//! An address or `FUN_`/`DAT_` name here is from the 1.16.2 dump unless labelled with another
//! build. The module calls none of them.
//!
//! # `walkType` decides whether anything happens
//!
//! `[vt+0x50]` (`FUN_1403d0250`), the forwarded slot that moves the body, computes the move vector
//! only inside
//!
//! ```text
//! if (aiIns->walkType != 0 && ChrIns::GetMoveType(chr) != 0) { ... wantToMoveTo - riderPos ... }
//! ```
//!
//! and otherwise leaves it `DL_ZERO_VECTOR`. `walkType`'s writers are all downstream of the goal
//! selection this crate no-ops at `[vt+0x48]`, so it must be written here. `GetMoveType` comes
//! from the creature's `NpcParam` row, so a stationary creature stays stationary. Byte proof in
//! [`crate::possess::layout::ai_ins`].
//!
//! # Forward is `(-sin yaw, 0, -cos yaw)`, two proofs
//!
//! **Route one -- the loop these writes feed.** `FUN_1402c9410`, the
//! `turnTarget` dispatch `AiIns::UpdateMovement` ends with, takes the direction to face
//! `d = wantToMoveTo - GetPhysicsPosition()` and stores an `AngleBundle` whose yaw is
//!
//! ```text
//! atan2f(d.x, d.z) + PI          ; 1.16.2 0x1402ca1c4, ADDSS XMM0,[0x1430b2614] = 3.14159274
//! ```
//!
//! into `aiIns+0xc3f0` (`FUN_1402c6850` writes `param_1[0x187e]`, i.e. byte `0xc3f0`). `[vt+0x50]`
//! then forms the frame's turn delta as `aiIns[0xc3f0] - ChrIns::GetOrientation()`. A body that
//! already faces `d` must produce a zero delta, so `GetOrientation().y = atan2(d.x, d.z) + PI`,
//! and inverting that gives `d = (-sin yaw, 0, -cos yaw)`. The `+ PI` is the minus sign.
//!
//! **Route two -- `GetForward`.** It is `CS::ChrCtrl::GetPhysicsOrientation`, which multiplies the
//! rotation from `qInterpolatedOrientation` by `DL_Z_VECTOR ^ FloatVector4_14329f470` -- `+Z` XOR'd
//! with `(-0.0, -0.0, -0.0, -0.0)`, i.e. negated. The models face local `-Z`.
//!
//! # Right is `(-cos yaw, 0, sin yaw)`
//!
//! Elden Ring is left-handed (`+X` right, `+Y` up, `+Z` forward), so `forward x up` yields left,
//! and a model facing local `-Z` has its right hand at local `-X`. No `GetRight`/`GetSide` export
//! exists, and `CalcSelfToDirectionPos` is ambiguous (it sets `AI_DIR_TYPE_L` to `-row1` but
//! `AI_DIR_TYPE_F` to `+row3`, against the body's `-row3`). The deciding evidence is measured: with
//! `+X` as right, pressing A (`stick.x = -1`) turned every creature type clockwise from above,
//! toward its own right.
//!
//! # The race this module has to lose safely
//!
//! `[vt+0x50]` runs `AiIns::UpdateMovement` before reading any of this, and that function branches
//! three ways over `wantToMoveTo`:
//!
//! ```text
//! if HasFollowPathMoveTarget(pathData) && <a second path predicate> && !IsArrived()
//!         wantToMoveTo = own physics position          // "stop"
//! else if HasFollowPathMoveTarget(pathData) && !aiIns[0xe990] && !IsArrived()
//!         wantToMoveTo = pathData->target              // the path wins
//! else    wantToMoveTo unchanged                        // OUR value survives
//! ```
//!
//! A possessed creature has no follow-path target (building one is `FUN_1402c65e0`, which this
//! crate does not reproduce), so the third branch is live. [`IntentWrite`] writes the same value
//! to `pathData->target` too, which covers branch two; no field write reaches branch one.
//!
//! # `turnTarget = TARGET_SELF` steers
//!
//! `UpdateMovement` ends with `FUN_1402c9410(aiIns, aiIns->turnTarget)`, whose `TARGET_SELF` branch
//! faces `wantToMoveTo - GetPhysicsPosition()` and stores the angles `[vt+0x50]` differences
//! against the live orientation. The body converges at its own `NpcParam` turn rate.
//!
//! # Nothing here writes a velocity
//!
//! `[vt+0x50]`'s move vector is a normalised direction, transformed by the model matrix and handed
//! to `CSChrActionRequestModule`, the request module the player's pad feeds; locomotion clips'
//! root motion moves the body.

// Pure math; stays ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::possess::layout::ai_ins;

/// How far ahead of the creature the move target is placed, in physics-space units, at full stick
/// deflection and `speed_scale = 1.0`.
///
/// A leash, not a speed: the engine walks to the point and stops, so too short stutters and too
/// long keeps running after release.
pub(crate) const REACH: f32 = 8.0;

/// The squared-norm window [`yaw_of_quaternion`] calls a unit quaternion. The engine renormalises
/// to within a few ULP; four floats from freed memory essentially never land inside.
const QUATERNION_NORM_MIN: f32 = 0.9;
const QUATERNION_NORM_MAX: f32 = 1.1;

/// What `[vt+0x50]` multiplies the move vector by for the walk gait: `DAT_14329e980`, read out of
/// `eldenring-deobf.bin` as `(0.5, 0.5, 0.5, 0.5)`, applied only when `walkType == 1`.
pub(crate) const WALK_SPEED_SCALE: f32 = 0.5;

/// How long the horizontal part of the facing vector must be to count as a heading (0.006 degrees
/// off straight down, far looser than a computed nose-down quaternion's error).
const HEADING_MIN_HORIZONTAL: f32 = 1e-4;

/// Stick deflection below this is no input: an XInput stick at rest reports a few hundred counts of
/// noise. Separate from `[movement].turn_deadzone_deg`.
pub(crate) const STICK_DEADZONE: f32 = 0.25;

/// Deflection at or below this walks; above it runs. The engine has exactly two moving gaits
/// (`CSAiFunc::MoveTo` writes `2 - walk`); a keyboard gives full deflection, so WASD runs.
const RUN_DEFLECTION: f32 = 0.5;

/// Full deflection on an XInput thumbstick axis; the negative extreme is `-32768`, hence the clamp.
const XINPUT_AXIS_FULL: f32 = 32767.0;

/// A normalised stick reading: `x` right-positive, `y` forward-positive, magnitude at most 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Stick {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

impl Stick {
    /// Normalise a raw XInput axis pair, or `None` inside the (radial) deadzone.
    #[must_use]
    pub(crate) fn from_xinput(raw_x: i16, raw_y: i16) -> Option<Self> {
        Self::from_axes(
            f32::from(raw_x) / XINPUT_AXIS_FULL,
            f32::from(raw_y) / XINPUT_AXIS_FULL,
        )
    }

    /// Normalise an already-unit-scaled axis pair, or `None` inside the deadzone.
    #[must_use]
    pub(crate) fn from_axes(x: f32, y: f32) -> Option<Self> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let magnitude = x.hypot(y);
        if magnitude < STICK_DEADZONE {
            return None;
        }
        // Clamp, not normalise: only a square gate's corners exceed 1.
        let scale = if magnitude > 1.0 {
            1.0 / magnitude
        } else {
            1.0
        };
        Some(Self {
            x: x * scale,
            y: y * scale,
        })
    }

    /// How far the stick is pushed, `0.0..=1.0`. Decides walk versus run.
    #[must_use]
    fn magnitude(self) -> f32 {
        self.x.hypot(self.y)
    }

    /// The angle off the body's own forward, in radians, `-PI..=PI` (the stick is
    /// creature-relative), as `[movement].turn_deadzone_deg` measures it.
    #[must_use]
    fn off_heading(self) -> f32 {
        self.x.atan2(self.y)
    }
}

/// The writes one frame of movement intent turns into, as a testable value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IntentWrite {
    /// The physics-space point to walk to; not written to any game field. Telemetry and the move
    /// direction are measured from it.
    pub(crate) target: [f32; 3],
    /// The physics-space point to face, written to `AiIns.wantToMoveTo` and
    /// `AiIns.pathData->target`. Equal to [`Self::target`] unless [`Self::aiming_at`] replaced it:
    /// `UpdateMovement`'s closing `FUN_1402c9410(aiIns, turnTarget)` turns it into `aiIns+0xc3f0`,
    /// which `[vt+0x50]` differences against the live orientation outside the `walkType` gate.
    pub(crate) aim: [f32; 3],
    /// `AiIns.walkType`, the gate: `0` builds no move vector, `1` walks, `2` runs.
    pub(crate) walk_type: i32,
    /// `AiIns.turnTarget`, always [`TURN_TARGET_SELF`]: face `wantToMoveTo` while moving, hold the
    /// current facing when stopped.
    ///
    /// [`TURN_TARGET_SELF`]: crate::possess::layout::ai_ins::TURN_TARGET_SELF
    pub(crate) turn_target: i32,
}

impl IntentWrite {
    /// Is this frame asking for movement at all?
    #[must_use]
    pub(crate) const fn moving(self) -> bool {
        self.walk_type != ai_ins::WALK_TYPE_STOP
    }

    /// How long the local-frame move vector staged at
    /// [`PENDING_MOVE_VECTOR`](crate::possess::layout::manipulator::PENDING_MOVE_VECTOR) should be.
    ///
    /// One of the three lengths `[vt+0x50]` produces: unit for run, [`WALK_SPEED_SCALE`] for walk,
    /// zero when the gate is shut.
    #[must_use]
    pub(crate) fn gait_scale(self) -> f32 {
        match self.walk_type {
            ai_ins::WALK_TYPE_WALK => WALK_SPEED_SCALE,
            ai_ins::WALK_TYPE_RUN => 1.0,
            _ => 0.0,
        }
    }

    /// The frame that stops the creature where it stands.
    ///
    /// Exactly what `CS::AiIns::ClearMoveRequest` writes: `walkType = 0` and
    /// `wantToMoveTo = own physics position`, which also reads as "arrived".
    #[must_use]
    pub(crate) const fn stopped(at: [f32; 3]) -> Self {
        Self {
            target: at,
            aim: at,
            walk_type: ai_ins::WALK_TYPE_STOP,
            turn_target: ai_ins::TURN_TARGET_SELF,
        }
    }

    /// Face `point` instead of the walk target; only `wantToMoveTo` changes.
    #[must_use]
    pub(crate) fn aiming_at(self, point: [f32; 3]) -> Self {
        if !point.iter().all(|v| v.is_finite()) {
            return self;
        }
        Self { aim: point, ..self }
    }
}

/// Turn a stick reading into the frame's intent.
///
/// `yaw` is the creature's heading in radians, from [`yaw_of_quaternion`]. The basis is
/// `forward = (-sin yaw, 0, -cos yaw)` and `right = (-cos yaw, 0, sin yaw)` (module note).
/// Creature-relative: the follow camera sits behind the body, so the two forwards converge.
///
/// A push within `[movement].turn_deadzone_deg` of straight ahead snaps to straight ahead, so the
/// derived turn delta is exactly zero and the body does not weave.
#[must_use]
pub(crate) fn intent(
    position: [f32; 3],
    yaw: f32,
    stick: Option<Stick>,
    speed_scale: f32,
    turn_deadzone_deg: f32,
) -> IntentWrite {
    let Some(stick) = stick else {
        return IntentWrite::stopped(position);
    };
    if !yaw.is_finite() || !speed_scale.is_finite() || speed_scale <= 0.0 {
        return IntentWrite::stopped(position);
    }
    // Same magnitude, so the gait is unaffected.
    let magnitude = stick.magnitude();
    let deadzone = turn_deadzone_deg.to_radians();
    let stick = if deadzone.is_finite() && stick.off_heading().abs() <= deadzone {
        Stick {
            x: 0.0,
            y: magnitude,
        }
    } else {
        stick
    };
    let (sin, cos) = yaw.sin_cos();
    // forward * stick.y + right * stick.x, with forward = (-sin, -cos) and right = (-cos, sin).
    let dx = (-cos).mul_add(stick.x, -sin * stick.y);
    let dz = sin.mul_add(stick.x, -cos * stick.y);
    let reach = REACH * speed_scale;
    let target = [
        reach.mul_add(dx, position[0]),
        position[1],
        reach.mul_add(dz, position[2]),
    ];
    IntentWrite {
        target,
        aim: target,
        walk_type: if magnitude > RUN_DEFLECTION {
            ai_ins::WALK_TYPE_RUN
        } else {
            ai_ins::WALK_TYPE_WALK
        },
        turn_target: ai_ins::TURN_TARGET_SELF,
    }
}

/// A point `distance` in front of a character facing `yaw`, at the same height.
///
/// Kept beside [`intent`] so the basis (`forward = (-sin yaw, 0, -cos yaw)`) has one copy. Height
/// is copied, never offset: the ground under a raised point is unknown here.
#[must_use]
pub(crate) fn ahead_of(position: [f32; 3], yaw: f32, distance: f32) -> [f32; 3] {
    if !yaw.is_finite() || !distance.is_finite() {
        return position;
    }
    let (sin, cos) = yaw.sin_cos();
    let back = -distance;
    [
        back.mul_add(sin, position[0]),
        position[1],
        back.mul_add(cos, position[2]),
    ]
}

/// How far in front of the creature the camera aim point is placed, in physics-space units.
///
/// A facing target, not a walk target: the engine turns toward `wantToMoveTo` and this distance
/// only has to be long enough that the direction to it is not swamped by the body's own radius.
/// `[vt+0x50]` calls a target closer than `hitRadius * 0.01` "arrived"; thirty units clears that
/// for every creature the game ships.
pub(crate) const AIM_REACH: f32 = 30.0;

/// The farthest a lock-on point may be and still be believed, in physics-space units.
///
/// The same fifty `game::pick_target` uses for target selection, and for the same reason: past it
/// the point is not something the player is fighting.
const LOCK_ON_MAX_DISTANCE: f32 = 50.0;

/// ...and the nearest, so a point collapsed onto the creature's own origin -- which is what an
/// untouched `lockOnTargetPos` reads as -- has no direction and is refused.
const LOCK_ON_MIN_DISTANCE: f32 = 0.1;

/// `cos(60 degrees)`: how far off the camera's own look direction a lock-on point may sit and
/// still be treated as the thing the player is aiming at.
///
/// The freshness test. Nothing clears `ChrIns+0xd0 lockOnTargetPos` on release, and the lock
/// handle `PlayerIns+0x6b0` is not written during a possession (`FUN_140716260` gates that store on
/// `IsMainPlayerIns(subject)`). Lock-on drives the camera, so a live lock point agrees with it, and
/// a stale one that still agrees is aimed at anyway.
const LOCK_ON_AGREEMENT_COS: f32 = 0.5;

/// Where the aim came from, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AimSource {
    /// `ChrIns+0xd0 lockOnTargetPos` on the possessed creature, agreed with the camera.
    LockOn,
    /// The camera's own look direction, which is the answer whenever there is no live lock.
    Camera,
}

impl AimSource {
    /// For the log line.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::LockOn => "lock-on",
            Self::Camera => "camera",
        }
    }
}

/// Where the possessed creature should be pointing this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Aim {
    /// The physics-space point to face. Goes into `AiIns.wantToMoveTo`.
    pub(crate) point: [f32; 3],
    /// The heading that point implies, in the same basis as [`intent`]. For the log only.
    pub(crate) yaw: f32,
    pub(crate) source: AimSource,
}

/// Turn "where the camera looks" and "what the lock-on system last wrote" into one facing target.
///
/// `look_yaw` is `ChrExFollowCam+0x154 anglesEuler.y` (see [`crate::camera::game::look_yaw`]),
/// which the engine computes as `atan2(look.x, look.z)`; `lock_on` is `ChrIns+0xd0
/// lockOnTargetPos` on the possessed creature (the lock-on subject). `None` when the camera is
/// unreadable, so the body faces where it walks.
///
/// The sign: `angleOnXZPlane` is `atan2f(v.x, v.z)`, so the look direction is
/// `(sin(look_yaw), 0, cos(look_yaw))`; a body facing `d` has yaw `atan2(-d.x, -d.z)`, so the
/// heading is `look_yaw + PI`.
///
/// Needed because bullet orientation comes from `FUN_1403fb0b0`, which starts from
/// `ChrCtrl::GetPhysicsOrientation` and bends toward the camera only when the `IsPlayerIns` vtable
/// virtual is true, false for every `EnemyIns`; `camOverrideChrIns` moves a pointer, not a class.
#[must_use]
pub(crate) fn aim(
    position: [f32; 3],
    look_yaw: Option<f32>,
    lock_on: Option<[f32; 3]>,
) -> Option<Aim> {
    if !position.iter().all(|value| value.is_finite()) {
        return None;
    }
    let look_yaw = look_yaw.filter(|yaw| yaw.is_finite())?;
    // Horizontal by construction, so a steep camera does not shorten the aim.
    let (look_x, look_z) = look_yaw.sin_cos();
    if let Some(aim) = lock_on.and_then(|point| lock_on_aim(position, point, look_x, look_z)) {
        return Some(aim);
    }
    // `atan2(-x, -z)`, i.e. `look_yaw + PI`.
    let yaw = (-look_x).atan2(-look_z);
    Some(Aim {
        point: ahead_of(position, yaw, AIM_REACH),
        yaw,
        source: AimSource::Camera,
    })
}

/// The lock-on refinement, or `None` when the point is out of range or disagrees with the camera.
///
/// `look_x`/`look_z` are an already-normalised horizontal look direction.
fn lock_on_aim(position: [f32; 3], point: [f32; 3], look_x: f32, look_z: f32) -> Option<Aim> {
    if !point.iter().all(|value| value.is_finite()) {
        return None;
    }
    let (dx, dz) = (point[0] - position[0], point[2] - position[2]);
    let distance = dx.hypot(dz);
    if !(LOCK_ON_MIN_DISTANCE..=LOCK_ON_MAX_DISTANCE).contains(&distance) {
        return None;
    }
    let agreement = (dx / distance).mul_add(look_x, (dz / distance) * look_z);
    if agreement < LOCK_ON_AGREEMENT_COS {
        return None;
    }
    Some(Aim {
        // `FUN_1402c9410` reads only X and Z of `wantToMoveTo - physicsPosition`.
        point: [point[0], position[1], point[2]],
        yaw: (-dx).atan2(-dz),
        source: AimSource::LockOn,
    })
}

/// The engine's own heading angle for a character, from its orientation quaternion
/// ([`crate::possess::layout::chr_physics_module::Q_INTERPOLATED_ORIENTATION`]).
///
/// `CS::CSChrPhysicsModule::GetTargetOrientation` builds a rotation matrix from the quaternion
/// whose rows are the images of the local axes, then hands it to
/// `FloatVector4::EulerFromTransformationMatrix`, whose yaw output is
/// `-atan2(row1.z, row1.x)` (the `XOR` against `FloatVector4_14329f470`, byte-read as
/// `(-0.0, -0.0, -0.0, -0.0)`, is that negation). Writing `row3` for the image of local `+Z`:
///
/// ```text
/// row3 = ( 2(wy + xz), 2(yz - wx), 1 - 2(x^2 + y^2) )
/// ```
///
/// and the heading is `atan2(row3.x, row3.z)`, which for a level character is the same angle
/// `EulerFromTransformationMatrix` reports and which stays the horizontal heading when the body is
/// pitched on a slope.
///
/// Returns `None` for a quaternion that is not finite or not unit-length (a freed physics module).
#[must_use]
pub(crate) fn yaw_of_quaternion(q: [f32; 4]) -> Option<f32> {
    let [x, y, z, w] = q;
    if !(x.is_finite() && y.is_finite() && z.is_finite() && w.is_finite()) {
        return None;
    }
    let norm_squared = w.mul_add(w, z.mul_add(z, x.mul_add(x, y * y)));
    if !(QUATERNION_NORM_MIN..=QUATERNION_NORM_MAX).contains(&norm_squared) {
        return None;
    }
    let row3_x = 2.0 * w.mul_add(y, x * z);
    let row3_z = 2.0f32.mul_add(-x.mul_add(x, y * y), 1.0);
    // A body pitched onto its nose has no horizontal heading, and `atan2` would answer 0.
    if row3_x.hypot(row3_z) < HEADING_MIN_HORIZONTAL {
        return None;
    }
    Some(row3_x.atan2(row3_z))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Within a millimetre, which is far below anything the engine can act on.
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    /// [`intent`] with the turn deadzone off, so a basis test's off-heading push stays off-heading.
    fn drive(position: [f32; 3], yaw: f32, stick: Option<Stick>, speed_scale: f32) -> IntentWrite {
        intent(position, yaw, stick, speed_scale, 0.0)
    }

    /// `ChrExFollowCam+0x154` for a camera looking along `-Z`, which is the direction a body at
    /// yaw 0 faces. The field is `atan2(look.x, look.z)`, so `atan2(0, -1)` is PI.
    const LOOK_YAW_MINUS_Z: f32 = core::f32::consts::PI;

    /// Aiming moves what the body faces and leaves what it walks toward alone.
    #[test]
    fn aiming_moves_the_facing_target_and_never_the_walk_target() {
        let at = [0.0, 0.0, 0.0];
        let walking = drive(at, 0.0, Stick::from_axes(0.0, 1.0), 1.0);
        let aimed = walking.aiming_at([100.0, 0.0, 100.0]);
        assert_eq!(aimed.target, walking.target, "the walk target is untouched");
        assert_eq!(aimed.walk_type, walking.walk_type, "so is the gait");
        assert!(close(aimed.gait_scale(), walking.gait_scale()));
        assert_eq!(aimed.aim, [100.0, 0.0, 100.0], "only the facing moved");
    }

    /// ...and with nothing aiming, the two are the same point.
    #[test]
    fn an_unaimed_frame_faces_wherever_it_was_told_to_walk() {
        let at = [3.0, 4.0, 5.0];
        for stick in [
            None,
            Stick::from_axes(0.0, 1.0),
            Stick::from_axes(-1.0, 0.0),
        ] {
            let write = drive(at, 0.7, stick, 1.0);
            assert_eq!(write.aim, write.target, "{write:?}");
        }
        assert_eq!(IntentWrite::stopped(at).aim, at);
    }

    /// A junk aim point is refused rather than written into `wantToMoveTo`.
    #[test]
    fn a_non_finite_aim_point_is_refused_rather_than_written() {
        let write = IntentWrite::stopped([1.0, 2.0, 3.0]);
        assert_eq!(write.aiming_at([f32::NAN, 0.0, 0.0]).aim, write.aim);
        assert_eq!(write.aiming_at([0.0, f32::INFINITY, 0.0]).aim, write.aim);
    }

    /// With no lock, the aim is the camera's own look direction -- and it is expressed in the
    /// same basis the body walks in, so `ahead_of` reproduces the point from the yaw.
    #[test]
    fn the_camera_alone_aims_the_body_where_the_camera_looks() {
        let at = [10.0, 5.0, -20.0];
        let aim = aim(at, Some(LOOK_YAW_MINUS_Z), None).expect("a camera yaw is always a heading");
        assert_eq!(aim.source, AimSource::Camera);
        // A camera looking down -Z asks for body yaw 0, which is what the body already calls -Z.
        assert!(close(aim.yaw, 0.0), "{aim:?}");
        let placed = ahead_of(at, 0.0, AIM_REACH);
        assert!(close(aim.point[0], placed[0]), "{aim:?}");
        assert!(close(aim.point[1], at[1]), "height is copied, not aimed");
        assert!(close(aim.point[2], placed[2]), "{aim:?}");
    }

    /// The sign, pinned at every eighth of a turn (a single `-Z` test is symmetric in x).
    #[test]
    fn the_aim_point_is_always_straight_along_the_cameras_own_look() {
        let at = [1.0, 2.0, 3.0];
        for eighth in 0..8 {
            let camera_yaw = core::f32::consts::FRAC_PI_4 * eighth as f32;
            let aim = aim(at, Some(camera_yaw), None).expect("every angle is a heading");
            // The direction the camera field describes: atan2(x, z) == camera_yaw.
            let (look_x, look_z) = camera_yaw.sin_cos();
            assert!(
                close(aim.point[0], AIM_REACH.mul_add(look_x, at[0])),
                "{eighth}: {aim:?}"
            );
            assert!(
                close(aim.point[2], AIM_REACH.mul_add(look_z, at[2])),
                "{eighth}: {aim:?}"
            );
            // ...and the heading it reports is the one `ahead_of` would reproduce the point from.
            let placed = ahead_of(at, aim.yaw, AIM_REACH);
            assert!(close(placed[0], aim.point[0]), "{eighth}: {aim:?}");
            assert!(close(placed[2], aim.point[2]), "{eighth}: {aim:?}");
        }
    }

    /// No camera, a junk angle or a junk position means no aim.
    #[test]
    fn an_unreadable_camera_or_position_produces_no_aim() {
        let at = [0.0; 3];
        assert_eq!(aim(at, None, None), None, "no camera at all");
        assert_eq!(aim(at, Some(f32::NAN), None), None);
        assert_eq!(aim(at, Some(f32::INFINITY), None), None);
        assert_eq!(
            aim([f32::NAN, 0.0, 0.0], Some(LOOK_YAW_MINUS_Z), None),
            None
        );
    }

    /// A lock point the camera agrees with wins, and the aim is at the point itself.
    #[test]
    fn a_lock_point_the_camera_agrees_with_is_the_aim() {
        let at = [0.0, 1.0, 0.0];
        let target = [1.0, 7.0, -9.0];
        let aim = aim(at, Some(LOOK_YAW_MINUS_Z), Some(target)).expect("a heading exists");
        assert_eq!(aim.source, AimSource::LockOn);
        assert!(close(aim.point[0], target[0]), "{aim:?}");
        assert!(close(aim.point[2], target[2]), "{aim:?}");
        assert!(
            close(aim.point[1], at[1]),
            "the target's own height is dropped: the engine reads only x and z"
        );
    }

    /// The freshness test: a lock point the camera has turned away from is stale.
    #[test]
    fn a_lock_point_the_camera_has_turned_away_from_is_refused() {
        let at = [0.0; 3];
        // Behind the camera entirely.
        let behind = aim(at, Some(LOOK_YAW_MINUS_Z), Some([0.0, 0.0, 9.0])).expect("heading");
        assert_eq!(behind.source, AimSource::Camera, "{behind:?}");
        // Ninety degrees off, which is outside the sixty-degree cone.
        let sideways = aim(at, Some(LOOK_YAW_MINUS_Z), Some([9.0, 0.0, 0.0])).expect("heading");
        assert_eq!(sideways.source, AimSource::Camera, "{sideways:?}");
        // ...and just inside it still wins.
        let inside = aim(at, Some(LOOK_YAW_MINUS_Z), Some([-3.0, 0.0, -9.0])).expect("heading");
        assert_eq!(inside.source, AimSource::LockOn, "{inside:?}");
    }

    /// A lock point with no direction (untouched) or past the selection range falls back to the
    /// camera.
    #[test]
    fn a_lock_point_with_no_direction_or_out_of_range_is_refused() {
        let at = [4.0, 0.0, 4.0];
        for point in [at, [4.0, 0.0, 3.95], [4.0, 0.0, -60.0]] {
            let answer = aim(at, Some(LOOK_YAW_MINUS_Z), Some(point)).expect("heading");
            assert_eq!(answer.source, AimSource::Camera, "{point:?} -> {answer:?}");
        }
        let just_inside =
            aim(at, Some(LOOK_YAW_MINUS_Z), Some([4.0, 0.0, -45.0])).expect("heading");
        assert_eq!(just_inside.source, AimSource::LockOn);
    }

    /// The spawn point uses the same basis as the movement target.
    #[test]
    fn ahead_of_agrees_with_the_movement_basis_and_never_changes_height() {
        let at = [10.0, 5.0, -20.0];
        // Yaw 0 faces -Z: the models face local -Z and `GetForward` negates the axis.
        let ahead = ahead_of(at, 0.0, 3.0);
        assert!(close(ahead[0], 10.0), "{ahead:?}");
        assert!(close(ahead[1], 5.0), "height is copied, not offset");
        assert!(close(ahead[2], -23.0), "{ahead:?}");
        // A quarter turn faces -X.
        let turned = ahead_of(at, core::f32::consts::FRAC_PI_2, 3.0);
        assert!(close(turned[0], 7.0), "{turned:?}");
        assert!(close(turned[2], -20.0), "{turned:?}");
        // ...and it is the same direction `intent` walks toward on full forward stick.
        let walked = drive(at, 1.0, Stick::from_axes(0.0, 1.0), 1.0);
        let placed = ahead_of(at, 1.0, REACH);
        assert!(close(walked.target[0], placed[0]), "{walked:?} {placed:?}");
        assert!(close(walked.target[2], placed[2]), "{walked:?} {placed:?}");
    }

    /// A junk yaw or distance places the creature on the player, never at a NaN.
    #[test]
    fn a_non_finite_input_places_the_creature_on_the_player_rather_than_nowhere() {
        let at = [1.0, 2.0, 3.0];
        assert_eq!(ahead_of(at, f32::NAN, 3.0), at);
        assert_eq!(ahead_of(at, 0.0, f32::INFINITY), at);
    }

    #[test]
    fn a_resting_stick_is_no_input_and_a_pushed_one_is() {
        assert_eq!(Stick::from_xinput(0, 0), None);
        assert_eq!(Stick::from_xinput(3000, 2000), None, "inside the deadzone");
        let pushed = Stick::from_xinput(0, 32767).expect("full forward is input");
        assert!(close(pushed.x, 0.0) && close(pushed.y, 1.0));
    }

    #[test]
    fn the_deadzone_is_radial_not_per_axis() {
        // Each axis alone is under the threshold; together they are over it.
        let each = STICK_DEADZONE * 0.8;
        let stick = Stick::from_axes(each, each).expect("the diagonal is outside the deadzone");
        assert!(close(stick.x, stick.y), "and it stays diagonal");
        assert_eq!(Stick::from_axes(each, 0.0), None, "one axis alone is not");
    }

    /// A square-gated stick reads past 1.0 in the corners; the request must not get longer there.
    #[test]
    fn a_corner_deflection_is_clamped_to_unit_length() {
        let corner = Stick::from_axes(1.0, 1.0).expect("a corner is input");
        assert!(close(corner.x.hypot(corner.y), 1.0));
        let half = Stick::from_axes(0.0, 0.5).expect("half forward is input");
        assert!(close(half.y, 0.5), "a half push stays a half push");
    }

    /// NaN out of a bad read must not become a NaN move target.
    #[test]
    fn a_non_finite_axis_is_not_input() {
        assert_eq!(Stick::from_axes(f32::NAN, 0.0), None);
        assert_eq!(Stick::from_axes(0.0, f32::INFINITY), None);
    }

    /// The basis: yaw 0 faces `-Z`, a quarter turn faces `-X`, and Y is never touched.
    #[test]
    fn forward_is_minus_z_at_yaw_zero_and_minus_x_a_quarter_turn_later() {
        let at = [10.0, 5.0, -20.0];
        let forward = Stick::from_axes(0.0, 1.0);
        let ahead = drive(at, 0.0, forward, 1.0);
        assert!(ahead.moving());
        assert!(close(ahead.target[0], 10.0), "{:?}", ahead.target);
        assert!(close(ahead.target[1], 5.0), "height is never written");
        assert!(close(ahead.target[2], -20.0 - REACH), "{:?}", ahead.target);

        let turned = drive(at, core::f32::consts::FRAC_PI_2, forward, 1.0);
        assert!(close(turned.target[0], 10.0 - REACH), "{:?}", turned.target);
        assert!(close(turned.target[2], -20.0), "{:?}", turned.target);
    }

    /// Right on the stick is right of the body.
    #[test]
    fn right_on_the_stick_is_the_bodys_own_right_which_is_minus_x_at_yaw_zero() {
        let at = [0.0, 0.0, 0.0];
        let right = drive(at, 0.0, Stick::from_axes(1.0, 0.0), 1.0);
        assert!(close(right.target[0], -REACH), "{:?}", right.target);
        assert!(close(right.target[2], 0.0), "{:?}", right.target);
        let left = drive(at, 0.0, Stick::from_axes(-1.0, 0.0), 1.0);
        assert!(close(left.target[0], REACH), "{:?}", left.target);
    }

    /// The measured observable: a left push turns the body counter-clockwise viewed from above
    /// (fails if `right` is re-derived from `forward x up`).
    #[test]
    fn a_left_push_turns_the_body_counter_clockwise() {
        let at = [0.0, 0.0, 0.0];
        for yaw in [0.0_f32, 1.0, -2.296, 3.0] {
            let left = drive(at, yaw, Stick::from_axes(-1.0, 0.0), 1.0);
            let (sin, cos) = yaw.sin_cos();
            // forward x target about +Y, forward = (-sin, -cos); positive is counter-clockwise.
            let cross = (-sin) * left.target[2] - (-cos) * left.target[0];
            assert!(
                cross > 0.0,
                "yaw {yaw} turned the wrong way: {:?}",
                left.target
            );
        }
    }

    /// Releasing the stick stops the creature.
    #[test]
    fn no_stick_asks_for_the_creatures_own_position_so_it_stops() {
        let at = [1.5, 2.5, 3.5];
        let idle = drive(at, 1.0, None, 1.0);
        assert!(!idle.moving());
        assert_eq!(idle.target, at, "arrived, by construction");
    }

    /// `speed_scale` lengthens the leash, and a junk one must not produce a junk target.
    #[test]
    fn speed_scale_scales_the_reach_and_nonsense_stops_the_creature() {
        let at = [0.0, 0.0, 0.0];
        let forward = Stick::from_axes(0.0, 1.0);
        let doubled = drive(at, 0.0, forward, 2.0);
        assert!(close(doubled.target[2], -REACH * 2.0));
        for junk in [0.0, -1.0, f32::NAN] {
            let out = drive(at, 0.0, forward, junk);
            assert!(!out.moving(), "{junk}");
            assert_eq!(out.target, at, "{junk}");
        }
    }

    /// A creature whose yaw could not be read must not be sent somewhere arbitrary.
    #[test]
    fn a_non_finite_yaw_stops_the_creature_rather_than_guessing_a_heading() {
        let at = [4.0, 0.0, 4.0];
        let out = drive(at, f32::NAN, Stick::from_axes(0.0, 1.0), 1.0);
        assert!(!out.moving());
        assert_eq!(out.target, at);
    }

    /// The target stays finite, one reach away, at every heading.
    #[test]
    fn every_heading_produces_a_finite_target() {
        for step in 0..64u8 {
            let yaw = core::f32::consts::TAU * f32::from(step) / 64.0;
            let out = drive([100.0, -3.0, 7.0], yaw, Stick::from_axes(0.6, -0.8), 1.0);
            assert!(out.moving());
            assert!(out.target.iter().all(|v| v.is_finite()), "yaw {yaw}");
            let dx = out.target[0] - 100.0;
            let dz = out.target[2] - 7.0;
            assert!(close(dx.hypot(dz), REACH), "yaw {yaw}");
        }
    }

    /// A frame asking for movement carries a non-zero `walkType`, the gate.
    #[test]
    fn a_moving_frame_never_carries_the_stop_gait() {
        let at = [0.0, 0.0, 0.0];
        for (x, y) in [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-0.7, 0.7), (0.3, 0.3)] {
            let Some(stick) = Stick::from_axes(x, y) else {
                continue;
            };
            let out = drive(at, 0.0, Some(stick), 1.0);
            assert!(out.moving(), "({x}, {y})");
            assert_ne!(out.walk_type, ai_ins::WALK_TYPE_STOP, "({x}, {y})");
        }
    }

    /// ...and every frame that is not moving carries the stop gait.
    #[test]
    fn every_non_moving_frame_carries_the_stop_gait_and_the_bodys_own_position() {
        let at = [1.5, 2.5, 3.5];
        let stops = [
            drive(at, 1.0, None, 1.0),
            drive(at, f32::NAN, Stick::from_axes(0.0, 1.0), 1.0),
            drive(at, 0.0, Stick::from_axes(0.0, 1.0), -1.0),
            IntentWrite::stopped(at),
        ];
        for out in stops {
            assert!(!out.moving());
            assert_eq!(out.walk_type, ai_ins::WALK_TYPE_STOP);
            assert_eq!(out.target, at, "arrived, by construction");
        }
    }

    /// Half deflection or less walks, past it runs.
    #[test]
    fn a_gentle_push_walks_and_a_hard_one_runs() {
        let at = [0.0, 0.0, 0.0];
        let gait = |x: f32, y: f32| drive(at, 0.0, Stick::from_axes(x, y), 1.0).walk_type;
        assert_eq!(gait(0.0, 0.3), ai_ins::WALK_TYPE_WALK);
        assert_eq!(
            gait(0.0, RUN_DEFLECTION),
            ai_ins::WALK_TYPE_WALK,
            "at, not past"
        );
        assert_eq!(gait(0.0, 1.0), ai_ins::WALK_TYPE_RUN);
        // A corner is clamped to unit length, so it runs rather than reading as 1.41.
        assert_eq!(gait(1.0, 1.0), ai_ins::WALK_TYPE_RUN);
    }

    /// Every frame, stopped ones included, carries `TARGET_SELF`.
    #[test]
    fn every_frame_asks_the_body_to_face_where_it_was_told_to_walk() {
        let at = [0.0, 0.0, 0.0];
        for out in [
            drive(at, 0.0, Stick::from_axes(0.0, 1.0), 1.0),
            drive(at, 0.0, None, 1.0),
            IntentWrite::stopped(at),
        ] {
            assert_eq!(out.turn_target, ai_ins::TURN_TARGET_SELF);
        }
    }

    /// The staged vector's length is one of the engine's own three, and it tracks the gait.
    #[test]
    fn the_staged_move_vector_is_one_of_the_three_lengths_the_engine_writes() {
        let at = [0.0, 0.0, 0.0];
        let run = drive(at, 0.0, Stick::from_axes(0.0, 1.0), 1.0);
        assert_eq!(run.walk_type, ai_ins::WALK_TYPE_RUN);
        assert!(close(run.gait_scale(), 1.0));

        let walk = drive(at, 0.0, Stick::from_axes(0.0, 0.3), 1.0);
        assert_eq!(walk.walk_type, ai_ins::WALK_TYPE_WALK);
        assert!(close(walk.gait_scale(), WALK_SPEED_SCALE));

        assert!(close(IntentWrite::stopped(at).gait_scale(), 0.0));
        assert!(close(drive(at, 0.0, None, 1.0).gait_scale(), 0.0));

        assert!(close(WALK_SPEED_SCALE, 0.5));
        assert!(walk.gait_scale() < run.gait_scale());
    }

    /// Two angles equal modulo a full turn, within a millirad.
    fn wrapped_close(a: f32, b: f32) -> bool {
        use core::f32::consts::{PI, TAU};
        let mut delta = (a - b) % TAU;
        if delta > PI {
            delta -= TAU;
        }
        if delta < -PI {
            delta += TAU;
        }
        delta.abs() < 1e-3
    }

    /// The basis, pinned to the engine's own equation: `FUN_1402c9410` stores
    /// `atan2f(d.x, d.z) + PI` into `aiIns+0xc3f0` and `FUN_1403d0250` turns the body by
    /// `aiIns[0xc3f0] - ChrIns::GetOrientation()`:
    ///
    /// ```text
    /// a body already facing d is a body whose turn delta is zero,
    ///   so  yaw == atan2(d.x, d.z) + PI   for d = the direction it faces.
    /// ```
    ///
    /// A flipped sign in [`ahead_of`] or [`intent`] fails this by exactly PI.
    #[test]
    fn the_forward_direction_satisfies_the_engines_own_facing_equation() {
        use core::f32::consts::PI;
        let origin = [0.0, 0.0, 0.0];
        for step in 0..32u8 {
            let yaw = core::f32::consts::TAU * f32::from(step) / 32.0 - PI;
            // `ahead_of` places a point in the direction the body faces...
            let placed = ahead_of(origin, yaw, 5.0);
            assert!(
                wrapped_close(placed[0].atan2(placed[2]) + PI, yaw),
                "ahead_of at yaw {yaw}: {placed:?}"
            );
            // ...and a full-forward stick walks toward that same direction.
            let walked = drive(origin, yaw, Stick::from_axes(0.0, 1.0), 1.0);
            assert!(
                wrapped_close(walked.target[0].atan2(walked.target[2]) + PI, yaw),
                "intent at yaw {yaw}: {:?}",
                walked.target
            );
        }
    }

    /// `yaw_of_quaternion` must invert the rotation the engine builds from a heading.
    ///
    /// A yaw of `psi` about `+Y` is the quaternion `(0, sin(psi/2), 0, cos(psi/2))`, and
    /// `CSChrPhysicsModule::GetTargetOrientation` into `EulerFromTransformationMatrix` reports
    /// `psi` back for it.
    #[test]
    fn a_pure_yaw_quaternion_decodes_to_the_yaw_it_was_built_from() {
        use core::f32::consts::PI;
        for step in 0..32u8 {
            let psi = core::f32::consts::TAU * f32::from(step) / 32.0 - PI;
            let (half_sin, half_cos) = (psi * 0.5).sin_cos();
            let decoded =
                yaw_of_quaternion([0.0, half_sin, 0.0, half_cos]).expect("a unit quaternion");
            assert!(wrapped_close(decoded, psi), "{psi} decoded to {decoded}");
        }
        // The identity quaternion is heading zero, not a refusal.
        assert_eq!(yaw_of_quaternion([0.0, 0.0, 0.0, 1.0]), Some(0.0));
    }

    /// The decoded heading agrees with `GetForward` (minus the image of local `+Z`), computed
    /// straight from the quaternion.
    #[test]
    fn the_decoded_heading_points_where_getforward_points() {
        // A yaw, and a yaw with a pitch on top of it: the heading must stay horizontal.
        for q in [
            [0.0f32, 0.382_683_4, 0.0, 0.923_879_5],
            [0.130_526_2, 0.353_553_4, -0.146_446_6, 0.914_527_3],
        ] {
            let [x, y, z, w] = q;
            // row3 = the image of local +Z; forward is its negation.
            let row3_x = 2.0 * w.mul_add(y, x * z);
            let row3_z = 2.0f32.mul_add(-x.mul_add(x, y * y), 1.0);
            let (forward_x, forward_z) = (-row3_x, -row3_z);

            let yaw = yaw_of_quaternion(q).expect("a unit quaternion");
            let placed = ahead_of([0.0, 0.0, 0.0], yaw, 1.0);
            let scale = forward_x.hypot(forward_z);
            assert!(close(placed[0], forward_x / scale), "{q:?} gave {placed:?}");
            assert!(close(placed[2], forward_z / scale), "{q:?} gave {placed:?}");
        }
    }

    /// Only a unit quaternion is a heading; `(0,0,0,0)` (what `CSChrPhysicsModule+0x2d0` reads on a
    /// live character) is refused.
    #[test]
    fn only_a_unit_quaternion_is_a_heading() {
        assert_eq!(
            yaw_of_quaternion([0.0, 0.0, 0.0, 0.0]),
            None,
            "the dead field"
        );
        assert!(yaw_of_quaternion([0.5, 0.5, 0.5, 0.5]).is_some());
        assert_eq!(yaw_of_quaternion([3.0, 0.0, 0.0, 0.0]), None, "not unit");
        assert_eq!(yaw_of_quaternion([f32::NAN, 0.0, 0.0, 1.0]), None);
        assert_eq!(yaw_of_quaternion([0.0, 0.0, f32::INFINITY, 0.0]), None);
        // A quarter turn about X stands the body on its nose: no horizontal heading.
        let quarter = core::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(yaw_of_quaternion([quarter, 0.0, 0.0, quarter]), None);
        // A half turn about X is upside down but faces +Z, yaw PI.
        let upside_down = yaw_of_quaternion([1.0, 0.0, 0.0, 0.0]).expect("still has a heading");
        assert!(wrapped_close(upside_down, core::f32::consts::PI));
    }

    /// `turn_deadzone_deg` straightens a nearly-forward push into an exactly-forward one.
    #[test]
    fn a_push_inside_the_turn_deadzone_asks_for_no_turn_at_all() {
        let at = [0.0, 0.0, 0.0];
        // Ten degrees off forward, with the deadzone at twenty.
        let off = 10.0_f32.to_radians();
        let nudged = Stick::from_axes(off.sin(), off.cos());
        let straightened = intent(at, 0.0, nudged, 1.0, 20.0);
        // Yaw 0 faces -Z, so "no turn asked for" is a target with no X component at all.
        assert!(close(straightened.target[0], 0.0), "{straightened:?}");
        assert!(close(straightened.target[2], -REACH), "{straightened:?}");
        // Outside the deadzone it keeps its angle (right is `-X` at yaw 0).
        let kept = intent(at, 0.0, nudged, 1.0, 5.0);
        assert!(kept.target[0] < -0.1, "{kept:?}");
    }

    /// Straightening keeps the gait and the reach.
    #[test]
    fn the_turn_deadzone_changes_the_heading_and_not_the_gait_or_the_reach() {
        let at = [0.0, 0.0, 0.0];
        let off = 5.0_f32.to_radians();
        for magnitude in [0.3_f32, 0.5, 0.9, 1.0] {
            let stick = Stick::from_axes(off.sin() * magnitude, off.cos() * magnitude);
            let free = intent(at, 0.0, stick, 1.0, 0.0);
            let snapped = intent(at, 0.0, stick, 1.0, 20.0);
            assert_eq!(free.walk_type, snapped.walk_type, "{magnitude}");
            let reach = |w: IntentWrite| w.target[0].hypot(w.target[2]);
            assert!(close(reach(free), reach(snapped)), "{magnitude}");
        }
    }

    /// A junk deadzone leaves the push alone (`NaN` comparisons are false).
    #[test]
    fn a_non_finite_turn_deadzone_leaves_the_push_alone() {
        let at = [0.0, 0.0, 0.0];
        let right = Stick::from_axes(1.0, 0.0);
        for junk in [f32::NAN, f32::INFINITY, -1.0] {
            let out = intent(at, 0.0, right, 1.0, junk);
            assert!(out.moving(), "{junk}");
            assert!(close(out.target[0], -REACH), "{junk} {out:?}");
        }
    }
}
