//! The live side: read the creature's size, build this DLL's own `LockCamParam` row for it, serve
//! that copy through the getter detour, and point `ChrExFollowCam+0x468` at the id it is served
//! under. Everything reversible, everything reversed on release.
//!
//! # It writes no param row
//!
//! The resident `LockCamParam` table is only read (the base row, and each candidate id to prove it
//! is not a row); the copy lives in this DLL and reaches the game through
//! [`crate::camera::getter`]. Seamless Co-op's `lobby_key` fingerprints the loaded param tables. The
//! one game write is `ChrExFollowCam+0x468`, which nothing writes after the constructor's -1.
//!
//! `CS::ChrExFollowCam::ApplyZoomLerp` (2.7.2.0 `0x1403b7570`) calls `LookupLockCamParam` every
//! frame from `ChrExFollowCam::Update` and re-derives distance, pivot height, pitch minimum, FOV and
//! chase rate from the row, so a served row holds where written camera state would be overwritten.
//!
//! # Failure modes
//!
//! * `LookupLockCamParam` returns null for an id not in the table and `ApplyZoomLerp` then skips
//!   its update, so `+0x468` is written only after the copy is published and restored before it is
//!   withdrawn (a racing frame keeps the previous framing once).
//! * The getter cannot be hooked (not 2.7.2.0, bytes not matching `build.rs`'s windows, or MinHook
//!   declining): vanilla framing, refusal named in the derived file.
//! * The constructor writes `+0x464|+0x468 = -1`, so a camera rebuilt mid-possession drops the
//!   override; [`Session::reassert`] re-resolves the camera every frame.

use eldenring::cs::{CSPersCam, LockCamParam, SoloParam, SoloParamRepository, WorldChrMan};
use er_game_base::game_build::game_file_version;
use er_game_base::mem::{safe_read_f32, safe_read_i32, safe_read_usize};
use fromsoftware_shared::FromStatic;

use crate::camera::derived;
use crate::camera::geometry::{Refusal, Report, shape};
use crate::camera::getter;
use crate::camera::layout::{self, Offsets};
use crate::camera::served::{self, pick_served_id};
use crate::log::possess_log;
use crate::possess::layout::{chr_ins, modules};
use crate::settings::CameraSettings;

/// Compile-time cross-check, as in [`crate::possess::game`]. `ChrCam.chrExFollowCam` is private
/// upstream but immediately follows the `CSPersCam` superclass. `WorldChrMan.chr_cam` is not
/// checked: upstream models the pre-2.7.2.0 layout (`0x10` before
/// [`layout::world_chr_man::CHR_CAM`]).
const _: () = {
    assert!(core::mem::size_of::<CSPersCam>() == layout::chr_cam::EX_FOLLOW_CAM);
};

/// `LockCamParam` row 0 -- the player's own camera row, and the fallback base when the id the
/// camera resolved last frame is unreadable. Its `camDistTarget` 3.8 and `camFovY` 48 are the
/// modal values across the whole 166-row table.
const PLAYER_LOCK_CAM_ROW: u32 = 0;

/// Everything that has to be put back, captured before anything was written.
struct Installed {
    /// The id the copy is served under, which is not a row of `LockCamParam`.
    served_id: u32,
    /// The offsets for the running build, kept so the per-frame re-assert does not look them up.
    offsets: Offsets,
    /// `ChrExFollowCam+0x468` on the camera that holds the override now. Moves when the camera is
    /// rebuilt somewhere else; see [`Session::reassert`].
    override_slot: usize,
    /// What that slot held before (`-1` on every game-constructed camera).
    original_param_id: i32,
}

/// One possession's worth of camera adaptation; constructed even when nothing is installed, so the
/// derived file can say why.
pub(crate) struct Session {
    report: Report,
    installed: Option<Installed>,
    /// The subject, kept so a config reload can rebuild the copy.
    chr_ins: usize,
    /// ...and its `NpcParam` id / 10000, for the per-character `camera_distance_scale` lookup.
    chr_id: u32,
    /// The `[camera]` table this was built from.
    settings: CameraSettings,
    /// `[chr.cNNNN].camera_distance_scale` at the same moment.
    distance_scale: f32,
    /// `crate::config::generation()` when the two above were read. See [`Self::refresh`].
    generation: usize,
}

