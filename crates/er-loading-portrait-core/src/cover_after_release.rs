//! Post-release cover watch + in-game-menu open stamps + the log/telemetry clock map.
//!
//! The product functions it reads (the debug-log sink, the JSON emitter, the log and boot-view
//! clocks, the game's cover-plate read) cross the seam through [`crate::loading_cover_host`].

use crate::loading_cover_host::{
    boot_view_epoch_ms_if_anchored, fake_loading_screen_visible, process_log_elapsed_ms,
    push_json_usize,
};
use crate::prelude::*;

// Post-release cover watch, for the reported defect: pressing Escape right after the loading screen
// fades (location banner still up) briefly brings the loading screen and portrait back. The mirror
// of [`native_ls_exposure_record`], which switches off unless `CS::LoadingScreen` ticked within
// 250 ms, for the other side of the release.
//
// What each oracle means:
//
//   oracle_cover_after_release_samples == 0
//       the watch never opened. Every zero below is then meaningless -- read this first. It is 0
//       when no cover window has stopped yet, or when every stop is older than the watch span.
//   oracle_cover_plate_visible_after_release > 0
//       the game's own `CSFakeLoadingScreenImp` cover plate read visible on a frame that reached
//       Present, after our cover had already released. That is the surface the user described, and
//       it is the game's, not ours. `_max_run` separates a brief reappearance (short run) from a
//       plate that simply never went down (one run as long as the watch).
//   oracle_native_ls_activity_after_release_updates / _fadeouts > 0
//       the game's own loading screen kept working past our release: `CS::LoadingScreen::Update`
//       ticks and Scaleform fade-out stamps, measured as deltas against baselines snapshotted at
//       the stop. A legitimate new load starting inside the watch span (a death, a fast travel)
//       would also show here, so read these next to `oracle_portrait_loadwin_history` rather than
//       alone.
//   oracle_in_game_menu_open_first_ms_after_cover_stop
//       when the in-world pause/System menu opened after the release (the Escape press).
//       Subtracted from `oracle_cover_plate_visible_after_release_first_ms` it is the
//       press-to-reappearance interval. 0 means no open was seen past a stop. `_edges` /
//       `_last_ms` cover the session; see `in_game_menu_note_run_tick`.
//   oracle_log_epoch_offset_ms
//       `log [+Nms] = telemetry *_ms + offset`.
//
// Telemetry only, read from RAM rather than a pixel probe. Cost: two `ReadProcessMemory`
// self-reads per sampled frame (`fake_loading_screen_visible`) and a few atomics, for
// `COVER_AFTER_RELEASE_WATCH_MS` after each stop.

/// How long past a cover stop the watch samples: an order of magnitude past the banner's seconds.
/// A cost bound, not a judgement about when a spurious cover may occur.
const COVER_AFTER_RELEASE_WATCH_MS: u64 = 30_000;

/// How long a break in `02_000_IngameTop` `MenuWindowJob::Run` ticks separates one menu session
/// from the next.
///
/// The job runs once per presented frame while the menu is up: 47-62 ms apart early and 21-23 ms
/// later in a 2026-08-22 session log, so a hitch is not a reopen. Two opens within a second read as
/// one; under-counting is the safe direction for a stamp read as the user's press.
const IN_GAME_MENU_TICK_GAP_MS: u64 = 1_000;

/// How far the telemetry clock may advance across the clock-map's own pair of readings before the
/// pair is discarded as not simultaneous (1 ms is both clocks' resolution).
const CLOCK_MAP_MAX_BRACKET_MS: u64 = 1;

