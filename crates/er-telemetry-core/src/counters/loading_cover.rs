//! The product's loading cover: how it arms and draws, how it lets go, and the vanilla
//! loading screen it is measured against.
//!
//! The `BOOT_VIEW_*` half is the cover's own lifecycle -- the window it is armed for, the
//! D3D12 objects it draws through, its one-way release fade, the release latches that
//! decide when letting go is safe, and the absolute backstop that ends a cover nothing
//! else released. The `NATIVE_LS_*` half is the counter-measurement: a Present frame on
//! which the game's own `CS::LoadingScreen` was live and the cover did not draw is the
//! frame a user sees vanilla, and each one is attributed to the `NATIVE_LS_GATE_*` code
//! for whatever blocked the composite.
//!
//! Re-exported from `er_telemetry_core::counters` with a glob.

use std::sync::atomic::{AtomicU64, AtomicUsize};

pub static BOOT_VIEW_DRAW_STATE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_STOPPED: AtomicUsize = AtomicUsize::new(0);
/// Why the boot-view cover last stopped (Phase 1; 0 = armed/none,
/// 1 = release-fade after render-release, 2 = FPS bail, 3 = release-fade after can-move world proof).
/// Values are the `BOOT_VIEW_STOP_REASON_*` consts in boot_progress.rs. Reset to 0 on every rearm.
pub static BOOT_VIEW_STOP_REASON: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms when the current cover window was (re)armed (0 = initial boot window).
pub static BOOT_VIEW_WINDOW_ARM_MS: AtomicUsize = AtomicUsize::new(0);
/// Rearm -> stop duration (ms) of the last completed cover window (oracle_boot_view_cover_window_ms).
pub static BOOT_VIEW_COVER_WINDOW_MS_LAST: AtomicUsize = AtomicUsize::new(0);
/// `LOADING_BG_PORTRAIT_RGBA_VERSION` snapshotted at the FPS-bail stop; a later version bump while the
/// native loading screen is still active is the Phase-2 resume trigger.
pub static BOOT_VIEW_FPS_BAIL_PUBLISH_VERSION: AtomicUsize = AtomicUsize::new(0);
/// `BOOT_VIEW_OWN_MENU_LOAD_ACTIVE` slot key at the FPS-bail stop (the bail clears the live one; the
/// resume restores it so the own-menu stop semantics survive the resume).
pub static BOOT_VIEW_FPS_BAIL_SLOT_KEY: AtomicUsize = AtomicUsize::new(0);
/// Once-per-epoch resume latch: 1 after a publish-triggered FPS-bail resume in the current cover
/// window; also suppresses the permille re-bail for the rest of the window (the 20s composite cap
/// stays armed as the FPS backstop). Reset on every rearm.
pub static BOOT_VIEW_FPS_BAIL_RESUMED: AtomicUsize = AtomicUsize::new(0);
/// Cumulative count of publish-triggered FPS-bail resumes (oracle_boot_view_fps_bail_resumes).
pub static BOOT_VIEW_FPS_BAIL_RESUMES: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_OWN_MENU_LOAD_ACTIVE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_LOADSCREEN_TABLE_BASELINE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_DRAW_HITS: AtomicUsize = AtomicUsize::new(0);
/// `BOOT_VIEW_DRAW_HITS` as it stood when the cover window was last armed.
///
/// `BOOT_VIEW_DRAW_HITS` is process-cumulative (`boot_view_reset_cover_window` does not clear it);
/// subtracting this baseline answers "has this cover epoch drawn anything", which
/// `title_visual_suppression_active` needs so a rearmed cover that never composites cannot
/// force-hide the title.
pub static BOOT_VIEW_DRAW_HITS_ARM_BASELINE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_LAST_PERMILLE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_DECISION_LOG_MS: AtomicU64 = AtomicU64::new(0);
pub static BOOT_VIEW_MONO_EPOCH: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static BOOT_VIEW_MONO_ORD: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_MONO_LABEL_PTR: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_MONO_LABEL_LEN: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_REACHED_MASK: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_MILESTONE_IDX: AtomicUsize = AtomicUsize::new(0);
/// Load epoch identity. One epoch = one arm-to-teardown lifetime of the bar.
/// `SEQ` increments on every epoch reset and is the key every per-epoch high-water latch is stamped
/// with, so a new epoch invalidates them all at once. Not the fresh-deser counter, which bumps only
/// at the reload's deserialize, too late to bound the epoch.
pub static BOOT_VIEW_EPOCH_SEQ: AtomicUsize = AtomicUsize::new(0);
/// Which phase sequence this epoch publishes: 0 = process boot, 1 = character reload.
pub static BOOT_VIEW_EPOCH_KIND: AtomicUsize = AtomicUsize::new(0);
/// Per-epoch baselines for counters that are sticky for the whole process. A reload epoch must
/// assert its phases from what happened since the rearm, never from `!= 0` on a counter a previous
/// load already moved.
pub static BOOT_VIEW_CONTINUE_ALLOW_BASELINE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_TFC_CONTINUE_BASELINE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_PORTRAIT_SPARED_BASELINE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_FRESH_DESER_BASELINE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_LAST_LABEL_HASH: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_ALLOCATOR: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_LIST: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_FENCE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_QUEUE: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_UPLOAD: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_UPLOAD_SIZE: AtomicU64 = AtomicU64::new(0);
pub static BOOT_VIEW_RTV_HEAP: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_DRAW_BUSY: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_SELF_PRESENTS: AtomicUsize = AtomicUsize::new(0);
// Full-backbuffer black clears before copying the boot bar. `_PRESENT_` is the important product
// oracle: after the self-present pump yields to the game's render loop, every boot-view Present frame
// must still cover the rest of the game instead of leaving whatever Elden Ring rendered under/around
// the loading bar.
pub static BOOT_VIEW_SELF_FULL_CLEAR_HITS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_PRESENT_FULL_CLEAR_HITS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_PRESENT_COVER_FAILURES: AtomicUsize = AtomicUsize::new(0);
// Nonzero means the cover stopped before a world/playable handoff. Native loading becoming visible is
// not enough; the product owns the full backbuffer until the game can safely show.
pub static BOOT_VIEW_PRE_WORLD_STOP_FAILURES: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_SWAPCHAIN_FOUND_MS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_PUMP_STOP_REASON: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_PUMP_STOP_MS: AtomicU64 = AtomicU64::new(0);
pub static BOOT_VIEW_STRIP_W: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_STRIP_H: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_DRAWN_PERMILLE: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static BOOT_VIEW_DRAWN_IDX: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static BOOT_VIEW_DRAWN_BG_ACTIVE: AtomicUsize = AtomicUsize::new(usize::MAX);
pub static BOOT_VIEW_HANDOFF_SEEN_MS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_FADE_START_MS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_FADE_COMPLETE_MS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_FADE_HITS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_FADE_LAST_ALPHA: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_FADE_FAILURES: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_NATIVE_GFX_FADE_HOLD_HITS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_NATIVE_GFX_FADE_HOLD_COMPLETE_MS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_STOP_NATIVE_HITS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_HANDOFF_NATIVE_HITS_BASELINE: AtomicUsize = AtomicUsize::new(0);

