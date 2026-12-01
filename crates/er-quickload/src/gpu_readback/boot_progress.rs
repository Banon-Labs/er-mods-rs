use super::*;
use er_game_base::fnv1a::fnv1a64;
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
/// backstop release as a healthy one -- see [`boot_view_absolute_backstop`].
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

/// Optional, pre-decoded local screenshot background, resolved once per process. Decoding and the
/// pixel passes live in `er-boot-background`; this holds the cache and the lookup paths.
static BOOT_BG_IMAGE: std::sync::OnceLock<Option<er_boot_background::BootBgImage>> =
    std::sync::OnceLock::new();

/// The phase sequence this load epoch publishes. Boot walks engine bring-up through the first world;
/// a character reload cannot replay any of that, so it publishes a strictly smaller sequence and its
/// visible `N/M` denominator shrinks accordingly.
fn boot_view_phase_set() -> &'static er_loading_bar_core::PhaseSet {
    if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
        &er_loading_bar_core::RELOAD_PHASE_SET
    } else {
        &er_loading_bar_core::BOOT_PHASE_SET
    }
}
/// Fill edge the bar pauses at while the startup save picker holds the boot (the main menu phase, whose
/// creep tops out near here). `boot_view_progress` clamps the fill here while a pick is pending, then
/// lifts it the frame the pick clears the latch.
const BOOT_VIEW_SAVE_CHECK_PERMILLE: usize = 470;
/// Seamless handoff: the cover holds fully lit over the game's black gap and the loading screen's
/// fade-in, then cuts once the native loading screen is lit. Measured (run 194254 pixel telemetry):
/// native fade-in luminance plateaus around CS::LoadingScreen update hit ~12, ~1.8s after the
/// loading-table build.
const BOOT_VIEW_NATIVE_LIT_UPDATE_HITS: usize = 12;
/// After the native loading close/result and a render-ready player, keep a black overlay and fade it
/// away over the live world. This covers the final native loading fade/black edge without popping from
/// a full loading-cover frame straight into gameplay.
const BOOT_VIEW_RELEASE_FADE_MS: u64 = 640;
/// The native now-loading GFx movie plays its own `FadeOut` label over ~15 frames at 30fps
/// (root black-plate alpha 239 -> 0, frames 105..119). Then the game may still have the loading
/// movie/background as the last presented backbuffer. Hold opaque until both the authored fade window
/// and the native loading update stream have been quiet long enough that our later alpha fade reveals
/// gameplay instead of the loading art.
const BOOT_VIEW_NATIVE_GFX_FADEOUT_HOLD_MS: u64 = 600;
const BOOT_VIEW_NATIVE_LOADING_QUIET_HOLD_MS: u64 = 900;
/// Largest single-frame step the fade's pause accumulator will credit. ER presents as slowly as
/// ~5 fps while loading, so 250 ms accepts every real frame, while a render thread descheduled for
/// seconds cannot stretch the 640 ms fade.
const BOOT_VIEW_FADE_HOLD_MAX_STEP_MS: u64 = 250;
/// Total pause the release fade absorbs before it proceeds regardless. A honored hold clears once
/// `CS::LoadingScreen::Update` has been quiet for `BOOT_VIEW_NATIVE_LOADING_QUIET_HOLD_MS`, well
/// inside this. The fade is the only exit from a world-handoff cover window, so an unbounded pause
/// would be an unbounded cover.
///
/// This bounds a running fade only; a fade never entered is bounded by
/// [`boot_view_absolute_backstop`]. A true `world_handoff` does not keep frames out of the FPS bail,
/// only a started fade does (run br-20260831-160354-2513: handoff at 224208 ms, the native-loading
/// hold kept the fade from starting, the bail stopped the window at 239858 ms with `reason=2`), so
/// the composite cap must tell a finished gauge from a frozen one
/// ([`er_loading_portrait_core::native_loading_progress`]).
const BOOT_VIEW_FADE_MAX_HELD_MS: u64 = 2_000;

// ---- Absolute cover backstop ----
//
// A backstop that fires during a slow but progressing load tears the cover off mid-load, so every
// threshold sits well past the slowest load on record: a failing run's handoff at
// `handoff_seen_ms = 19117`, the 20 s own-menu composite cap, and the 120 s / 300 s reload and boot
// backstops in `scripts/capture-samechar-3x.py`.
/// Wall-clock lifetime of one cover window, from `BOOT_VIEW_WINDOW_ARM_MS` (the load request). The
/// last resort, and the only arm that works when the world clock cannot be read. Expiry raises the
/// load-error screen unless the world turned out to be live. 120 s is ~6x the 19.1 s handoff above.
const BOOT_VIEW_BACKSTOP_LIFETIME_MS: u64 = 120_000;
/// How long `GameDataMan::play_time` must rise continuously under the opaque cover before the world
/// counts as live (the primary arm). 5x the repo's `PLAY_TIME_LIVE_THRESHOLD_MS` of 1_000; a
/// healthy release lands within ~1 s of the world coming up.
const BOOT_VIEW_BACKSTOP_WORLD_LIVE_MS: u64 = 5_000;
/// Largest single-sample `play_time` rise counted as one frame of world simulation (~5 fps under
/// readback is 200 ms, so 10x headroom). A character switch replaces the clock with another
/// character's playtime, a jump of hours either way, which must not count as simulation.
const BOOT_VIEW_BACKSTOP_PT_MAX_STEP_MS: usize = 2_000;
/// A world clock flat for this long ends the current live run: a flat `play_time` window is a load
/// (`er_telemetry_core::read::epoch`), so rises across it are not summed.
const BOOT_VIEW_BACKSTOP_FLAT_RESET_MS: u64 = 1_000;
/// `BOOT_VIEW_BACKSTOP_TRIGGER` values (0 = never tripped).
const BOOT_VIEW_BACKSTOP_TRIGGER_WORLD_LIVE: usize = 1;
const BOOT_VIEW_BACKSTOP_TRIGGER_LIFETIME: usize = 2;

// Per-window backstop state. Internal sampling state only, cleared by
// `boot_view_reset_cover_window`; the counters a reader is meant to look at
// (`BOOT_VIEW_BACKSTOP_RELEASES` / `_FIRST_MS` / `_TRIGGER`) deliberately survive a rearm.
/// Epoch-ms at which the backstop tripped for the current window (0 = not tripped). A latch: once
/// set, the window is committed to the backstop release and a later flat sample cannot undo it.
static BOOT_VIEW_BACKSTOP_TRIPPED_MS: AtomicUsize = AtomicUsize::new(0);
/// Previous `play_time` sample (game ms; 0 = none yet).
static BOOT_VIEW_BACKSTOP_PT_LAST: AtomicUsize = AtomicUsize::new(0);
/// Boot-view epoch ms of the first and most recent rise in the current continuous-rise run.
static BOOT_VIEW_BACKSTOP_PT_RISE_FIRST_MS: AtomicUsize = AtomicUsize::new(0);
static BOOT_VIEW_BACKSTOP_PT_RISE_LAST_MS: AtomicUsize = AtomicUsize::new(0);

// Strip geometry (pixels; text is the 5x7 font at 2x = 10x14): a hairline bar on a dark track near
// the bottom with a dim label above; the rest of the strip is black, matching the boot frames. The
// game's own loading-bar widget cannot be reused: its menu resources are not in memory until
// ~+12.7s and the DLL must not unpack assets from disk.
pub(crate) const BOOT_VIEW_GLYPH_H: usize = er_loading_bar_core::GLYPH_H;
/// Advance per character (5px glyph + 1px gap, pre-scale).
#[allow(dead_code)] // Retained: Glyph metric pair with the live BOOT_VIEW_GLYPH_H; kept so the two are read together.
pub(crate) const BOOT_VIEW_GLYPH_ADV: usize = er_loading_bar_core::GLYPH_ADV;
/// Hairline bar, like the game's own loading bar.
const BOOT_VIEW_BAR_H: usize = 3;
/// Gap between the text row and the bar track.
const BOOT_VIEW_TEXT_BAR_GAP: usize = 5;
/// Bottom padding row so the handoff marker never touches the strip edge.
const BOOT_VIEW_PAD_BOTTOM: usize = 3;
/// Total strip height: text row, gap, bar, bottom pad.
fn boot_view_strip_height(text_scale: usize) -> usize {
    BOOT_VIEW_GLYPH_H * text_scale + BOOT_VIEW_TEXT_BAR_GAP + BOOT_VIEW_BAR_H + BOOT_VIEW_PAD_BOTTOM
}

fn boot_view_text_scale(backbuffer_h: u32) -> usize {
    // Shared with the save picker's overlay so both surfaces size text alike.
    er_loading_bar_core::boot_text_scale(backbuffer_h as usize)
}
/// Strip width = backbuffer width * NUM/DEN (clamped to a sane minimum).
const BOOT_VIEW_STRIP_W_NUM: u32 = 19;
const BOOT_VIEW_STRIP_W_DEN: u32 = 25;
const BOOT_VIEW_STRIP_MIN_W: u32 = 220;
/// Strip top edge = backbuffer height * NUM/DEN (near the bottom, where the game's own bar lives).
const BOOT_VIEW_STRIP_Y_NUM: u32 = 91;
const BOOT_VIEW_STRIP_Y_DEN: u32 = 100;

// Palette (R, G, B): off-white fill over a near-black track, dim warm-grey text, black elsewhere.
const BOOT_VIEW_RGB_BLACK: [u8; 3] = [0, 0, 0];
const BOOT_VIEW_RGB_TRACK: [u8; 3] = [26, 26, 26];
const BOOT_VIEW_RGB_FILL: [u8; 3] = [226, 223, 214];
const BOOT_VIEW_RGB_TEXT: [u8; 3] = [150, 147, 138];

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

/// True once `phase`'s semaphore has asserted for the current epoch. Pure atomic/pointer reads,
/// safe from the render thread. Keyed on phase identity, not table index, so the boot and reload
/// sequences cannot drift apart.
fn boot_phase_reached(phase: er_loading_bar_core::LoadPhase) -> bool {
    use er_loading_bar_core::LoadPhase as P;
    let reload = BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD;
    let quick_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    match phase {
        // Drawing at all proves the present hook + game swapchain are live.
        P::StartingUp => true,
        // A reload epoch exists because a slot was confirmed; the rearm is that confirmation.
        P::SwitchConfirmed => true,
        P::GameSystems => game_man_ptr_or_null() != 0,
        // The title menu starts acquiring its Scaleform resources (~12.7s), right after GameMan.
        P::AcquiringAssets => TITLE_MENU_RESOURCE_ACQUIRE_HITS.load(Ordering::SeqCst) != 0,
        // The .gfx file-open counter climbs to ~113 across the load; ascending thresholds spread
        // these two labels through it.
        P::OpeningMenuUi => TITLE_SCALEFORM_FILE_OPEN_HITS.load(Ordering::SeqCst) >= 30,
        P::BuildingMenuUi => TITLE_SCALEFORM_FILE_OPEN_HITS.load(Ordering::SeqCst) >= 70,
        // Returning to TITLE: the switch wrote menuData+0x5d and the quickload FSM left the confirm.
        P::ReturningToTitle => quick_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED,
        P::TitleReady => {
            if reload {
                // The switch FSM owns this on a reload. The boot-only press start / fade-in-skip
                // latches below are sticky for the whole process and would assert instantly.
                quick_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN
            } else {
                // Press start is bound (~40s, the title is up internally), or the fade-in skip fired.
                TITLE_PRESS_START_BIND_HITS.load(Ordering::SeqCst) != 0
                    || TITLE_FADEIN_SKIP_FIRED.load(Ordering::SeqCst)
                        != TITLE_OWNER_SCAN_START_ADDRESS
            }
        }
        P::PreparingSave => {
            if reload {
                quick_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_AUTOLOAD_HANDOFF
            } else {
                // Menu opened internally: the own-stepper latch, or the network-check shortcircuit
                // (~10ms after the natural menu-open on the product path).
                PRODUCT_CORE_LAST_MENU_OPENED_LATCH.load(Ordering::SeqCst) != 0
                    || NETWORK_CHECK_SHORTCIRCUIT_COUNT.load(Ordering::SeqCst) != 0
            }
        }
        P::LoadingSave => boot_view_load_confirmed_this_epoch(),
        // Epoch-relative (the epoch reset clears their counters). The boot epoch also gates on a
        // load request so the boot-to-title loading screen cannot fill the bar.
        P::BuildingWorld | P::StreamingWorld | P::FinalizingWorld | P::EnteringWorld => {
            (reload || boot_view_load_flow_requested()) && boot_world_phase_reached(phase)
        }
    }
}

