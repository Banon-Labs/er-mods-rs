use crate::prelude::*;

// Loading-screen portrait semaphores, derived from the captured `LOADING_BG_PORTRAIT_RGBA`:
//   Bug A -- the portrait renders too small (correct content, ~256px): the
//            `find_d3d12_resource_ex` "largest TEXTURE2D" scan picked a small RT.
//   Bug B -- our neutral stats-panel texture (RGB 30,28,26) leaks onto the loading screen: the same
//            scan grabbed one of our 256x256 neutral CreateTpfResCap textures.
// They carry the captured dims, the neutral-color fraction, and once-seen latches stamped with the
// capture version.
/// Threshold (px): a captured portrait whose larger side is <= this is too small. The target is
/// 1024x1024 after native supersampling.
pub const LS_PORTRAIT_SMALL_MAX_SIDE: u32 = 512;
/// Read-back portrait dimensions packed as `(width << 16) | height`. 0 until captured. Exposed as
/// `oracle_loading_bg_portrait_gx_dims`.
pub use er_telemetry_core::counters::LOADING_BG_PORTRAIT_DIMS;
/// The DXGI_FORMAT value of the read-back offscreen render target. 0 until captured. Exposed as
/// `oracle_loading_bg_portrait_gx_format`.
pub use er_telemetry_core::counters::LOADING_BG_PORTRAIT_FORMAT;
/// 1 if the read-back portrait looks like a checker placeholder (see `portrait_looks_like_checker`).
/// A bright checker passes the nonblack test, so real-face proof is `nonblack && !is_checker`.
/// Exposed as `oracle_loading_bg_portrait_is_checker`.
pub use er_telemetry_core::counters::LOADING_BG_PORTRAIT_IS_CHECKER;
pub use er_telemetry_core::counters::LS_PORTRAIT_LAST_H;
/// Percent (0..100) of sampled texels within tolerance of the neutral bg color in the most recent
/// capture. High == our neutral texture is the portrait source (Bug B).
pub use er_telemetry_core::counters::LS_PORTRAIT_LAST_NEUTRAL_PCT;
/// Latched capture width/height of the most recent loading-screen portrait capture (px, 0 if none).
pub use er_telemetry_core::counters::LS_PORTRAIT_LAST_W;
/// Once-seen latch: a capture that is our neutral texture (Bug B). Stores the capture version at first
/// detection (0 == never seen).
pub use er_telemetry_core::counters::LS_PORTRAIT_NEUTRAL_LEAK_SEEN_VERSION;
/// Identity tag of the currently-published head: slot+1 and the FNV-1a64 name hash, written next to the
/// bridge on every publish, cleared with the bridge. Exposed as
/// `oracle_ls_portrait_slot` / `oracle_ls_portrait_name_hash`.
pub use er_telemetry_core::counters::LS_PORTRAIT_PUBLISHED_NAME_HASH;
pub use er_telemetry_core::counters::LS_PORTRAIT_PUBLISHED_SLOT;
/// Captures rejected by the readiness gate (neutral or too small).
pub use er_telemetry_core::counters::LS_PORTRAIT_REJECTED_PUBLISHES;
/// Once-seen latch: a capture with correct (non-neutral) content but too-small dims (Bug A). Stores the
/// `LOADING_BG_PORTRAIT_RGBA_VERSION` at first detection (0 == never seen).
pub use er_telemetry_core::counters::LS_PORTRAIT_TOO_SMALL_SEEN_VERSION;
/// Same-identity bridge holds across own-menu-switch rearms, and
/// what became of them: the outstanding provisional hold (slot+1, 0 = none), holds revoked by the
/// record-vs-preview face fingerprint, and holds that rode a whole window with neither outcome.
/// Exposed as `oracle_portrait_bridge_hold_*`.
pub use er_telemetry_core::counters::PORTRAIT_BRIDGE_HOLD_PROVISIONAL;
pub use er_telemetry_core::counters::PORTRAIT_BRIDGE_HOLD_REVOCATIONS;
pub use er_telemetry_core::counters::PORTRAIT_BRIDGE_HOLD_UNPROVEN;
pub use er_telemetry_core::counters::PORTRAIT_BRIDGE_SAME_IDENTITY_HOLDS;
/// Confirm (RETARGET) timestamp + measured confirm->publish latency.
pub use er_telemetry_core::counters::PORTRAIT_CONFIRM_MS;
pub use er_telemetry_core::counters::PORTRAIT_CONFIRM_TO_PUBLISH_MS_LAST;
/// Name-hash of the pipeline's current target slot, stamped at the game-thread build kick.
pub use er_telemetry_core::counters::PORTRAIT_TARGET_NAME_HASH;
/// CSMenuProfModelRend "marked-for-delete" byte (renderer+0x756) and the CSChrAsmModelIns* pointer
/// (renderer+0x778), non-null only once the model has finished async-loading: the real "portrait is
/// rendering" gate (+0x754/+0x755 are only a setup-submitted latch).
pub const PROFILE_RENDERER_MARKED_DELETE_OFFSET: usize = 0x756;
pub const PROFILE_RENDERER_MODEL_INS_OFFSET: usize = 0x778;
/// `CSMenuAsmModelRend`'s row-major model transform (`renderer+0x900..0x93f`), copied into the
/// rendered `CSModelIns` every task tick by `0x140bbc310`; the default is the identity matrix at
/// `0x1430b5ba0`. Its Z axis is the model's backing orientation, which the camera orbits to face.
pub const PROFILE_RENDERER_MODEL_MATRIX_OFFSET: usize = 0x900;
/// Per-slot model-facing yaw latched from the first live model matrix and added to the camera orbit,
/// so the portrait faces the viewer even when the root pose is off-axis.
pub static PROFILE_CAM_FACE_YAW: std::sync::Mutex<[Option<f32>; 10]> =
    std::sync::Mutex::new([None; 10]);
