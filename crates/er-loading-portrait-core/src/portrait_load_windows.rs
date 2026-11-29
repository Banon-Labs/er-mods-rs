//! Per-load-window portrait verdict semaphores.
//!
//! The product functions it reads (the debug-log sink, the JSON emitter and the boot-view clock)
//! cross the seam through [`crate::host`] and [`crate::loading_cover_host`].

use std::sync::Mutex;

use crate::host::{append_autoload_debug, boot_view_epoch_ms};
use crate::loading_cover_host::push_json_usize;
use crate::portrait_semaphores::LS_PORTRAIT_SMALL_MAX_SIDE;
use std::sync::atomic::{AtomicUsize, Ordering};

// Per-load-window portrait verdicts. Telemetry only: it reads existing counters and native-hook
// timestamps. For every native loading-screen window (anything that ticks
// `CS::LoadingScreen::Update`) it latches one record: did the portrait display, at what size, and
// if not, which pipeline stage was empty. Exposed three ways:
//   1. a `PORTRAIT-LOADWIN VERDICT #n` debug-log line at window close (human-readable per load),
//   2. scalar aggregate oracles (`oracle_portrait_loadwin_total/ok_full/...`),
//   3. `oracle_portrait_loadwin_history` -- a JSON array of the last N window records, so one
//      telemetry snapshot names every load of the session and its failure class.
//
// Window boundaries: Open when `LOADING_SCREEN_UPDATE_LAST_MS` turns fresh (the native
// LoadingScreen update hook stamps it every frame the screen is live); Closed after it has been
// quiet for `LOADWIN_QUIET_CLOSE_MS`. Sampled from the telemetry writer (~4 Hz), so boundaries are
// within ~250 ms.
//
// Verdict classes (`cause`):
//   ok-full                 displayed, published side >= LOADWIN_FULL_MIN_SIDE (the product bar)
//   displayed-small         displayed, published side <= the small threshold (the PIXELATED defect)
//   displayed-mid           displayed, published side in between
//   displayed-stale         overlay drew frames but nothing published this window: the shown head
//                           is a prior window's held frame (the WRONG/STALE-portrait defect)
//   published-not-displayed publishes happened but the overlay never drew them
//   captures-rejected       captures arrived but every publish was rejected (neutral/small gate)
//   kicked-no-publish       a renderer build was kicked but no capture ever published
//   no-kick                 the pipeline never even targeted this window
// A `+short` suffix marks windows shorter than the ~confirm->publish latency, where a missing
// portrait is expected-by-latency rather than a pipeline failure.
// A `+not-ours` suffix marks a miss on a loading screen the product's cover never owned (fast
// travel, death respawn, area transition). Those count in `oracle_portrait_loadwin_not_ours`, not
// the miss aggregates; `cover_owned=` on the verdict line carries the raw answer.