/// The world-load phases, keyed off the game's native CS::LoadingScreen so they assert on every load
/// path (normal autoload and own-menu switch), independent of the profile-table build. Pure atomic
/// reads; safe from the render thread.
fn boot_world_phase_reached(phase: er_loading_bar_core::LoadPhase) -> bool {
    use er_loading_bar_core::LoadPhase as P;
    let update_hits = LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst);
    let progress = LOADING_SCREEN_BAR_PROGRESS_PERMILLE.load(Ordering::SeqCst);
    let close_hits = LOADING_SCREEN_CLOSE_SENT_HITS.load(Ordering::SeqCst);
    match phase {
        P::BuildingWorld => update_hits != 0,
        P::StreamingWorld => progress > 0,
        P::FinalizingWorld => progress >= 500,
        // Gauge near-complete, or a close on a finished (or absent) gauge. A reload's loading
        // screen sends a close at gauge frame 1/500, so a bare `close_hits != 0` fires early (run
        // samechar-3x-threedll-20260730-082930: fill jumped 48% -> 91% ~1s into the reload).
        P::EnteringWorld => {
            let max_frame = LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst);
            let cur_frame = LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst);
            progress >= 900 || (close_hits != 0 && np::gauge_done(cur_frame, max_frame))
        }
        _ => false,
    }
}

fn boot_view_player_render_ready() -> bool {
    let Ok(player) = (unsafe { PlayerIns::local_player_mut() }) else {
        return false;
    };
    let chr_model_ins = player.chr_ins.chr_model_ins.as_ptr() as usize;
    let chr_ctrl = player.chr_ins.chr_ctrl.as_ptr() as usize;
    chr_model_ins != TITLE_OWNER_SCAN_START_ADDRESS
        && chr_ctrl != TITLE_OWNER_SCAN_START_ADDRESS
        && player.chr_ins.chr_flags1c4.is_render_group_enabled()
        && player.chr_ins.chr_flags1c5.enable_render()
}

/// The local player carries a loaded character (model + controller built). Unlike the render flags
/// of [`boot_view_player_render_ready`], which spike for ~2 s at a load's tail, this stays true.
fn boot_view_player_loaded() -> bool {
    unsafe { PlayerIns::local_player_mut() }
        .map(|player| {
            player.chr_ins.chr_model_ins.as_ptr() as usize != TITLE_OWNER_SCAN_START_ADDRESS
                && player.chr_ins.chr_ctrl.as_ptr() as usize != TITLE_OWNER_SCAN_START_ADDRESS
        })
        .unwrap_or(false)
}

/// Is the game ready to be revealed?
///
/// The two facts are "the player model is render-enabled" and "the native loading screen is
/// finishing", and they occur seconds apart (render-ready at +27491ms in run
/// slot-portrait-proof-20260731-115718, the native close later), so each is latched for the window
/// and the release fires once both were seen. `can_move_handoff` is an immediate release, written
/// only by the proof-only can-move probe, never in a normal session.
fn boot_view_cover_release_ready(can_move_handoff: bool) -> bool {
    use er_telemetry_core::counters::{
        BOOT_VIEW_RELEASE_NATIVE_DONE_SEEN, BOOT_VIEW_RELEASE_READY_MS,
        BOOT_VIEW_RELEASE_RENDER_READY_SEEN, BOOT_VIEW_SEMANTIC_RELEASES,
    };
    // Second-screen gate, above `can_move_handoff` on purpose: at a switch's arm frame
    // `CAN_MOVE_CONFIRMED && MOVE_PROBE_EPOCH == cur_load_epoch` still describes the outgoing world
    // (br-20260905-234626-ce9a: `can_move_handoff=true fresh_deser=0 move_epoch=0` at arm, cover
    // stopped after 689 ms, before the incoming loading screen opened).
    //
    // Cover from the first plate to the character load's plate fading out.
    // `LOADING_SCREEN_COMPLETED_CLOSE_HITS` is reset per window and counts finishes whose gauge is at
    // 500/500, so `>= 1` means the character load's own screen finished.
    if er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_SECOND_SCREEN.load(Ordering::SeqCst)
        != 0
    {
        // Counts completed plates, not all plates: the ProfileSelect switch shows one plate per
        // window (`loadscreen_builds` +1 per window, `frame=500/500`), while a two-plate switch's
        // teardown finishes at `frame=1/500` (br-20260905-235624-a149) and does not count.
        let screens =
            er_telemetry_core::counters::LOADING_SCREEN_COMPLETED_CLOSE_HITS.load(Ordering::SeqCst);
        er_telemetry_core::counters::BOOT_VIEW_NATIVE_SCREENS_SEEN.store(screens, Ordering::SeqCst);
        if !er_loading_portrait_core::native_loading_progress::switch_cover_may_release(screens) {
            er_telemetry_core::counters::BOOT_VIEW_RELEASE_HELD_FOR_SECOND_SCREEN
                .fetch_add(1, Ordering::SeqCst);
            // Both release facts are true during the teardown plate; clear them so they must be
            // observed again against the character load.
            BOOT_VIEW_RELEASE_RENDER_READY_SEEN.store(0, Ordering::SeqCst);
            BOOT_VIEW_RELEASE_NATIVE_DONE_SEEN.store(0, Ordering::SeqCst);
            return false;
        }
        // Release without falling through: the confirm gate below waits on
        // `SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT`, which never moves on the ProfileSelect
        // path (`fresh_deser=0` throughout br-20260905-235624-a149), and the finished plate already
        // proves the character load it stands for.
        er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_CONFIRM.store(0, Ordering::SeqCst);
        return true;
    }
    if can_move_handoff {
        return true;
    }
    // Character-load gate. A two-screen switch (return-to-title teardown, then the character load)
    // satisfies both facts during the teardown (run slot-portrait-proof-20260731-122038: released at
    // 28047ms in the teardown, the load at ~42513ms ran uncovered). Hold until the fresh-deser count
    // bumps at the reload's deserialize; it has not at arm time (see
    // `rearm_boot_progress_for_own_menu_load`). While held, clear both latches so they must be seen
    // again against the character load.
    if er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_CONFIRM.load(Ordering::SeqCst) != 0 {
        let baseline =
            er_telemetry_core::counters::BOOT_VIEW_RELEASE_CONFIRM_BASELINE.load(Ordering::SeqCst);
        let fresh_deser =
            crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
        if fresh_deser <= baseline {
            er_telemetry_core::counters::BOOT_VIEW_RELEASE_HELD_FOR_CONFIRM
                .fetch_add(1, Ordering::SeqCst);
            BOOT_VIEW_RELEASE_RENDER_READY_SEEN.store(0, Ordering::SeqCst);
            BOOT_VIEW_RELEASE_NATIVE_DONE_SEEN.store(0, Ordering::SeqCst);
            return false;
        }
    }
    // The ready signal must still be true once the gate above opens. Render-ready is transient:
    // true for ~2 sampled seconds at each load's tail (permille 990-1000; runs 20260731-115718,
    // -122038, -125800), which the gate discards while holding. Per-epoch world-live is preferred
    // when present, but a probe that tears down soon after the world appears never reaches it
    // (runs -125800, -130326: `play_time_live=false`).
    let cur_load_epoch =
        crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
    let epoch_world_live = cur_load_epoch != 0
        && crate::constants::BOOT_VIEW_EPOCH_WORLD_LIVE.load(Ordering::SeqCst) == cur_load_epoch;
    // A loaded local character is reachable and persistent (runs -125800 and -130326 ended
    // `player_present=true` while world-live stayed false). It cannot reveal early: the gate above
    // blocks everything before the confirm, and the release also needs the native-done latch.
    let player_loaded = boot_view_player_loaded();
    if epoch_world_live || player_loaded || boot_view_player_render_ready() {
        BOOT_VIEW_RELEASE_RENDER_READY_SEEN.store(1, Ordering::SeqCst);
    }
    // The game's own "this loading screen is going away" signals. The Scaleform fadeout is not one:
    // it landed after the release in both windows of the validating run (release 28047ms vs
    // fadeout 28569ms), and a burst of 64 "fadeout" label stamps lands during return-to-title. The
    // gauge must be asked, as in `boot_world_phase_reached(EnteringWorld)`: a reload's transient
    // screen closes at `frame=1/500` (run br-20260831-160354-2513 latched a release 17 s early, which
    // also stood the backstop down).
    if np::release_native_done(
        LOADING_SCREEN_CLOSE_SENT_HITS.load(Ordering::SeqCst),
        LOADING_SCREEN_BAR_PROGRESS_PERMILLE.load(Ordering::SeqCst),
        LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst),
        LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst),
    ) {
        BOOT_VIEW_RELEASE_NATIVE_DONE_SEEN.store(1, Ordering::SeqCst);
    }
    let ready = BOOT_VIEW_RELEASE_RENDER_READY_SEEN.load(Ordering::SeqCst) != 0
        && BOOT_VIEW_RELEASE_NATIVE_DONE_SEEN.load(Ordering::SeqCst) != 0;
    if ready && BOOT_VIEW_RELEASE_READY_MS.load(Ordering::SeqCst) == 0 {
        let now_ms = boot_view_epoch_ms().max(1) as usize;
        BOOT_VIEW_RELEASE_READY_MS.store(now_ms, Ordering::SeqCst);
        let n = BOOT_VIEW_SEMANTIC_RELEASES.fetch_add(1, Ordering::SeqCst) + 1;
        // A release before the switch's character load began is a defect; counted for the harness.
        let require =
            er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_CONFIRM.load(Ordering::SeqCst);
        let baseline =
            er_telemetry_core::counters::BOOT_VIEW_RELEASE_CONFIRM_BASELINE.load(Ordering::SeqCst);
        let fresh_deser =
            crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
        let before_confirm = require != 0 && fresh_deser <= baseline;
        if before_confirm {
            er_telemetry_core::counters::BOOT_VIEW_RELEASE_BEFORE_CONFIRM
                .fetch_add(1, Ordering::SeqCst);
        }
        append_autoload_debug(format_args!(
            "boot-view: COVER RELEASE #{n} at {now_ms}ms -- render-ready and native loading screen finishing both latched this window (the real handoff; no bail needed) require_confirm={require} fresh_deser={fresh_deser} baseline={baseline} before_confirm={before_confirm}"
        ));
    }
    ready
}