pub use er_telemetry_core::counters::PROFILE_CAM_FACE_YAW_LATCHED_MASK;
/// `CSGxTexture` GPU-resource child pointer (gx+0x10): non-null once at least one offscreen draw has
/// uploaded the texture. Refcount is the uniform DLReferenceCountObject i32 at obj+0x8.
pub const GX_TEXTURE_GPU_RESOURCE_OFFSET: usize = 0x10;
pub const GX_TEXTURE_REFCOUNT_OFFSET: usize = 0x8;
/// The GPU child of a portrait `CSGxTexture` (gx+0x10) may be a `CSOffscreenGxTexture` C++ wrapper,
/// recognized by this vtable; the real `ID3D12Resource` is then at one of the offsets below. Calling
/// a COM method on the wrapper crashes.
pub const PROFILE_GX_GPU_WRAPPER_VTABLE_RVA: usize = 0x2b85418;
/// Wrapper -> real `ID3D12Resource` primary slot (`gpu_child + 0x18`); used when non-null.
pub const PROFILE_GX_GPU_WRAPPER_RESOURCE_PRIMARY_OFFSET: usize = 0x18;
/// Wrapper -> real `ID3D12Resource` fallback slot (`gpu_child + 0x10`); used when +0x18 is null.
pub const PROFILE_GX_GPU_WRAPPER_RESOURCE_FALLBACK_OFFSET: usize = 0x10;
/// Content-RT resolution chain (from a live /proc dump, 2026-06-29): the vkd3d ID3D12Resource is 4
/// fixed hops from the CSGxTexture, avoiding the memory scan that races the teardown free:
///   srv_gx +0x10  -> CSOffscreenGxTexture  (vt game_base+PROFILE_GX_GPU_WRAPPER_VTABLE_RVA 0x2b85418)
///   +0x18         -> holder A              (vt game_base+0x2f0ae60)
///   +0x40         -> holder B              (vt game_base+0x30a92f0)
///   +0x20         -> ID3D12Resource        (vt in d3d12core.dll)
/// Each vtable is validated, so a layout change fails closed.
pub const GX_RES_CHAIN_HOLDER_A_OFFSET: usize = 0x18;
pub const GX_RES_CHAIN_HOLDER_A_VTABLE_RVA: usize = 0x2f0ae60;
pub const GX_RES_CHAIN_HOLDER_B_OFFSET: usize = 0x40;
pub const GX_RES_CHAIN_HOLDER_B_VTABLE_RVA: usize = 0x30a92f0;
pub const GX_RES_CHAIN_RESOURCE_OFFSET: usize = 0x20;
/// TpfResCap container (the 0xb8 object CreateTpfResCap returns): texture count and the array of
/// `TexResCap*`. We rewrite `array[0]`'s `+0x78` CSGxTexture to the kept portrait.
pub const TPF_RESCAP_CONTAINER_COUNT_OFFSET: usize = 0x78;
pub const TPF_RESCAP_CONTAINER_ARRAY_OFFSET: usize = 0x80;
/// Teardown-all `FUN_1409b44b0`: unconditional 10-slot loop of
/// `FUN_140e7a9f0(GLOBAL_CSDelayDeleteMan, table[i]); table[i]=0`. The enqueue is null-guarded, so
/// nulling `table[slot]` before the original spares that slot's renderer.
pub const PROFILE_RENDERER_TEARDOWN_RVA: usize = 0x9b44b0;
/// Offscreen-draw driver `FUN_140bba880`, `fn(renderer)`: submits
/// `FUN_140bb8e90(*(renderer+0xa8))` using the global GxDrawContext. Its menu-owned per-frame caller
/// stops at Continue.
pub const PROFILE_OFFSCREEN_DRIVE_RVA: usize = 0xbba880;
/// Render-thread offscreen drives issued from the Present hook (gate
/// `portrait_render_drive_enabled`). Exposed as `oracle_portrait_render_drive_hits`.
pub use er_telemetry_core::counters::PROFILE_RENDER_DRIVE_HITS;
/// Profile-portrait draw step `FUN_1409ab8e0`, no-arg: for each non-null slot of the 10-slot title
/// table at base+0x3d74960 calls the offscreen-draw thunk (PROFILE_OFFSCREEN_DRIVE_RVA). The engine
/// calls it only on profile data change (e.g. `FUN_14082ced0`). It needs a recording GX frame: at
/// FrameBegin the subcontext pool pop returns 0 and the draw is a black no-op.
pub const PROFILE_DRAW_STEP_RVA: usize = 0x9ab8e0;
/// Profile-renderer table builder `FUN_1409b0aa0`, no-arg: tears down the existing 10
/// (FUN_1409b44b0, no-op on a null table), then HeapAllocs (0xa30, align 0x10,
/// GLOBAL_GfxHeapAllocator) and constructs a fresh CSMenuProfModelRend into each title-table slot
/// (base+0x3d74960), each registering its build/draw tasks with ResMan. The ctor depends only on
/// process-lifetime singletons (no TitleTopDialog).
pub const PROFILE_TABLE_BUILDER_RVA: usize = 0x9b0aa0;
/// One-shot latch: the table was rebuilt for the current load window; cleared when now-loading drops.
pub use er_telemetry_core::counters::PROFILE_LOADSCREEN_REBUILT;
/// Count of post-Continue profile-table (re)builds for the loading-screen portrait (telemetry/sweep).
pub use er_telemetry_core::counters::PROFILE_LOADSCREEN_TABLE_BUILDS;
/// 1 while the populated renderer table is the loading-screen table we built, not the
/// ProfileSelect one. Portrait consumers key on it so the menu's static renderer is ignored.
pub use er_telemetry_core::counters::PROFILE_LOADSCREEN_TABLE_OWNED;
// Per-slot build kick, replacing the engine's global refresh FUN_1409abcd0 after Continue. The
// refresh kicks every marked slot, so a multi-character save built every character mid-load and
// the scan flipped onto a foreign slot's RT; suppressing it by writing the +0x754/+0x755 latches on
// unconfigured renderers overflowed the GX command queue (null write at 0x141aee465). So only the
// loaded slot's body is replicated. All RVAs below are the refresh body's callees.
/// `FUN_140261b90(summary, slot) -> record*`: the slot's ProfileSummary record.
pub const PROFILE_SUMMARY_RECORD_RVA: usize = 0x261b90;
/// `CS::FaceData::GetFaceDataBuffer(record+0x38, true) -> FaceDataBuffer*` (`FUN_140252130`).
pub const PROFILE_FACEDATA_BUFFER_RVA: usize = 0x252130;
/// `FUN_140bbfda0(renderer, record+0x1a8)`: model-source/ChrAsm equip config
/// (weapons cleared, default protectors, the record's equip source installed).
pub const PROFILE_RENDERER_SET_MODEL_SOURCE_RVA: usize = 0xbbfda0;
/// `FUN_140bbb440(renderer, facedata_buffer)`: `FaceDataBuffer::Copy(renderer+0x630, buf)`.
pub const PROFILE_RENDERER_SET_FACEDATA_RVA: usize = 0xbbb440;
/// `FUN_140bbb450(renderer, 1)`: byte setter the refresh always passes 1.
pub const PROFILE_RENDERER_SET_FLAG_ONE_RVA: usize = 0xbbb450;
/// `FUN_140bbb460(renderer, record->0x290)`.
pub const PROFILE_RENDERER_SET_BYTE290_RVA: usize = 0xbbb460;
/// `FUN_140bbb470(renderer, record->0x294)`.
pub const PROFILE_RENDERER_SET_BYTE294_RVA: usize = 0xbbb470;
/// `FUN_140bba7e0(renderer, slot*2)`: `*(renderer+0x9a8) = slot*2` (the stream/pair index).
pub const PROFILE_RENDERER_SET_STREAM_INDEX_RVA: usize = 0xbba7e0;
/// `FUN_140bbb3f0(renderer)`: `renderer+0x754 = 1` (the "load requested" idempotency latch).
pub const PROFILE_RENDERER_SET_REQ_754_RVA: usize = 0xbbb3f0;
/// `FUN_140bbb410(renderer)`: `renderer+0x755 = 1` (set together with +0x754 at kick time).
pub const PROFILE_RENDERER_SET_REQ_755_RVA: usize = 0xbbb410;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_INBOX_ARM_STYLE_FED;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_INBOX_ARM_STYLE_READBACK;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_INBOX_ARM_STYLE_WRITES;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_LIVE_ARM_STYLE;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_LIVE_WEAPON_ID;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_RECORD_ARM_STYLE;
/// The equipment-restore semaphores: what the write-back over the native feed actually changed.
/// See `crate::portrait_equip_restore` for why the feed strips weapons and forces bare hands/legs,
/// and `crate::portrait_equip_apply` for what publishes these.
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_RESTORE_AMMO_SLOTS;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_RESTORE_FAILURES;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_RESTORE_KICKS;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_RESTORE_NOOP_KICKS;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_RESTORE_PROTECTOR_SLOTS;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_RESTORE_RECORD_ID;
pub use er_telemetry_core::counters::PORTRAIT_EQUIP_RESTORE_WEAPON_SLOTS;
pub use er_telemetry_core::counters::PORTRAIT_MODEL_ARM_STYLE_READBACK;
pub use er_telemetry_core::counters::PORTRAIT_MODEL_ARM_STYLE_WRITES;
/// Max non-target renderers seen holding a live model (+0x778 != 0) during our feed window
/// (`oracle_portrait_foreign_models`). > 0 means another character was built on the loading screen.
pub use er_telemetry_core::counters::PROFILE_FOREIGN_MODELS_MAX;
/// Draw-tick publishes suppressed because more than one profile model was live
/// (`oracle_portrait_multi_model_publish_skips`).
pub use er_telemetry_core::counters::PROFILE_MULTI_MODEL_PUBLISH_SKIPS;
/// Consecutive ticks the title table has been seen empty. The menu's teardown and rebuild are one
/// synchronous call (FUN_1409b0aa0), so only a real Continue leaves it empty across ticks; a short
/// streak fires our own-renderer build right after the teardown (~17s) instead of at the
/// now-loading flag (~21s, too late for ResMan to build the model). Reset when a populated table is
/// seen.
pub use er_telemetry_core::counters::PROFILE_TABLE_EMPTY_STREAK;
/// Target-slot build kicks through the per-slot replica (`oracle_portrait_target_kicks`); 0 means the
/// loaded character's model was never requested.
pub use er_telemetry_core::counters::PROFILE_TARGET_KICKS;
/// Empty-table streak (ticks) that triggers the early own-renderer build.
pub const PROFILE_TABLE_EMPTY_STREAK_BUILD_THRESHOLD: usize = 3;
/// The spared slot-0 CSMenuProfModelRend renderer (0 until the Continue teardown spares it). Its
/// global ResMan model-update task keeps loading/animating the model while the object lives.
pub use er_telemetry_core::counters::LOADING_BG_PORTRAIT_SPARED_RENDERER;
/// Spare candidate: the target slot's renderer, recorded by force_profile_render on a menu frame
/// where its model is built (+0x778 valid, ~4-11% of frames). The teardown-spare hook protects this
/// renderer whether or not +0x778 is valid at the teardown instant. 0 = none recorded.
pub use er_telemetry_core::counters::PROFILE_SPARE_CANDIDATE;
/// model_ins (renderer+0x778) captured with the spare candidate. By spare time the renderer's own
/// field is zeroed, so this is the only reference to the model object.
pub use er_telemetry_core::counters::PROFILE_SPARE_CANDIDATE_MODEL;
/// Set once a populated profile table has been seen. The early empty-streak build requires it: at
/// boot the table is empty too, and the builder faults inside FUN_1409b0aa0 before the engine is
/// ready (observed 2026-06-29 at title).
pub use er_telemetry_core::counters::PROFILE_TABLE_WAS_POPULATED;
pub static PROFILE_RENDERER_TEARDOWN_HOOK_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub use er_telemetry_core::counters::PROFILE_RENDERER_TEARDOWN_HOOK_INSTALLED;
/// Diagnostic + repair hook on the native profile-portrait builder (`PROFILE_RENDERER_REFRESH_RVA`
/// = `FUN_1409abcd0`). The builder walks all 10 `DAT_143d74960` entries and derefs
/// `table[slot]+0x754` with no null check for every slot whose profile record exists -- the
/// null-slot AV. Its table setup (`PROFILE_TABLE_BUILDER_RVA`) is called from exactly one
/// native site, the TitleTopDialog constructor (Ghidra xref), so our cloned in-world ProfileSelect
/// reopens run the builder against whatever the last teardown left; by the 3rd in-session open the
/// table is fully empty. The detour logs degraded tables, rebuilds a fully-empty one via the native
/// setup, and fail-soft skips the builder when a slot would still null-deref. `LAST` is the
/// per-episode latch (distinct valid/null mask + caller) so the degraded log does not fire per frame.
pub static PROFILE_SELECT_TABLE_DIAG_ORIG: AtomicUsize = AtomicUsize::new(HOOK_ORIGINAL_UNSET);
pub use er_telemetry_core::counters::PROFILE_SELECT_TABLE_DIAG_INSTALLED;
pub use er_telemetry_core::counters::PROFILE_SELECT_TABLE_DIAG_LAST;
/// All ten profile-renderer table slots (bit per slot 0..9): the fully-empty `null_mask` value that
/// triggers the in-world table rebuild.
pub const PROFILE_TABLE_ALL_SLOTS_MASK: u32 = (1 << TITLE_PROFILE_SLOT_COUNT) - 1;
/// Portrait hold: the autoload's load commit (`maybe_fire_tfc_continue`) waits at the main menu,
/// where the ProfileSelect render context is valid, until the portrait is captured
/// (`LOADING_BG_PORTRAIT_GX_KEPT`) or `PORTRAIT_HOLD_MAX_TICKS` ticks pass (~60/s, so ~4s).
pub use er_telemetry_core::counters::PORTRAIT_HOLD_WAIT_TICKS;
pub use er_telemetry_core::counters::PROFILE_RENDERER_SPARE_HITS;
/// Fail-soft skips of the native builder: after the repair a slot still held a null entry, so the
/// original would fault at `[entry+0x754]`. Exposed as `oracle_profileselect_table_guard_skips`.
pub use er_telemetry_core::counters::PROFILE_SELECT_TABLE_GUARD_SKIP_COUNT;
/// Distinct-state latch for the guard-skip log line (same keying idea as the diag latch).
pub use er_telemetry_core::counters::PROFILE_SELECT_TABLE_GUARD_SKIP_LAST;
/// In-world table repairs: the detour found the table fully empty and re-ran the native setup.
/// Exposed as `oracle_profileselect_table_repairs`.
pub use er_telemetry_core::counters::PROFILE_SELECT_TABLE_REPAIR_COUNT;
pub const PORTRAIT_HOLD_MAX_TICKS: usize = 240;
/// Profile-render refresh `FUN_1409abcd0`, no-arg: from GameDataMan's ProfileSummary, for each
/// enabled slot with a profile and `+0x754/+0x755 == 0`, equips ChrAsm, copies FaceData and kicks
/// the async model build. The Continue autoload never runs it for our slot (req754=0).
pub const PROFILE_RENDERER_REFRESH_RVA: usize = 0x9abcd0;
/// One-shot log latch so the semaphore's crash-log/debug line prints exactly once before the fault.
pub use er_telemetry_core::counters::PORTRAIT_RENDER_SEMAPHORE_LOGGED;
/// Fail-fast semaphore: our renderer must build the slot the game loaded (`GameMan.save_slot`/ac0).
/// Packed on a violation as `(loaded_slot<<16) | (render_target_slot<<8) | cond`; `cond` bit0 =
/// wrong slot, bit1 = null loaded-slot renderer while the table is live. 0 = never tripped. Exposed
/// as `oracle_portrait_render_semaphore`.
pub use er_telemetry_core::counters::PORTRAIT_RENDER_SEMAPHORE_STATE;
pub use er_telemetry_core::counters::PROFILE_REFRESH_KICKED;
/// Null-page address the semaphore writes to force a VEH-captured crash on diagnostic runs
/// (`crash_vectored_handler` logs, then CONTINUE_SEARCH terminates); `fault_addr=0xdead` marks it.
pub const PORTRAIT_RENDER_SEMAPHORE_FAULT_ADDR: usize = 0xDEAD;
/// Per-call tick counter for `force_profile_render_tick`, used to re-fire the model build on a timer.
pub use er_telemetry_core::counters::PROFILE_FORCE_TICK_COUNTER;
/// Ticks left in the post-Continue feed window, during which the mark+refresh feed runs every tick
/// to drive the new renderers' ResMan model build to completion (fed once, the build decays). Set
/// when we build our own table; decremented each force_profile_render_tick.
pub use er_telemetry_core::counters::PROFILE_LOADSCREEN_FEED_TICKS;
/// One-shot log latch for the immediate build kick (edge-triggered when the target slot's
/// fingerprint goes real while its +0x754 latch is still 0).
pub use er_telemetry_core::counters::PROFILE_REAL_SLOT_KICK_LOGGED;
/// Bitmask (bit per slot 0..9) of which profile-renderer slots have had their forced render dumped
/// to `portrait-capture-slot{N}.bin` -- so the all-slot diagnostic dumps each slot exactly once.
pub use er_telemetry_core::counters::PROFILE_SLOT_DUMP_MASK;
/// Length of the post-Continue feed window (ticks); the refresh is idempotent once the model is
/// built.
pub const PROFILE_LOADSCREEN_FEED_WINDOW_TICKS: usize = 1800;
/// Per-slot offscreen base-size table read by the `CSMenuProfModelRend` ctor (0x140bbfb20):
/// `width = *(u32*)(base+0x3b40868 + slot*0x20)`, `height = *(u32*)(...+0x4)` -> packed u64
/// `(height<<32)|width`. Static init `FUN_1400a7bb0` writes every slot `0x8000000080` (128x128; the
/// menu's x2 supersample makes 256x256). Entries still at the init value are patched before the
/// renderers are constructed (TitleTopDialog ctor); the readback reads desc.Width/Height.
pub const PROFILE_OFFSCREEN_SIZE_TABLE_RVA: usize = 0x3b40868;
pub const PROFILE_OFFSCREEN_SIZE_TABLE_STRIDE: usize = 0x20;
/// The value `FUN_1400a7bb0` writes (base 128x128 = `(128<<32)|128`); self-validate before patching.
pub const PROFILE_OFFSCREEN_SIZE_INIT: usize = 0x8000000080;
/// Height of the portrait offscreen render target, in pixels before the native supersample flag.
/// The width follows the display (see [`profile_offscreen_size_target`]); the stats font sizes
/// against this height (`stats_loading_text.rs`).
pub const PROFILE_OFFSCREEN_SIZE_HEIGHT: usize = 0x606;