// One-way release fade. `native_gfx_hold_pending` in `composite_boot_progress_inner` is recomputed
// every frame from two recency predicates (the loading screen's Scaleform fade-out stamped in the
// last 600 ms; `CS::LoadingScreen::Update` ticked in the last 900 ms). It is a start gate for the
// release fade: re-asserted mid-fade, it would fall through to the opaque cover path, which
// rasterizes with `draw_portrait: true` and puts the portrait back at full alpha.
/// `LOADING_SCREEN_UPDATE_HITS` snapshotted the frame the release fade started. Only the
/// `CS::LoadingScreen::Update` detour writes that counter, so a mid-fade hold is backed by the game's
/// own loading screen if and only if the count moved past this snapshot. Per cover window.
pub static BOOT_VIEW_FADE_START_LS_UPDATE_HITS: AtomicUsize = AtomicUsize::new(0);
/// Frames the opaque cover path drew while this process's release fade was running and not yet
/// complete (10 in run br-20260822-184123-fa3d, where every `BOOT_VIEW_STOPPED`-gated detector read
/// 0). Expected 0. Session-cumulative, never cleared at a rearm.
pub static BOOT_VIEW_NONFADE_DRAW_DURING_FADE: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms of the first such frame (0 = never). Subtract `oracle_boot_view_fade_start_ms`
/// and the answer is how far into the fade the cover went opaque again.
pub static BOOT_VIEW_NONFADE_DRAW_DURING_FADE_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
/// Frames on which the start-gate predicate (`fadeout_pending || update_quiet_pending`) was true
/// while the release fade was already running, whether or not the hold was honored.
/// Session-cumulative.
pub static BOOT_VIEW_FADE_HOLD_REASSERTS: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms of the first re-assert (0 = none).
pub static BOOT_VIEW_FADE_HOLD_REASSERTS_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
/// Re-asserts refused: no `CS::LoadingScreen::Update` tick past
/// `BOOT_VIEW_FADE_START_LS_UPDATE_HITS` backed them, so the fade carried on.
pub static BOOT_VIEW_FADE_HOLD_REFUSED: AtomicUsize = AtomicUsize::new(0);
/// Re-asserts honored: the game's own loading screen ticked again mid-fade, so the fade paused at
/// its current alpha rather than completing over live loading art.
pub static BOOT_VIEW_FADE_HOLD_HONORED: AtomicUsize = AtomicUsize::new(0);
/// Total ms this cover window's release fade spent paused by honored holds. The fade clock
/// subtracts it, so the visible fade is always the full `BOOT_VIEW_RELEASE_FADE_MS` of ramp however
/// often it was interrupted. Uncapped; the cap is applied where it is used.
pub static BOOT_VIEW_FADE_HELD_MS: AtomicUsize = AtomicUsize::new(0);
/// Pause accumulator state, not an answer: the boot-view ms of the previous paused frame, or 0 when
/// the last frame was not paused. Differencing it is what turns per-frame pauses into `_HELD_MS`.
pub static BOOT_VIEW_FADE_HOLD_TICK_MS: AtomicUsize = AtomicUsize::new(0);
/// Consecutive re-asserting frames right now; 0 on any fade frame with no re-assert. Only the
/// frame that takes it from 0 to 1 logs, so one Escape press produces one line instead of the ~36
/// a 600 ms recency window would otherwise emit from inside Present.
pub static BOOT_VIEW_FADE_HOLD_REASSERT_RUN: AtomicUsize = AtomicUsize::new(0);
// Loud gap oracle: nonzero means the boot cover stopped from the bail clock before
// the native loading screen produced enough update ticks to be visibly lit.
pub static BOOT_VIEW_DARK_GAP_FAILURES: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_DARK_GAP_LAST_HELD_MS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_DARK_GAP_LAST_NATIVE_HITS: AtomicUsize = AtomicUsize::new(0);
// Handoff stamps made from telemetry/update context because the draw path may already be yielded or
// skipped on the exact frame the native loading screen first appears.
pub static BOOT_VIEW_TELEMETRY_HANDOFF_STAMPS: AtomicUsize = AtomicUsize::new(0);
pub static BOOT_VIEW_IDX_CHANGED_MS: AtomicU64 = AtomicU64::new(0);
// Native loading-screen exposure: a Present frame on which the game's own CS::LoadingScreen is live
// but our cover did not draw over the backbuffer, the frame the user sees vanilla. Counted in the
// Present detour, attributed to the gate that blocked the composite (`NATIVE_LS_GATE_*`).
/// Present frames with the native loading screen live and our cover not drawn. Includes screens the
/// product does not cover (fast travel, death, area transition); the defect count is
/// [`NATIVE_LS_EXPOSURE_OWNED_FRAMES`] (see [`cover_owns_current_loading_screen`]).
pub static NATIVE_LS_EXPOSURE_FRAMES: AtomicUsize = AtomicUsize::new(0);
/// Present frames with the native loading screen live and our cover drawn (the healthy case).
pub static NATIVE_LS_COVERED_FRAMES: AtomicUsize = AtomicUsize::new(0);
/// Consecutive exposure frames right now; resets on any covered frame.
pub static NATIVE_LS_EXPOSURE_CUR_RUN: AtomicUsize = AtomicUsize::new(0);
/// Longest consecutive exposure run this session. 1 == the user's "about one frame" flash.
pub static NATIVE_LS_EXPOSURE_MAX_RUN: AtomicUsize = AtomicUsize::new(0);
pub static NATIVE_LS_EXPOSURE_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
pub static NATIVE_LS_EXPOSURE_LAST_MS: AtomicUsize = AtomicUsize::new(0);
/// `NATIVE_LS_GATE_*` code for the most recent exposure frame.
pub static NATIVE_LS_EXPOSURE_LAST_GATE: AtomicUsize = AtomicUsize::new(0);
/// `BOOT_VIEW_STOP_REASON` sampled at the most recent exposure frame.
pub static NATIVE_LS_EXPOSURE_LAST_STOP_REASON: AtomicUsize = AtomicUsize::new(0);
/// Per-gate exposure tallies, indexed by the `NATIVE_LS_GATE_*` codes.
pub static NATIVE_LS_EXPOSURE_BY_GATE: [AtomicUsize; NATIVE_LS_GATE_COUNT] =
    [const { AtomicUsize::new(0) }; NATIVE_LS_GATE_COUNT];