/// Wall-clock ms over which `GameDataMan::play_time` has been rising continuously, sampled once per
/// composited frame. 0 whenever there is no such run.
///
/// A span of plausible rises, not a total delta: on an own-menu switch the arm-time clock belongs to
/// the outgoing character, so the incoming one's deserialize is one implausible step that resets the
/// run.
fn boot_view_backstop_world_live_dwell_ms(now_ms: u64) -> u64 {
    let gdm = crate::game_data_man_ptr_or_null();
    // A pointer walk, not a counter any detour writes.
    let play_time = if gdm == 0 {
        0
    } else {
        unsafe { crate::safe_read_usize(gdm + crate::GAME_DATA_MAN_PLAY_TIME_A0_OFFSET) }
            .map_or(0, |value| value & 0xffff_ffff)
    };
    let prev = BOOT_VIEW_BACKSTOP_PT_LAST.swap(play_time, Ordering::SeqCst);
    let now = now_ms.max(1) as usize;
    let step = play_time.saturating_sub(prev);
    let rose = play_time != 0 && prev != 0 && step != 0;
    // Unreadable, backwards, or a jump no frame can make (no character yet, or a different one).
    if play_time == 0 || play_time < prev || step > BOOT_VIEW_BACKSTOP_PT_MAX_STEP_MS {
        BOOT_VIEW_BACKSTOP_PT_RISE_FIRST_MS.store(0, Ordering::SeqCst);
        BOOT_VIEW_BACKSTOP_PT_RISE_LAST_MS.store(0, Ordering::SeqCst);
        return 0;
    }
    if rose {
        BOOT_VIEW_BACKSTOP_PT_RISE_LAST_MS.store(now, Ordering::SeqCst);
        let _ = BOOT_VIEW_BACKSTOP_PT_RISE_FIRST_MS.compare_exchange(
            0,
            now,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
    let first = BOOT_VIEW_BACKSTOP_PT_RISE_FIRST_MS.load(Ordering::SeqCst) as u64;
    let last = BOOT_VIEW_BACKSTOP_PT_RISE_LAST_MS.load(Ordering::SeqCst) as u64;
    if first == 0 || last == 0 {
        return 0;
    }
    // A step of 0 is ordinary (two presents in one game tick); only a sustained flat window ends it.
    if now_ms.saturating_sub(last) >= BOOT_VIEW_BACKSTOP_FLAT_RESET_MS {
        BOOT_VIEW_BACKSTOP_PT_RISE_FIRST_MS.store(0, Ordering::SeqCst);
        BOOT_VIEW_BACKSTOP_PT_RISE_LAST_MS.store(0, Ordering::SeqCst);
        return 0;
    }
    last.saturating_sub(first)
}

/// The backstop's world-live arm, as of this frame's sample: the world has simulated for
/// `BOOT_VIEW_BACKSTOP_WORLD_LIVE_MS` with a character loaded.
///
/// On an own-menu switch the outgoing world keeps simulating through the return-to-title teardown,
/// so this arm stays shut until the character load has begun (the same fresh-deser advance
/// `boot_view_cover_release_ready` holds on). The boot epoch clears
/// `BOOT_VIEW_RELEASE_REQUIRE_CONFIRM`. The wall-clock arm is not gated: it must survive a switch
/// that never deserializes.
fn boot_view_backstop_world_live(world_live_ms: u64) -> bool {
    let confirm_pending = er_telemetry_core::counters::BOOT_VIEW_RELEASE_REQUIRE_CONFIRM
        .load(Ordering::SeqCst)
        != 0
        && crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst)
            <= er_telemetry_core::counters::BOOT_VIEW_RELEASE_CONFIRM_BASELINE
                .load(Ordering::SeqCst);
    !confirm_pending
        && world_live_ms >= BOOT_VIEW_BACKSTOP_WORLD_LIVE_MS
        && boot_view_player_loaded()
}

/// [`boot_view_backstop_world_live`] as of the last composited frame. The backstop's trigger is
/// latched per window, so a window whose lifetime arm tripped first reads this to learn that the
/// world arrived after all.
static BOOT_VIEW_BACKSTOP_WORLD_LIVE_NOW: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The save picker this cover draws, as its stop decisions see it.
fn boot_view_cover_picker() -> np::CoverPicker {
    if save_picker_overlay_presentable() {
        np::CoverPicker::Presentable
    } else if save_picker_overlay_active() {
        np::CoverPicker::Empty
    } else {
        np::CoverPicker::None
    }
}

/// Absolute backstop: has this cover window failed so completely that it must be torn down by
/// force? Returns the per-window latch, true until the window re-arms.
///
/// Both normal exits sit downstream of the CS::LoadingScreen detour: the release fade needs
/// [`boot_view_cover_release_ready`]'s native-done half, fed only by that detour, and the FPS bail
/// runs only for own-menu epochs. With that detour uninstalled a boot-epoch cover full-cleared every
/// Present indefinitely (`present_full_clear_hits = 5001` vs `present_hook_hits = 4794`,
/// `release_native_done_seen = 0`). So both arms here are pointer walks, never detour-written
/// counters: `GameDataMan::play_time` rising (flat during loads, `er_telemetry_core::read::epoch`)
/// with a loaded character, and the wall clock as last resort. A window whose only expired arm is
/// the clock gets the load-error screen (`np::cover_exit_verdict`).
///
/// While `release_reachable` (`world_handoff`) is true the normal path owns the window and this only
/// samples.
fn boot_view_absolute_backstop(now_ms: u64, release_reachable: bool) -> bool {
    // Sample every frame: skipping frames would put holes in the continuous-rise run.
    let world_live_ms = boot_view_backstop_world_live_dwell_ms(now_ms);
    let world_live = boot_view_backstop_world_live(world_live_ms);
    BOOT_VIEW_BACKSTOP_WORLD_LIVE_NOW.store(world_live, Ordering::SeqCst);
    if BOOT_VIEW_BACKSTOP_TRIPPED_MS.load(Ordering::SeqCst) != 0 {
        return true;
    }
    if release_reachable {
        return false;
    }
    // `BOOT_VIEW_WINDOW_ARM_MS` is 0 until the load request stamps it; 0 means the cover is still
    // over the pre-Continue title, where the user may dwell indefinitely.
    let arm_ms = BOOT_VIEW_WINDOW_ARM_MS.load(Ordering::SeqCst) as u64;
    let armed_ms = if arm_ms == 0 {
        0
    } else {
        now_ms.saturating_sub(arm_ms)
    };
    let lifetime = armed_ms >= BOOT_VIEW_BACKSTOP_LIFETIME_MS;
    if !(world_live || lifetime) {
        return false;
    }
    let now = now_ms.max(1) as usize;
    if BOOT_VIEW_BACKSTOP_TRIPPED_MS
        .compare_exchange(0, now, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // Another Present thread tripped it on the same frame; it owns the log line.
        return true;
    }
    let trigger = if world_live {
        BOOT_VIEW_BACKSTOP_TRIGGER_WORLD_LIVE
    } else {
        BOOT_VIEW_BACKSTOP_TRIGGER_LIFETIME
    };
    er_telemetry_core::counters::BOOT_VIEW_BACKSTOP_TRIGGER.store(trigger, Ordering::SeqCst);
    let _ = er_telemetry_core::counters::BOOT_VIEW_BACKSTOP_FIRST_MS.compare_exchange(
        0,
        now,
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    let n =
        er_telemetry_core::counters::BOOT_VIEW_BACKSTOP_RELEASES.fetch_add(1, Ordering::SeqCst) + 1;
    // Once per window (the latch above), so an unconditional log line is affordable.
    append_autoload_debug(format_args!(
        "boot-view: ABSOLUTE BACKSTOP #{n} at {now}ms -- THIS IS A DEFECT, NOT A HEALTHY RELEASE. The cover window had no reachable exit and is being force-released through the fade (trigger={trigger} world_live_ms={world_live_ms} armed_ms={armed_ms} arm_ms={arm_ms} epoch_kind={} epoch_seq={} own_menu={} render_ready_seen={} native_done_seen={} handoff_seen_ms={} fade_start_ms={} draws={} full_clears={} permille={}). native_done_seen=0 here means the CS::LoadingScreen detour never wrote; investigate the hook install, not the cover.",
        BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst),
        BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst),
        BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst),
        er_telemetry_core::counters::BOOT_VIEW_RELEASE_RENDER_READY_SEEN.load(Ordering::SeqCst),
        er_telemetry_core::counters::BOOT_VIEW_RELEASE_NATIVE_DONE_SEEN.load(Ordering::SeqCst),
        BOOT_VIEW_HANDOFF_SEEN_MS.load(Ordering::SeqCst),
        BOOT_VIEW_FADE_START_MS.load(Ordering::SeqCst),
        BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst),
        BOOT_VIEW_PRESENT_FULL_CLEAR_HITS.load(Ordering::SeqCst),
        BOOT_VIEW_LAST_PERMILLE.load(Ordering::SeqCst),
    ));
    true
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

