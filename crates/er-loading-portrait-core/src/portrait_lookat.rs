use crate::prelude::*;

// Look-at layout and the portrait pump's counters. The portrait no longer tracks the cursor; the
// pump publishes a neutral pose. ER's c0000 rig has no eye bone: the eyes are FaceGen mesh skinned
// to the single "Head" bone.
//
// Reach from renderer R = CSMenuProfModelRend*: require *(R+0x778) != 0 (model built);
// X = *(R + ANIM_LOCATION); importer = *(X + IMPORTER); poseHolder = importer + POSEHOLDER
// (embedded, not a deref). Verified at 0x140bbc2c0 + GetPosHolder (lea rax,[rcx+0x48]).
pub const PROFILE_LOOKAT_ANIM_LOCATION_OFFSET: usize = 0x948;
pub const PROFILE_LOOKAT_IMPORTER_OFFSET: usize = 0x20;
pub const PROFILE_LOOKAT_POSEHOLDER_OFFSET: usize = 0x48;
/// `CSFD4LocationHkaPoseImporter::PoseHolder` (0x50) field offsets.
pub const POSEHOLDER_SKELETON_OFFSET: usize = 0x0; // hkaSkeleton*
pub const POSEHOLDER_LOCAL_BONE_DATA_OFFSET: usize = 0x8; // hkArray<BoneData>.data
pub const POSEHOLDER_MODEL_BONE_DATA_OFFSET: usize = 0x18; // hkArray<BoneData>.data
pub const POSEHOLDER_DIRTY_FLAGS_OFFSET: usize = 0x28; // uint*[boneCount] bitflags (stride 4)
pub const POSEHOLDER_IS_UPDATED_OFFSET: usize = 0x38; // bool
/// `BoneData` (0x30): xyz @+0x0, q (quaternion x,y,z,w) @+0x10, scale @+0x20.
pub const BONE_DATA_STRIDE: usize = 0x30;
pub const BONE_DATA_Q_OFFSET: usize = 0x10;
/// `hkaSkeleton` (0x90, get_structure-verified) + `hkaBone` (0x10) field offsets.
pub const HKA_SKELETON_PARENT_INDICES_DATA_OFFSET: usize = 0x20; // hkArray<i16>.data
pub const HKA_SKELETON_BONES_DATA_OFFSET: usize = 0x30; // hkArray<hkaBone>.data
pub const HKA_SKELETON_BONES_SIZE_OFFSET: usize = 0x38; // i32 bone count
pub const HKA_BONE_STRIDE: usize = 0x10;
pub const HKA_BONE_NAME_OFFSET: usize = 0x0; // hkStringPtr (char* ASCII; mask bit0 owner flag)
/// `dirtyFlags[idx] |= this` marks a bone's model-space transform stale so `updateBoneModelSpace`
/// rebuilds it (and its descendants) from the local pose.
pub const POSE_DIRTY_MODEL_SPACE_BIT: u32 = 0x2;
/// Standard ER c0000 bone names, confirmed via the ragdoll bone map 0x141d73600.
pub const LOOKAT_BONE_HEAD: &str = "Head";
pub const LOOKAT_BONE_NECK: &str = "Neck";
pub const LOOKAT_BONE_SPINE2: &str = "Spine2";
/// Bound on the bone enumeration (a c0000 skeleton is well under this).
pub const LOOKAT_MAX_BONES: usize = 512;
/// Look angle gains (radians at the window edge); the head carries most of the turn.
pub const LOOKAT_HEAD_YAW_GAIN: f32 = 0.34;
pub const LOOKAT_HEAD_PITCH_GAIN: f32 = 0.22;
pub const LOOKAT_NECK_YAW_GAIN: f32 = 0.15;
pub const LOOKAT_NECK_PITCH_GAIN: f32 = 0.10;
pub const LOOKAT_SPINE2_YAW_GAIN: f32 = 0.08;
pub const LOOKAT_SPINE2_PITCH_GAIN: f32 = 0.05;
/// Per-renderer-slot look-at state: resolved bone indices (`-1` = not found) and the idle local
/// quaternions.
#[derive(Clone, Copy, Debug)]
pub struct LookatSlot {
    pub head: i32,
    pub neck: i32,
    pub spine2: i32,
    /// Idle local quaternions, latched once per model rebuild so each frame composes
    /// `base ⊗ delta` instead of compounding `current ⊗ delta`.
    pub head_base: [f32; 4],
    pub neck_base: [f32; 4],
    pub spine2_base: [f32; 4],
    pub base_latched: bool,
}
pub static PROFILE_LOOKAT_SLOTS: std::sync::Mutex<[Option<LookatSlot>; 10]> =
    std::sync::Mutex::new([None; 10]);