// Cover-after-release semaphores, watching the window after the cover released (where
// `native_ls_exposure_record`, which early-returns unless `CS::LoadingScreen` ticked within 250 ms,
// sees nothing). Two questions, kept apart:
//   1. Did our compositor draw after it latched stopped?  -> `BOOT_VIEW_DRAW_AFTER_STOP*`.
//      Expected 0 forever.
//   2. Was the game's own cover plate up, and was its loading screen still working?
//      -> `COVER_PLATE_*_AFTER_RELEASE` / `NATIVE_LS_ACTIVITY_AFTER_RELEASE_*`.
/// Frames on which the boot-view compositor incremented a draw/fade counter while
/// `BOOT_VIEW_STOPPED` was already set. Per cover window (cleared at every rearm). Nonzero means our
/// own compositor drew after release.
pub static BOOT_VIEW_DRAW_AFTER_STOP: AtomicUsize = AtomicUsize::new(0);
/// Session-cumulative twin of `BOOT_VIEW_DRAW_AFTER_STOP`, never cleared (a rearm zeroes the
/// per-window one).
pub static BOOT_VIEW_DRAW_AFTER_STOP_TOTAL: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms of the first post-stop draw in the current cover window (0 = none).
pub static BOOT_VIEW_DRAW_AFTER_STOP_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms at which the current cover window latched `BOOT_VIEW_STOPPED` (0 = armed).
///
/// Not `BOOT_VIEW_FADE_COMPLETE_MS`, which the FPS-bail exit never sets. Written at both stop
/// sites, cleared at rearm and by the FPS-bail resume.
pub static BOOT_VIEW_STOP_MS: AtomicUsize = AtomicUsize::new(0);
/// `LOADING_SCREEN_UPDATE_HITS` snapshotted at the stop, so post-release native ticks are a delta.
pub static BOOT_VIEW_STOP_LS_UPDATE_BASELINE: AtomicUsize = AtomicUsize::new(0);
/// `SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT` snapshotted at the stop, so a world load started
/// after the cover let go is a delta. Read by [`cover_owns_current_loading_screen`].
pub static BOOT_VIEW_STOP_LOAD_WITNESS: AtomicUsize = AtomicUsize::new(0);
/// `LOADING_SCREEN_GFX_FADEOUT_HITS` snapshotted at the stop, for the same reason.
pub static BOOT_VIEW_STOP_LS_FADEOUT_BASELINE: AtomicUsize = AtomicUsize::new(0);
/// Present frames the post-release watch actually sampled. 0 means the watch never opened, which
/// is not the same answer as "sampled and saw nothing" -- without it every zero below is ambiguous.
pub static COVER_PLATE_AFTER_RELEASE_SAMPLES: AtomicUsize = AtomicUsize::new(0);
/// Sampled frames where the game's own `CSFakeLoadingScreenImp` cover plate read visible after our
/// cover had already released: whether a reappearing surface was the game's plate, on a frame
/// that reached Present.
pub static COVER_PLATE_VISIBLE_AFTER_RELEASE: AtomicUsize = AtomicUsize::new(0);
pub static COVER_PLATE_VISIBLE_AFTER_RELEASE_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
pub static COVER_PLATE_VISIBLE_AFTER_RELEASE_LAST_MS: AtomicUsize = AtomicUsize::new(0);
/// Consecutive visible-plate frames right now; resets on any sampled frame with the plate down.
pub static COVER_PLATE_VISIBLE_AFTER_RELEASE_CUR_RUN: AtomicUsize = AtomicUsize::new(0);
/// Longest consecutive visible-plate run since release. A brief reappearance is a short run; a
/// plate that simply never went down is one run as long as the watch.
pub static COVER_PLATE_VISIBLE_AFTER_RELEASE_MAX_RUN: AtomicUsize = AtomicUsize::new(0);
/// Largest `LOADING_SCREEN_UPDATE_HITS` delta observed past the stop baseline: the game's own
/// loading screen still ticking after our cover let go.
pub static NATIVE_LS_ACTIVITY_AFTER_RELEASE_UPDATES: AtomicUsize = AtomicUsize::new(0);
/// Same for `LOADING_SCREEN_GFX_FADEOUT_HITS` (Scaleform fade-out stamps past the stop).
pub static NATIVE_LS_ACTIVITY_AFTER_RELEASE_FADEOUTS: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms the first post-release native activity was observed (0 = none).
pub static NATIVE_LS_ACTIVITY_AFTER_RELEASE_FIRST_MS: AtomicUsize = AtomicUsize::new(0);