/// One-way release fade: record a native-loading hold that went true again after the fade started.
///
/// `native_gfx_hold_pending` is rebuilt every frame from two recency predicates: a Scaleform
/// fade-out stamp within `BOOT_VIEW_NATIVE_GFX_FADEOUT_HOLD_MS`, or a `CS::LoadingScreen::Update`
/// tick within `BOOT_VIEW_NATIVE_LOADING_QUIET_HOLD_MS`. 98 of the 106 vanilla menu `.gfx` movies
/// carry a `FadeOut` label (including `02_000_ingametop.gfx`, the pause menu), so a label match is
/// no loading-screen signal; falling back to the opaque path (`draw_portrait: true`) mid-fade
/// redrew the portrait at full alpha. Once `BOOT_VIEW_FADE_START_MS` is set the fade owns the
/// window:
///
///   * the Scaleform half is a start gate only; it stamps only for
///     `LOADING_SCREEN_LAST_THIS + LOADING_SCREEN_FADEOUT_CLIP_OFFSET`, and other movies' labels land
///     in `LOADING_SCREEN_GFX_FADEOUT_FOREIGN_HITS`.
///   * the `CS::LoadingScreen::Update` half stays live, but only for ticks past
///     `BOOT_VIEW_FADE_START_LS_UPDATE_HITS` (only the loading-screen detour writes that counter).
///
/// An honored hold pauses the fade at its current alpha ([`boot_view_fade_hold_tick`]). It is
/// expected to stay at 0: the fade starts after 900 ms of quiet, and a new load re-arms the window.
fn boot_view_note_fade_hold_reassert(
    now_ms: usize,
    honored: bool,
    fadeout_pending: bool,
    update_quiet_pending: bool,
    ls_ticked_since_fade_start: bool,
) {
    let n = BOOT_VIEW_FADE_HOLD_REASSERTS.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = BOOT_VIEW_FADE_HOLD_REASSERTS_FIRST_MS.compare_exchange(
        0,
        now_ms,
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    if honored {
        BOOT_VIEW_FADE_HOLD_HONORED.fetch_add(1, Ordering::SeqCst);
    } else {
        BOOT_VIEW_FADE_HOLD_REFUSED.fetch_add(1, Ordering::SeqCst);
    }
    // Log the first frame of each contiguous run only: one stamp holds the window for up to 600 ms.
    if BOOT_VIEW_FADE_HOLD_REASSERT_RUN.fetch_add(1, Ordering::SeqCst) != 0 {
        return;
    }
    append_autoload_debug(format_args!(
        "boot-view: FADE HOLD RE-ASSERT #{n} at {now_ms}ms -- the native-loading hold went true again {}ms into a release fade that had already started (honored={honored} fadeout_pending={fadeout_pending} update_quiet_pending={update_quiet_pending} ls_ticked_since_fade_start={ls_ticked_since_fade_start} alpha={} held_ms={}); refused holds are an over-matched Scaleform \"fadeout\" label from some other movie and the fade carries on, honored ones pause it",
        (now_ms as u64).saturating_sub(BOOT_VIEW_FADE_START_MS.load(Ordering::SeqCst) as u64),
        BOOT_VIEW_FADE_LAST_ALPHA.load(Ordering::SeqCst),
        BOOT_VIEW_FADE_HELD_MS.load(Ordering::SeqCst),
    ));
}

/// Accumulate the time the release fade spends paused by an honored hold, and return the total the
/// fade clock should subtract.
///
/// Differences consecutive paused frames, so nothing needs unwinding when a hold ends; `_TICK_MS` is
/// cleared on unpaused frames so a new pause's first frame credits nothing. The returned total is
/// clamped to `BOOT_VIEW_FADE_MAX_HELD_MS`; the stored one is not.
fn boot_view_fade_hold_tick(now_ms: u64, held: bool) -> u64 {
    let stamp = if held { now_ms.max(1) as usize } else { 0 };
    let prev = BOOT_VIEW_FADE_HOLD_TICK_MS.swap(stamp, Ordering::SeqCst) as u64;
    if !held || prev == 0 {
        return (BOOT_VIEW_FADE_HELD_MS.load(Ordering::SeqCst) as u64)
            .min(BOOT_VIEW_FADE_MAX_HELD_MS);
    }
    let step = now_ms
        .saturating_sub(prev)
        .min(BOOT_VIEW_FADE_HOLD_MAX_STEP_MS);
    let total = BOOT_VIEW_FADE_HELD_MS.fetch_add(step as usize, Ordering::SeqCst) as u64 + step;
    total.min(BOOT_VIEW_FADE_MAX_HELD_MS)
}

/// Count an opaque cover draw that reached the backbuffer while this window's release fade was
/// already running and had not yet completed. [`boot_view_note_draw_after_stop`] and the
/// `cover_plate_visible_after_release` watch open only once `BOOT_VIEW_STOPPED` latches, so they
/// cannot see this (run br-20260822-184123-fa3d: ten opaque draws inside a fade window).
///
/// Expected 0; a nonzero value means a path back to the opaque rasterizer survived, and `_FIRST_MS`
/// minus `oracle_boot_view_fade_start_ms` says how far into the fade it was.
fn boot_view_note_nonfade_draw_during_fade() {
    if BOOT_VIEW_FADE_START_MS.load(Ordering::SeqCst) == 0
        || BOOT_VIEW_STOPPED.load(Ordering::SeqCst) != 0
    {
        return;
    }
    let n = BOOT_VIEW_NONFADE_DRAW_DURING_FADE.fetch_add(1, Ordering::SeqCst) + 1;
    let now_ms = boot_view_epoch_ms().max(1) as usize;
    let _ = BOOT_VIEW_NONFADE_DRAW_DURING_FADE_FIRST_MS.compare_exchange(
        0,
        now_ms,
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    // First of the window only: this runs inside Present.
    if n == 1 {
        append_autoload_debug(format_args!(
            "boot-view: NON-FADE DRAW DURING FADE at {now_ms}ms -- the OPAQUE cover path (draw_portrait=true) drew {}ms into the release fade, which is the 2026-08-22 \"portrait comes back briefly\" defect (fade_start_ms={} last_alpha={} hold_reasserts={} refused={} honored={})",
            (now_ms as u64).saturating_sub(BOOT_VIEW_FADE_START_MS.load(Ordering::SeqCst) as u64),
            BOOT_VIEW_FADE_START_MS.load(Ordering::SeqCst),
            BOOT_VIEW_FADE_LAST_ALPHA.load(Ordering::SeqCst),
            BOOT_VIEW_FADE_HOLD_REASSERTS.load(Ordering::SeqCst),
            BOOT_VIEW_FADE_HOLD_REFUSED.load(Ordering::SeqCst),
            BOOT_VIEW_FADE_HOLD_HONORED.load(Ordering::SeqCst),
        ));
    }
}

/// Detector for a cover draw after the window latched stopped; expected 0 for the process.
///
/// Called at both composite counter sites, reading `BOOT_VIEW_STOPPED` before the frame's own store.
/// `BOOT_VIEW_STOPPED`, not `BOOT_VIEW_FADE_COMPLETE_MS`, because the FPS-bail exit never sets the
/// latter.
///
/// It can over-report: both stop stores precede taking `BOOT_VIEW_DRAW_BUSY`, so the pump and
/// render threads inside the composite together could race. The log carries `stop_ms`: a
/// same-instant stop is that race.
fn boot_view_note_draw_after_stop(site: &str) {
    if BOOT_VIEW_STOPPED.load(Ordering::SeqCst) == 0 {
        return;
    }
    let n =
        er_telemetry_core::counters::BOOT_VIEW_DRAW_AFTER_STOP.fetch_add(1, Ordering::SeqCst) + 1;
    er_telemetry_core::counters::BOOT_VIEW_DRAW_AFTER_STOP_TOTAL.fetch_add(1, Ordering::SeqCst);
    let now_ms = boot_view_epoch_ms().max(1) as usize;
    let _ = er_telemetry_core::counters::BOOT_VIEW_DRAW_AFTER_STOP_FIRST_MS.compare_exchange(
        0,
        now_ms,
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    // First of the window only: this runs inside Present.
    if n == 1 {
        append_autoload_debug(format_args!(
            "boot-view: DRAW AFTER STOP at {now_ms}ms site={site} -- the cover composited a frame with BOOT_VIEW_STOPPED already set (stop_reason={} stop_ms={} epoch_seq={}); the 2026-08-22 \"our compositor did not draw it\" diagnosis does not hold",
            BOOT_VIEW_STOP_REASON.load(Ordering::SeqCst),
            er_telemetry_core::counters::BOOT_VIEW_STOP_MS.load(Ordering::SeqCst),
            BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst),
        ));
    }
}

/// Snapshot everything the post-release watch measures deltas against, at the instant the cover
/// latches stopped. Called from both stop sites (release fade and FPS bail).
fn boot_view_stamp_stop_baselines(now_ms: usize) {
    er_telemetry_core::counters::BOOT_VIEW_STOP_MS.store(now_ms.max(1), Ordering::SeqCst);
    // A new watch starts with a clean run, or a stale count would corrupt `_max_run`. The
    // cumulative frame/first/last counters are session totals and survive.
    er_telemetry_core::counters::COVER_PLATE_VISIBLE_AFTER_RELEASE_CUR_RUN
        .store(0, Ordering::SeqCst);
    er_telemetry_core::counters::BOOT_VIEW_STOP_LS_UPDATE_BASELINE.store(
        LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    er_telemetry_core::counters::BOOT_VIEW_STOP_LS_FADEOUT_BASELINE.store(
        LOADING_SCREEN_GFX_FADEOUT_HITS.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    // Total-load witness, read only by `er_telemetry_core::counters::cover_owns_current_loading_screen`.
    er_telemetry_core::counters::BOOT_VIEW_STOP_LOAD_WITNESS.store(
        SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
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

fn boot_view_progress() -> (usize, usize) {
    boot_view_rearm_for_first_load_request_if_needed();
    let set = boot_view_phase_set();
    // Highest phase with evidence, then downward closure over 0..=highest: the sequence is ordered,
    // so reaching phase k proves every earlier phase.
    //
    // Epoch fence: the game thread's epoch reset zeroes the mask and the `LOADING_SCREEN_*` counters
    // while this samples on the render thread, so a sample of the outgoing load must not store its
    // mask after the reset (run br-20260905-221201-969c: three switches inherited `mask 0x1ff`,
    // `0x7f` and `0x3`).
    let epoch_at_sample = BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst);
    let mut highest = 0usize;
    for i in 0..set.len() {
        if boot_phase_reached(set.phase(i)) {
            highest = i;
        }
    }
    // A frame can straddle the epoch swap; masking to the active set's width keeps `idx` in range.
    let set_mask = (1usize << set.len()) - 1;
    let prev_mask = BOOT_VIEW_REACHED_MASK.load(Ordering::SeqCst) & set_mask;
    let mask = prev_mask | ((1usize << (highest + 1)) - 1);
    let idx = ((usize::BITS - 1 - mask.max(1).leading_zeros()) as usize).min(set.main_total());
    let now_ms = boot_view_epoch_ms();
    if mask != prev_mask && BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst) == epoch_at_sample {
        BOOT_VIEW_REACHED_MASK.store(mask, Ordering::SeqCst);
        for i in 0..set.len() {
            if mask & (1 << i) != 0 && prev_mask & (1 << i) == 0 {
                append_autoload_debug(format_args!(
                    "boot-view: milestone -> {} (idx {i}/{}, mask 0x{mask:x})",
                    set.label(i),
                    set.main_total(),
                ));
            }
        }
    }
    if BOOT_VIEW_MILESTONE_IDX.swap(idx, Ordering::SeqCst) != idx {
        BOOT_VIEW_IDX_CHANGED_MS.store(now_ms, Ordering::SeqCst);
    }
    let base = set.base_permille(idx);
    let next = set.next_permille(idx);
    let gap = next.saturating_sub(base);
    // Substep-driven fill: the active phase's substeps are RAM semaphores. `sub_i` is 1-based (the
    // substep in progress), so `sub_i - 1` is the count completed.
    let (_, sub_i, sub_max) = boot_view_phase_submilestone(set.phase(idx));
    let done = sub_i.saturating_sub(1).min(sub_max);
    let sub_fill = base + gap * done / sub_max.max(1);
    // Never estimate from a clock: a stalled phase must look stalled. A phase with no substeps holds
    // at its base, labelled `<phase-specific label> 1/1`.
    let pm = sub_fill.min(next).min(1000);
    // While the startup save picker holds the boot, pause at the preparing-save edge.
    let pm = if missing_save_selection_pending() {
        pm.min(BOOT_VIEW_SAVE_CHECK_PERMILLE)
    } else {
        pm
    };
    // World-load tail: drive the fill from the game's Gauge_3 progress, mapped above this epoch's
    // building-world floor. Triggered by the phase walk, not the handoff latch, which can assert
    // within a frame of a reload arming.
    let native = LOADING_SCREEN_BAR_PROGRESS_PERMILLE
        .load(Ordering::SeqCst)
        .min(1000);
    let world_idx = set
        .index_of(er_loading_bar_core::LoadPhase::BuildingWorld)
        .unwrap_or(0);
    let pm = if idx >= world_idx || native > 0 {
        let floor = set.base_permille_of(er_loading_bar_core::LoadPhase::BuildingWorld);
        pm.max(floor + native * (1000 - floor) / 1000)
    } else {
        pm
    };
    // Monotonic display: an idx re-latch or timer wobble must never walk the bar backwards.
    let shown = BOOT_VIEW_LAST_PERMILLE
        .fetch_max(pm, Ordering::SeqCst)
        .max(pm);
    (idx, shown)
}

/// Is a Terms of Service prompt on screen right now? The ToS ctor hook latches the object and its
/// vtable; the object still carrying that vtable is the prompt alive. `safe_read_usize` tolerates
/// the read landing on freed memory after teardown.
fn boot_view_tos_prompt_is_live() -> bool {
    let this = er_title_flow::POLICY_TOS_TITLE_LAST_THIS.load(Ordering::SeqCst);
    let vtable = er_title_flow::POLICY_TOS_TITLE_LAST_VTABLE.load(Ordering::SeqCst);
    if this == 0 || this == TITLE_OWNER_SCAN_START_ADDRESS || vtable == 0 {
        return false;
    }
    let live = unsafe { crate::safe_read_usize(this) };
    live == Some(vtable)
}

fn boot_view_label_hash(text: &str) -> usize {
    fnv1a64(text.as_bytes()) as usize
}

fn boot_view_single_submilestone(label: &'static str) -> (&'static str, usize, usize) {
    (label, 1, 1)
}

fn boot_view_counter_submilestone(
    label: &'static str,
    current: usize,
    max: usize,
    fallback: &'static str,
) -> (&'static str, usize, usize) {
    if current == 0 || max == 0 {
        boot_view_single_submilestone(fallback)
    } else {
        (label, current.min(max), max)
    }
}

fn boot_view_first_pending_substep(
    substeps: &[(bool, &'static str)],
) -> (&'static str, usize, usize) {
    let total = substeps.len().max(1);
    for (idx, (ok, label)) in substeps.iter().enumerate() {
        if !*ok {
            return (*label, idx + 1, total);
        }
    }
    ("COMPLETE", total, total)
}

fn boot_view_world_gauge_submilestone(fallback: &'static str) -> (&'static str, usize, usize) {
    let current = LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst);
    let max = LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst);
    if LOADING_SCREEN_BAR_ENABLED.load(Ordering::SeqCst) != 0 && max != 0 {
        ("WORLD LOADING", current.min(max), max)
    } else {
        boot_view_single_submilestone(fallback)
    }
}

fn boot_view_entering_world_submilestone() -> (&'static str, usize, usize) {
    let request_code = SWITCH_ORACLE_REQUEST_CODE.load(Ordering::SeqCst);
    let mms_step = SWITCH_ORACLE_MMS_STEP.load(Ordering::SeqCst);
    let current_epoch = SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
    let bar_terminal = LOADING_SCREEN_BAR_PROGRESS_PERMILLE.load(Ordering::SeqCst) >= 998
        || (LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst) != 0
            && LOADING_SCREEN_BAR_CURRENT_FRAME.load(Ordering::SeqCst)
                >= LOADING_SCREEN_BAR_MAX_FRAME.load(Ordering::SeqCst));
    let ls730_held = SWITCH_ORACLE_LOADING_FIELD10.load(Ordering::SeqCst) != 0;
    let ls731_clear = SWITCH_ORACLE_LOADING_FIELD11.load(Ordering::SeqCst) == 0;
    let loading_close_sent = LOADING_SCREEN_CLOSE_SENT.load(Ordering::SeqCst) != 0
        || SWITCH_ORACLE_LOADING_FIELD11.load(Ordering::SeqCst) != 0;
    // The two post-finish InGameStep stages ride here, as substeps of the phase they belong to.
    let request_started = request_code >= INGAMESTEP_REQUEST_CODE_MAP_FINISH;
    let request_stable = request_code >= INGAMESTEP_REQUEST_CODE_IN_WORLD;
    let menu_job_present = SWITCH_ORACLE_MENU_JOB_PRESENT.load(Ordering::SeqCst) != 0;
    let player_present = SWITCH_ORACLE_PLAYER_PRESENT.load(Ordering::SeqCst) != 0;
    let movemap_done = request_stable || mms_step >= MOVEMAPSTEP_STEP_FINISH_INDEX;
    let movement_proven = CAN_MOVE_CONFIRMED.load(Ordering::SeqCst)
        && MOVE_PROBE_EPOCH.load(Ordering::SeqCst) == current_epoch;
    if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
        boot_view_first_pending_substep(&[
            (bar_terminal, "LOAD BAR FULL"),
            (ls730_held, "LOAD SCREEN UP"),
            (ls731_clear, "CLOSE HANDSHAKE"),
            (movemap_done, "MAP STEP DONE"),
            (request_stable, "WORLD HANDOFF"),
            (menu_job_present, "GAME UI LIVE"),
            (player_present, "PLAYER IN WORLD"),
            (movement_proven, "CAN MOVE"),
        ])
    } else {
        boot_view_first_pending_substep(&[
            (bar_terminal, "LOAD BAR FULL"),
            (loading_close_sent, "CLOSING SCREEN"),
            (request_started, "MAP LOAD SENT"),
            (movemap_done, "MAP STEP DONE"),
            (request_stable, "WORLD HANDOFF"),
            (menu_job_present, "GAME UI LIVE"),
            (player_present, "PLAYER IN WORLD"),
            (movement_proven, "CAN MOVE"),
        ])
    }
}

fn boot_view_load_save_submilestone() -> (&'static str, usize, usize) {
    if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
        // Process-sticky counters, read as deltas since this epoch's rearm.
        boot_view_first_pending_substep(&[
            (
                SYSTEM_QUIT_PROFILE_LOAD_ACTIVATE_COUNT.load(Ordering::SeqCst) != 0,
                "SAVE SELECTED",
            ),
            (
                boot_view_epoch_delta(
                    &SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT,
                    &BOOT_VIEW_FRESH_DESER_BASELINE,
                ),
                "READING SAVE",
            ),
            (
                boot_view_epoch_delta(
                    &SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT,
                    &BOOT_VIEW_CONTINUE_ALLOW_BASELINE,
                ),
                "LOAD CONFIRMED",
            ),
        ])
    } else {
        let table_seen = PROFILE_LOADSCREEN_TABLE_BUILDS.load(Ordering::SeqCst)
            > BOOT_VIEW_LOADSCREEN_TABLE_BASELINE.load(Ordering::SeqCst);
        boot_view_first_pending_substep(&[
            (
                SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.load(Ordering::SeqCst) != 0
                    || TFC_CONTINUE_FIRED.load(Ordering::SeqCst) != 0
                    || LOADING_BG_PORTRAIT_SPARED_RENDERER.load(Ordering::SeqCst) != 0,
                "LOAD CONFIRMED",
            ),
            (table_seen, "SCREEN DATA READY"),
        ])
    }
}

/// Starting up (phase 0) sub-progression: the render bring-up chain, each step a semaphore our own
/// present path sets. Each predicate ORs in every later signal so the step stays monotonic when a
/// path is skipped (no self-present pump on Wine). Labels are 5x7 font-safe (uppercase A-Z + space).
fn boot_view_starting_up_submilestone() -> (&'static str, usize, usize) {
    use er_telemetry_core::counters as c;
    let swapchain = c::GAME_SWAPCHAIN.load(Ordering::SeqCst) != 0
        || c::PRESENT_HOOK_INSTALLED.load(Ordering::SeqCst) != 0
        || BOOT_VIEW_SWAPCHAIN_FOUND_MS.load(Ordering::SeqCst) != 0
        || c::PRESENT_HOOK_HITS.load(Ordering::SeqCst) != 0;
    let device = BOOT_VIEW_DRAW_STATE.load(Ordering::SeqCst) == 1
        || BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst) != 0
        || BOOT_VIEW_SELF_PRESENTS.load(Ordering::SeqCst) != 0
        || c::PRESENT_HOOK_HITS.load(Ordering::SeqCst) != 0;
    let cover = BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst) != 0
        || BOOT_VIEW_SELF_PRESENTS.load(Ordering::SeqCst) != 0
        || c::PRESENT_HOOK_HITS.load(Ordering::SeqCst) != 0;
    let engine_frames = c::PRESENT_HOOK_HITS.load(Ordering::SeqCst) != 0
        || BOOT_VIEW_PUMP_STOP_REASON.load(Ordering::SeqCst) == 1;
    let steps: [(bool, &'static str); 4] = [
        (swapchain, "SWAPCHAIN"),
        (device, "RENDER DEVICE"),
        (cover, "COVER LIVE"),
        (engine_frames, "ENGINE FRAMES"),
    ];
    let mut current = steps.len();
    for (i, (ok, _)) in steps.iter().enumerate() {
        if !*ok {
            current = i + 1;
            break;
        }
    }
    (steps[current - 1].1, current, steps.len())
}

