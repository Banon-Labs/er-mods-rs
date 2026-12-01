//! Every game struct offset the camera layer touches, and the build gate over them (constants, as
//! in [`crate::possess::layout`], so an unmeasured build gets `None`).
//!
//! # Evidence
//!
//! Read out of the 2.7.2.0 image (`eldenring-deobf-1.17.2.bin`); the same sites were byte-proven on
//! 1.16.2 and 1.17 before that:
//!
//! * **`WorldChrMan+0x1ecf0 chrCam`** -- the 1.16.2 named dump types the field (`FUN_1404a6c30`
//!   there, 92 bytes: `UpdateRecursive`, then `GLOBAL_WorldChrMan`, then `[+chrCam]`, then a 4x4
//!   matrix copy). The same function is 2.7.2.0 `0x1404a7270`, loading `[rax+0x1ecf0]` at
//!   `0x1404a728e` off `GLOBAL_WorldChrMan` at `0x143d6d018`; see [`world_chr_man::CHR_CAM`].
//! * **`ChrCam+0x60 chrExFollowCam`** -- `CS::ChrCam::Update` is `0x1403b11d0`, and four sites in
//!   it (`0x1403b12b4`, `0x1403b1359`, `0x1403b137d`, `0x1403b145b`) do `MOV RCX,[RDI+0x60]`
//!   ahead of `ChrExFollowCam::Update` (`0x1403b5ad0`). The crate's `ChrCam` models the same
//!   field; the `const` assertion in [`crate::camera::game`] pins the two together through
//!   `size_of::<CSPersCam>()`.
//! * **`ChrExFollowCam+0x468`** -- see [`chr_ex_follow_cam::LOCK_CAM_PARAM_OVERRIDE`].
//! * **`ChrExFollowCam+0x460`** -- written by `ApplyZoomLerp` at `0x1403b76da`
//!   (`mov [rbx+0x460],edx`).
//! * **`ChrExFollowCam+0x150/+0x154 anglesEuler`** -- see
//!   [`chr_ex_follow_cam::ANGLES_EULER_YAW`]; `ChrExFollowCam::Update` reads them at
//!   `0x1403b62f8` / `0x1403b62e4` (`movss xmm1,[rsi+0x150]` / `movss xmm1,[rsi+0x154]`).
//! * **`CSChrPhysicsModule+0x340/+0x344`** -- `ChrIns::GetPhysicsHitHeight` is
//!   `[ChrIns+0x190] -> [+0x68] -> MOVSS XMM0,[RCX+0x340]; RET` in the 1.16.2 named dump; on
//!   2.7.2.0 the chain is `0x1403efe50 -> 0x14045e670`, and its neighbour
//!   `0x1403efe60 -> 0x14045e680` reads `0x344`, the radius.
//!
//! A build other than 2.7.2.0 gets `None`, and the derived file says `unmeasured-build`.

// Pure arithmetic; ungated so its tests run on the host.
#![cfg_attr(not(windows), allow(dead_code))]

use er_game_base::game_build::{FileVersion, SUPPORTED_FILE_VERSION};

/// `WorldChrManImp`.
pub(crate) mod world_chr_man {
    /// `WorldChrManImp.chrCam` on 2.7.2.0.
    ///
    /// 2.7.2.0 inserted two qwords at `+0x1e5f0` (the spEffect sync queue and its partner), moving
    /// every later member `+0x10`: the `WorldChrManImp` allocation in `_Common_Initialize` is
    /// `mov ecx,0x1f3f0` (2.7.2.0 `0x140aef292`; 1.17.1 `0x1f3e0`), and the chrCam reader loads
    /// `[rax+0x1ecf0]` at `0x1404a728e`. fromsoftware-rs's `WorldChrMan.chr_cam` is still at the
    /// 1.17.1 offset and must not be read.
    pub(crate) const CHR_CAM: usize = 0x1ecf0;
}

/// `ChrCam`, the object `WorldChrMan.chrCam` points at.
pub(crate) mod chr_cam {
    /// `ChrCam.chrExFollowCam`. The crate spells this field privately, so the compile-time
    /// cross-check goes through `size_of::<CSPersCam>()` instead -- `ChrCam` opens with its
    /// `CSPersCam` superclass and this pointer is the very next field.
    pub(crate) const EX_FOLLOW_CAM: usize = 0x60;
}