/// Published-vs-loaded identity check for one closed window: the slot we published against the
/// slot whose deserialize completed, plus their record name hashes as a second axis. Not yet seen
/// firing on a live run. Returns a short tag for the verdict line.
fn portrait_published_identity_check(published_slot_tag: usize) -> &'static str {
    use crate::portrait_identity::{PublishedIdentity, published_identity_verdict};
    use er_telemetry_core::counters::{
        LS_PORTRAIT_PUBLISHED_NAME_HASH, PORTRAIT_PUBLISHED_IDENTITY_CHECKS,
        PORTRAIT_PUBLISHED_NAME_HASH_MISMATCHES, PORTRAIT_PUBLISHED_SLOT_MISMATCHES,
        PORTRAIT_TARGET_NAME_HASH, SYSTEM_QUIT_FRESH_DESER_DONE_SLOT,
    };
    // "Which character loaded" is the slot whose deserialize completed, not `GameMan.save_slot`,
    // which the game's selector and our `set_save_slot` write for unrelated reasons.
    let loaded = SYSTEM_QUIT_FRESH_DESER_DONE_SLOT
        .load(Ordering::SeqCst)
        .checked_sub(1)
        .map(|s| s as i32);
    let verdict = published_identity_verdict(published_slot_tag, loaded);
    match verdict {
        PublishedIdentity::NothingPublished => "no-publish",
        PublishedIdentity::NoLoadedSlot => "no-loaded-slot",
        PublishedIdentity::Match => {
            PORTRAIT_PUBLISHED_IDENTITY_CHECKS.fetch_add(1, Ordering::SeqCst);
            // A slot index can match while the record under it was rewritten.
            let published_hash = LS_PORTRAIT_PUBLISHED_NAME_HASH.load(Ordering::SeqCst);
            let target_hash = PORTRAIT_TARGET_NAME_HASH.load(Ordering::SeqCst);
            if published_hash != 0 && target_hash != 0 && published_hash != target_hash {
                let n = PORTRAIT_PUBLISHED_NAME_HASH_MISMATCHES.fetch_add(1, Ordering::SeqCst) + 1;
                append_autoload_debug(format_args!(
                    "PORTRAIT-PUBLISHED-IDENTITY NAME MISMATCH #{n}: published head name hash 0x{published_hash:x} != loaded character's record hash 0x{target_hash:x} (slot matched) -- the displayed face is not the loaded character"
                ));
                "name-mismatch"
            } else {
                "ok"
            }
        }
        PublishedIdentity::SlotMismatch { published, loaded } => {
            PORTRAIT_PUBLISHED_IDENTITY_CHECKS.fetch_add(1, Ordering::SeqCst);
            let n = PORTRAIT_PUBLISHED_SLOT_MISMATCHES.fetch_add(1, Ordering::SeqCst) + 1;
            append_autoload_debug(format_args!(
                "PORTRAIT-PUBLISHED-IDENTITY SLOT MISMATCH #{n}: the loading screen displayed slot {published}'s portrait for this whole window while slot {loaded} was the character that loaded"
            ));
            "slot-mismatch"
        }
    }
}

/// Window considered closed after the native LoadingScreen update has been quiet this long.
const LOADWIN_QUIET_CLOSE_MS: usize = 1500;
/// Backstop for the deferred window-state release: if the boot-view cover has still not latched
/// stopped this long after a window closed, release anyway.
///
/// The measured gap is ~710 ms (run br-20260822-184123-fa3d), so this is a large margin; it exists
/// so a cover that never arms cannot leave the release pending forever.
const LOADWIN_RESET_COVER_GRACE_MS: usize = 5000;
/// Published side at/above this = the full-size product portrait.
const LOADWIN_FULL_MIN_SIDE: usize = 1024;
/// Windows shorter than this get the `+short` suffix (below the ~2.3s confirm->publish latency).
const LOADWIN_SHORT_WINDOW_MS: usize = 2500;
/// History ring capacity (records, newest last).
const LOADWIN_HISTORY_CAP: usize = 16;

const LOADWIN_CLOSED: usize = 0;
const LOADWIN_OPEN: usize = 1;