/// Game systems (phase 1) sub-progression: the game's top-level boot state machine,
/// CS::CSSystemStep. `current_state` (0..20 of CSSystemStepState, u32 low dword) names the subsystem
/// the boot thread is constructing. A null global or out-of-range value falls back to the coarse
/// label. RVA/state names from the Ghidra 1.16.2 dump (CSSystemStep ctor @0x140dec7c0, singleton
/// @base+0x3d85680 -- 2.7.2.0 base+0x3d8c720) and the game's 21-entry StepperFn table (initializer
/// 0x1400b16f0); the offset is measured, see `er_game_base::rva::CS_SYSTEM_STEP_CURRENT_STATE_OFFSET`.
/// The Wait* states map to the ctor child steps (res/file/pad/sound/graphics). InitBootN/WaitBootN
/// pairs are early core-boot sub-phases whose per-index subsystem was not statically pinned.
const BOOT_SYS_STEP_GLOBAL_RVA: usize = er_game_base::rva::CS_SYSTEM_STEP_GLOBAL_RVA;
const BOOT_SYS_STEP_STATE_OFFSET: usize = er_game_base::rva::CS_SYSTEM_STEP_CURRENT_STATE_OFFSET;
const BOOT_SYS_STEP_STATE_COUNT: usize = 21;
const BOOT_SYS_STEP_SUBLABELS: [&str; BOOT_SYS_STEP_STATE_COUNT] = [
    "SYSTEM INIT",     // 0  Init
    "CORE BOOT 1",     // 1  InitBoot1
    "CORE BOOT 1",     // 2  WaitBoot1
    "CORE BOOT 2",     // 3  InitBoot2
    "CORE BOOT 2",     // 4  WaitBoot2
    "CORE BOOT 3",     // 5  InitBoot3
    "CORE BOOT 3",     // 6  WaitBoot3
    "CORE BOOT 4",     // 7  InitBoot4
    "CORE BOOT 4",     // 8  WaitBoot4
    "CORE BOOT 5",     // 9  InitBoot5
    "CORE BOOT 5",     // 10 WaitBoot5
    "GAME FLOW INIT",  // 11 InitGameFlow
    "GAME FLOW WAIT",  // 12 WaitGameFlow
    "GAME FLOW DONE",  // 13 FinishGameFlow
    "PRE GRAPHICS",    // 14 WaitPreGraphics
    "GRAPHICS UP",     // 15 WaitGraphics
    "INPUT DEVICES",   // 16 WaitPad
    "RESOURCE SYSTEM", // 17 WaitRes
    "SOUND SYSTEM",    // 18 WaitSound
    "FILE SYSTEM",     // 19 WaitFile
    "SYSTEMS READY",   // 20 Finish
];

fn boot_view_game_systems_submilestone() -> (&'static str, usize, usize) {
    let total = BOOT_SYS_STEP_STATE_COUNT - 1; // 20 (Finish)
    let state = crate::game_module_base()
        .ok()
        .and_then(|base| unsafe {
            crate::safe_read_usize(er_game_base::mem::game_data_addr(
                base,
                BOOT_SYS_STEP_GLOBAL_RVA,
                "BOOT_SYS_STEP_GLOBAL_RVA",
            ))
        })
        .filter(|instance| *instance >= 0x10000)
        .and_then(|instance| unsafe {
            crate::safe_read_usize(instance + BOOT_SYS_STEP_STATE_OFFSET)
        })
        .map(|v| v & 0xffff_ffff);
    match state {
        Some(s) if s < BOOT_SYS_STEP_STATE_COUNT => (BOOT_SYS_STEP_SUBLABELS[s], s, total),
        _ => boot_view_single_submilestone("GAME CORE UP"),
    }
}

/// Switching save (reload phase 0): no finer RAM granularity exists before the return-title request.
fn boot_view_switch_confirmed_submilestone() -> (&'static str, usize, usize) {
    boot_view_single_submilestone("SLOT CONFIRMED")
}

/// Returning to title (reload) sub-progression: the menuData+0x5d teardown request we write, then
/// the quickload FSM observing the title owner.
fn boot_view_returning_to_title_submilestone() -> (&'static str, usize, usize) {
    let quick_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    boot_view_first_pending_substep(&[
        (
            ENDING_REQUEST_SET.load(Ordering::SeqCst) != 0,
            "TEARDOWN REQUEST",
        ),
        (
            quick_phase >= SYSTEM_QUIT_QUICKLOAD_PHASE_TITLE_OWNER_SEEN,
            "WORLD RELEASED",
        ),
    ])
}

/// Sub-progression for the active phase, keyed on phase identity. A phase without RAM granularity
/// exposes one phase-specific substep (`<label> 1/1`).
fn boot_view_phase_submilestone(
    phase: er_loading_bar_core::LoadPhase,
) -> (&'static str, usize, usize) {
    use er_loading_bar_core::LoadPhase as P;
    match phase {
        P::StartingUp => boot_view_starting_up_submilestone(),
        P::GameSystems => boot_view_game_systems_submilestone(),
        P::AcquiringAssets => boot_view_counter_submilestone(
            "MENU FILES",
            TITLE_MENU_RESOURCE_ACQUIRE_HITS.load(Ordering::SeqCst),
            38,
            "MENU FILES",
        ),
        P::OpeningMenuUi => boot_view_counter_submilestone(
            "UI FILES",
            TITLE_SCALEFORM_FILE_OPEN_HITS.load(Ordering::SeqCst),
            113,
            "UI FILES",
        ),
        P::BuildingMenuUi => boot_view_counter_submilestone(
            "UI BUILD",
            TITLE_SCALEFORM_RESOURCE_CTOR_HITS.load(Ordering::SeqCst),
            112,
            "UI BUILD",
        ),
        P::SwitchConfirmed => boot_view_switch_confirmed_submilestone(),
        P::ReturningToTitle => boot_view_returning_to_title_submilestone(),
        P::TitleReady => {
            if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
                // The boot latches below are process-sticky; the switch FSM is the reload's evidence.
                boot_view_single_submilestone("TITLE OWNER UP")
            } else {
                boot_view_first_pending_substep(&[
                    (
                        TITLE_PRESS_START_BIND_HITS.load(Ordering::SeqCst) != 0,
                        "PRESS START",
                    ),
                    (
                        TITLE_FADEIN_SKIP_FIRED.load(Ordering::SeqCst)
                            != TITLE_OWNER_SCAN_START_ADDRESS,
                        "TITLE UP",
                    ),
                ])
            }
        }
        P::PreparingSave => {
            if BOOT_VIEW_EPOCH_KIND.load(Ordering::SeqCst) == BOOT_VIEW_EPOCH_KIND_RELOAD {
                boot_view_single_submilestone("AUTOLOAD HANDOFF")
            } else {
                // The Terms of Service prompt blocks this phase (run br-20260913-041749-def1: the
                // game asked for `06_000_TermOfService_BNE` after the other substeps latched).
                boot_view_first_pending_substep(&[
                    (
                        PRODUCT_CORE_LAST_MENU_OPENED_LATCH.load(Ordering::SeqCst) != 0,
                        "MENU OPEN",
                    ),
                    (
                        NETWORK_CHECK_SHORTCIRCUIT_COUNT.load(Ordering::SeqCst) != 0,
                        "NETWORK CHECK",
                    ),
                    (
                        // Liveness, not `POLICY_TOS_TITLE_WRAPPER_HITS`, which only counts up.
                        !boot_view_tos_prompt_is_live(),
                        "TERMS OF SERVICE",
                    ),
                ])
            }
        }
        P::LoadingSave => boot_view_load_save_submilestone(),
        P::BuildingWorld => boot_view_world_gauge_submilestone("LOAD SCREEN"),
        P::StreamingWorld | P::FinalizingWorld => {
            boot_view_world_gauge_submilestone("WORLD LOADING")
        }
        P::EnteringWorld => boot_view_entering_world_submilestone(),
    }
}

/// Pixel width of `text` in the 5x7 label font at `scale`.
#[allow(dead_code)] // Retained: Measurement half of the boot-view text API, beside the live draw half.
pub(crate) fn boot_text_width(text: &str, scale: usize) -> usize {
    er_loading_bar_core::text_width(text, scale)
}

/// Blit `text` into the tight RGBA buffer at (x, y), scaled by `scale`.
// Pass-through of `er_loading_bar_core::draw_text_rgb`; the argument count belongs to that API.
#[allow(clippy::too_many_arguments)]
pub(crate) fn boot_draw_text_rgb(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    text: &str,
    rgb: [u8; 3],
    scale: usize,
) {
    er_loading_bar_core::draw_text_rgb(buf, w, h, x, y, text, rgb, scale);
}

fn boot_draw_text(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    text: &str,
    scale: usize,
) {
    boot_draw_text_rgb(buf, w, h, x, y, text, BOOT_VIEW_RGB_TEXT, scale);
}

fn boot_draw_text_shadowed(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    text: &str,
    scale: usize,
) {
    boot_draw_text_rgb(
        buf,
        w,
        h,
        x.saturating_add(scale),
        y.saturating_add(scale),
        text,
        BOOT_VIEW_RGB_BLACK,
        scale,
    );
    boot_draw_text(buf, w, h, x, y, text, scale);
}

/// Axis-aligned opaque fill into the tight RGBA buffer (clamped).
// Pass-through of `er_loading_bar_core::fill_rect_rgb`.
#[allow(clippy::too_many_arguments)]
pub(super) fn boot_fill_rect(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x0: usize,
    y0: usize,
    rw: usize,
    rh: usize,
    rgb: [u8; 3],
) {
    er_loading_bar_core::fill_rect_rgb(buf, w, h, x0, y0, rw, rh, rgb);
}

fn boot_bg_image() -> Option<&'static er_boot_background::BootBgImage> {
    BOOT_BG_IMAGE
        .get_or_init(|| {
            er_boot_background::load(
                &er_boot_background::Sources {
                    configured_image: crate::config::configured_boot_background_image(),
                    game_directory: game_directory_path(),
                },
                append_autoload_debug,
            )
        })
        .as_ref()
}

/// Render the boot/loading-screen frame once, device-agnostically: the loading bar and, when armed,
/// the save picker, load-error screen, stats or portrait. Shared by the Wine in-swapchain composite
/// and the native-Windows separate-window overlay. The caller uploads `rgba` and copies it to its
/// backbuffer at `(dx, dy)`.
pub(crate) fn boot_view_render_frame(bw: usize, bh: usize) -> BootViewFrame {
    let bw32 = bw as u32;
    let bh32 = bh as u32;
    let text_scale = boot_view_text_scale(bh32);
    let strip_w = (bw32 * BOOT_VIEW_STRIP_W_NUM / BOOT_VIEW_STRIP_W_DEN)
        .max(BOOT_VIEW_STRIP_MIN_W)
        .min(bw32);
    let strip_h = (boot_view_strip_height(text_scale) as u32).min(bh32);
    let strip_dx = (bw32 - strip_w) / 2;
    let strip_dy = (bh32 * BOOT_VIEW_STRIP_Y_NUM / BOOT_VIEW_STRIP_Y_DEN).min(bh32 - strip_h);
    let bg = boot_bg_image();
    // A load that cannot finish owns the whole frame.
    let load_error = load_error_screen_active();
    let picker_active = !load_error && save_picker_overlay_active();
    // Stats (5%/60%) and the portrait (upper-left) need the full-screen canvas, like the picker.
    let stats_active = stats_overlay_active();
    let portrait_active = portrait_overlay_active();
    let full_frame = load_error || bg.is_some() || picker_active || stats_active || portrait_active;
    let (region_w, region_h, dx, dy, content_x, content_y, content_w) = if full_frame {
        (
            bw,
            bh,
            0usize,
            0usize,
            strip_dx as usize,
            strip_dy as usize,
            strip_w as usize,
        )
    } else {
        (
            strip_w as usize,
            strip_h as usize,
            strip_dx as usize,
            strip_dy as usize,
            0usize,
            0usize,
            strip_w as usize,
        )
    };
    let (ms_idx, permille) = boot_view_progress();
    let draw_portrait = portrait_active && !picker_active && !load_error;
    let mut rgba = boot_view_rasterize(
        BootViewRaster {
            w: region_w,
            h: region_h,
            idx: ms_idx,
            permille,
            content_x,
            content_y,
            content_w,
            text_scale,
            draw_portrait,
        },
        bg,
    );
    if load_error {
        let _ = overlay_load_error_onto(&mut rgba, region_w, region_h);
    } else if picker_active {
        let _ = overlay_save_picker_onto(&mut rgba, region_w, region_h);
    } else if stats_active {
        let _ = overlay_stats_onto(&mut rgba, region_w, region_h);
    }
    BootViewFrame {
        rgba,
        w: region_w,
        h: region_h,
        dx,
        dy,
    }
}