/// Widest render requested, as a multiple of the height (x10): a guard against a nonsense
/// `GetSystemMetrics` pair. 32:9 is the widest display sold.
const PROFILE_OFFSCREEN_MAX_ASPECT: usize = 36;

/// The size-table value to write: `(height << 32) | width`, with the width from the display's aspect
/// so the render is the shape of the screen it is composited onto.
///
/// A square render on a 16:9 display either shows a long weapon's straight cut edge or, anchored to
/// that edge, throws the character off center. With the aspect matched, a silhouette that runs off
/// the render runs off the screen's own edge.
///
/// `CS::CSMenuProfModelRend::CSMenuProfModelRend` (1.16.2 dump; 2.7.2.0 `0x140bbfb20`) sets the
/// camera aspect at `+0xa24` to `(float)*(int *)(&DAT_143b40868 + row) / (float)*(int *)(&DAT_143b4086c + row)`,
/// so the low dword is width and the engine derives the aspect from the pair.
///
/// The display is read once, before the renderers are constructed; moving the game to another
/// monitor mid-load keeps this aspect, and the covering composite crops.
#[must_use]
pub fn profile_offscreen_size_target() -> usize {
    offscreen_size_for_display(display_size())
}

/// [`profile_offscreen_size_target`] with the display passed in, so the fallback is testable (the
/// tests run under Wine, where `GetSystemMetrics` answers with the real monitor).
#[must_use]
fn offscreen_size_for_display(display: Option<(usize, usize)>) -> usize {
    let height = PROFILE_OFFSCREEN_SIZE_HEIGHT;
    let width = match display {
        Some((w, h)) if w > 0 && h > 0 => {
            (height * w / h).clamp(height, height * PROFILE_OFFSCREEN_MAX_ASPECT / 10)
        }
        _ => height,
    };
    (height << 32) | width
}