static LOADWIN_STATE: AtomicUsize = AtomicUsize::new(LOADWIN_CLOSED);
pub(crate) static LOADWIN_INDEX: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_OPEN_MS: AtomicUsize = AtomicUsize::new(0);
// Cumulative-counter baselines snapshotted at window open.
static LOADWIN_BASE_ONTO_DRAWS: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_BASE_RGBA_VERSION: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_BASE_REJECTS: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_BASE_TABLE_BUILDS: AtomicUsize = AtomicUsize::new(0);
/// Native-loading-screen exposure frames at window open, so each window reports its own
/// flash-through count (`expo` in the history record) rather than the session total.
static LOADWIN_BASE_EXPOSURE: AtomicUsize = AtomicUsize::new(0);
// Maxima tracked while the window is open.
static LOADWIN_MAX_CAP_SIDE: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_MAX_PUB_SIDE: AtomicUsize = AtomicUsize::new(0);
/// 1 once a window has closed and its portrait-state release has not yet run (see
/// `portrait_loadwin_try_release_window_state`).
static LOADWIN_RESET_PENDING: AtomicUsize = AtomicUsize::new(0);
/// Boot-view-epoch ms the pending release was armed, for the grace backstop.
static LOADWIN_RESET_PENDING_MS: AtomicUsize = AtomicUsize::new(0);
// Last update-hook timestamp seen while the window was open. The close uses this, because
// boot-view zeroes LOADING_SCREEN_UPDATE_LAST_MS at its teardown.
static LOADWIN_LAST_LIVE_MS: AtomicUsize = AtomicUsize::new(0);
// Aggregates across the session.
static LOADWIN_TOTAL: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_OK_FULL: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_DISPLAYED_SMALL: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_DISPLAYED_STALE: AtomicUsize = AtomicUsize::new(0);
static LOADWIN_MISSING: AtomicUsize = AtomicUsize::new(0);
/// Windows the product's cover does not own at all -- a fast travel, a death respawn, an area
/// transition. Counted apart from [`LOADWIN_MISSING`] because they are not misses.
static LOADWIN_NOT_OURS: AtomicUsize = AtomicUsize::new(0);
/// 1 if the loading cover owned this window's loading screen, sampled while the window is still
/// open and latched sticky.
///
/// Never sampled at close: `cover_owns_current_loading_screen()` goes false once the cover stops,
/// which on a healthy load is before the window closes.
static LOADWIN_COVER_OWNED: AtomicUsize = AtomicUsize::new(0);
/// Last N per-window records, each a pre-rendered JSON object string (ASCII only).
static LOADWIN_HISTORY: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Advance the window state machine and emit the loadwin oracles. Called from the telemetry
/// writer on every write (~4 Hz). Read-only against game state; writes only our own counters.
pub fn portrait_loadwin_sample_and_write(body: &mut String) {
    portrait_loadwin_tick();
    push_json_usize(
        body,
        "oracle_portrait_loadwin_total",
        LOADWIN_TOTAL.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_loadwin_ok_full",
        LOADWIN_OK_FULL.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_loadwin_displayed_small",
        LOADWIN_DISPLAYED_SMALL.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_loadwin_displayed_stale",
        LOADWIN_DISPLAYED_STALE.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_loadwin_missing",
        LOADWIN_MISSING.load(Ordering::SeqCst),
    );
    // Windows the cover never owned, so a gate on `_missing` does not fail on a warp.
    push_json_usize(
        body,
        "oracle_portrait_loadwin_not_ours",
        LOADWIN_NOT_OURS.load(Ordering::SeqCst),
    );
    push_json_usize(
        body,
        "oracle_portrait_loadwin_open",
        LOADWIN_STATE.load(Ordering::SeqCst),
    );
    let history = match LOADWIN_HISTORY.lock() {
        Ok(g) => g.join(","),
        Err(p) => p.into_inner().join(","),
    };
    body.push_str(&format!(
        "  \"oracle_portrait_loadwin_history\": [{history}],\n"
    ));
}

fn loadwin_max_side_packed(packed: usize) -> usize {
    ((packed >> 16) & 0xffff).max(packed & 0xffff)
}

