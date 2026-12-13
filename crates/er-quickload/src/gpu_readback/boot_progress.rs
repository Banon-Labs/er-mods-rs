use super::*;
// Boot-progress view: our own pre-Continue cover, drawn from the first presented frame.
//
// With splash/logo/title suppressed, every frame between the first `Present` (~+3.5s after attach)
// and the post-Continue loading window (~+15.5s) is black. The Present-hook VMT swap is installed
// before the first present (task tick ~+3.0s), so this module draws from Present hit #1: a hairline
// bar plus a milestone label (5x7 embedded font, no game-derived assets), driven by our own
// latched RAM semaphores:
//
//   Boot     -- drawing at all (present hook + swapchain live)
//   game     -- `game_man_ptr_or_null() != 0` (GameMan constructed)
//   offline  -- `FORCE_OFFLINE_BYTES_CLEARED` (GameMan online bytes cleared, ~+8.5s)
//   title    -- `TITLE_FADEIN_SKIP_FIRED` (zero-input FadeIn->Loop transition)
//   menu     -- `PRODUCT_CORE_LAST_MENU_OPENED_LATCH` (title menu natural-open latch)
//   continue -- `SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT` / `TFC_CONTINUE_FIRED`
//               (the visible save load tick marks the save-data pause immediately after this)
//   loading  -- forced Continue/native CS::LoadingScreen update -> HANDOFF. Early profile/keyed
//               semaphores only keep the cover drawing; they do not start the bail clock.
//
// Reached milestones latch into a monotonic bitmask (a latch that later reads 0 cannot walk the bar
// backwards); the fill within a milestone comes from that phase's substep semaphores, never from a
// clock. A phase whose substeps stop advancing holds, so a frozen bar means frozen work. The draw is
// one submit on our own queue (present->COPY_DEST, CopyTextureRegion upload->strip rect, transition
// back, CPU fence wait); no readback, since the pre-Continue frames are black and the rect is ours.
//
// Split by owner (roadmap R5): this file keeps the product epoch/arming adapter -- the counter
// re-exports, the load-epoch baselines and the rearm/reset entry points. The phase walk, its
// substep labels and the strip geometry/text raster live in `loading_bar`; the cover-release
// policy, backstop, release fade, background cache and the composite live in `boot_cover`.

mod boot_cover;
mod loading_bar;
pub(crate) use boot_cover::*;
pub(crate) use loading_bar::*;