/// `ChrExFollowCam` -- the third-person follow camera, and the only thing this layer writes.
pub(crate) mod chr_ex_follow_cam {
    /// `ChrExFollowCam+0x468` -- the lever.
    ///
    /// `CS::ChrExFollowCam::ApplyZoomLerp` (2.7.2.0 `0x1403b7570`) runs every frame out of
    /// `ChrExFollowCam::Update` and opens its param-id resolution by loading this field, before
    /// the branch that picks lock-on or normal framing. It is first in both chains:
    ///
    /// * normal: `+0x468` -> `GameMan+0x40` -> `GameMan+0x48` -> `GameMan+0x4c` -> `+0x464` -> 0
    /// * lock-on: `+0x468` -> `GameMan+0x44` -> `GameMan+0x54` -> `+0x464` -> 0
    ///
    /// Nothing in the game writes it. Across every `.pdata` function starting in the
    /// camera code range (`0x1403b0000`-`0x1403c0000`) of the 2.7.2.0 image there is exactly one
    /// instruction with displacement `0x468`, the `MOV EAX,[RBX+0x468]` load at `0x1403b7668`;
    /// image-wide (measured on 1.17) there were only eight 32-bit stores at that displacement and
    /// every one is in unrelated code far outside the camera module (several are `[RBP+0x468]`
    /// stack frames). The constructor sets it with a single qword store covering `+0x464|+0x468`
    /// -- `MOV qword [RDI+0x464],-1` at 2.7.2.0 `0x1403b3b93` -- and never touches it again.
    ///
    /// `+0x464` is not free: `FUN_1403b1140` writes it from the map region
    /// (`MOV [RCX+0x464],EDX` at 2.7.2.0 `0x1403b5950`).
    pub(crate) const LOCK_CAM_PARAM_OVERRIDE: usize = 0x468;
    /// `ChrExFollowCam+0x460` -- the id `ApplyZoomLerp` resolved last frame
    /// (`MOV [RBX+0x460],EDX` at 2.7.2.0 `0x1403b76da`). Read at possession start to pick the base
    /// row the copy starts from.
    pub(crate) const RESOLVED_LOCK_CAM_PARAM: usize = 0x460;

    /// `ChrExFollowCam+0x150 anglesEuler` -- the camera's Euler angles; `x` is the pitch (unread).
    pub(crate) const ANGLES_EULER: usize = 0x150;
    /// `ChrExFollowCam+0x154 anglesEuler.y` -- where the player is looking.
    ///
    /// `ChrExFollowCam::Update` closes by deriving the camera's Euler angles from the vector
    /// between the point it is aimed at and the smoothed subject anchor:
    ///
    /// ```text
    /// delta = targetCoordinates(+0xe0) - pivot         ; MOVAPS/SUBPS, 1.16.2 0x1403b62c9
    /// pitch = angleFromXZPlane(delta, anglesEuler.x)   ; +0x150 goes in as the fallback
    /// yaw   = angleOnXZPlane  (delta, anglesEuler.y)   ; +0x154 goes in as the fallback
    /// anglesEuler = (pitch, yaw, pitch, yaw)           ; three UNPCKLPS, then MOVAPS to +0x150
    /// ```
    ///
    /// and `angleOnXZPlane` (1.16.2 `0x1403b0c20`) is `atan2f(v.x, v.z)`, returning the passed-in
    /// previous angle unchanged when the delta has no horizontal part: `atan2(look.x, look.z)`.
    /// (`targetCoordinates - cameraCoordinates(+0x110)` is not what the engine computes.)
    ///
    /// The body heading for this look is this plus PI; [`crate::possess::intent::aim`] converts.
    ///
    /// Byte-proven: the 73-byte window carrying `+0xe0`, `+0x150` and `+0x154` matched uniquely in
    /// 1.16.2 and 1.17, and on 2.7.2.0 it opens with `movaps xmm0,[rsi+0xe0]` at `0x1403b62d9`.
    pub(crate) const ANGLES_EULER_YAW: usize = ANGLES_EULER + core::mem::size_of::<f32>();
}