/// Sample the post-release state for one presented frame. Called from
/// [`native_ls_exposure_record`] on the frames it declines to judge (native loading screen stale),
/// so the two never double-count. Render thread, inside Present: no allocation, scan or lock.
pub fn cover_after_release_record(base: usize, now_ms: u64) {
    use er_telemetry_core::counters::{
        BOOT_VIEW_STOP_LS_FADEOUT_BASELINE, BOOT_VIEW_STOP_LS_UPDATE_BASELINE, BOOT_VIEW_STOP_MS,
        BOOT_VIEW_STOPPED, COVER_PLATE_AFTER_RELEASE_SAMPLES, COVER_PLATE_VISIBLE_AFTER_RELEASE,
        COVER_PLATE_VISIBLE_AFTER_RELEASE_CUR_RUN, COVER_PLATE_VISIBLE_AFTER_RELEASE_FIRST_MS,
        COVER_PLATE_VISIBLE_AFTER_RELEASE_LAST_MS, COVER_PLATE_VISIBLE_AFTER_RELEASE_MAX_RUN,
        LOADING_SCREEN_GFX_FADEOUT_HITS, LOADING_SCREEN_UPDATE_HITS,
        NATIVE_LS_ACTIVITY_AFTER_RELEASE_FADEOUTS, NATIVE_LS_ACTIVITY_AFTER_RELEASE_FIRST_MS,
        NATIVE_LS_ACTIVITY_AFTER_RELEASE_UPDATES,
    };
    // `BOOT_VIEW_STOPPED`, not `BOOT_VIEW_FADE_COMPLETE_MS`: the FPS-bail exit never sets the
    // latter, so keying on it would leave a bail-stopped window unwatched.
    if BOOT_VIEW_STOPPED.load(Ordering::SeqCst) == 0 {
        return;
    }
    let stop_ms = BOOT_VIEW_STOP_MS.load(Ordering::SeqCst) as u64;
    if stop_ms == 0 || now_ms.saturating_sub(stop_ms) > COVER_AFTER_RELEASE_WATCH_MS {
        return;
    }
    COVER_PLATE_AFTER_RELEASE_SAMPLES.fetch_add(1, Ordering::SeqCst);
    let now_usize = now_ms as usize;
    // Deltas of process-cumulative counters since the stop.
    let updates = LOADING_SCREEN_UPDATE_HITS
        .load(Ordering::SeqCst)
        .saturating_sub(BOOT_VIEW_STOP_LS_UPDATE_BASELINE.load(Ordering::SeqCst));
    let fadeouts = LOADING_SCREEN_GFX_FADEOUT_HITS
        .load(Ordering::SeqCst)
        .saturating_sub(BOOT_VIEW_STOP_LS_FADEOUT_BASELINE.load(Ordering::SeqCst));
    NATIVE_LS_ACTIVITY_AFTER_RELEASE_UPDATES.fetch_max(updates, Ordering::SeqCst);
    NATIVE_LS_ACTIVITY_AFTER_RELEASE_FADEOUTS.fetch_max(fadeouts, Ordering::SeqCst);
    if updates + fadeouts > 0 {
        let _ = NATIVE_LS_ACTIVITY_AFTER_RELEASE_FIRST_MS.compare_exchange(
            0,
            now_usize,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
    // Is the game's cover plate up on this presented frame?
    let visible = unsafe { fake_loading_screen_visible(base) };
    if !visible {
        COVER_PLATE_VISIBLE_AFTER_RELEASE_CUR_RUN.store(0, Ordering::SeqCst);
        return;
    }
    let n = COVER_PLATE_VISIBLE_AFTER_RELEASE.fetch_add(1, Ordering::SeqCst) + 1;
    let run = COVER_PLATE_VISIBLE_AFTER_RELEASE_CUR_RUN.fetch_add(1, Ordering::SeqCst) + 1;
    COVER_PLATE_VISIBLE_AFTER_RELEASE_MAX_RUN.fetch_max(run, Ordering::SeqCst);
    COVER_PLATE_VISIBLE_AFTER_RELEASE_LAST_MS.store(now_usize, Ordering::SeqCst);
    let _ = COVER_PLATE_VISIBLE_AFTER_RELEASE_FIRST_MS.compare_exchange(
        0,
        now_usize,
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    // First frame of each run only -- a sustained plate is one event, and this is the Present hook.
    if run == 1 {
        append_autoload_debug(format_args!(
            "COVER-AFTER-RELEASE #{n}: the game's own CSFakeLoadingScreenImp plate is VISIBLE at {now_usize}ms, {}ms after our cover stopped (stop_reason={} native_ls_updates_since_stop={updates} fadeouts_since_stop={fadeouts}) -- this surface is the GAME's, not our compositor's",
            now_ms.saturating_sub(stop_ms),
            er_telemetry_core::counters::BOOT_VIEW_STOP_REASON.load(Ordering::SeqCst),
        ));
    }
}

/// Note one `02_000_IngameTop` `MenuWindowJob::Run` tick, and stamp the ones that start a menu
/// session.
///
/// `02_000_IngameTop` is the in-world pause/System menu (opened by `request_open_ingame_menu` via
/// `CSPopupMenu+0x121`), whose `MenuWindowJob` runs once per presented frame while it is up and
/// never otherwise (2026-08-22 session log: none in the first 39.9 s, then one every ~20-60 ms), so
/// a tick after a gap is an open. Called from the product `MenuWindowJob::Run` post-hook, which
/// already resolves the resource name.
pub fn in_game_menu_note_run_tick(job: usize, window: usize) {
    use er_telemetry_core::counters::{
        BOOT_VIEW_STOP_MS, BOOT_VIEW_STOPPED, IN_GAME_MENU_OPEN_EDGES, IN_GAME_MENU_OPEN_FIRST_MS,
        IN_GAME_MENU_OPEN_FIRST_MS_AFTER_COVER_STOP, IN_GAME_MENU_OPEN_LAST_MS,
        IN_GAME_MENU_OPEN_MS_FIRST_N, IN_GAME_MENU_OPEN_MS_FIRST_N_LEN, IN_GAME_MENU_RUN_LAST_MS,
    };
    // Read the boot-view clock without starting it: starting it here would move every telemetry
    // `*_ms` origin.
    let Some(now_ms) = boot_view_epoch_ms_if_anchored() else {
        return;
    };
    let now = now_ms.max(1) as usize;
    let prev = IN_GAME_MENU_RUN_LAST_MS.swap(now, Ordering::SeqCst) as u64;
    if prev != 0 && now_ms.saturating_sub(prev) <= IN_GAME_MENU_TICK_GAP_MS {
        // A later frame of the same menu session.
        return;
    }
    let n = IN_GAME_MENU_OPEN_EDGES.fetch_add(1, Ordering::SeqCst) + 1;
    IN_GAME_MENU_OPEN_LAST_MS.store(now, Ordering::SeqCst);
    // Stamp every edge before the cover-stop test: the reported press lands during the release
    // fade, before the stop the latch below waits for.
    let _ = IN_GAME_MENU_OPEN_FIRST_MS.compare_exchange(0, now, Ordering::SeqCst, Ordering::SeqCst);
    if n <= IN_GAME_MENU_OPEN_MS_FIRST_N_LEN {
        IN_GAME_MENU_OPEN_MS_FIRST_N[n - 1].store(now, Ordering::SeqCst);
    }
    if BOOT_VIEW_STOPPED.load(Ordering::SeqCst) == 0 {
        // No cover has released: counted, not logged (opening the menu is ordinary play).
        return;
    }
    let first = IN_GAME_MENU_OPEN_FIRST_MS_AFTER_COVER_STOP
        .compare_exchange(0, now, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok();
    let stop_ms = BOOT_VIEW_STOP_MS.load(Ordering::SeqCst) as u64;
    // One line per open past a cover stop, rare by construction.
    append_autoload_debug(format_args!(
        "IN-GAME MENU OPEN #{n}: the game's own 02_000_IngameTop MenuWindowJob started running at {now}ms, {}ms after our cover stopped (boot_view_stop_ms={stop_ms} first_after_cover_stop={first} job=0x{job:x} window=0x{window:x}) -- correlate this against oracle_cover_plate_visible_after_release_first_ms",
        now_ms.saturating_sub(stop_ms),
    ));
}

/// State once, in the log, how the log's own `[+Nms]` prefix and the telemetry `*_ms` fields relate.
///
/// Two lazily anchored `Instant`s: the log's at the first log line (near DLL_PROCESS_ATTACH), the
/// telemetry clock's at the first `boot_view_epoch_ms()` call, seconds later; their difference is
/// constant for the process. Called from the per-Present exposure recorder; steady state is one
/// atomic load.
pub fn log_clock_map_once() {
    use er_telemetry_core::counters::{LOG_EPOCH_OFFSET_LOGGED, LOG_EPOCH_OFFSET_MS};
    if LOG_EPOCH_OFFSET_LOGGED.load(Ordering::SeqCst) != 0 {
        return;
    }
    if LOG_EPOCH_OFFSET_LOGGED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    let Some(telemetry_ms) = boot_view_epoch_ms_if_anchored() else {
        // The telemetry clock has not started; re-arm.
        LOG_EPOCH_OFFSET_LOGGED.store(0, Ordering::SeqCst);
        return;
    };
    let log_ms = process_log_elapsed_ms() as u64;
    // Bracket the reading: a preemption between the two clock reads would inflate the offset, so
    // if the telemetry clock moved meanwhile, re-arm and try a later frame.
    let telemetry_after = boot_view_epoch_ms_if_anchored().unwrap_or(u64::MAX);
    if telemetry_after.saturating_sub(telemetry_ms) > CLOCK_MAP_MAX_BRACKET_MS {
        LOG_EPOCH_OFFSET_LOGGED.store(0, Ordering::SeqCst);
        return;
    }
    let offset = log_ms.saturating_sub(telemetry_ms);
    LOG_EPOCH_OFFSET_MS.store(offset as usize, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "CLOCK MAP: this log's [+Nms] prefix and every telemetry *_ms field are DIFFERENT epochs. Read back to back just now: log=+{log_ms}ms telemetry={telemetry_ms}ms, so offset = log - telemetry = {offset}ms, constant for this process. To convert: log_ms = telemetry_ms + {offset}; telemetry_ms = log_ms - {offset}. (log epoch = first log line, near DLL_PROCESS_ATTACH; telemetry epoch = first boot-view tick. Also emitted as oracle_log_epoch_offset_ms.)"
    ));
}

/// Emit the post-release watch oracles plus the boot-view null detector. Called from the telemetry
/// writer.
pub fn cover_after_release_write(body: &mut String) {
    use er_telemetry_core::counters::{
        BOOT_VIEW_DRAW_AFTER_STOP, BOOT_VIEW_DRAW_AFTER_STOP_FIRST_MS,
        BOOT_VIEW_DRAW_AFTER_STOP_TOTAL, BOOT_VIEW_FADE_HELD_MS, BOOT_VIEW_FADE_HOLD_HONORED,
        BOOT_VIEW_FADE_HOLD_REASSERTS, BOOT_VIEW_FADE_HOLD_REASSERTS_FIRST_MS,
        BOOT_VIEW_FADE_HOLD_REFUSED, BOOT_VIEW_NONFADE_DRAW_DURING_FADE,
        BOOT_VIEW_NONFADE_DRAW_DURING_FADE_FIRST_MS, BOOT_VIEW_STOP_MS,
        COVER_PLATE_AFTER_RELEASE_SAMPLES, COVER_PLATE_VISIBLE_AFTER_RELEASE,
        COVER_PLATE_VISIBLE_AFTER_RELEASE_FIRST_MS, COVER_PLATE_VISIBLE_AFTER_RELEASE_LAST_MS,
        COVER_PLATE_VISIBLE_AFTER_RELEASE_MAX_RUN, IN_GAME_MENU_OPEN_EDGES,
        IN_GAME_MENU_OPEN_FIRST_MS, IN_GAME_MENU_OPEN_FIRST_MS_AFTER_COVER_STOP,
        IN_GAME_MENU_OPEN_LAST_MS, IN_GAME_MENU_OPEN_MS_FIRST_N, IN_GAME_MENU_OPEN_MS_FIRST_N_LEN,
        LOG_EPOCH_OFFSET_MS, NATIVE_LS_ACTIVITY_AFTER_RELEASE_FADEOUTS,
        NATIVE_LS_ACTIVITY_AFTER_RELEASE_FIRST_MS, NATIVE_LS_ACTIVITY_AFTER_RELEASE_UPDATES,
    };
    push_json_usize(
        body,
        "oracle_boot_view_draw_after_stop",
        BOOT_VIEW_DRAW_AFTER_STOP.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_draw_after_stop_total",
        BOOT_VIEW_DRAW_AFTER_STOP_TOTAL.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_draw_after_stop_first_ms",
        BOOT_VIEW_DRAW_AFTER_STOP_FIRST_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_stop_ms",
        BOOT_VIEW_STOP_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_cover_after_release_samples",
        COVER_PLATE_AFTER_RELEASE_SAMPLES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_cover_plate_visible_after_release",
        COVER_PLATE_VISIBLE_AFTER_RELEASE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_cover_plate_visible_after_release_first_ms",
        COVER_PLATE_VISIBLE_AFTER_RELEASE_FIRST_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_cover_plate_visible_after_release_last_ms",
        COVER_PLATE_VISIBLE_AFTER_RELEASE_LAST_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_cover_plate_visible_after_release_max_run",
        COVER_PLATE_VISIBLE_AFTER_RELEASE_MAX_RUN.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_activity_after_release_updates",
        NATIVE_LS_ACTIVITY_AFTER_RELEASE_UPDATES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_activity_after_release_fadeouts",
        NATIVE_LS_ACTIVITY_AFTER_RELEASE_FADEOUTS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_native_ls_activity_after_release_first_ms",
        NATIVE_LS_ACTIVITY_AFTER_RELEASE_FIRST_MS.load(Ordering::SeqCst),
    );
    // The release fade, before `BOOT_VIEW_STOPPED` latches:
    //   oracle_boot_view_nonfade_draw_during_fade > 0
    //       the opaque cover path (which rasterizes the portrait) drew while the fade was running.
    //       That is the defect. Expected 0; `_first_ms` minus `oracle_boot_view_fade_start_ms` says
    //       how far into the fade it happened.
    //   oracle_boot_view_fade_hold_reasserts > 0
    //       the native-loading hold went true again mid-fade -- the pressure the fix exists to
    //       absorb. Split into `_refused` (an over-matched Scaleform "fadeout" label from another
    //       movie, e.g. the in-world menu opening; the fade carried on) and `_honored` (the game's
    //       own `CS::LoadingScreen::Update` genuinely ticked again, so the fade paused instead of
    //       completing over live loading art). Refused > 0 with nonfade_draw == 0 is the fix working.
    //   oracle_boot_view_fade_held_ms
    //       total ms honored holds paused the fade. Nonzero means a fade took longer in wall clock
    //       than `BOOT_VIEW_RELEASE_FADE_MS` while still showing the full ramp.
    push_json_usize(
        body,
        "oracle_boot_view_nonfade_draw_during_fade",
        BOOT_VIEW_NONFADE_DRAW_DURING_FADE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_nonfade_draw_during_fade_first_ms",
        BOOT_VIEW_NONFADE_DRAW_DURING_FADE_FIRST_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_fade_hold_reasserts",
        BOOT_VIEW_FADE_HOLD_REASSERTS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_fade_hold_reasserts_first_ms",
        BOOT_VIEW_FADE_HOLD_REASSERTS_FIRST_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_fade_hold_refused",
        BOOT_VIEW_FADE_HOLD_REFUSED.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_fade_hold_honored",
        BOOT_VIEW_FADE_HOLD_HONORED.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_boot_view_fade_held_ms",
        BOOT_VIEW_FADE_HELD_MS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_in_game_menu_open_edges",
        IN_GAME_MENU_OPEN_EDGES.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_in_game_menu_open_last_ms",
        IN_GAME_MENU_OPEN_LAST_MS.load(Ordering::SeqCst),
    );
    // Same clock as `oracle_cover_plate_visible_after_release_first_ms`.
    push_json_usize(
        body,
        "oracle_in_game_menu_open_first_ms_after_cover_stop",
        IN_GAME_MENU_OPEN_FIRST_MS_AFTER_COVER_STOP.load(Ordering::SeqCst),
    );
    // Every edge, including presses during the fade. A 0 below `_edges` fired before the boot-view
    // clock was anchored.
    push_json_usize(
        body,
        "oracle_in_game_menu_open_first_ms",
        IN_GAME_MENU_OPEN_FIRST_MS.load(Ordering::SeqCst),
    );
    let menu_edges = (0..IN_GAME_MENU_OPEN_MS_FIRST_N_LEN)
        .map(|i| {
            IN_GAME_MENU_OPEN_MS_FIRST_N[i]
                .load(Ordering::SeqCst)
                .to_string()
        })
        .collect::<Vec<_>>()
        .join(",");
    body.push_str(&format!(
        "  \"oracle_in_game_menu_open_ms_first_n\": [{menu_edges}],\n"
    ));
    // Add to any `*_ms` above to reach the matching `[+Nms]` DLL-log prefix; subtract to go back.
    push_json_usize(
        body,
        "oracle_log_epoch_offset_ms",
        LOG_EPOCH_OFFSET_MS.load(Ordering::SeqCst),
    );
}