/// Cover-window measurability + FPS-bail resume state: why the
/// cover last stopped, when the window armed, the last window's arm->stop duration, and the
/// publish-version/slot-key snapshots + once-per-epoch latch behind the publish-triggered resume.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_COVER_WINDOW_MS_LAST;
/// Last process-ms the per-frame boot-view stop decision was logged (rate-limits that log to ~1/s).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DECISION_LOG_MS;
/// Per-frame composite counter (RAM semaphore: the boot view is actually reaching the backbuffer).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DRAW_HITS;
/// Draw-state machine: 0 = uninit, 1 = ready, 2 = failed (give up; never retry).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DRAW_STATE;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FPS_BAIL_PUBLISH_VERSION;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FPS_BAIL_RESUMED;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FPS_BAIL_RESUMES;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FPS_BAIL_SLOT_KEY;
/// Last displayed progress in permille (monotonic; includes the inter-milestone creep).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_LAST_PERMILLE;
/// Baseline `PROFILE_LOADSCREEN_TABLE_BUILDS` when the own-menu switch rearmed the boot view; a later
/// increment is this switch's loading-window handoff. Default 0 preserves first-start behavior.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_LOADSCREEN_TABLE_BASELINE;
/// Monotonic-display clamp for the (phase idx, substep) label numbers: within one load epoch they
/// only advance. Ordinal = idx*ORD_SCALE + sub. The held label is a `&'static str` from const
/// tables, so its ptr/len stay valid. Reset per load epoch.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_MONO_EPOCH;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_MONO_LABEL_LEN;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_MONO_LABEL_PTR;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_MONO_ORD;
/// Nonzero while the System->Quit custom ProfileSelect flow is switching to a picked slot. Value is
/// selected_slot + 1 so slot 0 is representable. This reopens the boot bar after the first world load.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_OWN_MENU_LOAD_ACTIVE;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_STOP_REASON;
/// One-shot stop latch: the loading window / world took over; reset only for a deliberate own-menu
/// character switch so the same custom progress bar can cover the return-title/autoload black gap.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_STOPPED;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_WINDOW_ARM_MS;
/// `BOOT_VIEW_STOP_REASON` values (0 = armed/none).
pub(crate) const BOOT_VIEW_STOP_REASON_RELEASE_FADE: usize = 1;
pub(crate) const BOOT_VIEW_STOP_REASON_FPS_BAIL: usize = 2;
pub(crate) const BOOT_VIEW_STOP_REASON_WORLD_HANDOFF: usize = 3;
/// The absolute backstop ended the window. Reasons 1-3 are the cover working; this one is the
/// cover having failed and being torn down by force. Kept distinct so no reader can file a
/// backstop release as a healthy one -- see [`boot_cover::boot_view_absolute_backstop`].
pub(crate) const BOOT_VIEW_STOP_REASON_ABSOLUTE_BACKSTOP: usize = 4;
const BOOT_VIEW_MONO_ORD_SCALE: usize = 1000;
/// Load-epoch identity + the per-epoch baselines for process-sticky counters.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_CONTINUE_ALLOW_BASELINE;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_EPOCH_KIND;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_EPOCH_SEQ;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FRESH_DESER_BASELINE;
/// Hash of the last composed visible loading label logged to the runtime debug log.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_LAST_LABEL_HASH;
/// Highest reached milestone index (drives the label).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_MILESTONE_IDX;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_PORTRAIT_SPARED_BASELINE;
/// Monotonic bitmask of reached milestones (bit i = milestone i seen reached at least once).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_REACHED_MASK;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_TFC_CONTINUE_BASELINE;
/// `BOOT_VIEW_EPOCH_KIND` values.
const BOOT_VIEW_EPOCH_KIND_RELOAD: usize = 1;
use crate::constants::BOOT_VIEW_EPOCH_COMPOSITE_CAP_MS as COMPOSITE_CAP;
use er_loading_portrait_core::native_loading_progress as np;

/// LOADING_SCREEN_UPDATE_HITS baseline latched at handoff detection: the counter is cumulative
/// across loads, so an own-menu second load must measure only its loading screen's ticks.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DARK_GAP_FAILURES;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DARK_GAP_LAST_HELD_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DARK_GAP_LAST_NATIVE_HITS;
/// Draw mutual-exclusion latch: the self-present pump thread and the game's render thread (Present
/// detour) share the command allocator/list; whoever loses the swap skips its frame.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DRAW_BUSY;
/// 1 when the last rasterized upload included the optional cached screenshot background.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DRAWN_BG_ACTIVE;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DRAWN_IDX;
/// Last (permille, idx) actually rasterized into the upload buffer (skip the map/write when unchanged).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_DRAWN_PERMILLE;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_COMPLETE_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_FAILURES;
/// One-way release fade: how long the fade was paused by an honored hold, the pause accumulator's
/// previous-frame stamp, and the re-assert tallies the pause is decided from.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_HELD_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_HITS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_HOLD_HONORED;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_HOLD_REASSERT_RUN;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_HOLD_REASSERTS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_HOLD_REASSERTS_FIRST_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_HOLD_REFUSED;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_HOLD_TICK_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_LAST_ALPHA;
/// `LOADING_SCREEN_UPDATE_HITS` as it stood when this window's release fade began -- the snapshot a
/// mid-fade hold is tested against, so an over-matched Scaleform label cannot pass for the game's
/// own loading screen still running.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_START_LS_UPDATE_HITS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_FADE_START_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_HANDOFF_NATIVE_HITS_BASELINE;
/// Epoch-ms (never 0 once set) when the real loading/world handoff was first detected; the hold
/// clock for the seamless cut. Early profile/keyed-frame semaphores must not start this clock.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_HANDOFF_SEEN_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_NATIVE_GFX_FADE_HOLD_COMPLETE_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_NATIVE_GFX_FADE_HOLD_HITS;
/// Defect counter: opaque cover draws while the release fade was already running. Expected 0.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_NONFADE_DRAW_DURING_FADE;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_NONFADE_DRAW_DURING_FADE_FIRST_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_PRE_WORLD_STOP_FAILURES;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_PRESENT_COVER_FAILURES;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_PRESENT_FULL_CLEAR_HITS;
/// Why the self-present pump stopped: 0 = still running/never ran, 1 = game started presenting
/// (the goal), 2 = timeout budget, 3 = Present returned a failure HRESULT.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_PUMP_STOP_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_PUMP_STOP_REASON;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_SELF_FULL_CLEAR_HITS;
/// Frames we presented on the game's swapchain before its render loop produced its first frame.
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_SELF_PRESENTS;
/// CS::LoadingScreen update hits at the moment the cover stopped (telemetry: proves the cut
/// happened on a lit loading screen, not into the black gap).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_STOP_NATIVE_HITS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_STRIP_H;
/// (w, h) the current upload buffer was rasterized for (strip geometry follows the backbuffer).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_STRIP_W;
/// Pump-relative ms at which the game swapchain was found + hooked (0 = never; pump path only).
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_SWAPCHAIN_FOUND_MS;
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_TELEMETRY_HANDOFF_STAMPS;
/// First-load latch: the initial game boot-to-title native loading-screen counters are sticky. Do not
/// let those stale "already reached 100%" semaphores drive the user-started load bar.
static BOOT_VIEW_FIRST_LOAD_REQUEST_REARMED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
pub(crate) use er_telemetry_core::counters::BOOT_VIEW_IDX_CHANGED_MS;

