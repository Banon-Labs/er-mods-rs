//! The size law: one creature height in, one camera row out. Pure arithmetic, no game.
//!
//! # The composition it holds
//!
//! `LockCamParam` row 0 puts the camera 3.8 m from a pivot 1.45 m up a 1.5 m body with a 48-degree
//! vertical FOV: `tan(24 deg) = 0.4452`, so the frame is 1.6919 m tall above centre at 3.8 m, the
//! head sits 0.05 m (2.96%) above centre, and the headroom is `(1 - 0.0296) * 1.6919 = 1.642 m`,
//! 1.09 subject heights (the user described it as "at least a full character's height").
//!
//! # The law
//!
//! For a subject of height `H`:
//!
//! 1. The head lands in the same place on screen: `(H - pivot) / distance == (1.5 - 1.45) / 3.8`,
//!    solved for [`Shape::pivot_height`].
//! 2. The headroom is the same fraction of `H`, so `distance = 3.8 * H / 1.5`.
//!
//! That is similarity: neither the FOV (copied from the base row) nor the camera pitch appears in
//! the answer. Condition 1 is solved against the distance actually used, so when the clearance
//! floor, the ceiling or `camera_distance_scale` moves the distance, the shot gets wider or
//! tighter but the head stays framed.
//!
//! # Anchor numbers
//!
//! | constant | value | source |
//! |---|---|---|
//! | [`PLAYER_HIT_HEIGHT`] | 1.5 | `NpcParam` row 0 (`c0000`, the player) `hitHeight` |
//! | [`PLAYER_CAM_DIST`] | 3.8 | `LockCamParam` row 0 `camDistTarget` |
//! | [`PLAYER_PIVOT`] | 1.45 | `LockCamParam` row 0 `chrOrgOffset_Y` |
//! | [`PLAYER_FOV_Y_DEG`] | 48.0 | `LockCamParam` row 0 `camFovY` |
//!
//! Read them back with `python3 scripts/er-param-read.py LockCamParam --row 0`. `camFovY` is a
//! vertical angle in degrees: `CS::ChrExFollowCam::ApplyZoomLerp` (1.16.2 `0x1403b7560`)
//! multiplies it by `GLOBAL_DegreeToRadian` into `CSCam.fov`, and `CS::CSPersCam::ToPerspective`
//! (`0x1403e9ac0`) builds `m11 = cot(fov/2)` and `m00 = cot(fov/2) / aspectRatio`.
//!
//! # Not the vanilla `lockCameraParamId` rows
//!
//! The 155 `NpcParam` rows naming a `lockCameraParamId` fit `camDistTarget ~ 3.75 * H^0.10` with
//! `chrOrgOffset_Y` flat at 1.3-2.15 m, but those rows are selected by the target and applied to
//! the subject, which in vanilla is always the 1.5 m player. They do confirm `camFovY` does not
//! move with size (48-50 across the range).
//!
//! # Checked over every possessable creature
//!
//! `scripts/er-possess-camera-framing.py` runs the law over the 405 creatures in
//! `data/moveset.tbl` with a usable height (0.30 m to 59.00 m, median 2.00 m): head at `+0.0296`
//! half-frames, headroom `1.0946` heights, except `c5472`/`c6082` Great Dragonfly (0.8 m tall,
//! 2.0 m wide), where the clearance floor widens it to 1.35. Pinned by
//! [`tests::the_framing_is_the_players_for_every_size_the_game_ships`].
//!
//! # What it does not do
//!
//! * It writes no pitch limit. `ChrExFollowCam.anglesEuler.x` comes from `angleFromXZPlane`
//!   (1.16.2 `0x1403b0b70`), `atan2(v.y, |v.xz|)` negated for `v` camera-to-target, so positive is
//!   the camera above looking down. `applyControlMovement` (1.16.2 `0x1403b7be0`) clamps it below
//!   by `+0x258` (where `ApplyZoomLerp` writes `rotRangeMinX`) and above by `+0x25c`, which the
//!   constructor fixes at `0x3f9c61aa` = 1.2217 rad = +70 degrees and nothing else writes (same on
//!   1.17 at `+0x10`: `uv run --with capstone python3 scripts/scan-struct-field-access.py --image
//!   eldenring-deobf-1.17.bin --range 0x1403b0000-0x1403c0000 --disp 0x258,0x25c,0x2d4`). So
//!   `rotRangeMinX` limits how far below the camera may drop; the framing is pitch-invariant, and a
//!   map region's narrowed pitch range survives a possession.
//! * It follows the physics capsule (`hitHeight`), not the model. FLVER bounding box against
//!   `NpcParam.hitHeight` over 400 chrs (`scripts/chr-flver-bbox-census.py` +
//!   `scripts/chr-hitheight-bbox-ratio.py`): ratio 0.24 to 12.4 (p10 0.89, p90 2.08), median
//!   1.15/1.20/1.17/1.26/1.06/1.18 across 0-1/1-2/2-4/4-8/8-15/15+ m, rank correlation with height
//!   -0.03. A size-independent scatter is a per-creature constant, which
//!   `[chr.cNNNN].camera_distance_scale` covers (`c3670`'s 12.4 is wings and props in the
//!   bind-pose extent). No chr-scale param exists in the 179 paramdefs, and the bbox is degenerate
//!   (`FLT_MAX`, `meshCount = 0`) on eleven chrs including `c0000`. The lock-on manager also uses
//!   `hitHeight` for its search-origin height.
//! * The mount blend: `ApplyZoomLerp`'s branch for `ChrExFollowCam+0x488` adds a constructor-cached
//!   delta and clamps the pivot to 10 m, so a giant possessed while mounted gets a clamped shot
//!   (unmeasured).