// In-game menu open stamp, so a cover plate reappearing at ms X can be tied to the Escape press.
//
// The signal is the game's own `02_000_IngameTop` `MenuWindowJob` running (the in-world
// pause/System menu Escape opens), seen by the product `MenuWindowJob::Run` detour (the PAB one at
// 0x7ae4f0) that maintains `SYSTEM_QUIT_INGAME_TOP_WINDOW`. The job runs once per frame while that
// menu is up and not otherwise, so a tick after a gap is the open. From a 2026-08-22 session log
// (`er-quickload-autoload-debug.log`): no such line for the first 39.9 s, a first at `[+39905ms]`
// with `prev=0x0`, then one every ~20-60 ms while the menu was open.
//
// The gap threshold (`IN_GAME_MENU_TICK_GAP_MS`) merges two sessions closer than it, and a job that
// pauses while a submenu owns the screen reads Back as a second open; both errors land in `_EDGES`.
/// Boot-view-epoch ms of the most recent `02_000_IngameTop` `MenuWindowJob::Run` tick (0 = never):
/// the edge detector's state, compared against the next tick.
pub static IN_GAME_MENU_RUN_LAST_MS: AtomicUsize = AtomicUsize::new(0);
/// Times the in-game menu was observed opening (a tick more than `IN_GAME_MENU_TICK_GAP_MS` after
/// the previous one, or the first ever). Session-cumulative.
pub static IN_GAME_MENU_OPEN_EDGES: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms of the most recent open edge (0 = the menu never opened this session).
pub static IN_GAME_MENU_OPEN_LAST_MS: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms of the first open edge that landed while `BOOT_VIEW_STOPPED` was set -- i.e.
/// the first time the user opened the menu after a cover released.
/// `COVER_PLATE_VISIBLE_AFTER_RELEASE_FIRST_MS` minus this is the press-to-reappearance interval.
/// 0 = no such open. Process-lifetime, like that latch, so both describe the first occurrence.
pub static IN_GAME_MENU_OPEN_FIRST_MS_AFTER_COVER_STOP: AtomicUsize = AtomicUsize::new(0);
/// How many of the session's earliest open edges are stamped individually (the loads that matter
/// come a handful of menu sessions into a run).
pub const IN_GAME_MENU_OPEN_MS_FIRST_N_LEN: usize = 8;
/// Boot-view-epoch ms of the first open edge of the session, whenever it happened (0 = never). A
/// press during the release fade, before `BOOT_VIEW_STOPPED` latches, misses the after-stop latch
/// (run br-20260822-184123-fa3d).
pub static IN_GAME_MENU_OPEN_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
/// The first `IN_GAME_MENU_OPEN_MS_FIRST_N_LEN` open edges, in order, each at its own index.
///
/// Edges past the end are counted by `IN_GAME_MENU_OPEN_EDGES` and stamped by `_LAST_MS`. Zero at an
/// index below `_EDGES` means that edge fired before the boot-view clock was anchored.
pub static IN_GAME_MENU_OPEN_MS_FIRST_N: [AtomicUsize; IN_GAME_MENU_OPEN_MS_FIRST_N_LEN] =
    [const { AtomicUsize::new(0) }; IN_GAME_MENU_OPEN_MS_FIRST_N_LEN];