pub(crate) fn boot_view_d3d12_compositor_frame(
    bw: usize,
    bh: usize,
    _present_frame_index: usize,
) -> er_d3d12_compositor::CompositorFrame {
    let frame = boot_view_render_frame(bw, bh);
    er_d3d12_compositor::CompositorFrame {
        rgba: er_loading_bar_core::RgbaFrame {
            width: frame.w,
            height: frame.h,
            pixels: frame.rgba,
        },
        dst_x: frame.dx,
        dst_y: frame.dy,
    }
}

/// Everything `boot_view_rasterize` rasterizes into, named so positional `usize` arguments cannot
/// be swapped.
struct BootViewRaster {
    w: usize,
    h: usize,
    idx: usize,
    permille: usize,
    content_x: usize,
    content_y: usize,
    content_w: usize,
    text_scale: usize,
    draw_portrait: bool,
}

/// Rasterize either the original tight black progress strip, or a full-screen cached screenshot
/// background with the same understated bar/label geometry overlaid near the bottom.
fn boot_view_rasterize(
    spec: BootViewRaster,
    bg: Option<&er_boot_background::BootBgImage>,
) -> Vec<u8> {
    let BootViewRaster {
        w,
        h,
        idx,
        permille,
        content_x,
        content_y,
        content_w,
        text_scale,
        draw_portrait,
    } = spec;
    let mut buf = vec![0u8; w * h * RGBA8_BPP];
    let has_bg = bg.is_some();
    if let Some(bg) = bg {
        er_boot_background::boot_fill_aspect_cover_background(&mut buf, w, h, bg);
    } else {
        boot_fill_rect(&mut buf, w, h, 0, 0, w, h, BOOT_VIEW_RGB_BLACK);
    }
    // The portrait goes right after the background so the bar and label draw in front of it.
    if draw_portrait {
        let _ = portrait_onto(&mut buf, w, h);
    }
    // Label = "<PHASE NAME> <i>/<N> (<SUBMILESTONE> <x>/<y>)".
    let set = boot_view_phase_set();
    let (raw_sub_label, raw_sub_i, sub_max) = boot_view_phase_submilestone(set.phase(idx));
    // Clamp the substep to a per-phase high-water within the epoch; on a regression hold the
    // last-advanced label.
    let (sub_label, sub_i) = {
        let epoch = BOOT_VIEW_EPOCH_SEQ.load(Ordering::SeqCst);
        if BOOT_VIEW_MONO_EPOCH.swap(epoch, Ordering::SeqCst) != epoch {
            BOOT_VIEW_MONO_ORD.store(0, Ordering::SeqCst);
            BOOT_VIEW_MONO_LABEL_PTR.store(0, Ordering::SeqCst);
        }
        let ord = idx
            .saturating_mul(BOOT_VIEW_MONO_ORD_SCALE)
            .saturating_add(raw_sub_i.min(BOOT_VIEW_MONO_ORD_SCALE - 1));
        let hw = BOOT_VIEW_MONO_ORD.load(Ordering::SeqCst);
        if ord >= hw {
            BOOT_VIEW_MONO_ORD.store(ord, Ordering::SeqCst);
            BOOT_VIEW_MONO_LABEL_PTR.store(raw_sub_label.as_ptr() as usize, Ordering::SeqCst);
            BOOT_VIEW_MONO_LABEL_LEN.store(raw_sub_label.len(), Ordering::SeqCst);
            (raw_sub_label, raw_sub_i)
        } else if hw / BOOT_VIEW_MONO_ORD_SCALE == idx {
            let held_sub = hw % BOOT_VIEW_MONO_ORD_SCALE;
            let ptr = BOOT_VIEW_MONO_LABEL_PTR.load(Ordering::SeqCst);
            let len = BOOT_VIEW_MONO_LABEL_LEN.load(Ordering::SeqCst);
            let held: &str = if ptr != 0 {
                unsafe {
                    core::str::from_utf8_unchecked(core::slice::from_raw_parts(
                        ptr as *const u8,
                        len,
                    ))
                }
            } else {
                raw_sub_label
            };
            (held, held_sub)
        } else {
            (raw_sub_label, raw_sub_i)
        }
    };
    // GameMan load FSM (b80 == save_state) while a load is active (b80 > 0): shows the
    // finalize-time b80=resident stall on the bar.
    let b80 = SWITCH_ORACLE_B80.load(Ordering::SeqCst);
    let mms_step = SWITCH_ORACLE_MMS_STEP.load(Ordering::SeqCst);
    let finalize = SWITCH_ORACLE_FINALIZE_12A.load(Ordering::SeqCst);
    // The MoveMapStep step/finalize-substate name rides in the suffix, and only in the world phases:
    // before them the switch oracle still holds the previous epoch's values (run
    // samechar-3x-threedll-20260730-082930).
    let world_phase = matches!(
        set.phase(idx),
        er_loading_bar_core::LoadPhase::BuildingWorld
            | er_loading_bar_core::LoadPhase::StreamingWorld
            | er_loading_bar_core::LoadPhase::FinalizingWorld
            | er_loading_bar_core::LoadPhase::EnteringWorld
    );
    let load_suffix = if b80 > 0 {
        format!(" - SAVE {}", save_state_b80_name(b80))
    } else if !world_phase {
        String::new()
    } else if finalize >= 0 {
        format!(" - {}", movemapstep_finalize_substate_name(finalize))
    } else if mms_step != usize::MAX && mms_step < MOVEMAPSTEP_STEP_NAMES.len() {
        format!(" - {}", movemapstep_step_name(mms_step as i32))
    } else {
        String::new()
    };
    let label_model = er_loading_bar_core::LoadingLabel::new(
        set.label(idx),
        idx.min(set.main_total()),
        set.main_total(),
        sub_label,
        sub_i,
        sub_max,
    );
    let mut label_buf = String::new();
    label_model.write_text_with_sub_suffix(&mut label_buf, &load_suffix);
    let label: &str = &label_buf;
    let label_hash = boot_view_label_hash(label);
    if BOOT_VIEW_LAST_LABEL_HASH.swap(label_hash, Ordering::SeqCst) != label_hash {
        append_autoload_debug(format_args!("boot-view: label -> {label}"));
    }
    let strip_h = boot_view_strip_height(text_scale);
    let bar_y = content_y + BOOT_VIEW_GLYPH_H * text_scale + BOOT_VIEW_TEXT_BAR_GAP;
    if has_bg {
        // Shadow band around the UI keeps the bar readable on bright screenshots.
        er_boot_background::boot_darken_bar_shadow(
            &mut buf, w, h, content_x, content_y, content_w, strip_h,
        );
    }
    if has_bg {
        boot_draw_text_shadowed(&mut buf, w, h, content_x, content_y, label, text_scale);
    } else {
        boot_draw_text(&mut buf, w, h, content_x, content_y, label, text_scale);
    }
    boot_fill_rect(
        &mut buf,
        w,
        h,
        content_x,
        bar_y,
        content_w,
        BOOT_VIEW_BAR_H,
        BOOT_VIEW_RGB_TRACK,
    );
    boot_fill_rect(
        &mut buf,
        w,
        h,
        content_x,
        bar_y,
        content_w * permille.min(1000) / 1000,
        BOOT_VIEW_BAR_H,
        BOOT_VIEW_RGB_FILL,
    );
    buf
}

/// Draw one release-fade frame. The GPU draw lives in `er-cover-fade`; this takes the draw-busy
/// latch shared with the opaque path, rasterizes the frame, and does the window's bookkeeping.
unsafe fn composite_boot_release_fade_frame(swapchain_raw: usize, alpha: u8) -> bool {
    if BOOT_VIEW_DRAW_BUSY.swap(1, Ordering::SeqCst) != 0 {
        return false;
    }
    let _busy = BootViewBusyGuard;
    let mut rasterize = |w: usize, h: usize| -> Vec<u8> {
        let text_scale = boot_view_text_scale(h as u32);
        let strip_w = ((w as u32 * BOOT_VIEW_STRIP_W_NUM / BOOT_VIEW_STRIP_W_DEN)
            .max(BOOT_VIEW_STRIP_MIN_W)
            .min(w as u32)) as usize;
        let strip_h = boot_view_strip_height(text_scale).min(h);
        let strip_x = (w - strip_w) / 2;
        let strip_y = ((h as u32 * BOOT_VIEW_STRIP_Y_NUM / BOOT_VIEW_STRIP_Y_DEN) as usize)
            .min(h.saturating_sub(strip_h));
        let (ms_idx, permille) = boot_view_progress();
        boot_view_rasterize(
            BootViewRaster {
                w,
                h,
                idx: ms_idx,
                permille,
                content_x: strip_x,
                content_y: strip_y,
                content_w: strip_w,
                text_scale,
                draw_portrait: false,
            },
            None,
        )
    };
    if !unsafe { er_cover_fade::composite_release_fade_frame(swapchain_raw, alpha, &mut rasterize) }
    {
        return false;
    }
    boot_view_note_draw_after_stop("release-fade");
    BOOT_VIEW_FADE_HITS.fetch_add(1, Ordering::SeqCst);
    true
}

/// Composite the boot-progress strip onto the swapchain backbuffer. Called from the Present detour
/// for every pre-loading-window frame. It full-clears first: once the game renders, a strip-only
/// copy would let the title/menu/world show around the bar.
pub(crate) unsafe fn composite_boot_progress_on_swapchain(
    _base: usize,
    swapchain_raw: usize,
) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        composite_boot_progress_inner(swapchain_raw, true, false)
    }))
    .unwrap_or(false)
}

/// Self-present-pump frame (pre-first-game-present): same draw, but the engine has never rendered
/// this backbuffer, so its contents are undefined -- clear the whole RT to black before the strip
/// copy so no init-garbage flashes on screen.
pub(crate) unsafe fn composite_boot_progress_self_frame(swapchain_raw: usize) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        composite_boot_progress_inner(swapchain_raw, true, true)
    }))
    .unwrap_or(false)
}

/// RAII release of [`BOOT_VIEW_DRAW_BUSY`] on every exit path of the draw section.
struct BootViewBusyGuard;
impl Drop for BootViewBusyGuard {
    fn drop(&mut self) {
        BOOT_VIEW_DRAW_BUSY.store(0, Ordering::SeqCst);
    }
}

/// FPS-bail resume on publish. The permille arm of the bail latches on a fast switch load ~2s after
/// confirm (run product-continue-direct-20260729-194759: bail at +136108 permille=960, publish at
/// +138063). A portrait publish past the bail-time version while the native loading screen is still
/// active (same hold windows as the release path) clears the stop once per window. A frozen load
/// never publishes a portrait, and the 20s composite cap stays armed.
fn boot_view_try_fps_bail_resume_on_publish() -> bool {
    if BOOT_VIEW_STOP_REASON.load(Ordering::SeqCst) != BOOT_VIEW_STOP_REASON_FPS_BAIL
        || BOOT_VIEW_FPS_BAIL_RESUMED.load(Ordering::SeqCst) != 0
    {
        return false;
    }
    let version = LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst);
    let bail_version = BOOT_VIEW_FPS_BAIL_PUBLISH_VERSION.load(Ordering::SeqCst);
    if version <= bail_version {
        return false;
    }
    let now_ms = boot_view_epoch_ms().max(1);
    let update_last = LOADING_SCREEN_UPDATE_LAST_MS.load(Ordering::SeqCst) as u64;
    let fadeout_anchor = LOADING_SCREEN_GFX_FADEOUT_LAST_MS
        .load(Ordering::SeqCst)
        .max(LOADING_SCREEN_CLOSE_SENT_FIRST_MS.load(Ordering::SeqCst))
        as u64;
    let update_recent = update_last != 0
        && now_ms.saturating_sub(update_last) < BOOT_VIEW_NATIVE_LOADING_QUIET_HOLD_MS;
    let fadeout_recent = fadeout_anchor != 0
        && now_ms.saturating_sub(fadeout_anchor) < BOOT_VIEW_NATIVE_GFX_FADEOUT_HOLD_MS;
    if !(update_recent || fadeout_recent) {
        return false;
    }
    // Once per cover window (swap guards a concurrent Present racing this check).
    if BOOT_VIEW_FPS_BAIL_RESUMED.swap(1, Ordering::SeqCst) != 0 {
        return false;
    }
    // The bail cleared BOOT_VIEW_OWN_MENU_LOAD_ACTIVE; restore it for own-menu stop semantics.
    BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.store(
        BOOT_VIEW_FPS_BAIL_SLOT_KEY.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    BOOT_VIEW_STOP_REASON.store(0, Ordering::SeqCst);
    BOOT_VIEW_STOPPED.store(0, Ordering::SeqCst);
    // Drawing again: close the post-release watch.
    er_telemetry_core::counters::BOOT_VIEW_STOP_MS.store(0, Ordering::SeqCst);
    let n = BOOT_VIEW_FPS_BAIL_RESUMES.fetch_add(1, Ordering::SeqCst) + 1;
    append_autoload_debug(format_args!(
        "boot-view: FPS-bail RESUME #{n} on portrait publish (version {bail_version} -> {version}, update_recent={update_recent} fadeout_recent={fadeout_recent}) -- compositing the published head for the rest of the window; release fade owns the end"
    ));
    true
}