/// One-shot latch: dump a single checker frame (slot 103).
pub use er_telemetry_core::counters::PROFILE_CHECKER_DUMPED;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_APPLY_CALLS;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_BONE_COUNT;
/// One-shot bone-name dump latch, a bit per slot.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_BONES_DUMPED_MASK;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_HEAD_IDX;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_NECK_IDX;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_SPINE2_IDX;
pub use er_telemetry_core::counters::PROFILE_READBACK_CHECKER;
/// Readbacks that returned content; `_some - _checker` == the publish count.
pub use er_telemetry_core::counters::PROFILE_READBACK_SOME;
/// `updateBoneModelSpace` (`0x1416568b0`): rebuilds `modelSpaceBoneData` from the anim-imported
/// `localSpaceBoneData` for every dirty bone, each frame. The only injection point that survives
/// the per-frame anim re-import (a game-task write is clobbered).
pub const UPDATE_BONE_MODEL_SPACE_RVA: usize = 0x16568b0;
/// Per-frame per-model push task (`0x140bbc2c0`), `fn(renderer, frame)`: if model_ins(+0x778) &&
/// X(+0x948) it reads importer=*(X+0x20) and calls `0x1409eb100(model_ins, frame, importer)`, which
/// copies the importer's model-space bones into every submodel's poseHolder (what the GPU skins
/// from). Hooked because the `frame` arg, which feeds the render-entity commit and cloth, cannot be
/// synthesized.
pub const PROFILE_PER_FRAME_PUSH_RVA: usize = 0xbbc2c0;
pub static PROFILE_PERFRAME_HOOK_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub use er_telemetry_core::counters::PROFILE_PERFRAME_HOOK_HITS;
pub use er_telemetry_core::counters::PROFILE_PERFRAME_HOOK_INSTALLED;
/// Profile-renderer update task (`0x140bbc310`), `fn(renderer, FD4TaskData*)`: runs the FD4
/// state-machine stepper (vtable+0xc0), then the anim step with `*(td+8)` delta-time, the model
/// matrix and FaceData. A `CSEzUpdateTask` paired with the draw task (`PROFILE_PER_FRAME_PUSH_RVA`);
/// after Continue ResMan runs both only ~4-19 times per loading screen.
pub const PROFILE_MODEL_UPDATE_TASK_RVA: usize = 0xbbc310;
/// `FD4Singleton<CS::CSCloth>` instance pointer at 0x143d7cfb8 (its readers load `[0x143d7cfb8]`,
/// `test rcx,rcx`, and DLPanic "accessed an uninitialized singleton" (FD4Singleton.h:0xb4) when
/// null). Driving the profile model runs its cloth release, so the drive is skipped while null.
pub const CS_CLOTH_GLOBAL_RVA: usize = 0x3d7cfb8;
/// Menu-model anim bind (`0xbbbdf0`), `fn(renderer, &anim_id_i32, force, mode)`: stops the current
/// anim entry (handle at +0x96c), plays `anim_id` on the anim holder X(+0x948), and caches id/handle
/// at +0x968/+0x96c; id -1 unbinds (handle := the null sentinel). Returns early on an unchanged id
/// unless `force != 0`. The update task steps the bound anim only while `+0x96c != sentinel`. The
/// native pipeline binds id 0 (FUN_140bbfda0 <- refresh FUN_1409abcd0), the static menu pose.
pub const PROFILE_ANIM_BIND_RVA: usize = 0xbbbdf0;
/// Null anim-handle sentinel global `DAT_143b40490`; the CSMenuAsmModelRend ctor initializes
/// renderer+0x96c from it.
pub const PROFILE_ANIM_NULL_HANDLE_RVA: usize = 0x3b40490;
/// The bound-anim handle cache on the renderer (low16 = anim-entry index, high16 = generation).
pub const PROFILE_ANIM_HANDLE_OFFSET: usize = 0x96c;
/// Idle anim ids to bind, in order. The anim holder is built from the full c0000 ANIBND
/// (`0x140bbcf90`: `AnibndRepositoryImp::GetResCap(L"c0000")` -> `0x1401ac280` -> renderer+0x948),
/// so base c0000 ids resolve. 3000000 is the in-world standing idle (in-world telemetry reports
/// `current_animation_id = 3000000`); 100022 / 99900 are the CSMenuPlayerModelRend ctor's equip-menu
/// idles. The first id whose bind leaves a real handle (not the sentinel, not 0xffffffff) wins; a
/// failed candidate leaves no active entry.
pub use crate::portrait_equip_restore::{
    CHR_ASM_ARM_STYLE_TWO_HANDED, PORTRAIT_IDLE_ANIM_IDS, PORTRAIT_IDLE_ANIM_IDS_TWO_HANDED,
    portrait_idle_anim_ids,
};
pub use er_telemetry_core::counters::PORTRAIT_ANIM_BOUND_LOC;
/// The (renderer, anim-holder X) pair the idle was last bound on. A rebuild either constructs a new
/// renderer (+0x968 = -1, static pose) or recreates X, so rebind when either changes.
pub use er_telemetry_core::counters::PORTRAIT_ANIM_BOUND_RENDERER;
pub use er_telemetry_core::counters::PORTRAIT_DRIVE_TICKS;
/// Rebuild tripwire: drive frames where `STEP_Wait_Play`'s own FaceData compare
/// (`GetFaceDataBuffer(renderer_FaceData@+0x788, true)` vs the staged buffer at +0x218, 0x120 bytes)
/// mismatched, which makes the step invalidate the model (`0x1409ee1b0`). `NEQ_TICKS / DRIVE_TICKS`
/// near 1.0 means a FaceData loop.
pub use er_telemetry_core::counters::PORTRAIT_FACEDATA_NEQ_TICKS;
/// The renderer the kick was issued on. The continue teardown frees the menu-era renderer and our
/// table rebuild creates new ones, so re-kick when the renderer identity changes.
pub use er_telemetry_core::counters::PORTRAIT_KICK_RENDERER;
/// Kick latch keyed by slot + 1 (0 = none). The engine's refresh (FUN_1409abcd0) raises the
/// +0x754/+0x755 request latches once per profile data change, gated on both reading 0; re-kicking
/// mid-pipeline re-raised them and `STEP_Wait_Play` rebuilt forever (~1/s, flickering shadows).
/// A plain one-shot is wrong too: ac0 may still name the previous slot at first kick. Each slot
/// value kicks once per window, so the ac0 flip gives one corrective rebuild. Reset by
/// `loading_portrait_window_reset`.
pub use er_telemetry_core::counters::PORTRAIT_KICK_SLOT_KEY;
/// Last confirmed loaded slot + 1 seen by the display tick (0 = none). On an ac0 flip the displayed
/// snapshot is hidden at once, so the previous character's head is never shown.
pub use er_telemetry_core::counters::PORTRAIT_LAST_CONFIRMED_SLOT;
/// ac0 flaps mid-load (5->3->5->3 within 1.3s), so a slot change must hold for
/// `PORTRAIT_SLOT_FLIP_ACCEPT_TICKS` present ticks (~1s). Candidate = the differing value + 1.
pub use er_telemetry_core::counters::PORTRAIT_SLOT_FLIP_CANDIDATE;
pub use er_telemetry_core::counters::PORTRAIT_SLOT_FLIP_STREAK;
pub use er_telemetry_core::counters::PORTRAIT_WINDOW_RETARGETS_SUPPRESSED;
pub use er_telemetry_core::counters::PORTRAIT_WINDOW_TARGET_SLOT;
pub use er_telemetry_core::counters::{
    PORTRAIT_WINDOW_TARGET_FROM_PICK, PORTRAIT_WINDOW_TARGET_PICK_PROMOTIONS,
    PORTRAIT_WINDOW_TARGET_SOURCE,
};

