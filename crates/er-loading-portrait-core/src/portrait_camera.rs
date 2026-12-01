use crate::prelude::*;

// ---------------------------------------------------------------------------------------------------
// Custom profile-portrait camera. RE read 2026-06-29 on the 1.16.1 Ghidra runtime dump
// (`pc_eldenring_runtime.1.16.1.exe`); every address here is the 2.7.2.0 function with the same
// bytes.
//
// The `CSMenuProfModelRend` ctor (0x140bbfb20) sets the orbit camera once from
// `MenuOffscrRendParam` via `0x140bbfca0`, which (a) writes the orbit fields below, (b) builds a view
// matrix into `+0x9e0` via `PROFILE_CAM_BUILD_MATRIX_RVA`, (c) pushes the CSPersCam (`+0x9d0`) into the
// offscreen render via `PROFILE_CAM_PUSH_RVA`.
// We replicate steps (b)+(c) after writing our own orbit fields, and never call `0x140bbfca0` itself
// (it re-reads the param and clobbers the orbit fields).
//
// All offsets are byte offsets from the renderer (CSMenuProfModelRend) base.
/// Orbit target point, `Vec3` (x@+0x9b4, y@+0x9b8, z@+0x9bc); `w`@+0x9c0 is 1.0.
pub const PROFILE_CAM_TARGET_OFFSET: usize = 0x9b4;
pub const PROFILE_CAM_TARGET_W_OFFSET: usize = 0x9c0;
/// Orbit distance (f32). Consumed sign-flipped by the matrix builder (camera sits behind the target);
/// a smaller value = closer.
pub const PROFILE_CAM_DISTANCE_OFFSET: usize = 0x9c4;
/// Orbit yaw (f32, radians) -- horizontal turn (Y-axis rotation in the matrix builder). Runtime
/// check 2026-06-29: a large delta on +0x9cc shifted the framing vertically, so +0x9cc is pitch.
pub const PROFILE_CAM_YAW_OFFSET: usize = 0x9c8;
/// Orbit pitch (f32, radians) -- vertical tilt (X-axis rotation in the matrix builder).
pub const PROFILE_CAM_PITCH_OFFSET: usize = 0x9cc;
/// The embedded `CSPersCam` subobject (the `rdx` argument to the push). Its view matrix lives at
/// CSCam+0x10 == renderer+0x9e0; `fov`@+0xa20, `aspectRatio`@+0xa24 (far=10000, near=0.05 defaults).
pub const PROFILE_CAM_PERSCAM_OFFSET: usize = 0x9d0;
/// The computed 4x4 view matrix (16 f32 = 64 bytes), == the CSPersCam view matrix.
pub const PROFILE_CAM_VIEW_MATRIX_OFFSET: usize = 0x9e0;
/// Field-of-view (f32, radians) == CSPersCam.fov.
pub const PROFILE_CAM_FOV_OFFSET: usize = 0xa20;
/// Aspect ratio (f32) == CSPersCam.aspectRatio.
pub const PROFILE_CAM_ASPECT_OFFSET: usize = 0xa24;
/// View-matrix builder (`0x140bbff90`).
/// `fn(renderer /rcx/, out: *mut f32[16] /rdx/) -> *mut f32`. Pure orbit->view-matrix math (sinf/cosf
/// of pitch/yaw, target, -distance); reads renderer+0x9b4/+0x9c4/+0x9c8/+0x9cc; no render context,
/// allocation, or lock.
pub const PROFILE_CAM_BUILD_MATRIX_RVA: usize = 0xbbff90;
/// Camera push (`0x140bbc040`).
/// `fn(renderer /rcx/, persCam = renderer+0x9d0 /rdx/)`. Copies the cam matrix+projection into the
/// offscreen render's view-state (`*(renderer+0xa8)`) and recomputes derived matrices/viewport. Verified
/// pure CPU state (no GPU submit / allocation / lock) -- safe on the CSTaskImp game thread; it is the
/// exact path the engine runs at renderer construction.
pub const PROFILE_CAM_PUSH_RVA: usize = 0xbbc040;
/// Transform applied to the engine's latched baseline orbit. The distance scale is the only knob
/// that changes what the RT contains: the depth key needs background margin around even a large
/// helmet, and at 6.0 the character filled 1540 of the RT's 1542 rows (measured
/// `box=(270,0)-(1167,1539)`), cutting off the legs.
pub const PROFILE_CAM_DISTANCE_SCALE: f32 = 8.0;
/// Slight vertical tilt only.
pub const PROFILE_CAM_PITCH_DELTA_RAD: f32 = 0.05;
/// Head-on: no horizontal turn.
pub const PROFILE_CAM_YAW_DELTA_RAD: f32 = 0.0;
pub const PROFILE_CAM_FOV_SCALE: f32 = 1.0;
/// Per-slot baseline orbit, latched once before the first override write, so every override
/// derives from it even if a refresh re-runs the engine camera setup.
#[derive(Clone, Copy, Debug)]
pub struct ProfileCamBaseline {
    pub target: [f32; 3],
    pub distance: f32,
    pub pitch: f32,
    pub yaw: f32,
    pub fov: f32,
}
pub static PROFILE_CAM_BASELINE: std::sync::Mutex<[Option<ProfileCamBaseline>; 10]> =
    std::sync::Mutex::new([None; 10]);