unsafe fn composite_boot_progress_inner(
    swapchain_raw: usize,
    clear_first: bool,
    self_present_frame: bool,
) -> bool {
    if BOOT_VIEW_STOPPED.load(Ordering::SeqCst) != 0 && !boot_view_try_fps_bail_resume_on_publish()
    {
        return false;
    }
    // Yield (not stop) while the native Terms of Service dialog is live, or the opaque cover hides
    // it (run br-20260913-042753-9767). Liveness, not the ask count: the prompt comes in two parts
    // and the cover must return between and after them.
    if boot_view_tos_prompt_is_live() {
        return false;
    }
    // Handoff. On an own-menu switch the old-world and keyed-frame latches are still set, so only a
    // fresh loading-screen table counts. `now_loading_active` is not consulted: its `load_done`
    // latch is false during boot too.
    let own_menu_active = BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst) != 0;
    let loadscreen_builds = PROFILE_LOADSCREEN_TABLE_BUILDS.load(Ordering::SeqCst);
    let table_baseline = BOOT_VIEW_LOADSCREEN_TABLE_BASELINE.load(Ordering::SeqCst);
    let loading_handoff = if own_menu_active {
        loadscreen_builds > table_baseline
    } else {
        loadscreen_builds != 0 || PROFILE_HAVE_KEYED_FRAME.load(Ordering::SeqCst) != 0
    };
    // IN_WORLD_REACHED is a one-shot latch already set by load 1, so a switch uses per-epoch signals.
    let cur_load_epoch =
        crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
    let can_move_handoff = crate::constants::CAN_MOVE_CONFIRMED.load(Ordering::SeqCst)
        && crate::constants::MOVE_PROBE_EPOCH.load(Ordering::SeqCst) == cur_load_epoch;
    let render_release_handoff = boot_view_cover_release_ready(can_move_handoff);
    let _epoch_world_handoff = render_release_handoff;
    // See [`boot_view_absolute_backstop`]. It routes the window down the normal release fade and
    // overrides only the native-loading hold, whose counters a dead loading-screen detour never writes.
    let backstop_tripped =
        boot_view_absolute_backstop(boot_view_epoch_ms(), render_release_handoff);
    // Every exit asks `np::cover_exit_verdict`. A picker with entries keeps the cover; an empty armed
    // picker, or an expired lifetime with no live world, raises the load-error screen (fading off
    // would reveal the hidden title as a black screen).
    let clock_only = backstop_tripped
        && !render_release_handoff
        && er_telemetry_core::counters::BOOT_VIEW_BACKSTOP_TRIGGER.load(Ordering::SeqCst)
            == BOOT_VIEW_BACKSTOP_TRIGGER_LIFETIME
        && !BOOT_VIEW_BACKSTOP_WORLD_LIVE_NOW.load(Ordering::SeqCst);
    let exit_verdict = (render_release_handoff || backstop_tripped).then(|| {
        np::cover_exit_verdict(
            if clock_only {
                np::CoverExit::ClockOnly
            } else {
                np::CoverExit::WorldReady
            },
            boot_view_cover_picker(),
        )
    });
    if exit_verdict == Some(np::CoverVerdict::LoadError) {
        arm_load_error_screen(if clock_only {
            "cover-lifetime-expired"
        } else {
            "picker-armed-with-nothing-listed"
        });
    }
    let exit_stops = exit_verdict == Some(np::CoverVerdict::Stop);
    let world_handoff = render_release_handoff && exit_stops;
    let backstop = backstop_tripped && !render_release_handoff && exit_stops;
    // The world arrived after all: the normal release owns the frame again.
    if world_handoff || backstop {
        disarm_load_error_screen(if world_handoff {
            "world-handoff"
        } else {
            "world-live-backstop"
        });
    }
    // Log the stop gates, rate-limited to ~1/s.
    {
        let now_log = boot_view_epoch_ms();
        let last_log = BOOT_VIEW_DECISION_LOG_MS.load(Ordering::SeqCst);
        if now_log.saturating_sub(last_log) >= 1000
            && BOOT_VIEW_DECISION_LOG_MS
                .compare_exchange(last_log, now_log, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            let fresh_deser = crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT
                .load(Ordering::SeqCst);
            let move_epoch = crate::constants::MOVE_PROBE_EPOCH.load(Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "boot-view DECISION: own_menu={} loading_handoff={} world_handoff={} backstop={} backstop_world_live_ms={} can_move_handoff={} render_ready={} permille={} draw_state={} in_world={} fresh_deser={} move_epoch={} loadscreen_builds={} table_baseline={} now_ms={}",
                own_menu_active,
                loading_handoff,
                world_handoff,
                backstop,
                BOOT_VIEW_BACKSTOP_PT_RISE_LAST_MS
                    .load(Ordering::SeqCst)
                    .saturating_sub(BOOT_VIEW_BACKSTOP_PT_RISE_FIRST_MS.load(Ordering::SeqCst)),
                can_move_handoff,
                boot_view_player_render_ready(),
                BOOT_VIEW_LAST_PERMILLE.load(Ordering::SeqCst),
                BOOT_VIEW_DRAW_STATE.load(Ordering::SeqCst),
                IN_WORLD_REACHED.load(Ordering::SeqCst),
                fresh_deser,
                move_epoch,
                loadscreen_builds,
                table_baseline,
                now_log,
            ));
        }
    }
    let forced_continue_handoff = SYSTEM_QUIT_CONTINUE_CONFIRM_ALLOW_COUNT.load(Ordering::SeqCst)
        != 0
        || TFC_CONTINUE_FIRED.load(Ordering::SeqCst) != 0
        || OWN_LOAD_CONTINUE_FIRED.load(Ordering::SeqCst)
        || OWN_LOAD_FORCED_CONTINUE_HANDOFF_MS.load(Ordering::SeqCst) != 0
        || TFC_FORCED_CONTINUE_HANDOFF_MS.load(Ordering::SeqCst) != 0;
    let native_loading_seen = LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst)
        > BOOT_VIEW_HANDOFF_NATIVE_HITS_BASELINE.load(Ordering::SeqCst);
    let real_loading_handoff = forced_continue_handoff || native_loading_seen;
    if loading_handoff && !real_loading_handoff && !world_handoff {
        // Early profile/keyed-frame semaphores mean "keep covering", not "start the handoff clock"
        // (starting it here bailed before CS::LoadingScreen appeared). Keep compositing.
    }
    if real_loading_handoff || world_handoff || backstop {
        // A lit native CS::LoadingScreen is not a stop condition; the bar owns the backbuffer until
        // the world is ready.
        let now_ms = boot_view_epoch_ms().max(1) as usize;
        let mut seen_ms = BOOT_VIEW_HANDOFF_SEEN_MS.load(Ordering::SeqCst);
        if seen_ms == 0 {
            match BOOT_VIEW_HANDOFF_SEEN_MS.compare_exchange(
                0,
                now_ms,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => {
                    seen_ms = now_ms;
                    BOOT_VIEW_HANDOFF_NATIVE_HITS_BASELINE.store(
                        LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst),
                        Ordering::SeqCst,
                    );
                    append_autoload_debug(format_args!(
                        "boot-view: handoff detected -> holding cover until native loading screen is lit (draws={} permille={} mask=0x{:x} own_menu={} table_builds={} table_baseline={})",
                        BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst),
                        BOOT_VIEW_LAST_PERMILLE.load(Ordering::SeqCst),
                        BOOT_VIEW_REACHED_MASK.load(Ordering::SeqCst),
                        own_menu_active,
                        loadscreen_builds,
                        table_baseline,
                    ));
                }
                Err(current) => seen_ms = current,
            }
        }
        let native_hits = LOADING_SCREEN_UPDATE_HITS
            .load(Ordering::SeqCst)
            .saturating_sub(BOOT_VIEW_HANDOFF_NATIVE_HITS_BASELINE.load(Ordering::SeqCst));
        let held_ms = (now_ms as u64).saturating_sub(seen_ms as u64);
        let native_lit = native_hits >= BOOT_VIEW_NATIVE_LIT_UPDATE_HITS;
        if world_handoff || backstop {
            let native_gfx_fadeout_start =
                LOADING_SCREEN_GFX_FADEOUT_FIRST_MS.load(Ordering::SeqCst);
            let native_gfx_fadeout_last = LOADING_SCREEN_GFX_FADEOUT_LAST_MS.load(Ordering::SeqCst);
            let loading_update_last = LOADING_SCREEN_UPDATE_LAST_MS.load(Ordering::SeqCst);
            let loading_close_ms = LOADING_SCREEN_CLOSE_SENT_FIRST_MS.load(Ordering::SeqCst);
            let fadeout_anchor = native_gfx_fadeout_last.max(loading_close_ms);
            let fadeout_pending = fadeout_anchor != 0
                && (now_ms as u64).saturating_sub(fadeout_anchor as u64)
                    < BOOT_VIEW_NATIVE_GFX_FADEOUT_HOLD_MS;
            let update_quiet_pending = loading_update_last != 0
                && (now_ms as u64).saturating_sub(loading_update_last as u64)
                    < BOOT_VIEW_NATIVE_LOADING_QUIET_HOLD_MS;
            // The hold is a start gate; once the fade has begun only a `CS::LoadingScreen::Update`
            // tick past the fade-start snapshot can pause it (see
            // [`boot_view_note_fade_hold_reassert`]).
            let start_gate_hold = fadeout_pending || update_quiet_pending;
            let fade_started = BOOT_VIEW_FADE_START_MS.load(Ordering::SeqCst) != 0;
            let native_gfx_hold_pending = if backstop {
                // No hold survives the backstop: both halves read counters the CS::LoadingScreen
                // detour writes, and a dead detour is what the backstop survives.
                false
            } else if fade_started {
                let ls_ticked_since_fade_start = LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst)
                    > BOOT_VIEW_FADE_START_LS_UPDATE_HITS.load(Ordering::SeqCst);
                let honored = ls_ticked_since_fade_start && update_quiet_pending;
                if start_gate_hold {
                    boot_view_note_fade_hold_reassert(
                        now_ms,
                        honored,
                        fadeout_pending,
                        update_quiet_pending,
                        ls_ticked_since_fade_start,
                    );
                } else {
                    BOOT_VIEW_FADE_HOLD_REASSERT_RUN.store(0, Ordering::SeqCst);
                }
                honored
            } else {
                start_gate_hold
            };
            if native_gfx_hold_pending && !fade_started {
                let hold_hits =
                    BOOT_VIEW_NATIVE_GFX_FADE_HOLD_HITS.fetch_add(1, Ordering::SeqCst) + 1;
                if hold_hits <= 8 || hold_hits.is_power_of_two() {
                    append_autoload_debug(format_args!(
                        "boot-view: holding opaque cover through native loading fade/quiet window (fadeout_elapsed={}ms/{}, update_quiet={}ms/{}, native_hits={native_hits}, held_ms={held_ms}, render_ready={}, fadeout_hits={}, first_fadeout_ms={}, close_ms={}, draws={} permille={})",
                        (now_ms as u64).saturating_sub(fadeout_anchor as u64),
                        BOOT_VIEW_NATIVE_GFX_FADEOUT_HOLD_MS,
                        (now_ms as u64).saturating_sub(loading_update_last as u64),
                        BOOT_VIEW_NATIVE_LOADING_QUIET_HOLD_MS,
                        boot_view_player_render_ready(),
                        LOADING_SCREEN_GFX_FADEOUT_HITS.load(Ordering::SeqCst),
                        native_gfx_fadeout_start,
                        loading_close_ms,
                        BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst),
                        BOOT_VIEW_LAST_PERMILLE.load(Ordering::SeqCst),
                    ));
                }
                // Fall through to the opaque path until native loading has faded and gone quiet, so
                // our fade reveals gameplay. Reachable only before the fade starts.
            } else if !native_gfx_hold_pending
                && BOOT_VIEW_NATIVE_GFX_FADE_HOLD_COMPLETE_MS
                    .compare_exchange(0, now_ms, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                append_autoload_debug(format_args!(
                    "boot-view: native loading fade/quiet hold complete (hold_hits={}, fadeout_hits={}, first_fadeout_ms={}, last_fadeout_ms={}, update_last_ms={}, close_ms={})",
                    BOOT_VIEW_NATIVE_GFX_FADE_HOLD_HITS.load(Ordering::SeqCst),
                    LOADING_SCREEN_GFX_FADEOUT_HITS.load(Ordering::SeqCst),
                    native_gfx_fadeout_start,
                    native_gfx_fadeout_last,
                    loading_update_last,
                    loading_close_ms,
                ));
            }
            // Once the fade owns the window a hold can pause it but never return to the opaque path.
            if !native_gfx_hold_pending || fade_started {
                let fade_start = match BOOT_VIEW_FADE_START_MS.compare_exchange(
                    0,
                    now_ms,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => {
                        BOOT_VIEW_STOP_NATIVE_HITS.store(native_hits, Ordering::SeqCst);
                        // Hold baseline, written by the one frame that wins the compare-exchange.
                        BOOT_VIEW_FADE_START_LS_UPDATE_HITS.store(
                            LOADING_SCREEN_UPDATE_HITS.load(Ordering::SeqCst),
                            Ordering::SeqCst,
                        );
                        append_autoload_debug(format_args!(
                            "boot-view: world/playable handoff -> start release fade (native_hits={native_hits} held_ms={held_ms} native_lit={native_lit} native_gfx_fadeout_start_ms={native_gfx_fadeout_start} forced_continue={forced_continue_handoff} draws={} permille={})",
                            BOOT_VIEW_DRAW_HITS.load(Ordering::SeqCst),
                            BOOT_VIEW_LAST_PERMILLE.load(Ordering::SeqCst),
                        ));
                        now_ms
                    }
                    Err(start) => start,
                };
                // An honored hold stops the elapsed clock (capped). Not the outer `held_ms`, which is
                // arm-to-now for the handoff log.
                let fade_held_ms = boot_view_fade_hold_tick(now_ms as u64, native_gfx_hold_pending);
                let fade_elapsed = (now_ms as u64)
                    .saturating_sub(fade_start as u64)
                    .saturating_sub(fade_held_ms);
                if fade_elapsed >= BOOT_VIEW_RELEASE_FADE_MS {
                    if BOOT_VIEW_STOPPED.swap(1, Ordering::SeqCst) == 0 {
                        BOOT_VIEW_FADE_COMPLETE_MS.store(now_ms, Ordering::SeqCst);
                        boot_view_stamp_stop_baselines(now_ms);
                        // Stop reason + arm->stop duration. The backstop is checked first: a window
                        // that tripped it stays a defect even if the release became reachable later.
                        BOOT_VIEW_STOP_REASON.store(
                            if backstop {
                                BOOT_VIEW_STOP_REASON_ABSOLUTE_BACKSTOP
                            } else if can_move_handoff {
                                BOOT_VIEW_STOP_REASON_WORLD_HANDOFF
                            } else {
                                BOOT_VIEW_STOP_REASON_RELEASE_FADE
                            },
                            Ordering::SeqCst,
                        );
                        BOOT_VIEW_COVER_WINDOW_MS_LAST.store(
                            now_ms.saturating_sub(BOOT_VIEW_WINDOW_ARM_MS.load(Ordering::SeqCst)),
                            Ordering::SeqCst,
                        );
                        append_autoload_debug(format_args!(
                            "boot-view: release fade complete -> stop cover (fade_ms={fade_elapsed} fade_hits={} cover_window_ms={} reason={})",
                            BOOT_VIEW_FADE_HITS.load(Ordering::SeqCst),
                            BOOT_VIEW_COVER_WINDOW_MS_LAST.load(Ordering::SeqCst),
                            BOOT_VIEW_STOP_REASON.load(Ordering::SeqCst),
                        ));
                    }
                    BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.store(0, Ordering::SeqCst);
                    return false;
                }
                let remaining = BOOT_VIEW_RELEASE_FADE_MS.saturating_sub(fade_elapsed);
                let alpha = ((remaining * 255 + BOOT_VIEW_RELEASE_FADE_MS / 2)
                    / BOOT_VIEW_RELEASE_FADE_MS)
                    .clamp(1, 255) as u8;
                // Monotone: the cover only ever gets more transparent, even when the pause cap expires.
                let ceiling = BOOT_VIEW_FADE_LAST_ALPHA.load(Ordering::SeqCst);
                let alpha = if ceiling == 0 {
                    alpha
                } else {
                    alpha.min(ceiling.min(255) as u8)
                };
                BOOT_VIEW_FADE_LAST_ALPHA.store(alpha as usize, Ordering::SeqCst);
                if unsafe { composite_boot_release_fade_frame(swapchain_raw, alpha) } {
                    return true;
                }
                BOOT_VIEW_FADE_FAILURES.fetch_add(1, Ordering::SeqCst);
                return false;
            }
        }
        // Native loading is not permission to reveal: keep drawing until the release is ready.
    }
    // FPS bail, own-menu epochs only (every epoch is bounded by [`boot_view_absolute_backstop`]): a
    // reload frozen at the finalize builds no loadscreen table and its play_time never advances, so
    // no handoff fires and the per-frame composite would run forever (~20fps). The per-epoch
    // composite cap decides by `np::cap_verdict`:
    //   * gauge finished, or frozen over a loaded character: stop;
    //   * frozen with no character loaded, or a picker armed with nothing listed: load-error screen;
    //   * frozen under a picker with entries, or still moving: keep covering.
    if own_menu_active && !load_error_screen_active() {
        let cur_epoch =
            crate::constants::SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_COUNT.load(Ordering::SeqCst);
        let now_ms = boot_view_epoch_ms().max(1);
        if crate::constants::BOOT_VIEW_COMPOSITE_EPOCH.swap(cur_epoch, Ordering::SeqCst)
            != cur_epoch
        {
            crate::constants::BOOT_VIEW_COMPOSITE_FIRST_MS.store(now_ms as usize, Ordering::SeqCst);
        }
        let first_ms = crate::constants::BOOT_VIEW_COMPOSITE_FIRST_MS.load(Ordering::SeqCst) as u64;
        let composite_ms = now_ms.saturating_sub(first_ms);
        let permille = BOOT_VIEW_LAST_PERMILLE.load(Ordering::SeqCst);
        // No permille arm: a healthy switch reads ~full ~1.3s in, before the portrait publishes.
        // `permille` and `resumed` only feed the stop log.
        let resumed = BOOT_VIEW_FPS_BAIL_RESUMED.load(Ordering::SeqCst) != 0;
        let decision = np::cap_fired(cur_epoch, now_ms, composite_ms, COMPOSITE_CAP);
        let player_loaded = decision.is_some() && boot_view_player_loaded();
        let picker = boot_view_cover_picker();
        let verdict = decision.map(|d| (d, np::cap_verdict(&d, player_loaded, picker)));
        if let Some((frozen, np::CoverVerdict::LoadError)) = verdict {
            let empty_picker = picker == np::CoverPicker::Empty;
            if arm_load_error_screen(if empty_picker {
                "picker-armed-with-nothing-listed"
            } else {
                "switch-load-frozen"
            }) {
                append_autoload_debug(format_args!(
                    "boot-view: switch load {} (own-menu reload epoch={cur_epoch} permille={permille} composite_ms={composite_ms} cover_window_ms={} player_loaded={player_loaded} picker={picker:?}) {} -- raising the load-error screen instead of stopping the cover onto a title with no menu",
                    if empty_picker {
                        "held by an armed picker with nothing listed"
                    } else {
                        "FROZEN with no character loaded"
                    },
                    (now_ms as usize)
                        .saturating_sub(BOOT_VIEW_WINDOW_ARM_MS.load(Ordering::SeqCst)),
                    np::bail_detail(&frozen),
                ));
            }
        }
        let stop = verdict.and_then(|(d, v)| (v == np::CoverVerdict::Stop).then_some(d));
        if let Some(cap) = stop {
            if BOOT_VIEW_STOPPED.swap(1, Ordering::SeqCst) == 0 {
                // Snapshots the publish-triggered resume compares and restores against.
                BOOT_VIEW_STOP_REASON.store(BOOT_VIEW_STOP_REASON_FPS_BAIL, Ordering::SeqCst);
                boot_view_stamp_stop_baselines(now_ms as usize);
                BOOT_VIEW_COVER_WINDOW_MS_LAST.store(
                    (now_ms as usize)
                        .saturating_sub(BOOT_VIEW_WINDOW_ARM_MS.load(Ordering::SeqCst)),
                    Ordering::SeqCst,
                );
                BOOT_VIEW_FPS_BAIL_PUBLISH_VERSION.store(
                    LOADING_BG_PORTRAIT_RGBA_VERSION.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
                BOOT_VIEW_FPS_BAIL_SLOT_KEY.store(
                    BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
                append_autoload_debug(format_args!(
                    "boot-view: FPS BAIL stop (own-menu reload epoch={cur_epoch} permille={permille} composite_ms={composite_ms} resumed={resumed} cover_window_ms={} player_loaded={player_loaded}) {}; the cover stops drawing entirely and the game's own frame shows (resumable once on a fresh portrait publish while native loading is active)",
                    BOOT_VIEW_COVER_WINDOW_MS_LAST.load(Ordering::SeqCst),
                    np::bail_detail(&cap),
                ));
            }
            BOOT_VIEW_OWN_MENU_LOAD_ACTIVE.store(0, Ordering::SeqCst);
            return false;
        }
    }
    if BOOT_VIEW_DRAW_STATE.load(Ordering::SeqCst) == 2 {
        return false;
    }
    // The pump thread and the render thread share the allocator/list/upload; the loser skips.
    if BOOT_VIEW_DRAW_BUSY.swap(1, Ordering::SeqCst) != 0 {
        return false;
    }
    let _busy = BootViewBusyGuard;

    let sc_raw = swapchain_raw as *mut c_void;
    let Some(sc) = (unsafe { IDXGISwapChain3::from_raw_borrowed(&sc_raw) }) else {
        return false;
    };
    let idx = unsafe { sc.GetCurrentBackBufferIndex() };
    let Ok(backbuffer) = (unsafe { sc.GetBuffer::<ID3D12Resource>(idx) }) else {
        return false;
    };

    if BOOT_VIEW_DRAW_STATE.load(Ordering::SeqCst) == 0 {
        if unsafe { er_cover_fade::ensure_cover_command_objects(&backbuffer) } {
            BOOT_VIEW_DRAW_STATE.store(1, Ordering::SeqCst);
            append_autoload_debug(format_args!("boot-view: draw state READY"));
        } else {
            BOOT_VIEW_DRAW_STATE.store(2, Ordering::SeqCst);
            append_autoload_debug(format_args!("boot-view: draw init FAILED -- giving up"));
            return false;
        }
    }

    let bb_desc = unsafe { backbuffer.GetDesc() };
    let bw = bb_desc.Width as u32;
    let bh = bb_desc.Height;
    if bw == 0 || bh == 0 || bw > MAX_RT_DIM || bh > MAX_RT_DIM {
        return false;
    }

    let load_error = load_error_screen_active();
    let picker_active = !load_error && save_picker_overlay_active();
    let full_frame = load_error
        || boot_bg_image().is_some()
        || picker_active
        || stats_overlay_active()
        || portrait_overlay_active();
    let frame = boot_view_render_frame(bw as usize, bh as usize);
    let ms_idx = BOOT_VIEW_MILESTONE_IDX.load(Ordering::SeqCst);
    let permille = BOOT_VIEW_LAST_PERMILLE.load(Ordering::SeqCst);
    let geom_changed = BOOT_VIEW_STRIP_W.swap(frame.w, Ordering::SeqCst) != frame.w
        || BOOT_VIEW_STRIP_H.swap(frame.h, Ordering::SeqCst) != frame.h;
    if picker_active {
        SAVE_PICKER_OVERLAY_DRAW_HITS.fetch_add(1, Ordering::SeqCst);
    }
    BOOT_VIEW_DRAWN_PERMILLE.store(permille, Ordering::SeqCst);
    BOOT_VIEW_DRAWN_IDX.store(ms_idx, Ordering::SeqCst);
    BOOT_VIEW_DRAWN_BG_ACTIVE.store(full_frame as usize, Ordering::SeqCst);

    let rgba = er_loading_bar_core::RgbaFrame {
        width: frame.w,
        height: frame.h,
        pixels: frame.rgba,
    };
    if !unsafe {
        er_d3d12_compositor::copy_rgba_frame_to_swapchain(
            swapchain_raw,
            &rgba,
            frame.dx,
            frame.dy,
            clear_first,
        )
    } {
        if geom_changed {
            append_autoload_debug(format_args!(
                "boot-view: shared compositor copy failed after geometry change (region {}x{} at {},{} clear_first={})",
                rgba.width, rgba.height, frame.dx, frame.dy, clear_first as usize,
            ));
        }
        return false;
    }

    if clear_first {
        if self_present_frame {
            BOOT_VIEW_SELF_FULL_CLEAR_HITS.fetch_add(1, Ordering::SeqCst);
        } else {
            BOOT_VIEW_PRESENT_FULL_CLEAR_HITS.fetch_add(1, Ordering::SeqCst);
        }
    }

    boot_view_note_draw_after_stop("composite");
    boot_view_note_nonfade_draw_during_fade();
    let hits = BOOT_VIEW_DRAW_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    if hits == 1 {
        append_autoload_debug(format_args!(
            "boot-view: first draw onto backbuffer {bw}x{bh} (region {}x{} at {},{}, bg={}, permille={permille})",
            rgba.width, rgba.height, frame.dx, frame.dy, full_frame as usize,
        ));
    }
    true
}
