//! The lock-on reticle's fallback anchor: the player's body, scaled to the creature's height.
//!
//! An address or `FUN_` name here is 1.16.2 unless labelled; none is called.
//!
//! # What the reticle is on
//!
//! The player's own body. `WorldChrManDbg+0xb8 camOverrideChrIns` makes the possessed creature the
//! lock-on subject:
//! `LockTgtMan`'s per-frame update (1.16.2 `FUN_140716260`, 1.17 `0x1407170b0`) opens by calling
//! `WorldChrManImp::GetMainPlayerIns` (1.16.2 `0x140507ff0`), which returns the override when one
//! is set and only falls back to the raw `+0x1e508 mainPlayerIns`. So every candidate the search
//! considers is measured against the creature -- and the one self-test in the whole scan is
//! `CMP R14,R15` at 1.16.2 `0x1407166e3`, raw pointer identity against that same overridden
//! pointer. The real `PlayerIns`, co-located with the creature and still lock-on-able, is not
//! excluded, so it is the nearest legal target: a 1.5 m body at the bottom of a 12 m dragon.
//!
//! The scan's other filter, `CS::ChrIns::CanTargetTeamType(subject, candidate)`, is what
//! [`crate::possess::layout::chr_ins::TEAM_TYPE_CHARMED`] fixes: while it holds, the body is not a
//! candidate. This scale is the fallback for when that byte does not read or a network
//! `TemporaryTeamType` slot outranks it in `GetTeamType`.
//!
//! # Why the reticle cannot be moved directly
//!
//! Its world position is a dummy polygon on the target's model. `CS::ChrSlotSys::AddActPntSlot`
//! (`0x140499980`) registers each character's lock points over the dummy-id range `0xdc..0xe4`
//! (220..228), selected per character by `NpcParam.lockGazePoint0..7`; `FUN_14049ce50` resolves
//! each one through `ChrIns::GetDmypolyPosition` and caches the result at `ActPntNode+0x00`; and
//! `FUN_140716260` copies that vector into the subject's `ChrIns+0xd0 lockOnTargetPos`. There is
//! no per-character "lock point offset" field anywhere in that chain -- the one offset field in
//! the neighbourhood, `ChrCtrl+0x1a0 lockOnTagOffset`, is added by
//! `CS::CSFeManImp::UpdateChrEnemyTagEntries` (`0x140776a30`) to the name/HP tag, which uses
//! dummy 210 (`MOV dword ptr [RSP+0x20],0xd2` at `0x140776c58`).
//!
//! # The lever: body scale
//!
//! `CS::ChrCtrl::RecalculateChrMatrix` builds `ChrCtrl.modelMatrix` from the physics matrix,
//! `verticalPositionOffset` and `scaleSize{X,Y,Z}`, and copies it into
//! `locationMtx44ChrEntity->mtx`, the root `GetLocationMdlDmypolyModifier` resolves dummies against,
//! so scaling the body moves its lock-gaze dummies. Only `Y` is written; see [`worn_scale`].
//!
//! `verticalPositionOffset` is recomputed every frame by `FUN_1403cbc50` (`= offsetY` from
//! `NpcParam.hitYOffset`, then `+= footIkCorrection`). `scaleSize`'s only writers are the
//! `ChrCtrl` constructor's `1.0` and `ChrCtrl::SetScaleSize`, whose single caller (`FUN_1403f74a0`
//! <- `FUN_140403320`) is character construction, so it holds once written.
//!
//! Render-only: `SetScaleSize` writes `ChrCtrl+0x2d4..0x2dc` and mirrors to
//! `CSChrDataModule+0x54..0x5c`, touching no `CSChrPhysicsModule` field, so the hknp capsule,
//! hurtbox and `hitHeight` do not move (`bd` `possession-camera-size-adaptation-levers-2026-09-01`).
//!
//! # The scale
//!
//! [`scale_for`] is `creature hitHeight / player hitHeight`; the player model's own lock-gaze dummy
//! scales with it, so no centre is chosen here. `hitHeight` is the only scalar proportional to
//! model size: no chr-scale param exists in the 179 paramdefs, and the FLVER bounding box is
//! degenerate (`FLT_MAX`) on eleven chrs including `c0000` (as in [`crate::camera::geometry`]). It
//! is the physics capsule, so on a long-necked creature the reticle sits below the visual centre.

// Pure arithmetic, ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::camera::geometry::MAX_PLAUSIBLE_HEIGHT;

/// Smallest height that is a creature rather than a broken row (the shortest shipped is about
/// 0.6 m).
pub(crate) const MIN_PLAUSIBLE_HEIGHT: f32 = 0.05;

/// The widest scale either way: the tallest shipped creature (59 m, `c4450`) is about 39x a 1.5 m
/// player; this catches modded or corrupt rows.
pub(crate) const MAX_SCALE: f32 = 64.0;
pub(crate) const MIN_SCALE: f32 = 1.0 / MAX_SCALE;