/// Delta of a process-sticky counter since this epoch's baseline. A reload epoch must never assert a
/// phase from `!= 0` on a counter a previous load already moved.
fn boot_view_epoch_delta(
    counter: &'static std::sync::atomic::AtomicUsize,
    baseline: &'static std::sync::atomic::AtomicUsize,
) -> bool {
    counter.load(Ordering::SeqCst) != baseline.load(Ordering::SeqCst)
}

/// True once this epoch's load request has been committed. Every source is process-sticky, so each
/// is measured against its rearm-time baseline.
fn boot_view_load_confirmed_this_epoch() -> bool {
    boot_view_epoch_delta(
        &SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT,
        &BOOT_VIEW_CONTINUE_ALLOW_BASELINE,
    ) || boot_view_epoch_delta(&TFC_CONTINUE_FIRED, &BOOT_VIEW_TFC_CONTINUE_BASELINE)
        || boot_view_epoch_delta(
            &LOADING_BG_PORTRAIT_SPARED_RENDERER,
            &BOOT_VIEW_PORTRAIT_SPARED_BASELINE,
        )
        || boot_view_epoch_delta(
            &SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT,
            &BOOT_VIEW_FRESH_DESER_BASELINE,
        )
        // The game's own PlayGame transition. The four above are Continue-confirm counters, so a
        // load the game commits itself asserts none of them (run br-20260913-044416-2748: world at
        // `+25463ms` with the label still on `PREPARING SAVE 6/11`).
        || boot_view_epoch_delta(
            &er_telemetry_core::counters::TITLE_SETSTATE_PLAY_GAME_COUNT,
            &er_telemetry_core::counters::BOOT_VIEW_PLAY_GAME_BASELINE,
        )
}

/// Has a real load been asked for this epoch -- the gate that stops the world phases asserting from
/// the boot-to-title loading screen, before anyone has chosen a character.
///
/// The autoload path commits none of the Continue-confirm counters, so the last clause is the
/// game's own PlayGame transition, as in [`boot_view_load_confirmed_this_epoch`] (run
/// br-20260913-044703-9d8c: without it the gauge ran to 1000 permille with the label on
/// `LOADING SAVE 7/11`).
fn boot_view_load_flow_requested() -> bool {
    BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst) != 0
        || SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.load(Ordering::SeqCst) != 0
        || TFC_CONTINUE_FIRED.load(Ordering::SeqCst) != 0
        || OWN_LOAD_CONTINUE_FIRED.load(Ordering::SeqCst)
        || OWN_LOAD_FORCED_CONTINUE_HANDOFF_MS.load(Ordering::SeqCst) != 0
        || TFC_FORCED_CONTINUE_HANDOFF_MS.load(Ordering::SeqCst) != 0
        || SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst) != 0
        || LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst) != 0
        || boot_view_epoch_delta(
            &er_telemetry_core::counters::TITLE_SETSTATE_PLAY_GAME_COUNT,
            &er_telemetry_core::counters::BOOT_VIEW_PLAY_GAME_BASELINE,
        )
}