/// `PORTRAIT_WINDOW_TARGET_FROM_PICK`: this window's latch came from a guess.
pub const PORTRAIT_WINDOW_TARGET_PICK_NO: usize = 0;
/// `PORTRAIT_WINDOW_TARGET_FROM_PICK`: this window's latch came from the user's explicit pick, so
/// nothing may replace it for the life of the window.
pub const PORTRAIT_WINDOW_TARGET_PICK_YES: usize = 1;
pub const PORTRAIT_SLOT_FLIP_ACCEPT_TICKS: usize = 60;
/// Depth-key outcomes: every key call ends in applied-fresh, applied-cached or no-mask; the
/// readback counters split the no-mask cause (in-flight skip, find failure, dims mismatch, no gap).
pub use er_telemetry_core::counters::DEPTH_KEY_CACHED;
pub use er_telemetry_core::counters::DEPTH_KEY_NOMASK;
pub use er_telemetry_core::counters::DEPTH_RB_DIMS_MISMATCHES;
pub use er_telemetry_core::counters::DEPTH_RB_FIND_FAILS;
pub use er_telemetry_core::counters::DEPTH_RB_INFLIGHT_SKIPS;
pub use er_telemetry_core::counters::DEPTH_RB_NOGAP;
pub use er_telemetry_core::counters::PORTRAIT_PUMP_BLOCK_MULTI;
pub use er_telemetry_core::counters::PORTRAIT_PUMP_BLOCK_OFF;
/// Frames where one of the four offscreen texture wrappers, or its `wrapper+0x40`, is null; see
/// `PROFILE_OFFSCREEN_SETTLE_FRAMES`.
pub use er_telemetry_core::counters::PORTRAIT_PUMP_BLOCK_OFF_RESOURCE;
/// Pump-block counters, one per gate: table entry invalid, vtable mismatch, offscreen invalid,
/// multi-model (menu churn).
pub use er_telemetry_core::counters::PORTRAIT_PUMP_BLOCK_R;
pub use er_telemetry_core::counters::PORTRAIT_PUMP_BLOCK_VTABLE;
/// The renderer's staged FaceData compare buffer (`param_1 + 0x43` longlongs) and embedded FaceData
/// object (`param_1 + 0xf1`), from the `STEP_Wait_Play` decompile; compare length 0x120.
pub const PROFILE_RENDERER_FACEDATA_CMP_OFFSET: usize = 0x218;
pub const PROFILE_RENDERER_FACEDATA_OBJ_OFFSET: usize = 0x788;
pub const PROFILE_FACEDATA_CMP_LEN: usize = 0x120;
pub use er_telemetry_core::counters::PORTRAIT_ANIM_BIND_ATTEMPTS;
/// 0 = not attempted this window, 1 = bound, 2 = every candidate failed. Reset by
/// `loading_portrait_window_reset`.
pub use er_telemetry_core::counters::PORTRAIT_ANIM_BIND_STATE;
/// The idle anim id that bound (0 until success).
pub use er_telemetry_core::counters::PORTRAIT_ANIM_BOUND_ID;
/// renderer+0x96c after the last bind attempt.
pub use er_telemetry_core::counters::PORTRAIT_ANIM_HANDLE;
/// renderer+0x96c before the first bind; != sentinel means the native anim-0 bind resolved.
pub use er_telemetry_core::counters::PORTRAIT_ANIM_HANDLE_BEFORE;
/// Runtime value of the null-handle sentinel global.
pub use er_telemetry_core::counters::PORTRAIT_ANIM_SENTINEL;
/// Luma delta on the motion metric's grid: lighting flicker, to compare against the alpha motion.
pub use er_telemetry_core::counters::PORTRAIT_LUMA_FLICKER_LAST;
pub use er_telemetry_core::counters::PORTRAIT_LUMA_FLICKER_MAX;
/// Pixel-motion oracle, immune to lighting (which changes every frame): mean abs delta x1000 of the
/// depth-keyed alpha silhouette between successive published frames, on a 32x32 downsample. Only
/// frames that both carry a cutout count. An idle anim must push `_max` clearly above 0.
pub use er_telemetry_core::counters::PORTRAIT_MOTION_METRIC_LAST;
pub use er_telemetry_core::counters::PORTRAIT_MOTION_METRIC_MAX;
/// One published frame's 32x32 downsample planes for the motion/flicker metrics:
/// `(alpha, luma, keyed)`, where `keyed` = the frame had transparent cells (depth cutout live).
pub type PortraitMotionPlanes = (Vec<u8>, Vec<u8>, bool);
/// Previous published frame's 32x32 downsample planes for the motion/flicker metrics.
/// Render thread only.
pub static PORTRAIT_MOTION_PREV_PLANES: std::sync::Mutex<Option<PortraitMotionPlanes>> =
    std::sync::Mutex::new(None);