// The two clocks. The DLL debug log's `[+Nms]` prefix counts from `PROCESS_LOG_EPOCH` (the first log
// line, near DLL_PROCESS_ATTACH); telemetry `*_ms` fields count from `BOOT_VIEW_EPOCH` (the first
// `boot_view_epoch_ms()` call, seconds later). The gap is constant per process (2840-2841 ms by
// hand-pairing on 2026-08-22).
/// `log_ms - telemetry_ms`: add to a telemetry `*_ms` to get its `[+Nms]` log prefix. Measured once,
/// both clocks read back to back. 0 = not measured yet (the boot-view clock had not started).
pub static LOG_EPOCH_OFFSET_MS: AtomicUsize = AtomicUsize::new(0);
/// One-shot latch for the clock-map log line, so it is stated once per process and not per frame.
pub static LOG_EPOCH_OFFSET_LOGGED: AtomicUsize = AtomicUsize::new(0);

// Cover release latches. The release needs the player render-ready and the native loading screen
// finishing, which do not happen at the same instant (render-ready at +27491ms, native close much
// later), so each is latched per cover window; both latched = release. Cleared by
// `boot_view_reset_cover_window`.
/// Set once the local player has been observed render-enabled during this cover window.
pub static BOOT_VIEW_RELEASE_RENDER_READY_SEEN: AtomicUsize = AtomicUsize::new(0);
/// Set once the native loading screen has been observed closing/complete during this cover window.
pub static BOOT_VIEW_RELEASE_NATIVE_DONE_SEEN: AtomicUsize = AtomicUsize::new(0);
/// Epoch ms at which both latches were first satisfied (the real handoff instant); 0 = not yet.
pub static BOOT_VIEW_RELEASE_READY_MS: AtomicUsize = AtomicUsize::new(0);
/// Cover windows released by the real end condition rather than by a bail. The product-health
/// counter: on a healthy session this should equal the number of character loads (boot + N
/// switches) -- Not the number of native loading screens, of which a switch shows two.
pub static BOOT_VIEW_SEMANTIC_RELEASES: AtomicUsize = AtomicUsize::new(0);