/// Clear the native CS::LoadingScreen counters so the next loading window is measured on its own.
/// They are process-cumulative; without this the world phases inherit the previous screen's
/// finished state for the whole next load.
fn boot_view_reset_native_loading_semaphores() {
    LOADING_SCREEN_UPDATE_HITS.store(0, Ordering::SeqCst);
    LOADING_SCREEN_BAR_PROGRESS_PERMILLE.store(0, Ordering::SeqCst);
    LOADING_SCREEN_BAR_CURRENT_FRAME.store(0, Ordering::SeqCst);
    LOADING_SCREEN_BAR_MAX_FRAME.store(0, Ordering::SeqCst);
    LOADING_SCREEN_CLOSE_SENT_HITS.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::LOADING_SCREEN_COMPLETED_CLOSE_HITS.store(0, Ordering::SeqCst);
    LOADING_SCREEN_CLOSE_SENT.store(0, Ordering::SeqCst);
    LOADING_SCREEN_UPDATE_LAST_MS.store(0, Ordering::SeqCst);
    LOADING_SCREEN_CLOSE_SENT_FIRST_MS.store(0, Ordering::SeqCst);
    LOADING_SCREEN_GFX_FADEOUT_HITS.store(0, Ordering::SeqCst);
    LOADING_SCREEN_GFX_FADEOUT_FOREIGN_HITS.store(0, Ordering::SeqCst);
    LOADING_SCREEN_GFX_FADEOUT_FIRST_MS.store(0, Ordering::SeqCst);
    LOADING_SCREEN_GFX_FADEOUT_LAST_MS.store(0, Ordering::SeqCst);
}