pub use er_telemetry_core::counters::PROFILE_COLOR_FROM_BUNDLE_WINDOW_MARK;
pub use er_telemetry_core::counters::PROFILE_COLOR_FROM_SCAN_WINDOW_MARK;
pub use er_telemetry_core::counters::PROFILE_DEPTH_FROM_BFS_WINDOW_MARK;
pub use er_telemetry_core::counters::PROFILE_DEPTH_FROM_CHAIN_WINDOW_MARK;
/// The engine's `FD4TaskData*` captured in `per_frame_push_hook` from its own calls. The GX enqueue
/// routes the model into the offscreen render pass through it; our draw-phase task_data renders to
/// the wrong pass.
pub use er_telemetry_core::counters::PROFILE_DRAW_TASK_CTX;
/// Pump runs skipped because CSCloth (`CS_CLOTH_GLOBAL_RVA`) was null.
pub use er_telemetry_core::counters::PROFILE_DRIVE_CLOTH_SKIPS;
/// Pump runs skipped because the teardown fence was up (a handful per switch is expected).
pub use er_telemetry_core::counters::PROFILE_DRIVE_FENCE_SKIPS;
pub use er_telemetry_core::counters::PROFILE_DRIVE_FENCE_SKIPS_WINDOW_MARK;
/// Set while we drive the draw task, so `per_frame_push_hook` captures `PROFILE_DRAW_TASK_CTX`
/// only from the engine's calls. Also the busy flag of the teardown fence: set before the fence
/// check, so the teardown can wait it out.
pub use er_telemetry_core::counters::PROFILE_IN_OUR_DRIVE;
pub use er_telemetry_core::counters::PROFILE_MULTI_MODEL_PUBLISH_SKIPS_WINDOW_MARK;
/// Previous window-reset snapshots of the publish/skip counters, for per-window deltas. Written only
/// by `loading_portrait_window_reset`.
pub use er_telemetry_core::counters::PROFILE_PUBLISH_CLEAN_WINDOW_MARK;
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_TORN_WINDOW_MARK;
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_UNKEYED_WINDOW_MARK;
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_UNPAIRED_WINDOW_MARK;
/// Teardown fence. `profile_renderer_teardown_spare_hook` raises it before any delete-enqueue
/// (orphan reclaim and the native table teardown) and lowers it after the original returns; the
/// pump sets `PROFILE_IN_OUR_DRIVE` first and skips while the fence is up. Both SeqCst, so one side
/// always yields and a renderer is never freed mid-drive.
pub use er_telemetry_core::counters::PROFILE_RENDERER_TEARDOWN_FENCE;
pub use er_telemetry_core::counters::PROFILE_RT_PIN_SWITCHES_WINDOW_MARK;
/// Fence waits that hit the 10ms cap and proceeded anyway. Must stay 0.
pub use er_telemetry_core::counters::PROFILE_TEARDOWN_FENCE_TIMEOUTS;
/// Teardowns that found the pump mid-drive and waited for it.
pub use er_telemetry_core::counters::PROFILE_TEARDOWN_FENCE_WAITS;
// `PORTRAIT_MIN_TRANSPARENT_PCT` lives in `bridge`, shared with the compositor, and arrives here
// through the prelude.
/// Frames whose mask cut something but under the floor (the partial-mask band) -- held, counted.
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_LOWMASK;
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_LOWMASK_WINDOW_MARK;
/// Window mark for checker-classified readback frames.
pub use er_telemetry_core::counters::PROFILE_READBACK_CHECKER_WINDOW_MARK;
/// One-shot latch for the per-run ProfileSummary slot->character-name dump.
pub use er_telemetry_core::counters::PROFILE_SLOT_NAMES_DUMPED;
/// Per-window EMA of accepted tear scores (adaptive baseline for textured characters whose honest
/// frames score high on the vertical-luma metric). 0 = window fresh; reset at each window reset.
pub use er_telemetry_core::counters::PROFILE_TEAR_EMA;
/// Display-frame index of the window's first clean publish (usize::MAX = none yet this window):
/// how long the make-before-break bridge held the prior head. Snapshot + reset per window.
pub use er_telemetry_core::counters::PROFILE_WINDOW_FIRST_KEYED_DISPLAY;
pub use er_telemetry_core::counters::PROFILE_WINDOW_FIRST_KEYED_DISPLAY_LAST;
// Native scene-alpha keying, from the disassembly of the engine's offscreen clear (`0x140bb8e90`):
// pop a GX frame context from g_GxDrawContext (GX_DRAW_CONTEXT_RVA), clear the scene bundle's RTV
// (bundle+0x30) through the frame's subcontext (+0x25c8), release the frame context. Replicated
// with clear color {0,0,0,0}: the engine's opaque-black FloatVector4 at 0x1432a3f30 is shared by
// many sites and not patchable.
/// RVA of the GX frame-context pop (`0x1419e8d90`).
pub const GX_FRAME_CTX_POP_RVA: usize = 0x19e8d90;
/// RVA of the ClearRTV wrapper (`0x1419e4370`).
/// Args: rcx = *(frame_ctx + GX_FRAME_SUBCTX_OFFSET), rdx = *(bundle+0x30) RTV view, r8 = &f32x4.
pub const GX_CLEAR_RTV_WRAPPER_RVA: usize = 0x19e4370;
/// RVA of the GX frame-context release (`0x1419edf80`).
pub const GX_FRAME_CTX_RELEASE_RVA: usize = 0x19edf80;
/// Offset of the clear-target subcontext pointer inside a popped GX frame context.
pub const GX_FRAME_SUBCTX_OFFSET: usize = 0x25c8;
/// One-shot log of the captured engine ctx and its `+8` delta-time.
pub use er_telemetry_core::counters::PROFILE_DRAW_TASK_CTX_LOGGED;
/// One-shot latch for the model node-array enumerator (backdrop-part identification).
pub use er_telemetry_core::counters::PROFILE_MODEL_PARTS_DUMPED;
/// Per-frame model draw-task drives we issue.
pub use er_telemetry_core::counters::PROFILE_PERFRAME_MODEL_DRAWS;
/// Whether the spared renderer still has a live model after Continue.
pub use er_telemetry_core::counters::PROFILE_SPARED_MODEL_OK;
/// g_GxDrawContext global. The offscreen draw rasterizes only when FUN_1419e8d90(ctx) returns
/// non-zero, i.e. the GX render-pass queue is non-empty: *(ctx+0xf8) != *(ctx+0x100). Sampled
/// without popping each draw frame.
pub const GX_DRAW_CONTEXT_RVA: usize = 0x47f6400;
pub const GX_DRAW_CONTEXT_QUEUE_HEAD_OFFSET: usize = 0xf8;
pub const GX_DRAW_CONTEXT_QUEUE_TAIL_OFFSET: usize = 0x100;
pub use er_telemetry_core::counters::PROFILE_GX_QUEUE_NONEMPTY;
pub use er_telemetry_core::counters::PROFILE_GX_QUEUE_SAMPLES;
/// GX subcontext pool (Initilize@0x1419eb250 + pop FUN_1419e8d90): `+0xf0` is a `Vector<subctx*>`
/// with floor at `+0xf8` and stack top at `+0x100` (empty when equal; pop takes `*(top-8)`), so free
/// subcontexts == `(*(ctx+0x100) - *(ctx+0xf8)) / 8`. `+0x110` is a 32-bit used-mask indexed by
/// `subctx+0x2580 & 0x1f`; once exercised its popcount is the allocated count
/// `min(config + clamp(threads,2,16), 32)`.
pub const GX_DRAW_CONTEXT_POOL_FLOOR_OFFSET: usize = 0xf8;
pub const GX_DRAW_CONTEXT_POOL_TOP_OFFSET: usize = 0x100;
pub const GX_DRAW_CONTEXT_POOL_USED_MASK_OFFSET: usize = 0x110;
/// Most-recent free-depth sample (diagnostic).
pub use er_telemetry_core::counters::PROFILE_GX_POOL_FREE_LAST;
/// Min free-depth across the loading screen (initialized to usize::MAX).
pub use er_telemetry_core::counters::PROFILE_GX_POOL_FREE_MIN;
/// Raw `+0x110` used-mask.
pub use er_telemetry_core::counters::PROFILE_GX_POOL_USED_MASK;
/// The profile PoseHolders resolved as ours (0 = empty); the hook writes only these.
pub static PROFILE_LOOKAT_HOLDERS: [AtomicUsize; 10] = [const { AtomicUsize::new(0) }; 10];
pub use er_telemetry_core::counters::PROFILE_LOOKAT_PITCH_BITS;
/// Look angles (f32 bits), written by the tick, read by the hook.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_YAW_BITS;
/// `updateBoneModelSpace` hook trampoline, install latch and hit count.
pub static PROFILE_LOOKAT_HOOK_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub use er_telemetry_core::counters::PROFILE_LOOKAT_HOOK_HITS;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_HOOK_INSTALLED;
/// Set while `profile_lookat_realtime_draw_tick` is live. The `updateBoneModelSpace` detour then
/// passes through, providing only the clean recompute trampoline; a second write would
/// double-apply the rotation.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_REALTIME;
/// Per-tick offscreen draw-step drives.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_RENDER_DRIVES;
/// Draw-phase sweep (diagnostic): the draw task is registered in each of these task-group phases
/// and every registration bumps `PROFILE_LOOKAT_PHASE_TICKS[i]`, but only index
/// `PROFILE_LOOKAT_SELECTED_PHASE` draws. The index is read live from
/// `er-quickload-lookat-phase.txt`. Order must match the registration array in `spawn_game_task`.
/// Default AdhocDraw (5): in the draw region (live GX pool) but not world-scene-gated like
/// GameSceneDraw.
pub const LOOKAT_DRAW_PHASE_COUNT: usize = 8;
pub const LOOKAT_DRAW_PHASE_NAMES: [&str; LOOKAT_DRAW_PHASE_COUNT] = [
    "Draw_Pre",
    "GraphicsStep",
    "DrawStep",
    "DrawBegin",
    "GameSceneDraw",
    "AdhocDraw",
    "DrawEnd",
    "Draw_Post",
];
pub const LOOKAT_DRAW_PHASE_DEFAULT: usize = 5;
pub static PROFILE_LOOKAT_PHASE_TICKS: [AtomicUsize; LOOKAT_DRAW_PHASE_COUNT] =
    [const { AtomicUsize::new(0) }; LOOKAT_DRAW_PHASE_COUNT];