fn portrait_loadwin_tick() {
    use er_telemetry_core::counters::{
        LOADING_BG_PORTRAIT_DIMS, LOADING_BG_PORTRAIT_RGBA_VERSION, LOADING_SCREEN_UPDATE_LAST_MS,
        LS_PORTRAIT_LAST_H, LS_PORTRAIT_LAST_W, LS_PORTRAIT_REJECTED_PUBLISHES,
        PORTRAIT_ONTO_DRAW_HITS, PROFILE_LOADSCREEN_TABLE_BUILDS,
    };
    let now_ms = boot_view_epoch_ms().max(1) as usize;
    let update_last = LOADING_SCREEN_UPDATE_LAST_MS.load(Ordering::SeqCst);
    let screen_live =
        update_last != 0 && now_ms.saturating_sub(update_last) < LOADWIN_QUIET_CLOSE_MS;
    let state = LOADWIN_STATE.load(Ordering::SeqCst);
    if state == LOADWIN_CLOSED && screen_live {
        // OPEN: snapshot the cumulative baselines this window's deltas are measured against.
        LOADWIN_OPEN_MS.store(now_ms, Ordering::SeqCst);
        LOADWIN_BASE_ONTO_DRAWS.store(
            PORTRAIT_ONTO_DRAW_HITS.load(Ordering::SeqCst),
            Ordering::SeqCst,
        );
        LOADWIN_BASE_RGBA_VERSION.store(
            LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst),
            Ordering::SeqCst,
        );
        LOADWIN_BASE_REJECTS.store(
            LS_PORTRAIT_REJECTED_PUBLISHES.load(Ordering::SeqCst),
            Ordering::SeqCst,
        );
        LOADWIN_BASE_TABLE_BUILDS.store(
            PROFILE_LOADSCREEN_TABLE_BUILDS.load(Ordering::SeqCst),
            Ordering::SeqCst,
        );
        LOADWIN_BASE_EXPOSURE.store(
            er_telemetry_core::counters::NATIVE_LS_EXPOSURE_FRAMES.load(Ordering::SeqCst),
            Ordering::SeqCst,
        );
        // Ownership, asked here and only here -- see LOADWIN_COVER_OWNED for why close is too late.
        LOADWIN_COVER_OWNED.store(
            er_telemetry_core::counters::cover_owns_current_loading_screen() as usize,
            Ordering::SeqCst,
        );
        // Reject-attribution baseline for non-switch windows (switches set it exactly at arm time
        // in `loading_portrait_window_reset_for_switch`). At ~4 Hz, a reject in the first ~250 ms
        // can still be misfiled. Not yet exercised against a live reject.
        er_telemetry_core::counters::LS_PORTRAIT_REJECT_PUBLISH_BASELINE.store(
            LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst),
            Ordering::SeqCst,
        );
        LOADWIN_MAX_CAP_SIDE.store(0, Ordering::SeqCst);
        LOADWIN_MAX_PUB_SIDE.store(0, Ordering::SeqCst);
        LOADWIN_LAST_LIVE_MS.store(update_last, Ordering::SeqCst);
        // A new window supersedes a deferred release (it arms its own at close), so a release
        // deferred behind a switch cannot fire inside the next window.
        LOADWIN_RESET_PENDING.store(0, Ordering::SeqCst);
        LOADWIN_STATE.store(LOADWIN_OPEN, Ordering::SeqCst);
        let i = LOADWIN_INDEX.fetch_add(1, Ordering::SeqCst) + 1;
        append_autoload_debug(format_args!(
            "portrait-loadwin: OPEN #{i} at {now_ms}ms (native LoadingScreen updating)"
        ));
        return;
    }
    if state == LOADWIN_OPEN {
        if update_last != 0 {
            LOADWIN_LAST_LIVE_MS.fetch_max(update_last, Ordering::SeqCst);
        }
        // Capture and publish size maxima. The last-capture dims are sticky, so sample them only
        // after a capture event this window.
        let cap_events_this_window = LOADING_BG_PORTRAIT_RGBA_VERSION
            .load(Ordering::SeqCst)
            .saturating_sub(LOADWIN_BASE_RGBA_VERSION.load(Ordering::SeqCst))
            + LS_PORTRAIT_REJECTED_PUBLISHES
                .load(Ordering::SeqCst)
                .saturating_sub(LOADWIN_BASE_REJECTS.load(Ordering::SeqCst));
        if cap_events_this_window > 0 {
            let cap_side = LS_PORTRAIT_LAST_W
                .load(Ordering::SeqCst)
                .max(LS_PORTRAIT_LAST_H.load(Ordering::SeqCst));
            LOADWIN_MAX_CAP_SIDE.fetch_max(cap_side, Ordering::SeqCst);
        }
        // DIMS is sticky too.
        if LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst)
            > LOADWIN_BASE_RGBA_VERSION.load(Ordering::SeqCst)
        {
            LOADWIN_MAX_PUB_SIDE.fetch_max(
                loadwin_max_side_packed(LOADING_BG_PORTRAIT_DIMS.load(Ordering::SeqCst)),
                Ordering::SeqCst,
            );
        }
        // Sticky, so a cover that armed a tick late stays ours.
        if er_telemetry_core::counters::cover_owns_current_loading_screen() {
            LOADWIN_COVER_OWNED.store(1, Ordering::SeqCst);
        }
        if !screen_live {
            portrait_loadwin_close(
                LOADWIN_LAST_LIVE_MS
                    .load(Ordering::SeqCst)
                    .max(LOADWIN_OPEN_MS.load(Ordering::SeqCst)),
            );
        }
    }
    // Deferred portrait-state release. Runs on the closing tick and on every later tick until its
    // preconditions hold; skipped entirely while a window is open.
    if LOADWIN_STATE.load(Ordering::SeqCst) == LOADWIN_CLOSED {
        portrait_loadwin_try_release_window_state(now_ms);
    }
}

