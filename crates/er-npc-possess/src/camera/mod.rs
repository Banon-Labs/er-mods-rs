//! The camera layer: framing the body being worn.
//!
//! The possession seam (`WorldChrManDbg+0xb8 camOverrideChrIns`) makes the camera and lock-on
//! follow the creature, but the follow camera's distance and pivot height come from a
//! `LockCamParam` row sized for a 1.5 m capsule. [`geometry`] derives both for the worn body from
//! the framing the vanilla row gives the player.
//!
//! At possession start the creature's `CSChrPhysicsModule+0x340 hitHeight` (what
//! `CS::ChrIns::GetPhysicsHitHeight` returns) becomes two numbers in this DLL's own copy of the
//! camera's `LockCamParam` row, and `ChrExFollowCam+0x468` (the highest-precedence input to
//! `ApplyZoomLerp`, written by nothing in the game) is pointed at an id the table lacks. A detour
//! on `LookupLockCamParam` (2.7.2.0 `0x140d40ba0`, [`getter`]) answers that id with the copy. On
//! release `+0x468` goes back. See [`game`], [`served`] and [`layout`].
//!
//! No param row is written: Seamless Co-op's `lobby_key` fingerprints the loaded tables. The
//! detour is a 2.7.2.0 rva, so other builds keep the vanilla framing.
//!
//! # Not done
//!
//! * The dummy-poly anchor (`GameMan+0x50 cameraFollowDummyPoly`, 220 the chest on 401 of 422 chr
//!   FLVERs): `GameMan::_Update` resets it to -1 every frame, and `GetDmypolyPosition` pre-fills an
//!   identity matrix and ignores its found-count, so a creature without dummy 220 pivots on the
//!   world origin unless guarded with `CS::ChrIns::ChrHasDmypolyId`.
//! * Pitch limits: `anglesEuler.x` is clamped in `applyControlMovement` (1.16.2 `0x1403b7be0`)
//!   between `+0x258` (from `rotRangeMinX`, -40 degrees for the player) and `+0x25c` (ctor-fixed
//!   `0x3f9c61aa` = +70 degrees, the overhead limit). The framing is pitch-invariant, and writing
//!   `rotRangeMinX` would override a map region's narrowing. `+0x2d4 verticalAngleLimit` is not a
//!   pitch clamp: `applyControlMovement` uses `cos(it)` as an auto-rotation threshold.
//! * The mount blend: with `ChrExFollowCam+0x488` set, `ApplyZoomLerp` adds the delta between the
//!   ctor-cached rows 1000 and 1001 (`+0x478`/`+0x480`) and row 0 (`+0x470`), clamped (distance
//!   100, pivot 10, FOV pi). Left alone, unmeasured; also why the copy is not served as row 1000
//!   ([`served`]).
//! * Body scale: `ChrCtrl::SetScaleSize` writes `ChrCtrl+0x2d4` and `CSChrDataModule+0x54`, never
//!   `CSChrPhysicsModule`, so a scaled subject would need the scale's scalar, not `hitHeight`.
//!   [`crate::possess::body_size`] scales only the player's invisible body, not the subject.

// Only `game` and `getter` touch live memory.
pub(crate) mod derived;
pub(crate) mod geometry;
pub(crate) mod layout;
pub(crate) mod served;

#[cfg(windows)]
pub(crate) mod game;
#[cfg(windows)]
mod getter;

// The getter's 2.7.2.0 address and window offsets, shared with build.rs; see `getter_sites.rs`.
include!(concat!(env!("CARGO_MANIFEST_DIR"), "/getter_sites.rs"));

#[cfg(windows)]
pub(crate) use game::Session;