// Portrait reject attribution. A refusal before the window's first clean publish is warm-up (run
// slot-portrait-proof-20260731-130803: 2 of 1542 refused, at capture version 1, all 1540 publishes
// clean); a refusal after it means the pipeline started emitting blanks mid-window.
/// Capture version stamped at the most recent rejected publish. Compared against a window's publish
/// baseline to place the reject before or after that window's first clean publish.
pub static LS_PORTRAIT_REJECT_LAST_VERSION: AtomicUsize = AtomicUsize::new(0);
/// Neutral percentage of the most recent rejected frame. `LS_PORTRAIT_LAST_NEUTRAL_PCT` is
/// overwritten by every capture, so the value that actually caused the refusal was being lost.
pub static LS_PORTRAIT_REJECT_LAST_NEUTRAL_PCT: AtomicUsize = AtomicUsize::new(0);
/// `LOADING_BG_PORTRAIT_RGBA_VERSION` (process-cumulative) snapshotted when the current portrait
/// window opened: the baseline for "has anything published yet".
pub static LS_PORTRAIT_REJECT_PUBLISH_BASELINE: AtomicUsize = AtomicUsize::new(0);
/// Rejects that occurred before this window published a clean frame (pipeline warm-up).
pub static LS_PORTRAIT_REJECTS_BEFORE_WINDOW_PUBLISH: AtomicUsize = AtomicUsize::new(0);
/// Rejects that occurred after this window published cleanly -- the signal worth failing a proof
/// on: the pipeline began emitting blanks mid-window.
pub static LS_PORTRAIT_REJECTS_AFTER_WINDOW_PUBLISH: AtomicUsize = AtomicUsize::new(0);