/// Re-arm the cover drawing window: stop latch, window clock, handoff/fade/dark-gap state, draw cache.
/// Independent of whether the phase walk also starts over.
fn boot_view_reset_cover_window() {
    BOOT_VIEW_STOPPED.store(0, Ordering::SeqCst);
    // Baseline for `title_visual_suppression_active`; the running total has other readers.
    er_telemetry_core::counters::BOOT_VIEW_DRAW_HITS_ARM_BASELINE
        .store(BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst), Ordering::SeqCst);
    BOOT_VIEW_STOP_REASON.store(0, Ordering::SeqCst);
    // Post-stop draw detector + the post-release watch's baselines belong to one window.
    er_telemetry_core::counters::BOOT_VIEW_DRAW_AFTER_STOP.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_DRAW_AFTER_STOP_FIRST_MS.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_STOP_MS.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_STOP_LS_UPDATE_BASELINE.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_STOP_LS_FADEOUT_BASELINE.store(0, Ordering::SeqCst);
    BOOT_VIEW_WINDOW_ARM_MS.store(boot_view_epoch_ms().max(1) as usize, Ordering::SeqCst);
    BOOT_VIEW_FPS_BAIL_RESUMED.store(0, Ordering::SeqCst);
    BOOT_VIEW_HANDOFF_SEEN_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_HANDOFF_NATIVE_HITS_BASELINE.store(0, Ordering::SeqCst);
    BOOT_VIEW_STOP_NATIVE_HITS.store(0, Ordering::SeqCst);
    BOOT_VIEW_FADE_START_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_FADE_COMPLETE_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_FADE_HITS.store(0, Ordering::SeqCst);
    BOOT_VIEW_FADE_LAST_ALPHA.store(0, Ordering::SeqCst);
    BOOT_VIEW_FADE_FAILURES.store(0, Ordering::SeqCst);
    // Per-window one-way-fade state. The re-assert tallies and `BOOT_VIEW_NONFADE_DRAW_DURING_FADE*`
    // are detectors and survive a rearm.
    BOOT_VIEW_FADE_START_LS_UPDATE_HITS.store(0, Ordering::SeqCst);
    BOOT_VIEW_FADE_HELD_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_FADE_HOLD_TICK_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_FADE_HOLD_REASSERT_RUN.store(0, Ordering::SeqCst);
    BOOT_VIEW_NATIVE_GFX_FADE_HOLD_HITS.store(0, Ordering::SeqCst);
    BOOT_VIEW_NATIVE_GFX_FADE_HOLD_COMPLETE_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_DARK_GAP_FAILURES.store(0, Ordering::SeqCst);
    BOOT_VIEW_DARK_GAP_LAST_HELD_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_DARK_GAP_LAST_NATIVE_HITS.store(0, Ordering::SeqCst);
    // Backstop sampling state is per-window; `BOOT_VIEW_BACKSTOP_RELEASES` / `_FIRST_MS` /
    // `_TRIGGER` survive a rearm.
    BOOT_VIEW_BACKSTOP_TRIPPED_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_BACKSTOP_PT_LAST.store(0, Ordering::SeqCst);
    BOOT_VIEW_BACKSTOP_PT_RISE_FIRST_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_BACKSTOP_PT_RISE_LAST_MS.store(0, Ordering::SeqCst);
    // Release latches belong to the window that observed them.
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_RENDER_READY_SEEN.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_NATIVE_DONE_SEEN.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_READY_MS.store(0, Ordering::SeqCst);
    // Off by default: boot's single load has no teardown screen and no fresh-deser bump.
    // `rearm_boot_progress_for_own_menu_load` turns these on after calling through here.
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_CONFIRM.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_SECOND_SCREEN.store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_NATIVE_SCREENS_SEEN.store(0, Ordering::SeqCst);
    BOOT_VIEW_DRAWN_PERMILLE.store(usize::MAX, Ordering::SeqCst);
    BOOT_VIEW_DRAWN_IDX.store(usize::MAX, Ordering::SeqCst);
    BOOT_VIEW_DRAWN_BG_ACTIVE.store(usize::MAX, Ordering::SeqCst);
}