/// The scale that puts the possessing player's body at the creature's size. `None` when either
/// height is implausible (`hitHeight` reads zero until `InitForEnemy` applies `NpcParam`).
#[must_use]
pub(crate) fn scale_for(creature_height: f32, player_height: f32) -> Option<f32> {
    let plausible = |height: f32| {
        height.is_finite() && (MIN_PLAUSIBLE_HEIGHT..=MAX_PLAUSIBLE_HEIGHT).contains(&height)
    };
    if !plausible(creature_height) || !plausible(player_height) {
        return None;
    }
    Some((creature_height / player_height).clamp(MIN_SCALE, MAX_SCALE))
}

/// Is this scale different enough from the one already in force to be worth writing?
///
/// A player-sized creature is a no-op rather than a write of `1.0000001`.
#[must_use]
pub(crate) fn worth_applying(scale: f32) -> bool {
    (scale - 1.0).abs() > 0.001
}

/// The scale to write, given what the body is already carrying.
///
/// `Y` only: the lock-gaze dummies sit on the centreline, and scaling `X`/`Z` would enlarge the
/// body for the shadow pass, the exported AABB (`CSFD4LocationGxModelMatricesAndAabbExporter`),
/// culling and VFX attach points. Multiplied onto `original` (another mod may have scaled it).
#[must_use]
pub(crate) fn worn_scale(original: [f32; 3], scale: f32) -> [f32; 3] {
    [original[0], original[1] * scale, original[2]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::geometry::PLAYER_HIT_HEIGHT;

    /// `c4500`'s `hitHeight` is 12.0 against the player's 1.5: the body is worn at 8x.
    #[test]
    fn a_flying_dragon_scales_the_body_by_eight() {
        let scale = scale_for(12.0, PLAYER_HIT_HEIGHT).expect("both heights are plausible");
        assert!((scale - 8.0).abs() < 1e-6, "{scale}");
        assert!(worth_applying(scale));
    }

    /// Possessing something player-sized changes nothing.
    #[test]
    fn a_body_the_players_own_size_is_left_alone() {
        let scale = scale_for(PLAYER_HIT_HEIGHT, PLAYER_HIT_HEIGHT).expect("plausible");
        assert!((scale - 1.0).abs() < f32::EPSILON, "{scale}");
        assert!(!worth_applying(scale));
    }

    /// A creature smaller than the player shrinks the body.
    #[test]
    fn a_creature_smaller_than_the_player_shrinks_the_body() {
        let scale = scale_for(1.0, PLAYER_HIT_HEIGHT).expect("plausible");
        assert!(scale < 1.0, "{scale}");
        assert!(worth_applying(scale));
    }

    /// A failed read is not a scale of zero.
    #[test]
    fn an_unreadable_height_refuses_rather_than_collapsing_the_body() {
        assert_eq!(scale_for(0.0, PLAYER_HIT_HEIGHT), None);
        assert_eq!(scale_for(12.0, 0.0), None);
        assert_eq!(scale_for(f32::NAN, PLAYER_HIT_HEIGHT), None);
        assert_eq!(scale_for(12.0, f32::NAN), None);
        assert_eq!(scale_for(f32::INFINITY, PLAYER_HIT_HEIGHT), None);
        assert_eq!(scale_for(-3.0, PLAYER_HIT_HEIGHT), None);
    }

    #[test]
    fn only_the_vertical_axis_is_touched_and_it_composes_with_what_was_there() {
        assert_eq!(worn_scale([1.0, 1.0, 1.0], 8.0), [1.0, 8.0, 1.0]);
        assert_eq!(worn_scale([2.0, 3.0, 2.0], 4.0), [2.0, 12.0, 2.0]);
    }

    /// The tallest shipped creature is inside the band.
    #[test]
    fn the_tallest_shipped_creature_is_not_clamped() {
        let tallest = 59.0;
        let scale = scale_for(tallest, PLAYER_HIT_HEIGHT).expect("plausible");
        assert!(
            (scale - tallest / PLAYER_HIT_HEIGHT).abs() < 1e-4,
            "{scale}"
        );
        assert!(scale < MAX_SCALE, "{scale}");
    }

    /// An implausible height is refused; an extreme ratio is clamped.
    #[test]
    fn an_implausible_height_is_refused_and_an_extreme_ratio_is_clamped() {
        assert_eq!(
            scale_for(MAX_PLAUSIBLE_HEIGHT + 1.0, PLAYER_HIT_HEIGHT),
            None
        );
        // Plausible heights whose ratio is extreme: a 200 m subject worn by a 0.05 m body.
        let scale = scale_for(MAX_PLAUSIBLE_HEIGHT, MIN_PLAUSIBLE_HEIGHT).expect("plausible");
        assert!((scale - MAX_SCALE).abs() < f32::EPSILON, "{scale}");
    }
}