// Pure arithmetic; ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::settings::CameraSettings;

/// `NpcParam` row 0 (`c0000`) `hitHeight` -- the player's physics capsule, in metres. Every
/// creature's size is expressed as a multiple of this.
pub(crate) const PLAYER_HIT_HEIGHT: f32 = 1.5;
/// `LockCamParam` row 0 `camDistTarget`.
pub(crate) const PLAYER_CAM_DIST: f32 = 3.8;
/// `LockCamParam` row 0 `chrOrgOffset_Y` -- the camera pivot, just below head height on a 1.5 m
/// body.
pub(crate) const PLAYER_PIVOT: f32 = 1.45;
/// `LockCamParam` row 0 `camFovY`, the vertical field of view in degrees (module docs). Never
/// written and not an input to the law; it turns the law's output into screen positions.
pub(crate) const PLAYER_FOV_Y_DEG: f32 = 48.0;

/// How far the player's head sits above their camera's aim point: 0.05 m. The subtraction is
/// exact in `f32`, so [`shape`] reproduces `chrOrgOffset_Y = 1.45` to the bit at player size.
const PLAYER_HEAD_ABOVE_PIVOT: f32 = PLAYER_HIT_HEIGHT - PLAYER_PIVOT;

/// How much further out than the creature's physics radius (`CSChrPhysicsModule+0x344`, the
/// capsule's horizontal half-extent) the camera must sit.
pub(crate) const RADIUS_CLEARANCE: f32 = 1.25;
/// Nothing is framed from closer than this, whatever the per-chr scale says.
pub(crate) const MIN_DISTANCE: f32 = 0.5;
/// Heights above this are a broken or modded row (the tallest shipped is 59 m, `c4450` Walking
/// Mausoleum); clamped rather than refused.
pub(crate) const MAX_PLAUSIBLE_HEIGHT: f32 = 200.0;

/// The shipped `[camera].distance_max` default: above the law's distance at
/// [`MAX_PLAUSIBLE_HEIGHT`] (`3.8 * 200 / 1.5 = 506.67`), so it can never crop a height the law
/// accepts. Rounded up to a power of two so the shipped `er-npc-possess.toml` literal parses back
/// to the same `f32`. Pinned by
/// [`tests::the_shipped_ceiling_cannot_crop_the_tallest_creature_that_exists`].
pub(crate) const MAX_FRAMING_DISTANCE: f32 = 512.0;