pub static PROFILE_LOOKAT_SELECTED_PHASE: AtomicUsize = AtomicUsize::new(LOOKAT_DRAW_PHASE_DEFAULT);
/// Throttle counter for `profile_lookat_phase_diag_tick`.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_PHASE_DIAG_COUNTER;
/// Per-stage validity counters for the look-at chain on probe slot 0, bumped every FrameBegin:
/// [0]=renderer table-valid, [1]=model_ins(+0x778), [2]=anim-holder X(+0x948), [3]=importer(*(X+0x20)),
/// [4]=skeleton, [5]=local-bone-data, [6]=bone-count-sane, [7]=frames-probed (denominator).
pub const PROFILE_LOOKAT_STAGE_COUNT: usize = 8;
pub const PROFILE_LOOKAT_STAGE_NAMES: [&str; PROFILE_LOOKAT_STAGE_COUNT] = [
    "rend",
    "model_ins",
    "anim948",
    "importer",
    "skel",
    "local",
    "bones",
    "frames",
];
pub static PROFILE_LOOKAT_STAGE_OK: [AtomicUsize; PROFILE_LOOKAT_STAGE_COUNT] =
    [const { AtomicUsize::new(0) }; PROFILE_LOOKAT_STAGE_COUNT];
/// Portrait pipeline generation, bumped at the top of `loading_portrait_window_reset`. Each worker
/// job snapshots it, and the consume discards the job if it moved, so a head captured for one
/// window is never published into the next.
pub use er_telemetry_core::counters::PORTRAIT_PIPELINE_GEN;
/// Microsecond accumulators for the readback's costs (avg = sum / count): wait =
/// ExecuteCommandLists + Signal + WaitForSingleObject; deswizzle = Map + color un-swizzle + depth
/// reinterpret; mask = `apply_depth_alpha_key`.
pub use er_telemetry_core::counters::PORTRAIT_RB_COUNT;
pub use er_telemetry_core::counters::PORTRAIT_RB_DESWIZZLE_US_SUM;
pub use er_telemetry_core::counters::PORTRAIT_RB_MASK_COUNT;
pub use er_telemetry_core::counters::PORTRAIT_RB_MASK_US_SUM;
pub use er_telemetry_core::counters::PORTRAIT_RB_WAIT_US_SUM;
/// Set once a good capture publishes this window; cleared at the window reset and at a confirm
/// retarget. Per window, unlike the persistent `PROFILE_HAVE_KEYED_FRAME`.
pub use er_telemetry_core::counters::PROFILE_BAKE_RGBA_CAPTURED;
/// One-shot guard for dumping the excluding-SRV content texture (slot 102).
pub use er_telemetry_core::counters::PROFILE_CONTENT_EXCL_DUMPED;
/// Set the first time a depth-keyed portrait publishes and never cleared at a window reset or
/// retarget: the make-before-break bridge that keeps the last good head up until the new model's
/// first keyed frame replaces it.
pub use er_telemetry_core::counters::PROFILE_HAVE_KEYED_FRAME;
/// Draw-task frame counter for the live portrait render/publish pump.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_DRAW_FRAME;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_RT_ALPHA_MAX;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_RT_CHANGED;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_RT_NONBLACK;
/// Last RT center max RGB and max alpha (0..255). rgb_max > 0 with alpha_max == 0 is content that
/// GFx composites as fully transparent.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_RT_RGB_MAX;
/// In-process pixel oracle on the probe slot's RT: samples, nonblack, changed (hash differs from the
/// previous same-slot sample), last hash.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_RT_SAMPLES;
/// Selftest flag for the RT oracle; kept false by the diag tick.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_SELFTEST_ON;
pub use er_telemetry_core::counters::PROFILE_PORTRAIT_RETARGETS;
/// Keyed-publish gate diagnostics: an unmasked model is never rendered.
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_UNKEYED;
/// One-shot guards for dumping the content RT and the bound SRV (0 = not yet dumped).
pub use er_telemetry_core::counters::PROFILE_RT_CONTENT_DUMPED;
/// Forced D3D12 RT->SRV CopyResource calls.
pub use er_telemetry_core::counters::PROFILE_RT_SRV_COPIES;
/// Per-window successful RT->SRV copies (reset each window).
pub use er_telemetry_core::counters::PROFILE_RT_SRV_COPIES_WINDOW;
/// One-shot guard for the RT/SRV resource-identity diagnostic log.
pub use er_telemetry_core::counters::PROFILE_RT_SRV_COPY_DIAGGED;
pub use er_telemetry_core::counters::PROFILE_SRV_DUMPED;
/// Torn-readback threshold. The readback has no cross-queue sync against the game's render of the
/// RT, so it can read rows mid-write. The score is the mean absolute vertical luma step over the
/// masked region (0..255); above the threshold the frame is not published and the bridge holds the
/// last clean head. Clean faces scored 1-7, torn frames 16-80 (runs 10m/10n), so 10 sits just
/// above the clean band.
pub const PROFILE_TEAR_SCORE_THRESHOLD: usize = 10;
/// The skip class of the most recent rejected frame (1=torn 2=unkeyed 3=badiou 4=lowmask, 0=none),
/// read by the fast-fail in the same tick.
pub use er_telemetry_core::counters::PORTRAIT_LAST_SKIP_CLASS;
/// The dominant skip-cause of the most recent publish-failure window (for the oracle/log): 1=torn,
/// 2=unkeyed, 3=badiou, 4=lowmask, 5=checker, 6=multi-model, 7=unpaired provenance,
/// 8=no RT->SRV copy, 9=no color/depth provenance, 0=none/other.
pub use er_telemetry_core::counters::PORTRAIT_WINDOW_PUBLISH_FAIL_CAUSE;
/// Per-window one-shot latch so the fast-fail trips PORTRAIT_WINDOW_PUBLISH_FAILURES exactly once.
pub use er_telemetry_core::counters::PORTRAIT_WINDOW_PUBLISH_FAIL_LATCHED;
/// Windows that rendered frames but published no clean portrait, bumped once per window at reset.
/// The readiness watcher fails the run when it is non-zero.
pub use er_telemetry_core::counters::PORTRAIT_WINDOW_PUBLISH_FAILURES;
pub use er_telemetry_core::counters::PROFILE_PUBLISH_CLEAN;
/// Clean portraits published in the current window (reset each window), read by the fast-fail.
pub use er_telemetry_core::counters::PROFILE_PUBLISH_CLEAN_WINDOW;
pub use er_telemetry_core::counters::PROFILE_PUBLISH_SKIPPED_TORN;
pub use er_telemetry_core::counters::PROFILE_TEAR_SCORE_CLEAN_MIN;
pub use er_telemetry_core::counters::PROFILE_TEAR_SCORE_LAST;
pub use er_telemetry_core::counters::PROFILE_TEAR_SCORE_MAX;
/// Driven frames allowed with nothing rendered before a window is declared broken. Zero on purpose:
/// a save that trips it has a real render bug to fix, not a tolerance to widen.
pub const PORTRAIT_PUBLISH_FAIL_GRACE_DRIVES: usize = 0;