/// `CSChrPhysicsModule` -- reached through `ChrIns+0x190 -> +0x68`, the same chain
/// [`crate::possess::layout::modules`] already names.
pub(crate) mod chr_physics_module {
    /// `hitHeight`, metres. What `CS::ChrIns::GetPhysicsHitHeight` returns, populated from
    /// `NpcParam.hitHeight` by `CSChrPhysicsModule::InitForEnemy`; the layer's size scalar (see
    /// [`crate::camera::geometry`]).
    pub(crate) const HIT_HEIGHT: usize = 0x340;
    /// `hitRadius`, metres -- the capsule's horizontal half-extent.
    pub(crate) const HIT_RADIUS: usize = 0x344;
}

/// The offsets for the running build, or `None` on one nobody has measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Offsets {
    pub(crate) chr_cam: usize,
    pub(crate) ex_follow_cam: usize,
    pub(crate) lock_cam_param_override: usize,
    pub(crate) resolved_lock_cam_param: usize,
    pub(crate) hit_height: usize,
    pub(crate) hit_radius: usize,
    pub(crate) angles_euler_yaw: usize,
}

/// The measured offsets, or `None`.
#[must_use]
pub(crate) fn offsets(version: Option<FileVersion>) -> Option<Offsets> {
    if version? != SUPPORTED_FILE_VERSION {
        return None;
    }
    Some(Offsets {
        chr_cam: world_chr_man::CHR_CAM,
        ex_follow_cam: chr_cam::EX_FOLLOW_CAM,
        lock_cam_param_override: chr_ex_follow_cam::LOCK_CAM_PARAM_OVERRIDE,
        resolved_lock_cam_param: chr_ex_follow_cam::RESOLVED_LOCK_CAM_PARAM,
        hit_height: chr_physics_module::HIT_HEIGHT,
        hit_radius: chr_physics_module::HIT_RADIUS,
        angles_euler_yaw: chr_ex_follow_cam::ANGLES_EULER_YAW,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_measured_build_answers_and_nothing_else_does() {
        let measured = offsets(Some(SUPPORTED_FILE_VERSION)).expect("2.7.2.0 is measured");
        assert_eq!(measured.chr_cam, 0x1ecf0);
        for other in [
            FileVersion {
                major: 2,
                minor: 7,
                build: 1,
                revision: 0,
            },
            FileVersion {
                major: 2,
                minor: 8,
                build: 0,
                revision: 0,
            },
        ] {
            assert_eq!(
                offsets(Some(other)),
                None,
                "a build nobody measured: {other}"
            );
        }
        // The host, where there is no game image at all.
        assert_eq!(offsets(None), None);
    }

    /// The override slot and the mirror (overwritten every frame) are distinct.
    #[test]
    fn the_override_and_the_mirror_are_distinct_adjacent_words() {
        assert_eq!(
            chr_ex_follow_cam::LOCK_CAM_PARAM_OVERRIDE - chr_ex_follow_cam::RESOLVED_LOCK_CAM_PARAM,
            core::mem::size_of::<i32>() * 2,
            "+0x460 mirror, +0x464 map-region id, +0x468 our override"
        );
    }

    /// The camera yaw is the second float of the Euler vector; the first is the pitch.
    #[test]
    fn the_camera_yaw_is_the_y_component_and_the_pitch_is_the_x() {
        assert!(
            chr_ex_follow_cam::ANGLES_EULER.is_multiple_of(16),
            "the whole vector is stored with one MOVAPS, so it is 16-aligned"
        );
        assert_eq!(
            chr_ex_follow_cam::ANGLES_EULER_YAW,
            0x154,
            "the byte-proven displacement, checked against the derivation rather than repeated \
             by it: +0x150 pitch, +0x154 yaw, because the UNPCKLPS interleave puts the yaw second"
        );
    }

    /// Height and radius are adjacent floats in the physics module, in that order.
    #[test]
    fn the_hit_extents_are_adjacent_floats() {
        assert_eq!(
            chr_physics_module::HIT_RADIUS - chr_physics_module::HIT_HEIGHT,
            core::mem::size_of::<f32>()
        );
    }
}