/// The primary display's pixel size, or `None` where there is no display to ask.
#[cfg(windows)]
fn display_size() -> Option<(usize, usize)> {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    (w > 0 && h > 0).then_some((w as usize, h as usize))
}

/// Host stub: the host tests pin the arithmetic, not the display.
#[cfg(not(windows))]
fn display_size() -> Option<(usize, usize)> {
    None
}
/// Byte offset within a size-table row of the per-slot supersample-enable flag (read as
/// `size_struct[+0x8]` by `FUN_140bc09f0`); zero it to force x1.
pub const PROFILE_OFFSCREEN_SIZE_SUPERSAMPLE_FLAG_OFFSET: usize = 0x8;
/// Bitmask of save slots whose profile offscreen base-size table row has been patched to the target size.
pub use er_telemetry_core::counters::PROFILE_SIZE_PATCHED;
/// Renderer field holding the IBL env-map-region object (`param_1[0xec]`, allocated by
/// FUN_140b3b4c0, filled by the IBL build FUN_140b3b510). The build stores the env-region id into
/// `*envObj` only when the `GILM####_rem` env map is resident; otherwise it stays 0 and the head is
/// unlit. `**(renderer+0x760) != 0` is the residency oracle.
pub const PROFILE_RENDERER_ENV_REGION_OFFSET: usize = 0x760;