pub use er_telemetry_core::counters::PROFILE_DISPLAY_FRAMES_WINDOW;
pub use er_telemetry_core::counters::PROFILE_DISPLAY_FRAMES_WINDOW_LAST;
/// Per window: drive frames rendered vs present frames the head was displayed. A low ratio means
/// the head froze early. Snapshotted to `_LAST` at the window reset, then zeroed.
pub use er_telemetry_core::counters::PROFILE_DRIVE_FRAMES_WINDOW;
pub use er_telemetry_core::counters::PROFILE_DRIVE_FRAMES_WINDOW_LAST;
pub use er_telemetry_core::counters::PROFILE_LOOKAT_RT_LASTHASH;
/// Last slot the oracle sampled (usize::MAX = none): "changed" counts only between two samples of
/// the same slot.
pub use er_telemetry_core::counters::PROFILE_LOOKAT_RT_LASTSLOT;
/// RT-readback oracle sampling interval in draw frames (a readback is a GPU->CPU stall).
pub const LOOKAT_RT_SAMPLE_INTERVAL: usize = 8;
/// Gate for the ProfileSelect load flow (see `profile_select_load_flow_enabled`). Off: the
/// ProfileSelect flow cannot get a window to navigate Load-Game, because the only reliable menu
/// open also commits Continue.
pub const PROFILE_SELECT_LOAD_FLOW_ENABLED: bool = false;
/// `MarkProfileIndexAsUsed` (0x140262260), `fn(summary, slot)`: sets
/// `ProfileSummary->saveSlotsStates[slot] = true` (the `bool[10]` at `ProfileSummary+0x8` that the
/// refresh `FUN_1409abcd0` gates each slot's portrait render on). The live ProfileLoadDialog's
/// header read marks the slots itself.
pub const PROFILE_MARK_SLOT_USED_RVA: usize = 0x262260;
/// Target save slot for the menu-phase `force_profile_render` manual diagnostic.
pub const FORCE_PROFILE_RENDER_MANUAL_SLOT: i32 = 0;
/// Latched once the portrait render window has released (captured or timed out), so the load
/// commits exactly once.
pub use er_telemetry_core::counters::PORTRAIT_RENDER_WINDOW_DONE;