// Character-load release gate. A profile switch presents two native loading
// screens: the return-to-title teardown, then the character load after continue_confirm. Both
// satisfy "player render-ready + native screen finishing", so the cover released on the first and
// left the character load bare. These hold the release until this switch's character load has
// actually begun, identified by the fresh-deser count advancing past its value at arm time.
/// `SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT` snapshotted when the cover armed for a switch.
pub static BOOT_VIEW_RELEASE_CONFIRM_BASELINE: AtomicUsize = AtomicUsize::new(0);
/// 1 while the current cover window must wait for a character load (set at an own-menu switch arm,
/// cleared for boot, whose single load has no teardown screen in front of it).
pub static BOOT_VIEW_RELEASE_REQUIRE_CONFIRM: AtomicUsize = AtomicUsize::new(0);
/// Times the gate held a release that would otherwise have fired on the teardown screen. Proves the
/// gate engaged; 0 on a chain with switches means it is not doing anything.
pub static BOOT_VIEW_RELEASE_HELD_FOR_CONFIRM: AtomicUsize = AtomicUsize::new(0);
/// Releases that still landed before their switch's character load began. Must stay 0.
pub static BOOT_VIEW_RELEASE_BEFORE_CONFIRM: AtomicUsize = AtomicUsize::new(0);

// Absolute cover backstop: the last-resort release for a cover whose exits both depend on a
// game-image detour that failed to install (2026-08-30: 7+ minutes of cover over live gameplay; see
// `boot_view_absolute_backstop`). Every one is a defect report: `BOOT_VIEW_BACKSTOP_RELEASES` must
// stay 0, and `_TRIGGER` says which arm fired. Not cleared by `boot_view_reset_cover_window`.
/// Cover windows released by the absolute backstop rather than by any healthy exit. Must stay 0.
pub static BOOT_VIEW_BACKSTOP_RELEASES: AtomicUsize = AtomicUsize::new(0);
/// Boot-view epoch ms at which the backstop first tripped in this process; 0 = never.
pub static BOOT_VIEW_BACKSTOP_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
/// Which arm tripped most recently: 0 = never, 1 = world demonstrably live under an opaque cover,
/// 2 = wall-clock cover lifetime exceeded (see `BOOT_VIEW_BACKSTOP_TRIGGER_*`).
pub static BOOT_VIEW_BACKSTOP_TRIGGER: AtomicUsize = AtomicUsize::new(0);

/// The cover drew this frame -- not an exposure.
pub const NATIVE_LS_GATE_DREW: usize = 0;
/// `portrait_overlay_enabled()` was false, so the composite was never attempted.
pub const NATIVE_LS_GATE_OVERLAY_DISABLED: usize = 1;
/// The in-world epoch fast-path skip fired (world clock live for the current load epoch).
pub const NATIVE_LS_GATE_EPOCH_WORLD_LIVE: usize = 2;
/// The native-Windows pre-loading-screen composite suppression fired.
pub const NATIVE_LS_GATE_NATIVE_SUPPRESSED: usize = 3;
/// The composite ran but drew nothing (internally gated: `BOOT_VIEW_STOPPED` / draw-state).
pub const NATIVE_LS_GATE_COVER_STOPPED: usize = 4;
/// The composite drew nothing because the product does not cover this loading screen -- see
/// [`cover_owns_current_loading_screen`]. Expected, not a defect: the cover is a boot/character-load
/// surface, and a fast travel, a death respawn or an area transition is the game's own screen.
pub const NATIVE_LS_GATE_UNOWNED_LOAD: usize = 5;
pub const NATIVE_LS_GATE_COUNT: usize = 6;

/// Present frames the cover should have covered and did not: [`NATIVE_LS_EXPOSURE_FRAMES`] minus
/// the [`NATIVE_LS_GATE_UNOWNED_LOAD`] frames. This is the number an acceptance gate reads.
pub static NATIVE_LS_EXPOSURE_OWNED_FRAMES: AtomicUsize = AtomicUsize::new(0);
/// Boot-view epoch ms of the first owned exposure frame (0 = none).
pub static NATIVE_LS_EXPOSURE_OWNED_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