#[cfg(test)]
mod offscreen_size_tests {
    use super::{
        PROFILE_OFFSCREEN_MAX_ASPECT, PROFILE_OFFSCREEN_SIZE_HEIGHT, offscreen_size_for_display,
        profile_offscreen_size_target,
    };

    /// Low dword width, high dword height, as `CSMenuProfModelRend`'s ctor reads them.
    #[test]
    fn the_low_dword_is_width_and_the_high_dword_is_height() {
        let target = profile_offscreen_size_target();
        assert_eq!(
            (target >> 32) & 0xffff_ffff,
            PROFILE_OFFSCREEN_SIZE_HEIGHT,
            "the height is the constant half"
        );
        assert!(target & 0xffff_ffff >= PROFILE_OFFSCREEN_SIZE_HEIGHT);
    }

    /// With no display to ask, the render is square. Passes `None` because under Wine the real
    /// `display_size` answers.
    #[test]
    fn with_no_display_it_falls_back_to_the_square_it_replaced() {
        let square = (PROFILE_OFFSCREEN_SIZE_HEIGHT << 32) | PROFILE_OFFSCREEN_SIZE_HEIGHT;
        assert_eq!(offscreen_size_for_display(None), square);
        // A zero axis is the same case and must not divide by it.
        assert_eq!(offscreen_size_for_display(Some((0, 0))), square);
        assert_eq!(offscreen_size_for_display(Some((1920, 0))), square);
    }

    /// A landscape display widens the render, and only up to the aspect cap.
    #[test]
    fn a_display_widens_the_render_and_the_cap_bounds_it() {
        let h = PROFILE_OFFSCREEN_SIZE_HEIGHT;
        assert_eq!(
            offscreen_size_for_display(Some((1920, 1080))) & 0xffff_ffff,
            h * 16 / 9
        );
        // Portrait display: never narrower than the square, because the composite covers.
        assert_eq!(
            offscreen_size_for_display(Some((1080, 1920))) & 0xffff_ffff,
            h
        );
        assert_eq!(
            offscreen_size_for_display(Some((10_000, 1000))) & 0xffff_ffff,
            h * PROFILE_OFFSCREEN_MAX_ASPECT / 10
        );
    }
}