/// The two `LockCamParam` fields the size law decides; the rest of the row is copied from the
/// base row (see [`crate::camera`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shape {
    /// `camDistTarget`, metres.
    pub(crate) distance: f32,
    /// `chrOrgOffset_Y`, metres above the character's origin.
    pub(crate) pivot_height: f32,
}

/// Where a [`Shape`] puts the subject on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Framing {
    /// The top of the subject, in half-screen-heights above the centre of the screen. `0.0` is
    /// dead centre, `1.0` is the top edge, and anything above `1.0` is cropped. The player's own
    /// body sits at `+0.0296`.
    pub(crate) head_screen_y: f32,
    /// The gap from the top of the subject to the top edge of the frame, measured in subject
    /// heights. The player gets `1.0946`.
    pub(crate) headroom_heights: f32,
}

/// Why a possession is framed with the vanilla camera; each is named in
/// `er-npc-possess.derived.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// `[camera].enabled = false`.
    Disabled,
    /// The running build is not 2.7.2.0, so no offset table applies.
    UnmeasuredBuild,
    /// `CSChrPhysicsModule+0x340` did not read, or read as zero/NaN.
    NoHeight,
    /// `SoloParamRepository` is not up, or its `LockCamParam` holder has not streamed in yet.
    ParamsNotReady,
    /// Every id tried for the copy, from `crate::camera::served::SERVED_ID_FIRST` on, is a row of
    /// this regulation. Serving the copy under a row id would hand it to whatever else asks for
    /// that row, so this refuses instead.
    NoFreeId,
    /// The row the camera was using, which the copy starts from, is not in `LockCamParam`.
    BaseRowMissing,
    /// `LookupLockCamParam` could not be hooked: the build is not 2.7.2.0, its bytes do not match
    /// the windows `build.rs` generated, or MinHook declined. The log says which.
    HookUnavailable,
    /// `WorldChrMan.chrCam` (`+0x1ecf0`) or `ChrCam+0x60 chrExFollowCam` did not resolve.
    NoFollowCam,
    /// `ChrExFollowCam+0x468` would not take the write.
    WriteFailed,
}

impl Refusal {
    /// One line for the log and for the derived file.
    pub(crate) fn describe(self) -> String {
        match self {
            Self::Disabled => "[camera].enabled is false".to_owned(),
            Self::UnmeasuredBuild => {
                "this build is not 2.7.2.0, the only build the camera offsets were measured on"
                    .to_owned()
            }
            Self::NoHeight => {
                "the creature's CSChrPhysicsModule+0x340 hitHeight did not read as a positive \
                 number"
                    .to_owned()
            }
            Self::ParamsNotReady => "SoloParamRepository has not streamed the params in".to_owned(),
            Self::NoFreeId => format!(
                "every id from {} to {} is a LockCamParam row in this regulation, so there is no \
                 id to serve the camera's copy under without handing it to something else",
                crate::camera::served::SERVED_ID_FIRST,
                crate::camera::served::SERVED_ID_FIRST + crate::camera::served::SERVED_ID_TRIES - 1,
            ),
            Self::BaseRowMissing => {
                "the LockCamParam row the camera was using, which the copy is derived from, is \
                 missing"
                    .to_owned()
            }
            Self::HookUnavailable => {
                "LookupLockCamParam could not be hooked on this build, so there is no way to hand \
                 the camera a row without writing one -- er-npc-possess.log says why"
                    .to_owned()
            }
            Self::NoFollowCam => {
                "WorldChrMan.chrCam or ChrCam+0x60 chrExFollowCam did not resolve".to_owned()
            }
            Self::WriteFailed => "ChrExFollowCam+0x468 would not take the write".to_owned(),
        }
    }

    /// A short token for the derived file's key, so a reader can grep for it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::UnmeasuredBuild => "unmeasured-build",
            Self::NoHeight => "no-height",
            Self::ParamsNotReady => "params-not-ready",
            Self::NoFreeId => "no-free-id",
            Self::BaseRowMissing => "base-row-missing",
            Self::HookUnavailable => "hook-unavailable",
            Self::NoFollowCam => "no-follow-cam",
            Self::WriteFailed => "write-failed",
        }
    }
}