impl Session {
    /// Adapt the camera to `chr_ins`, reading the settings that decide how.
    pub(crate) fn begin(chr_ins: usize, chr_id: u32) -> Self {
        let generation = crate::config::generation();
        let (settings, distance_scale) = live_settings(chr_id);
        Self::install(
            chr_ins,
            chr_id,
            settings,
            distance_scale,
            generation,
            None,
            None,
        )
    }

    /// Re-apply after a config reload moved something, so `[camera]` is live. Rebuilds through the
    /// fresh-possession path and publishes over the old copy without restoring `+0x468` in between;
    /// a refused rebuild undoes the old one in full. Answers whether anything was re-applied.
    pub(crate) fn refresh(&mut self) -> bool {
        let generation = crate::config::generation();
        if generation == self.generation {
            return false;
        }
        self.generation = generation;
        let (settings, distance_scale) = live_settings(self.chr_id);
        if settings == self.settings && distance_scale == self.distance_scale {
            return false;
        }
        // Carried over: `ChrExFollowCam+0x460` now names the served id, which is not a row.
        let base = self.report.base_row;
        let previous = self.installed.take();
        let next = Self::install(
            self.chr_ins,
            self.chr_id,
            settings,
            distance_scale,
            generation,
            base,
            // The pre-possession value, not the served id it holds now.
            previous.as_ref().map(|previous| previous.original_param_id),
        );
        if next.installed.is_none()
            && let Some(previous) = previous
        {
            restore_installed(&previous);
        }
        *self = next;
        true
    }

    /// Adapt the camera to `chr_ins`, or work out why not.
    ///
    /// Never leaves half an install: every refusal is checked before the copy is published, and
    /// the one write that can fail after it withdraws it.
    fn install(
        chr_ins: usize,
        chr_id: u32,
        settings: CameraSettings,
        distance_scale: f32,
        generation: usize,
        base_override: Option<u32>,
        original_override: Option<i32>,
    ) -> Self {
        let refuse = |reason: Refusal| Self {
            report: Report::refused(distance_scale, reason),
            installed: None,
            chr_ins,
            chr_id,
            settings,
            distance_scale,
            generation,
        };

        if !settings.enabled {
            return refuse(Refusal::Disabled);
        }
        let Some(offsets) = layout::offsets(game_file_version()) else {
            return refuse(Refusal::UnmeasuredBuild);
        };
        let Some((height, radius)) = hit_extents(chr_ins, offsets) else {
            return refuse(Refusal::NoHeight);
        };
        let Some(shape) = shape(height, radius, distance_scale, settings) else {
            return refuse(Refusal::NoHeight);
        };
        let Some(follow_cam) = follow_cam(offsets) else {
            return refuse(Refusal::NoFollowCam);
        };
        let override_slot = follow_cam + offsets.lock_cam_param_override;
        let original_param_id = match original_override {
            Some(original) => original,
            None => match unsafe { safe_read_i32(override_slot) } {
                Some(original) => served::original_override(original),
                None => return refuse(Refusal::WriteFailed),
            },
        };

        // Safety: the singleton reference exists only when populated, and every row read is inside
        // its param heap. The holder is checked first because `get` panics on a param not yet
        // streamed in (`get_param_file` does `holder.get_res_cap(0).expect(..)`). Read only.
        let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
            return refuse(Refusal::ParamsNotReady);
        };
        if !holder_ready::<LockCamParam>(repo) {
            return refuse(Refusal::ParamsNotReady);
        }
        let Some(served_id) = pick_served_id(|id| repo.get::<LockCamParam>(id).is_some()) else {
            return refuse(Refusal::NoFreeId);
        };
        // Always taken: `pick_served_id` only answers ids that are positive as an `i32`.
        let Ok(wanted) = i32::try_from(served_id) else {
            return refuse(Refusal::NoFreeId);
        };

        // Every field but distance and pivot (FOV, `rotRangeMinX`, lock vertical offset, chase
        // rate, lock-on radii) comes from the row resolved a frame ago, so a map region's camera
        // survives (see `crate::camera::geometry` on `rotRangeMinX`).
        let base_row = base_override
            .filter(|base| *base != served_id)
            .unwrap_or_else(|| base_row(follow_cam, offsets, served_id));
        let Some(mut copy) = repo.get::<LockCamParam>(base_row).cloned() else {
            return refuse(Refusal::BaseRowMissing);
        };
        copy.set_cam_dist_target(shape.distance);
        copy.set_chr_org_offset_y(shape.pivot_height);