#[cfg(feature = "quit-rows")]
/// Start a new load epoch: everything `boot_view_reset_cover_window` does, plus the phase walk, the
/// displayed fill, the label high-water, and the baselines for process-sticky counters.
///
/// Reset at the rearm, not the teardown: the cover has several exits, and the rearm is the one gate
/// every drawing epoch passes.
fn boot_view_reset_epoch_state(kind: usize) {
    let seq = BOOT_VIEW_EPOCH_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    BOOT_VIEW_EPOCH_KIND.store(kind, Ordering::SeqCst);
    boot_view_reset_cover_window();
    boot_view_reset_native_loading_semaphores();
    // The mask starts at zero so phase 0 latches on the first sample and is reported.
    BOOT_VIEW_REACHED_MASK.store(0, Ordering::SeqCst);
    BOOT_VIEW_MILESTONE_IDX.store(0, Ordering::SeqCst);
    BOOT_VIEW_LAST_PERMILLE.store(0, Ordering::SeqCst);
    BOOT_VIEW_IDX_CHANGED_MS.store(boot_view_epoch_ms(), Ordering::SeqCst);
    // Label high-water, keyed on the epoch seq (the fresh-deser counter bumps seconds into the load).
    BOOT_VIEW_MONO_EPOCH.store(seq, Ordering::SeqCst);
    BOOT_VIEW_MONO_ORD.store(0, Ordering::SeqCst);
    BOOT_VIEW_MONO_LABEL_PTR.store(0, Ordering::SeqCst);
    BOOT_VIEW_MONO_LABEL_LEN.store(0, Ordering::SeqCst);
    BOOT_VIEW_LAST_LABEL_HASH.store(0, Ordering::SeqCst);
    // Baselines for process-sticky counters.
    BOOT_VIEW_CONTINUE_ALLOW_BASELINE.store(
        SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    BOOT_VIEW_TFC_CONTINUE_BASELINE
        .store(TFC_CONTINUE_FIRED.load(Ordering::SeqCst), Ordering::SeqCst);
    BOOT_VIEW_PORTRAIT_SPARED_BASELINE.store(
        LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    BOOT_VIEW_FRESH_DESER_BASELINE.store(
        SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    er_telemetry_core::counters::BOOT_VIEW_PLAY_GAME_BASELINE.store(
        er_telemetry_core::counters::TITLE_SETSTATE_PLAY_GAME_COUNT.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
}

/// The boot epoch's user-started load continues the same phase walk, so this re-arms the cover
/// window and drops the stale boot-to-title native loading counters but leaves the walk alone.
fn boot_view_rearm_for_first_load_request_if_needed() {
    if BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst) != 0
        || !boot_view_load_flow_requested()
        || BOOT_VIEW_FIRST_LOAD_REQUEST_REARMED
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
    {
        return;
    }
    boot_view_reset_cover_window();
    boot_view_reset_native_loading_semaphores();
    append_autoload_debug(format_args!(
        "boot-view: first load request rearmed; cleared boot-to-title native loading semaphores (epoch {} kind=boot phases={})",
        BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst),
        boot_view_phase_set().len(),
    ));
}

// The clock every telemetry `*_ms` field is measured against. Re-exported at this path because
// `crate::*` globs through here, so `crate::boot_view_epoch_ms()` callers resolve unchanged.
pub(crate) use er_telemetry_core::boot_view_clock::{
    boot_view_epoch_ms, boot_view_epoch_ms_if_anchored,
};

#[cfg(feature = "quit-rows")]
/// Reopen the loading bar for an own-menu character switch: the System->Quit ProfileSelect path
/// reuses the title/autoload pipeline later in the same process.
pub(crate) fn rearm_boot_progress_for_own_menu_load(selected_slot: i32, source: &str) {
    let slot_key = selected_slot.saturating_add(1).max(0) as usize;
    let table_baseline = PROFILE_LOADSCREEN_TABLE_BUILDS.load(Ordering::SeqCst);
    BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.store(slot_key, Ordering::SeqCst);
    BOOT_VIEW_LOADSCREEN_TABLE_BASELINE.store(table_baseline, Ordering::SeqCst);
    boot_view_reset_epoch_state(BOOT_VIEW_EPOCH_KIND_RELOAD);
    // Force the FPS-bail composite clock to re-init: it is keyed on the fresh-deser epoch, which has
    // not bumped yet at rearm (run samechar-3x-threedll-20260729-203842: switch #2 bailed at
    // cover_window_ms=36). The usize::MAX sentinel never equals a real epoch.
    crate::constants::BOOT_VIEW_COMPOSITE_EPOCH.store(usize::MAX, Ordering::SeqCst);
    BOOT_VIEW_PUMP_STOP_MS.store(0, Ordering::SeqCst);
    BOOT_VIEW_PUMP_STOP_REASON.store(0, Ordering::SeqCst);
    // Character-load release gate: this arm precedes the teardown, so snapshot the fresh-deser count
    // and hold the release until the reload deserializes. Set after the epoch reset above.
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_CONFIRM_BASELINE.store(
        crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_CONFIRM.store(1, Ordering::SeqCst);
    // Second-screen gate, armed only for a switch; the epoch reset above zeroed the plate counters.
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_SECOND_SCREEN.store(1, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_RELEASE_HELD_FOR_SECOND_SCREEN
        .store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_NATIVE_SCREENS_SEEN.store(0, Ordering::SeqCst);
    // Clear the previous character's portrait state now (it is otherwise reset only on load
    // completion). When the incoming slot+name-hash matches the published head's identity tag, the
    // bridge + crop envelope are kept. Game thread (confirm-press hook), so the summary-record read
    // is safe.
    unsafe { loading_portrait_window_reset_for_switch(selected_slot, "own-menu-switch-rearm") };
    append_autoload_debug(format_args!(
        "boot-view: rearmed for own-menu character load selected_slot={selected_slot} source={source} table_baseline={table_baseline} epoch={} kind=reload phases={}",
        BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst),
        boot_view_phase_set().len(),
    ));
}