/// Camera-override telemetry (RAM semaphores): total applies (matrix build + push), bit-per-slot
/// latched-baseline mask, last applied slot, and whether the last built view matrix was all-finite.
pub use er_telemetry_core::counters::PROFILE_CAM_APPLY_CALLS;
pub use er_telemetry_core::counters::PROFILE_CAM_LATCHED_MASK;
pub static PROFILE_CAM_LAST_SLOT: AtomicUsize = AtomicUsize::new(TITLE_OWNER_SCAN_START_ADDRESS);
pub use er_telemetry_core::counters::PROFILE_CAM_LAST_MATRIX_OK;

/// The camera values the last apply wrote, as `f32` bits. The baseline comes from
/// `MenuOffscrRendParam` row 20 for all ten slots, so every slot should report the same seven.
pub use er_telemetry_core::counters::PROFILE_CAM_LAST_DISTANCE_BITS;
pub use er_telemetry_core::counters::PROFILE_CAM_LAST_FOV_BITS;
pub use er_telemetry_core::counters::PROFILE_CAM_LAST_PITCH_BITS;
pub use er_telemetry_core::counters::PROFILE_CAM_LAST_TARGET_X_BITS;
pub use er_telemetry_core::counters::PROFILE_CAM_LAST_TARGET_Y_BITS;
pub use er_telemetry_core::counters::PROFILE_CAM_LAST_TARGET_Z_BITS;
pub use er_telemetry_core::counters::PROFILE_CAM_LAST_YAW_BITS;
/// Offscreen render camera-params POD (the ~0xc4-byte block `0x140ccd190` blits). Verified RE
/// 2026-06-29 on the 1.16.1 dump; the addresses are the 2.7.2.0 functions. Reached via
/// the camera push: `0x140bbc040` -> `0x140bb9890` ->
/// `0x141adca20` -> `0x140ccd190(dst = *(offscreenRend+0x20) + 0xd0, src = *(offscreenRend+0x28))`.
/// The leading 4x4 view matrix at +0x00 is written by `0x141a56bf0` (copies exactly 0x40 bytes); the
/// 1280x720 (0x500x0x2d0) viewport rects and the fov/aspect copies are written by `0x140b13d40`.
/// Fields are named where the RE is confident, offset-named otherwise. This is the 0xc4 bytes
/// `0x140ccd190` copies; the allocation may be larger. `#[repr(C)]` with all-4-byte fields
/// keeps every field naturally aligned at its true offset (the engine reads some as unaligned u64).
/// Layout record only, never constructed; the asserts below guard it.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct OffscreenRenderCamParams {
    /// +0x00: 4x4 view matrix (row-major as the engine stores it). Written by `0x141a56bf0`.
    pub view_matrix: [f32; 16],
    /// +0x40: inferred camera position / extra row (set outside the copy path; unconfirmed).
    pub field_0x40: [f32; 4],
    /// +0x50: field-of-view (copied from view-state+0x50 by `0x140b13d40`).
    pub fov: f32,
    /// +0x54, +0x58: inferred near/far plane (copied from view-state+0x58/+0x5c).
    pub field_0x54: f32,
    pub field_0x58: f32,
    /// +0x5c/+0x60: primary viewport width/height (set to 1280/720 by `0x140b13d40`).
    pub viewport_width_a: u32,
    pub viewport_height_a: u32,
    /// +0x64, +0x68: unknown.
    pub field_0x64: u32,
    pub field_0x68: u32,
    /// +0x6c: aspect ratio (copied from view-state+0x54 by `0x140b13d40`).
    pub aspect_ratio: f32,
    /// +0x70: unknown (not copied by `0x140ccd190`; present in the layout).
    pub field_0x70: u32,
    /// +0x74..+0x9c: unknown.
    pub field_0x74: u32,
    pub field_0x78: u32,
    pub field_0x7c: u32,
    pub field_0x80: u32,
    pub field_0x84: u32,
    pub field_0x88: u32,
    pub field_0x8c: u32,
    pub field_0x90: u32,
    pub field_0x94: u32,
    pub field_0x98: u32,
    pub field_0x9c: u32,
    /// +0xa0..+0xb7: three more viewport width/height rects (also 1280/720; scissor/full/etc.).
    pub viewport_width_b: u32,
    pub viewport_height_b: u32,
    pub viewport_width_c: u32,
    pub viewport_height_c: u32,
    pub viewport_width_d: u32,
    pub viewport_height_d: u32,
    /// +0xb8..+0xc3: unknown (tail of the copied region).
    pub field_0xb8: u32,
    pub field_0xbc: u32,
    pub field_0xc0: u32,
}
const _: () = assert!(core::mem::size_of::<OffscreenRenderCamParams>() == 0xc4);
const _: () = assert!(core::mem::align_of::<OffscreenRenderCamParams>() == 4);