/// What happened to the camera for one possession, in the terms the derived file prints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Report {
    /// `CSChrPhysicsModule+0x340`, or `None` when it did not read.
    pub(crate) hit_height: Option<f32>,
    /// `CSChrPhysicsModule+0x344`.
    pub(crate) hit_radius: Option<f32>,
    /// The id the copy was served under, which is not a row of `LockCamParam`; `None` until one
    /// was picked.
    pub(crate) served_id: Option<u32>,
    /// The row the untouched fields were copied from -- whatever the camera resolved last frame,
    /// or 0 when that was unreadable.
    pub(crate) base_row: Option<u32>,
    /// The per-chr `camera_distance_scale` in force.
    pub(crate) distance_scale: f32,
    /// What was written, when something was.
    pub(crate) applied: Option<Shape>,
    /// Why nothing was, when nothing was.
    pub(crate) refusal: Option<Refusal>,
}

impl Report {
    /// A report for a possession whose camera was not adapted.
    pub(crate) const fn refused(distance_scale: f32, refusal: Refusal) -> Self {
        Self {
            hit_height: None,
            hit_radius: None,
            served_id: None,
            base_row: None,
            distance_scale,
            applied: None,
            refusal: Some(refusal),
        }
    }
}

/// The camera for a subject `hit_height` metres tall and `hit_radius` metres wide.
///
/// `None` when the height is not a usable number (three shipped `NpcParam` rows carry
/// `hitHeight = 0.0`).
pub(crate) fn shape(
    hit_height: f32,
    hit_radius: f32,
    distance_scale: f32,
    settings: CameraSettings,
) -> Option<Shape> {
    if !hit_height.is_finite() || hit_height <= 0.0 {
        return None;
    }
    let height = hit_height.min(MAX_PLAUSIBLE_HEIGHT);
    // A junk radius only costs the clearance floor.
    let radius = if hit_radius.is_finite() && hit_radius > 0.0 {
        hit_radius
    } else {
        0.0
    };
    let scale = height / PLAYER_HIT_HEIGHT;

    // The settings parser already rejects non-finite exponents.
    let exponent = if settings.distance_exponent.is_finite() {
        settings.distance_exponent
    } else {
        1.0
    };
    let per_chr = if distance_scale.is_finite() && distance_scale > 0.0 {
        distance_scale
    } else {
        1.0
    };
    let ceiling = if settings.distance_max.is_finite() && settings.distance_max > MIN_DISTANCE {
        settings.distance_max
    } else {
        f32::MAX
    };
    // The clearance floor is applied last and wins over the ceiling: inside the model is no shot.
    let distance = (PLAYER_CAM_DIST * scale.powf(exponent) * per_chr)
        .clamp(MIN_DISTANCE, ceiling)
        .max(radius * RADIUS_CLEARANCE);

    // The pivot solve (law condition 1), against the distance actually used.
    let head_above_aim = (distance / PLAYER_CAM_DIST) * PLAYER_HEAD_ABOVE_PIVOT;
    // Below the feet is reachable only with `camera_distance_scale` past ~30.
    let pivot_height = (height - head_above_aim).max(0.0);

    Some(Shape {
        distance,
        pivot_height,
    })
}