        // Last: the first time through it patches the getter's entry.
        if !getter::ensure_installed() {
            return refuse(Refusal::HookUnavailable);
        }
        // Published before `+0x468` names the id, so no frame asks for an id nothing serves.
        getter::publish(served_id, copy);
        if !write_i32(override_slot, wanted) {
            getter::withdraw();
            return refuse(Refusal::WriteFailed);
        }

        Self {
            report: Report {
                hit_height: Some(height),
                hit_radius: Some(radius),
                served_id: Some(served_id),
                base_row: Some(base_row),
                distance_scale,
                applied: Some(shape),
                refusal: None,
            },
            installed: Some(Installed {
                served_id,
                offsets,
                override_slot,
                original_param_id,
            }),
            chr_ins,
            chr_id,
            settings,
            distance_scale,
            generation,
        }
    }

    /// Put the override back if something reset it, into whichever camera is live now.
    ///
    /// The constructor's `-1` drops the override on a rebuilt camera, possibly at a new address, so
    /// the camera is re-resolved every frame and written only when the id is missing.
    pub(crate) fn reassert(&mut self) {
        let Some(installed) = self.installed.as_mut() else {
            return;
        };
        let Ok(wanted) = i32::try_from(installed.served_id) else {
            return;
        };
        let Some(follow_cam) = follow_cam(installed.offsets) else {
            return;
        };
        installed.override_slot = follow_cam + installed.offsets.lock_cam_param_override;
        if unsafe { safe_read_i32(installed.override_slot) } != Some(wanted) {
            write_i32(installed.override_slot, wanted);
        }
    }

    /// Undo everything, in the reverse order it was done. Answers whether it all took.
    ///
    /// Safe to call when nothing was installed.
    pub(crate) fn restore(&mut self) -> bool {
        let Some(installed) = self.installed.take() else {
            return true;
        };
        let restored = restore_installed(&installed);
        if !restored {
            possess_log(format_args!(
                "camera: restore incomplete -- ChrExFollowCam+0x468 could not be put back to {}, \
                 so a camera still naming id {} misses on that id until the next map load \
                 rebuilds it. This mod's LockCamParam copy is no longer served either way.",
                installed.original_param_id, installed.served_id,
            ));
        }
        restored
    }

    /// What to print in `er-npc-possess.derived.toml`.
    pub(crate) fn derived_block(&self, chr_id: u32) -> String {
        derived::render(chr_id, &self.report)
    }

    /// One line for `er-npc-possess.log`, said once at possession start.
    pub(crate) fn log_line(&self) -> String {
        match (self.report.applied, self.report.refusal) {
            (Some(shape), _) => {
                let height = self.report.hit_height.unwrap_or_default();
                let framing = crate::camera::geometry::framing(shape, height, 0.0);
                format!(
                    "camera: hitHeight {height:.2} m -> this mod's LockCamParam copy (dist {:.2} \
                     m, pivot {:.2} m, the rest from row {}) served under id {}, which the table \
                     does not contain, and ChrExFollowCam+0x468 pointed at it; no param row was \
                     written. That frames the top of the body at {:+.4} half-screen-heights with \
                     {:.2} body-heights above it; the player's own is +0.0296 / 1.09.",
                    shape.distance,
                    shape.pivot_height,
                    self.report.base_row.unwrap_or(PLAYER_LOCK_CAM_ROW),
                    self.report.served_id.unwrap_or_default(),
                    framing.head_screen_y,
                    framing.headroom_heights,
                )
            }
            (None, Some(reason)) => format!(
                "camera: not adapted -- {}. The creature is framed with the parameters your own \
                 body would have used, which on anything large puts the camera inside the model. \
                 See {}.",
                reason.describe(),
                crate::config::DERIVED_CONFIG_FILE_NAME,
            ),
            (None, None) => "camera: not adapted, and for no recorded reason".to_owned(),
        }
    }
}