fn portrait_loadwin_close(close_ms: usize) {
    use er_telemetry_core::counters::{
        LOADING_BG_PORTRAIT_RGBA_VERSION, LS_PORTRAIT_PUBLISHED_SLOT,
        LS_PORTRAIT_REJECTED_PUBLISHES, PORTRAIT_KICK_SLOT_KEY, PORTRAIT_ONTO_DRAW_HITS,
        PROFILE_LOADSCREEN_TABLE_BUILDS,
    };
    LOADWIN_STATE.store(LOADWIN_CLOSED, Ordering::SeqCst);
    let i = LOADWIN_INDEX.load(Ordering::SeqCst);
    let open_ms = LOADWIN_OPEN_MS.load(Ordering::SeqCst);
    let dur_ms = close_ms.saturating_sub(open_ms);
    let displayed = PORTRAIT_ONTO_DRAW_HITS
        .load(Ordering::SeqCst)
        .saturating_sub(LOADWIN_BASE_ONTO_DRAWS.load(Ordering::SeqCst));
    let publishes = LOADING_BG_PORTRAIT_RGBA_VERSION
        .load(Ordering::SeqCst)
        .saturating_sub(LOADWIN_BASE_RGBA_VERSION.load(Ordering::SeqCst));
    let rejects = LS_PORTRAIT_REJECTED_PUBLISHES
        .load(Ordering::SeqCst)
        .saturating_sub(LOADWIN_BASE_REJECTS.load(Ordering::SeqCst));
    let kicked = PROFILE_LOADSCREEN_TABLE_BUILDS
        .load(Ordering::SeqCst)
        .saturating_sub(LOADWIN_BASE_TABLE_BUILDS.load(Ordering::SeqCst))
        > 0
        || PORTRAIT_KICK_SLOT_KEY.load(Ordering::SeqCst) != 0;
    let cap_side = LOADWIN_MAX_CAP_SIDE.load(Ordering::SeqCst);
    let pub_side = LOADWIN_MAX_PUB_SIDE.load(Ordering::SeqCst);
    let slot_tag = LS_PORTRAIT_PUBLISHED_SLOT.load(Ordering::SeqCst);
    let identity = portrait_published_identity_check(slot_tag);
    // Frames where the game's own loading screen showed uncovered; independent of the portrait.
    let exposure = er_telemetry_core::counters::NATIVE_LS_EXPOSURE_FRAMES
        .load(Ordering::SeqCst)
        .saturating_sub(LOADWIN_BASE_EXPOSURE.load(Ordering::SeqCst));
    let base_cause = if displayed > 0 {
        if publishes == 0 {
            "displayed-stale"
        } else if pub_side >= LOADWIN_FULL_MIN_SIDE {
            "ok-full"
        } else if pub_side != 0 && pub_side as u32 <= LS_PORTRAIT_SMALL_MAX_SIDE {
            "displayed-small"
        } else {
            "displayed-mid"
        }
    } else if publishes > 0 {
        "published-not-displayed"
    } else if rejects > 0 {
        "captures-rejected"
    } else if kicked {
        "kicked-no-publish"
    } else {
        "no-kick"
    };
    let short = dur_ms < LOADWIN_SHORT_WINDOW_MS;
    // A window the cover never owned (a fast travel is the game's own screen) is not a portrait
    // failure; the same distinction as `NATIVE_LS_GATE_UNOWNED_LOAD` on the exposure side.
    let owned = LOADWIN_COVER_OWNED.load(Ordering::SeqCst) != 0;
    let displayed_ok = matches!(base_cause, "ok-full" | "displayed-small" | "displayed-mid");
    // Only a miss is excused: a not-ours window that displayed a portrait reports it.
    let not_ours = !owned && !displayed_ok;
    let cause = format!(
        "{base_cause}{}{}",
        if short { "+short" } else { "" },
        if not_ours { "+not-ours" } else { "" }
    );
    LOADWIN_TOTAL.fetch_add(1, Ordering::SeqCst);
    if not_ours {
        LOADWIN_NOT_OURS.fetch_add(1, Ordering::SeqCst);
    } else {
        match base_cause {
            "ok-full" => {
                LOADWIN_OK_FULL.fetch_add(1, Ordering::SeqCst);
            }
            "displayed-small" => {
                LOADWIN_DISPLAYED_SMALL.fetch_add(1, Ordering::SeqCst);
            }
            "displayed-stale" => {
                LOADWIN_DISPLAYED_STALE.fetch_add(1, Ordering::SeqCst);
            }
            _ => {
                LOADWIN_MISSING.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    append_autoload_debug(format_args!(
        "PORTRAIT-LOADWIN VERDICT #{i}: cause={cause} cover_owned={} dur_ms={dur_ms} displayed={displayed} publishes={publishes} rejects={rejects} kicked={} cap_max_side={cap_side} pub_max_side={pub_side} slot_tag={slot_tag} identity={identity} native_exposure_frames={exposure} window={open_ms}..{close_ms}ms",
        owned as u8, kicked as u8
    ));
    let record = format!(
        "{{\"i\":{i},\"open_ms\":{open_ms},\"dur_ms\":{dur_ms},\"disp\":{displayed},\"pub\":{publishes},\"rej\":{rejects},\"kick\":{},\"owned\":{},\"cap_side\":{cap_side},\"pub_side\":{pub_side},\"slot\":{slot_tag},\"expo\":{exposure},\"cause\":\"{cause}\"}}",
        kicked as u8, owned as u8
    );
    let mut guard = match LOADWIN_HISTORY.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if guard.len() >= LOADWIN_HISTORY_CAP {
        guard.remove(0);
    }
    guard.push(record);
    drop(guard);
    // Arm the release; `portrait_loadwin_try_release_window_state` runs it later.
    LOADWIN_RESET_PENDING.store(1, Ordering::SeqCst);
    // Now, not `close_ms` (the last native tick, `LOADWIN_QUIET_CLOSE_MS` in the past).
    LOADWIN_RESET_PENDING_MS.store(boot_view_epoch_ms().max(1) as usize, Ordering::SeqCst);
}

/// Release the portrait pipeline's per-window state once the loading window is over and nothing is
/// still displaying its head.
///
/// Runs `loading_portrait_window_reset` for a normal load, which releases the published head,
/// crop envelope, spared renderer, pins and target slot (see that function).
///
/// Deferred past the close until `BOOT_VIEW_STOPPED`: the cover's release fade outlives the window
/// close (~710 ms in run br-20260822-184123-fa3d, with the portrait still drawing), so releasing
/// at the close would blank it mid-fade. Deferring also puts the reset after the verdict line and
/// history record, which read the counters it clears.
///
/// Make-before-break guards:
///   * a System->Quit switch in flight (`BOOT_VIEW_OWN_MENU_LOAD_ACTIVE`, set at the rearm and
///     cleared when its cover stops) is skipped, so its return-to-title window cannot wipe state
///     the character-load window needs; that window re-arms the release at its own close;
///   * inside the reset, an outstanding provisional hold keeps the bridge and crop envelope.
fn portrait_loadwin_try_release_window_state(now_ms: usize) {
    if LOADWIN_RESET_PENDING.load(Ordering::SeqCst) == 0 {
        return;
    }
    // A switch in flight waits without the grace backstop: the gap between its teardown and load
    // windows can exceed any grace period.
    if er_telemetry_core::counters::BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst) != 0 {
        return;
    }
    let cover_released = er_telemetry_core::counters::BOOT_VIEW_STOPPED.load(Ordering::SeqCst) != 0;
    let waited_ms = now_ms.saturating_sub(LOADWIN_RESET_PENDING_MS.load(Ordering::SeqCst));
    // The backstop: a cover that never armed never sets its stop latch.
    if !cover_released && waited_ms < LOADWIN_RESET_COVER_GRACE_MS {
        return;
    }
    LOADWIN_RESET_PENDING.store(0, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "portrait-loadwin: releasing portrait window state at {now_ms}ms ({waited_ms}ms after the window closed, cover_released={}) -- dropping the published head, crop envelope, pins, anim binding and spared renderer so nothing survives into gameplay",
        cover_released as u8
    ));
    // Off the render thread: the reset drains in-flight jobs for up to ~15 ms, once per window.
    crate::portrait_shared::loading_portrait_window_reset("loadwin-close");
}