/// Where `shape` actually puts a subject of `height` metres, with the camera at `pitch_deg`.
///
/// Printed in the derived file; not an input to anything. `pitch_deg` is
/// `ChrExFollowCam.anglesEuler.x` in degrees, positive with the camera above looking down (module
/// docs). The headroom runs 1.0915 to 1.1119 across the game's -40..+70 range.
pub(crate) fn framing(shape: Shape, height: f32, pitch_deg: f32) -> Framing {
    let half_frame = (PLAYER_FOV_Y_DEG / 2.0).to_radians().tan();
    let above_aim = height - shape.pivot_height;
    let (sin_pitch, cos_pitch) = pitch_deg.to_radians().sin_cos();
    // Depth of the subject's top along the view axis.
    let depth = above_aim.mul_add(-sin_pitch, shape.distance);
    let head_screen_y = (above_aim * cos_pitch / depth) / half_frame;
    Framing {
        head_screen_y,
        headroom_heights: (1.0 - head_screen_y) * depth * half_frame / height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> CameraSettings {
        CameraSettings::default()
    }

    /// The player's own shot, the one every other shot is required to reproduce.
    fn player() -> Shape {
        shape(PLAYER_HIT_HEIGHT, 0.4, 1.0, settings()).expect("a real height")
    }

    /// A subject the size of the player comes out as `LockCamParam` row 0, to the float.
    #[test]
    fn at_player_size_the_derived_row_is_the_vanilla_row() {
        // c0000's own `NpcParam` row: hitHeight 1.5, hitRadius 0.4.
        let shape = player();
        assert_eq!(shape.distance, PLAYER_CAM_DIST);
        assert_eq!(shape.pivot_height, PLAYER_PIVOT);
    }

    /// Every size the game ships lands where the player lands: same head position, same headroom
    /// fraction. The sweep covers `NpcParam.hitHeight` over `data/moveset.tbl` (0.30 m to 59.00 m;
    /// re-derive with `scripts/er-possess-camera-framing.py`).
    #[test]
    fn the_framing_is_the_players_for_every_size_the_game_ships() {
        let want = framing(player(), PLAYER_HIT_HEIGHT, 0.0);
        // Radius zero: the size law alone; the clearance floor has its own test.
        for step in 0_u16..=400 {
            // 0.30 m (c1000 Talk Dummy) to 59.00 m (c4450 Walking Mausoleum).
            let height = 0.30 + (59.00 - 0.30) * f32::from(step) / 400.0;
            let shape = shape(height, 0.0, 1.0, settings()).expect("a real height");
            let got = framing(shape, height, 0.0);
            assert!(
                (got.head_screen_y - want.head_screen_y).abs() < 1.0e-4,
                "{height} m: head at {} half-frames, player is at {}",
                got.head_screen_y,
                want.head_screen_y
            );
            assert!(
                (got.headroom_heights - want.headroom_heights).abs() < 1.0e-3,
                "{height} m: headroom {} subject-heights, player gets {}",
                got.headroom_heights,
                want.headroom_heights
            );
        }
    }

    /// ...at every pitch: `-40` is `rotRangeMinX`, `+70` the constructor-fixed maximum at
    /// `ChrExFollowCam+0x25c`.
    #[test]
    fn the_framing_holds_across_the_whole_pitch_range() {
        for pitch in [-40.0_f32, -20.0, 0.0, 20.0, 45.0, 70.0] {
            let want = framing(player(), PLAYER_HIT_HEIGHT, pitch);
            for height in [0.3_f32, 1.5, 2.0, 7.2, 14.1, 29.0, 42.0, 59.0] {
                let shape = shape(height, 0.0, 1.0, settings()).expect("a real height");
                let got = framing(shape, height, pitch);
                assert!(
                    (got.head_screen_y - want.head_screen_y).abs() < 1.0e-4,
                    "{height} m at {pitch} deg: {} vs {}",
                    got.head_screen_y,
                    want.head_screen_y
                );
            }
        }
    }

    /// The player's composition, as the two numbers the module holds.
    #[test]
    fn the_player_framing_is_the_one_the_complaint_described() {
        let got = framing(player(), PLAYER_HIT_HEIGHT, 0.0);
        // "at least a full character's height between my head and the top of the screen"
        assert!(
            (got.headroom_heights - 1.0946).abs() < 1.0e-3,
            "{}",
            got.headroom_heights
        );
        assert!(got.headroom_heights > 1.0, "{}", got.headroom_heights);
        // ...and the head sits just above the centre of the screen, not up near the edge.
        assert!(
            (got.head_screen_y - 0.029_554).abs() < 1.0e-4,
            "{}",
            got.head_screen_y
        );
    }

    /// The shipped ceiling does not crop the tallest shipped creature (framed at 149.5 m).
    #[test]
    fn the_shipped_ceiling_cannot_crop_the_tallest_creature_that_exists() {
        // c4450, the Walking Mausoleum: the tallest `hitHeight` in the shipped regulation.
        let tallest = 59.0_f32;
        let biggest = shape(tallest, 18.0, 1.0, settings()).expect("a real height");
        assert!(
            biggest.distance < settings().distance_max,
            "{} m is at or past the {} m ceiling",
            biggest.distance,
            settings().distance_max
        );
        let want = framing(player(), PLAYER_HIT_HEIGHT, 0.0);
        let got = framing(biggest, tallest, 0.0);
        assert!(
            (got.headroom_heights - want.headroom_heights).abs() < 1.0e-3,
            "{}",
            got.headroom_heights
        );
        // ...and it sits above the law's distance at the height clamp.
        const {
            assert!(
                MAX_FRAMING_DISTANCE
                    >= PLAYER_CAM_DIST * (MAX_PLAUSIBLE_HEIGHT / PLAYER_HIT_HEIGHT),
                "the ceiling has fallen below the law it is derived from"
            );
        }
        let absurd = shape(MAX_PLAUSIBLE_HEIGHT * 10.0, 0.0, 1.0, settings()).expect("clamped");
        assert!(absurd.distance < MAX_FRAMING_DISTANCE, "{absurd:?}");
    }

    /// The clearance floor never lets the camera sit inside the physics capsule, for any of the
    /// creatures the shipped regulation actually contains.
    #[test]
    fn the_camera_clears_every_shipped_creatures_own_radius() {
        // (chr, hitHeight, hitRadius) straight out of `NpcParam`, biggest first.
        const CREATURES: [(u32, f32, f32); 9] = [
            (4450, 59.0, 18.0),
            (4504, 42.0, 17.0),
            (4760, 29.0, 10.0),
            (4501, 14.0, 14.0),
            (4500, 12.0, 12.0),
            (4520, 10.0, 10.0),
            (4600, 7.2, 1.8),
            (5210, 2.4, 3.5),
            // Wider than the law's own distance; the floor pushes the camera out.
            (5472, 0.8, 2.0),
        ];
        for (chr, height, radius) in CREATURES {
            let shape = shape(height, radius, 1.0, settings()).expect("a real height");
            assert!(
                shape.distance > radius,
                "c{chr}: camera at {} is inside a {radius} m radius",
                shape.distance
            );
        }
    }

    /// A camera the clearance floor pushed out still frames the head, wider than the player's.
    #[test]
    fn a_camera_pushed_out_by_the_floor_frames_wider_rather_than_cropping() {
        let want = framing(player(), PLAYER_HIT_HEIGHT, 0.0);
        // c5472 Great Dragonfly: 0.8 m tall, 2.0 m wide, so the floor beats the law.
        let pushed = shape(0.8, 2.0, 1.0, settings()).expect("a real height");
        assert_eq!(pushed.distance, 2.0 * RADIUS_CLEARANCE);
        let got = framing(pushed, 0.8, 0.0);
        assert!(
            (got.head_screen_y - want.head_screen_y).abs() < 1.0e-4,
            "{}",
            got.head_screen_y
        );
        assert!(
            got.headroom_heights > want.headroom_heights,
            "{} vs {}",
            got.headroom_heights,
            want.headroom_heights
        );
    }

    /// A ceiling low enough to pull the camera in still frames the head.
    #[test]
    fn a_camera_pulled_in_by_the_ceiling_still_frames_the_head() {
        let tight = CameraSettings {
            distance_max: 20.0,
            ..settings()
        };
        let want = framing(player(), PLAYER_HIT_HEIGHT, 0.0);
        let cropped = shape(29.0, 0.0, 1.0, tight).expect("a real height");
        assert_eq!(cropped.distance, 20.0, "the ceiling decided this one");
        let got = framing(cropped, 29.0, 0.0);
        assert!(
            (got.head_screen_y - want.head_screen_y).abs() < 1.0e-4,
            "the head must not be cropped by a low ceiling: {}",
            got.head_screen_y
        );
        // Less headroom, reported.
        assert!(
            got.headroom_heights < want.headroom_heights,
            "{}",
            got.headroom_heights
        );
    }

    /// The clearance floor beats the ceiling, because a camera inside the model is not a shot.
    #[test]
    fn the_radius_floor_wins_over_the_distance_ceiling() {
        let tight = CameraSettings {
            distance_max: 6.0,
            ..settings()
        };
        // c4504: 42 m tall, 17 m wide. The ceiling would put the camera 6 m out, well inside it.
        let shape = shape(42.0, 17.0, 1.0, tight).expect("a real height");
        assert_eq!(shape.distance, 17.0 * RADIUS_CLEARANCE);
    }

    /// Bigger is further away and pivots higher, monotonically; a sanity floor under
    /// [`the_framing_is_the_players_for_every_size_the_game_ships`].
    #[test]
    fn distance_and_pivot_rise_with_size() {
        let heights = [0.6_f32, 1.0, 1.5, 1.9, 3.6, 7.2, 12.0, 29.0, 59.0];
        let mut previous: Option<Shape> = None;
        for height in heights {
            let shape = shape(height, 0.0, 1.0, settings()).expect("a real height");
            if let Some(before) = previous {
                assert!(
                    shape.distance > before.distance,
                    "{height} m: {} is not further than {}",
                    shape.distance,
                    before.distance
                );
                assert!(
                    shape.pivot_height > before.pivot_height,
                    "{height} m: pivot {} is not above {}",
                    shape.pivot_height,
                    before.pivot_height
                );
            }
            previous = Some(shape);
        }
    }

    /// The pivot is the player's fraction of the body; a `0.65 * height` chest pivot puts a 29 m
    /// subject's head at `+0.31` half-frames instead of `+0.03`.
    #[test]
    fn a_big_body_is_framed_where_the_player_is_and_not_on_its_chest() {
        let huge = shape(29.0, 0.0, 1.0, settings()).expect("h");
        let vanilla_fraction = PLAYER_PIVOT / PLAYER_HIT_HEIGHT;
        assert!(
            (huge.pivot_height - 29.0 * vanilla_fraction).abs() < 1.0e-3,
            "{}",
            huge.pivot_height
        );
        assert!(huge.pivot_height > 0.65 * 29.0, "{}", huge.pivot_height);
        let chest = Shape {
            distance: huge.distance,
            pivot_height: 0.65 * 29.0,
        };
        assert!(framing(chest, 29.0, 0.0).head_screen_y > 0.3);
        assert!(framing(huge, 29.0, 0.0).head_screen_y < 0.04);
    }

    /// The three shipped `NpcParam` rows with `hitHeight = 0.0` -- and anything a modded
    /// regulation could put there -- refuse rather than divide by it.
    #[test]
    fn an_unusable_height_yields_nothing_at_all() {
        for height in [0.0_f32, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(shape(height, 1.0, 1.0, settings()), None, "{height}");
        }
    }

    /// An absurd modded height is clamped rather than refused, and still produces finite numbers.
    #[test]
    fn an_absurd_height_is_clamped_and_stays_finite() {
        let shape = shape(1.0e9, 0.0, 1.0, settings()).expect("clamped, not refused");
        assert!(shape.distance.is_finite());
        assert!(shape.pivot_height.is_finite());
        assert!(shape.distance <= MAX_FRAMING_DISTANCE);
        // The clamp is on the height, so the shot is still the player's.
        let got = framing(shape, MAX_PLAUSIBLE_HEIGHT, 0.0);
        let want = framing(player(), PLAYER_HIT_HEIGHT, 0.0);
        assert!((got.head_screen_y - want.head_screen_y).abs() < 1.0e-4);
    }

    /// A `distance_max` below the hard floor is ignored (`f32::clamp` would panic, and the parser
    /// accepts any positive number).
    #[test]
    fn a_ceiling_below_the_hard_floor_is_ignored_rather_than_a_panic() {
        let silly = CameraSettings {
            distance_max: 0.1,
            ..settings()
        };
        let ignored = shape(12.0, 0.0, 1.0, silly).expect("a real height");
        let plain = shape(12.0, 0.0, 1.0, settings()).expect("a real height");
        assert!(ignored.distance > MIN_DISTANCE);
        assert_eq!(ignored.distance, plain.distance);
    }

    /// A junk radius costs the clearance floor and nothing else.
    #[test]
    fn a_junk_radius_does_not_poison_the_distance() {
        let clean = shape(12.0, 0.0, 1.0, settings()).expect("a real height");
        for radius in [f32::NAN, -3.0, f32::INFINITY] {
            let junk = shape(12.0, radius, 1.0, settings()).expect("a real height");
            assert!(junk.distance.is_finite(), "{radius}");
            assert_eq!(junk.distance, clean.distance, "{radius}");
        }
    }

    /// `camera_distance_scale` moves the distance both ways and the head stays framed.
    #[test]
    fn the_per_chr_scale_moves_the_distance_both_ways_without_losing_the_head() {
        let want = framing(player(), PLAYER_HIT_HEIGHT, 0.0);
        let plain = shape(12.0, 0.0, 1.0, settings()).expect("h");
        for scale in [0.5_f32, 2.0] {
            let moved = shape(12.0, 0.0, scale, settings()).expect("h");
            assert!(
                (moved.distance - plain.distance * scale).abs() < 1.0e-3,
                "{scale}"
            );
            let got = framing(moved, 12.0, 0.0);
            assert!(
                (got.head_screen_y - want.head_screen_y).abs() < 1.0e-4,
                "{scale}: {}",
                got.head_screen_y
            );
        }
    }

    /// A junk `distance_scale` falls back to 1.0 rather than producing a NaN camera.
    #[test]
    fn a_junk_per_chr_scale_falls_back_to_one() {
        let plain = shape(12.0, 0.0, 1.0, settings()).expect("h");
        for scale in [f32::NAN, 0.0, -2.0] {
            assert_eq!(
                shape(12.0, 0.0, scale, settings()).expect("h").distance,
                plain.distance,
                "{scale}"
            );
        }
    }

    /// A zero exponent turns the size law off but not the clearance floor.
    #[test]
    fn a_flat_exponent_still_clears_the_body() {
        let flat = CameraSettings {
            distance_exponent: 0.0,
            ..settings()
        };
        let shape = shape(12.0, 12.0, 1.0, flat).expect("h");
        assert_eq!(shape.distance, 12.0 * RADIUS_CLEARANCE);
    }

    /// An exponent below 1.0 tightens the shot without cropping the head.
    #[test]
    fn a_sublinear_exponent_tightens_the_shot_without_cropping_the_head() {
        let old = CameraSettings {
            distance_exponent: 0.7,
            ..settings()
        };
        let want = framing(player(), PLAYER_HIT_HEIGHT, 0.0);
        let tight = shape(29.0, 0.0, 1.0, old).expect("h");
        let plain = shape(29.0, 0.0, 1.0, settings()).expect("h");
        assert!(tight.distance < plain.distance, "0.7 is the tighter shot");
        let got = framing(tight, 29.0, 0.0);
        assert!(
            (got.head_screen_y - want.head_screen_y).abs() < 1.0e-4,
            "{}",
            got.head_screen_y
        );
        assert!(got.headroom_heights < want.headroom_heights);
    }

    /// An absurd `distance_scale` cannot put the pivot underground.
    #[test]
    fn an_absurd_distance_scale_cannot_aim_below_the_feet() {
        let shape = shape(1.5, 0.0, 500.0, settings()).expect("h");
        assert!(shape.pivot_height >= 0.0, "{shape:?}");
        assert!(shape.pivot_height.is_finite());
    }

    /// Every refusal spells itself differently, so a derived file naming one is unambiguous.
    #[test]
    fn every_refusal_has_its_own_name_and_a_sentence() {
        let all = [
            Refusal::Disabled,
            Refusal::UnmeasuredBuild,
            Refusal::NoHeight,
            Refusal::ParamsNotReady,
            Refusal::NoFreeId,
            Refusal::BaseRowMissing,
            Refusal::HookUnavailable,
            Refusal::NoFollowCam,
            Refusal::WriteFailed,
        ];
        let mut names: Vec<&str> = all.iter().copied().map(Refusal::name).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "{names:?}");
        for refusal in all {
            let sentence = refusal.describe();
            assert!(sentence.len() > 20, "{refusal:?}: {sentence}");
        }
    }
}