/// Put `+0x468` back and stop serving the copy, in that order. Answers whether the slot took.
///
/// Slot first, so a frame that already loaded the served id still gets the copy. The slot is
/// resolved afresh (see [`Session::reassert`]); the copy is withdrawn regardless, never freed.
fn restore_installed(installed: &Installed) -> bool {
    let slot = follow_cam(installed.offsets)
        .map(|follow_cam| follow_cam + installed.offsets.lock_cam_param_override);
    let restored = slot.is_some_and(|slot| write_i32(slot, installed.original_param_id));
    getter::withdraw();
    restored
}

/// The two settings the size law needs, read together so they describe one instant of the file.
fn live_settings(chr_id: u32) -> (CameraSettings, f32) {
    let scale = crate::config::chr_override(chr_id)
        .and_then(|over| over.camera_distance_scale)
        .unwrap_or(1.0);
    (crate::config::camera(), scale)
}

/// Is `P`'s res cap streamed in? `rows` and `get` panic when it is not.
fn holder_ready<P: SoloParam>(repo: &SoloParamRepository) -> bool {
    repo.solo_param_holders
        .get(P::INDEX as usize)
        .and_then(|holder| holder.get_res_cap(0))
        .is_some()
}

/// The row the copy is built on: the `ChrExFollowCam+0x460` mirror, or the player row when it is
/// unreadable, negative, or the served id (as during a possession).
fn base_row(follow_cam: usize, offsets: Offsets, served_id: u32) -> u32 {
    let mirrored = unsafe { safe_read_i32(follow_cam + offsets.resolved_lock_cam_param) };
    match mirrored.and_then(|id| u32::try_from(id).ok()) {
        Some(id) if id != served_id => id,
        _ => PLAYER_LOCK_CAM_ROW,
    }
}

/// `WorldChrMan.chrCam -> +0x60 chrExFollowCam`, or `None` when either link has not come up.
fn follow_cam(offsets: Offsets) -> Option<usize> {
    // Safety: `instance()` yields a reference only when populated, and both raw reads are
    // fault-tolerant. `chrCam` is read at the table's offset; see `layout::world_chr_man::CHR_CAM`.
    let world_chr_man = unsafe { WorldChrMan::instance() }.ok()?;
    let base = core::ptr::from_ref(world_chr_man) as usize;
    let chr_cam = unsafe { safe_read_usize(base + offsets.chr_cam) }.filter(|&p| p != 0)?;
    let follow = unsafe { safe_read_usize(chr_cam + offsets.ex_follow_cam) }?;
    // Not a plausible heap pointer: a half-constructed ChrCam.
    unsafe { er_game_base::mem::is_heap_aligned_ptr(follow) }.then_some(follow)
}

/// Where the player is looking: the camera's own yaw, or `None` when the camera is not up.
///
/// `ChrExFollowCam+0x154 anglesEuler.y`, `atan2(look.x, look.z)`; see
/// [`layout::chr_ex_follow_cam::ANGLES_EULER_YAW`]. Not a character heading (that is this plus
/// PI, converted in [`crate::possess::intent::aim`]). A held lock-on drives the camera's aim
/// point, so this already points at the locked target.
pub(crate) fn look_yaw() -> Option<f32> {
    let offsets = layout::offsets(game_file_version())?;
    let follow_cam = follow_cam(offsets)?;
    // Safety: `ReadProcessMemory`-backed; an unmapped address answers `None`.
    let yaw = unsafe { safe_read_f32(follow_cam + offsets.angles_euler_yaw) }?;
    yaw.is_finite().then_some(yaw)
}

/// `[[ChrIns+0x190] + 0x68] + 0x340/0x344` -- the physics capsule's height and radius, in metres.
///
/// What `CS::ChrIns::GetPhysicsHitHeight` returns, by its own two loads.
fn hit_extents(chr_ins: usize, offsets: Offsets) -> Option<(f32, f32)> {
    let modules = unsafe { safe_read_usize(chr_ins + chr_ins::MODULES) }?;
    let physics = unsafe { safe_read_usize(modules + modules::PHYSICS) }?;
    let height = unsafe { safe_read_f32(physics + offsets.hit_height) }?;
    let radius = unsafe { safe_read_f32(physics + offsets.hit_radius) }?;
    Some((height, radius))
}

/// Write an `i32`, but only after proving the address reads (as in [`crate::possess::game`]).
fn write_i32(at: usize, value: i32) -> bool {
    if unsafe { safe_read_i32(at) }.is_none() {
        return false;
    }
    unsafe { (at as *mut i32).write(value) };
    true
}
