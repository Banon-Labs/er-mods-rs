//! The local invasion filter: judges each Seamless match at `CS::SosSignMan::SetMultiplayJoinData`
//! (destination at `ServerPushJoinData+0x00`, readable before the player moves) and rejects one by
//! driving ERSC's own "Cancel search" option, which is non-destructive (the session walks
//! `0x22 -> 0x00` and searching continues; `scripts/frida-ersc-session-trace.py`).
//!
//! It does not fake an invasion, spoof session state, or enter `CSNetMan` / `QuickmatchManager` /
//! `CSBreakInPointManager`; everything it calls is a path the game runs anyway.
//!
//! # Static facts about `ersc.dll` (2026-08-05, re-measured on the supported build)
//!
//! * Invade (`ersc+0x25850` in the 2026-08-05 build) requires the session idle, takes the mutex at
//!   `S+0x100`, bails if `S+0x14C == 0x7fffffff`, writes `S+0x150 = 0xe`, releases: 15 of the
//!   `0x75`-byte function's 31 instructions, the rest being two fatal blocks. Cancel
//!   (`ersc+0x258d0`) is the same shape without the idle precondition, writing `0x23`. Neither
//!   queries anything.
//! * Across all 4903 functions in the unpacked `.text`, the "searching" state is stored at exactly
//!   one site, so there is no client-side candidate list to filter: everything after that store
//!   happens in the Themida-virtualised dispatcher and remotely. `SetMultiplayJoinData` is the
//!   first instant the destination exists here, so accept-then-reject is the only available shape.
//! * Both actions read `rcx` only, so `(OSM, 0, 1, 1)` is equivalent to what the engine passes.
//!
//! The addresses, field offsets and state numbers moved with the last Seamless update, so they
//! live in [`ersc`], selected by byte-checking the invade action before any is used. OSM cannot be
//! read from a static (see [`ersc::NEXT_OBJECT_OFFSET`]), so it is learned by observing the menu
//! builder. That leaves two detours: `SetMultiplayJoinData` (a game function) and the read-only
//! `ersc!show` observer. The option actions are not hooked.
//!
//! `ersc.dll` is relocatable, so every ERSC address is `module base + RVA`, byte-checked. Without
//! Seamless loaded the filter never arms.
//!
//! # Which Seamless build
//!
//! The latest only: Seamless rotates the lobby-key salt on release, so clients of different
//! builds cannot see each other's sessions anyway. [`resolve_ersc_abi`] picks from
//! [`ersc::SUPPORTED`] by byte-checking the invade action (called, never hooked, so its bytes stay
//! the shipped ones). Exactly one entry has to match; zero or two both refuse.
//!
//! # Fail-closed direction
//!
//! Every uncertainty resolves toward not cancelling: config missing, OSM unresolvable, ERSC absent
//! or unmeasured, anchor unresolved. The byte checks run through each action's state write rather
//! than stopping at a prologue because five functions share the option-action opening, and the
//! write is the only instruction that says which one this is.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use er_game_base::fnv1a::fnv1a64;
use er_invasion_warp_core::local_invasion::{InvasionAnchor, LocalInvasionConfig};
use er_invasion_warp_core::local_invasion_config::{
    CONFIG_FILE_NAME, DEFAULT_CONFIG_TOML, HotConfig,
};
use er_invasion_warp_core::param_row::PinAppearance;

mod hotkeys;

/// Gated like the item itself (it reads `GetAsyncKeyState`), or the host test build fails.
#[cfg(windows)]
pub use hotkeys::MarkKeys;

mod ersc;

mod actions;

pub(crate) mod banner;
pub(crate) mod map_pins_view;
#[cfg(windows)]
pub mod menu_object;
#[cfg(windows)]
mod menu_seams;
pub use map_pins_view::{log_pin_tier_tally, pin_appearance_for, pin_choice_signature};
pub(crate) mod differential_scan;
mod failed_cycle;
mod finger_reach;
use finger_reach::apply_finger_override;
pub(crate) use finger_reach::{
    FINGER_REACH_NEAR_AND_FAR, FINGER_REACH_NEARBY, FINGER_REACH_NONE, finger_reach,
    finger_reach_is_near_and_far, finger_reach_is_nearby_only, may_climb_band,
    may_widen_to_anywhere, set_finger_reach,
};
mod join_outcome;
mod lobby_key_observer;
pub(crate) mod lock_report;
pub(crate) mod search_banner;
mod session_field_trace;
pub(crate) mod session_scan;
pub(crate) use join_outcome::not_identified_detail;
#[cfg(windows)]
pub(crate) use join_outcome::trace_join_progress;
pub use join_outcome::{join_progress_idle_samples, tallies};
use session_field_trace::trace_session_field_writes;

pub use actions::{
    arm_invade_request, drive_invade_inline, drive_invade_with_owner, request_invade,
};
use actions::{
    arm_self_recovery, cancel_stalled_attempt_inner, connect_phase, drive_pending_reinvade,
    log_refusal_once, watch_for_failed_connect, watch_for_stall,
};
use lock_report::{
    HANDLER_ERSC_LOBBY_KEY, HANDLER_ERSC_SHOW, HANDLER_GAME_TASK, HANDLER_JOIN_DATA,
    cancel_row_refusal, enter_ersc_callback, enter_handler, inside_ersc_callback,
    lock_shape_refusal, mutex_shape_identifies_a_session, report_lock_preconditions,
};
use session_scan::cached_scan_for_session;

/// The four-argument shape of an ERSC option action. Only the first is read by the callee; the
/// rest are the constants the engine passes, so a stack trace looks like a user's own click.
///
/// The ABI is `-unwind` because these functions throw: `ersc+0x258d0` reaches
/// `_Throw_Cpp_error(5)` (an MSVC `std::system_error` via `_CxxThrowException`) when `_Mtx_lock`
/// reports the session mutex busy, and none of the 403 catch clauses in ersc.dll's exception
/// directory is on that path. Unwinding through a non-unwinding ABI is undefined behaviour
/// (Reference `panic.unwind.ffi.undefined`, RFC 2945), and with `-unwind` [`OurCall`]'s `Drop`
/// runs. The detours themselves still go through `er_hook::UnionFn`'s non-unwinding ABI.
type ErscActionFn = unsafe extern "system-unwind" fn(usize, usize, usize, usize) -> usize;

/// The last session state this module saw, so a transition to "cancelling" that we did not cause
/// can be recognised as the user's own Cancel search -- polled, rather than hooked.
static LAST_SESSION_STATE: AtomicUsize = AtomicUsize::new(usize::MAX);
/// Set while the filter is itself driving ERSC, so our own cancel is not mistaken for the user's.
/// Only set through [`OurCall::enter`], whose `Drop` clears it on every exit path; a missed clear
/// would make every later ERSC cancel read as our own.
static IN_OUR_CALL: AtomicBool = AtomicBool::new(false);

/// Holds [`IN_OUR_CALL`] for the duration of one call into ERSC, and clears it on the way out of
/// the scope however that happens.
struct OurCall;

impl OurCall {
    #[must_use]
    fn enter() -> Self {
        IN_OUR_CALL.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for OurCall {
    fn drop(&mut self) {
        IN_OUR_CALL.store(false, Ordering::SeqCst);
    }
}
/// Whether the dead-radius warning has been said.
static RADIUS_WITHOUT_HUNT_SAID: AtomicBool = AtomicBool::new(false);

/// Say once when a configured search radius can never do anything: `prefilter_radius` is read only
/// inside `hunt_target` (which returns early when `hunt` is off), inside the `RequestLobbyList`
/// detour that `steam_hooks` installs.
#[cfg(windows)]
pub fn warn_if_radius_is_inert(hunt: bool, steam_hooks: bool, radius: u8) {
    if radius == 0 || (hunt && steam_hooks) {
        return;
    }
    if RADIUS_WITHOUT_HUNT_SAID.swap(true, Ordering::SeqCst) {
        return;
    }
    let missing = match (hunt, steam_hooks) {
        (false, false) => "`hunt` and `steam_hooks` are both off",
        (false, true) => "`hunt` is off",
        (true, false) => "`steam_hooks` is off",
        (true, true) => unreachable!("guarded above"),
    };
    crate::standalone_log(format_args!(
        "prefilter: `search_radius = {radius}` can never take effect, because {missing}. The ring \
         is decided inside the lobby query, and that query is only narrowed when both are on. \
         Nothing is broken; the radius is simply not consulted, and this is said once."
    ));
}

/// Host-side stub.
#[cfg(not(windows))]
pub fn warn_if_radius_is_inert(_hunt: bool, _steam_hooks: bool, _radius: u8) {}

/// One line about whether Seamless has a session at all, for the heartbeat. Without a session no
/// invade call or lobby query can happen, and every downstream symptom looks like this mod failing.
#[cfg(windows)]
#[must_use]
pub fn session_report() -> String {
    match resolve_session() {
        Ok(session) => match read_session_state(session.abi, session.session) {
            Some(state) => format!("{:#x}@{state:#04x}", session.session),
            None => format!("{:#x}@unreadable", session.session),
        },
        Err(cause) => format!("{cause:?}"),
    }
}

/// Host-side stub.
#[cfg(not(windows))]
#[must_use]
pub fn session_report() -> String {
    "not-windows".to_owned()
}

/// True once an invade call has actually been made, until the attempt it started is counted. This
/// separates an attempt from a decline: without it, a silent decline in `drive_pending_reinvade`
/// re-armed by `arm_self_recovery` counted as an ended attempt and advanced the prefilter ladder
/// (run br-20260916-020020-8468: 1,836 such ends, zero invade drives, zero `RequestLobbyList`).
static ATTEMPT_DRIVEN: AtomicBool = AtomicBool::new(false);
/// Whether the held-for-item-use line has been said since the last clear tick.
static USE_IN_FLIGHT_SAID: AtomicBool = AtomicBool::new(false);
/// Whether the half-armed report has been made since the last complete arming.
static MISMATCHED_ARM_SAID: AtomicBool = AtomicBool::new(false);
/// The last guard-refusal and action-refusal reported, so each is said once.
static INVADE_GUARD_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);
static INVADE_ACTION_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);
/// True while a drive of ERSC's invade is out on its own thread and has not returned. The call
/// may block, so this stops the restart loop stacking one blocked thread per round.
static INVADE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
/// Armed by our own cancel: search again as soon as the session settles back to idle. Cleared the
/// moment the re-invade fires, so a session that never returns to idle cannot make this repeat.
static PENDING_REINVADE: AtomicBool = AtomicBool::new(false);
/// Attempts that ended without us cancelling them, and were restarted anyway. Counted separately
/// from `REINVADES` so "Seamless dropped it" is distinguishable from "we rejected it" in a log.
static SELF_RECOVERIES: AtomicUsize = AtomicUsize::new(0);
/// Set once the invade action has been found uncallable, cleared when it is callable again.
/// Without it `arm_self_recovery` and `drive_pending_reinvade` re-arm and clear every tick, forever
/// (6056 lines on 2026-09-08, 7523 on 2026-09-09, both from a Frida trampoline over the
/// byte-checked prologue; any Seamless build with a different prologue spins the same way).
static INVADE_ACTION_UNCALLABLE: AtomicBool = AtomicBool::new(false);
/// Attempts cancelled because a handshake step stopped progressing.
static STALL_RECOVERIES: AtomicUsize = AtomicUsize::new(0);
/// Calls a connect lost once it has outlived every success on record, so the player is told and
/// freed instead of waiting out Seamless's timeout.
static ATTEMPT_VERDICT: Mutex<er_invasion_warp_core::attempt_verdict::AttemptVerdict> =
    Mutex::new(er_invasion_warp_core::attempt_verdict::AttemptVerdict::new());
/// How many attempts the deadline has called lost, so two failures in a row are two pieces of
/// news (`reject_notice::Announced::Failed`).
static FAILED_CONNECTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static STALL_WATCHDOG: Mutex<crate::stall_watchdog::StallWatchdog> =
    Mutex::new(crate::stall_watchdog::StallWatchdog::new());
/// Slows the restart when Seamless refuses attempts instantly, which the stall watchdog cannot see
/// because every state is held too short.
static RESTART_BACKOFF: Mutex<crate::restart_backoff::RestartBackoff> =
    Mutex::new(crate::restart_backoff::RestartBackoff::new());
/// Monotonic origin for the stall clock; the DLL log carries no timestamps.
static PROCESS_START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
/// Game-task ticks since load, and the tick and millisecond stamps of the last logged session
/// transition. Both are recorded because Seamless's no-match retry dwells in `0x11` for a fixed
/// interval before returning to `0x0d`, and only frame-rate variation within a run tells a frame
/// counter (constant ticks) from a clock (constant ms); ~600 ticks nine times at steady fps
/// settled nothing. The implied fps is printed alongside.
static TICKS: AtomicU64 = AtomicU64::new(0);
static LAST_TRANSITION_TICK: AtomicU64 = AtomicU64::new(0);
static LAST_TRANSITION_MS: AtomicU64 = AtomicU64::new(0);
/// Decides which rejections are worth announcing.
static REJECT_NOTICE: Mutex<er_invasion_warp_core::reject_notice::RejectNotice> =
    Mutex::new(er_invasion_warp_core::reject_notice::RejectNotice::new());
/// Set once the banner has failed, so a missing notice is reported one time instead of every 20
/// seconds for the rest of the session.
static NOTICE_FAILED: AtomicBool = AtomicBool::new(false);
/// Cleared by a cancel the user performed. Their cancel means "stop looking", and it has to beat
/// our re-arm or the filter would fight them.
static AUTO_SEARCH_ARMED: AtomicBool = AtomicBool::new(false);

static CANCELS: AtomicUsize = AtomicUsize::new(0);
static KEEPS: AtomicUsize = AtomicUsize::new(0);
static REINVADES: AtomicUsize = AtomicUsize::new(0);

/// When a search this module caused was last seen to start, or `0` for "no search of ours is
/// outstanding". Feeds [`release_a_search_nothing_is_running`].
static OUR_SEARCH_SET_AT_MS: AtomicU64 = AtomicU64::new(0);

/// The `RequestLobbyList` count when that search was set, so the detector reads a delta.
static OUR_SEARCH_SET_CLOCK: AtomicUsize = AtomicUsize::new(0);

/// Whether the "Seamless is running it" line has been said for the current search.
static SEARCH_IS_LIVE_SAID: AtomicUsize = AtomicUsize::new(0);

/// How many searches were released because nothing picked them up.
static SEARCHES_RELEASED: AtomicUsize = AtomicUsize::new(0);

/// So "cannot judge this, the detour is not live" is said once rather than every tick.
static RELEASE_BLIND_SAID: AtomicUsize = AtomicUsize::new(0);

/// How long a search gets to reach Steam before it is treated as one nothing picked up. A healthy
/// session queries within a second (run br-20260916-083935-5990, `0x0e -> 0x0f` nineteen times);
/// the window is far wider because releasing a real search costs one search, while a parked dead
/// one costs the rest of the session.
const SEARCH_MUST_REACH_STEAM_WITHIN_MS: u64 = 20_000;

pub(crate) static CONFIG: Mutex<Option<HotConfig>> = Mutex::new(None);

/// Trampoline to the original `SetMultiplayJoinData` -- the module's only detour, and it is on the
/// game, not on Seamless.
static ORIG_SET_JOIN_DATA: AtomicUsize = AtomicUsize::new(0);

/// Trampoline to the original `CS::CSSessionManager::JoinSession`.
static ORIG_JOIN_SESSION: AtomicUsize = AtomicUsize::new(0);

/// Install-once latch for the join refusal.
static JOIN_SESSION_HOOK_INSTALLED: AtomicUsize = AtomicUsize::new(0);

/// Set by a `Verdict::Reject` and consumed by the very next `JoinSession`, which the game makes 87
/// bytes later in the same caller: `SosSignMan::JoinSession` calls `SetMultiplayJoinData` then
/// `CSSessionManager::JoinSession` with nothing between that can fail. A join that skipped the
/// judgement (co-op sign, summon, the player's own quickmatch) finds it clear.
static REFUSE_NEXT_JOIN: AtomicBool = AtomicBool::new(false);

/// How many joins have been refused before the RPC was sent.
static JOINS_REFUSED: AtomicUsize = AtomicUsize::new(0);

/// Install-once latch. The installer runs from the recurring game task rather than `DllMain`
/// because MinHook must not run under the loader lock.
static JOIN_HOOK_INSTALLED: AtomicUsize = AtomicUsize::new(0);
/// Logged-once latch for a successful OSM resolve, so the log records the address the run used
/// without repeating it every frame.
static OSM_REPORTED: AtomicUsize = AtomicUsize::new(0);
/// Logged-once latch for the menu-seam report, apart from [`OSM_REPORTED`] because the seams can
/// be read later than the address is logged (a resolve with `owner 0x0` comes first), or never.
static MENU_SEAMS_REPORTED: AtomicUsize = AtomicUsize::new(0);

/// The config lives in the game directory, next to every other `er-*.toml`.
pub(crate) fn config_path() -> PathBuf {
    er_game_base::log::game_directory_path().map_or_else(
        || PathBuf::from(CONFIG_FILE_NAME),
        |dir| dir.join(CONFIG_FILE_NAME),
    )
}

/// Write the documented default once, if absent, so the file exists to be edited.
pub fn ensure_config_file() {
    let path = config_path();
    if !path.exists() {
        match std::fs::write(&path, DEFAULT_CONFIG_TOML) {
            Ok(()) => crate::standalone_log(format_args!(
                "local-invasion: wrote the default config to {} (filter OFF until you enable it)",
                path.display()
            )),
            Err(error) => crate::standalone_log(format_args!(
                "local-invasion: could not write {}: {error} -- the filter stays OFF",
                path.display()
            )),
        }
    }
}

/// Re-read the config if it changed, logging the new state once per change.
fn refresh_config() {
    let path = config_path();
    let Ok(mut guard) = CONFIG.lock() else {
        return;
    };
    let hot = guard.get_or_insert_with(HotConfig::default);
    if let Some(outcome) = hot.reload_if_changed(&path) {
        if outcome.reverted_to_defaults {
            crate::standalone_log(format_args!(
                "local-invasion: config gone -- filter OFF (matches are left alone)"
            ));
        } else {
            // A radius alone does nothing: the widening search runs inside the `RequestLobbyList`
            // detour (`steam_hooks`) and starts from `hunt_filter_value`, `None` while `hunt` is
            // off. Name the missing switch.
            if outcome.config.prefilter_radius > 0 {
                let missing = match (outcome.config.hunt, outcome.config.steam_hooks) {
                    (true, true) => "",
                    (false, true) => "search_by_location",
                    (true, false) => "steam_hooks",
                    (false, false) => "search_by_location and steam_hooks",
                };
                if !missing.is_empty() {
                    crate::standalone_log(format_args!(
                        "local-invasion: search_radius={} does nothing while {} is off -- the \
                         widening search runs inside the lobby-query detour and starts from the \
                         tile hunt picks. Set {} = true in er-invasion-warp.toml.",
                        outcome.config.prefilter_radius, missing, missing
                    ));
                }
            }
            crate::standalone_log(format_args!(
                "local-invasion: config loaded enabled={} search_by_location={} \
                 search_radius={} reach={} may_widen_to_anywhere={} may_climb_band={} \
                 only_players_with_this_mod={} \
                 reject_notice={} auto_reinvade={} steam_hooks={} ersc_observers={} \
                 ersc_show_observer={} ersc_lobby_key_observer={} ersc_invade_observer={} \
                 blocks={} \
                 excluded={} mark={} unmark={} enable_toggle={} settings={} band_census={} \
                 band_census_view={}",
                outcome.config.enabled,
                outcome.config.hunt,
                outcome.config.prefilter_radius,
                // Printed together so a `reach=1` beside `may_widen_to_anywhere=true` (a broken
                // `Nearby only` promise) is visible.
                finger_reach(),
                may_widen_to_anywhere(),
                may_climb_band(),
                // Every option that changes behaviour appears on this line.
                outcome.config.dll_users_only,
                outcome.config.reject_notice,
                outcome.config.auto_reinvade,
                // The ersc_* switches decide whether this DLL detours Seamless at all (MinHook's
                // patch into it faulted at 0x140010043); they default off.
                outcome.config.steam_hooks,
                outcome.config.ersc_observers,
                outcome.config.ersc_show_observer,
                outcome.config.ersc_lobby_key_observer,
                outcome.config.ersc_invade_observer,
                outcome.config.allowed_blocks.len(),
                // Exclusions beat everything else, so a forgotten one looks like being elsewhere.
                outcome.config.blocked_blocks.len(),
                er_invasion_warp_core::keybind::key_name(outcome.config.mark_key),
                er_invasion_warp_core::keybind::key_name(outcome.config.unmark_key),
                er_invasion_warp_core::keybind::key_name(outcome.config.enable_toggle_key),
                er_invasion_warp_core::keybind::key_name(outcome.config.settings_key),
                er_invasion_warp_core::keybind::key_name(outcome.config.band_census_key),
                er_invasion_warp_core::keybind::key_name(outcome.config.band_census_view_key),
            ));
            warn_about_key_collisions(&outcome.config);
        }
        for issue in &outcome.issues {
            crate::standalone_log(format_args!(
                "local-invasion: config line {}: {}",
                issue.line, issue.message
            ));
        }
    }
}

/// Warn (not refuse) when two of this crate's keys land on the same physical key:
/// `GetAsyncKeyState`'s low bit is consumed by whichever poller reads it first, so the other fires
/// only sometimes.
fn warn_about_key_collisions(config: &LocalInvasionConfig) {
    let bindings = [
        ("mark_key", config.mark_key),
        ("unmark_key", config.unmark_key),
        ("enable_toggle_key", config.enable_toggle_key),
        ("settings_key", config.settings_key),
        // The view key is read only while the census panel holds the keyboard, so it is left out.
        ("band_census_key", config.band_census_key),
    ];
    for (index, (name, key)) in bindings.iter().enumerate() {
        for (other_name, other_key) in &bindings[index + 1..] {
            if key == other_key {
                crate::standalone_log(format_args!(
                    "local-invasion: {name} and {other_name} are BOTH {} -- two pollers on one key \
                     consume each other's press latch, so one of them will fire only sometimes. \
                     Give them different keys.",
                    er_invasion_warp_core::keybind::key_name(*key)
                ));
            }
        }
    }
}

/// Stand the auto re-search loop down because the player asked. Every cancel path re-arms the
/// hunt, and the only other player-driven stop (`install_show_observer`) needs `ersc_observers`,
/// which ships off; this one touches no `ersc.dll` seam.
#[cfg(windows)]
pub(crate) fn stand_down_hunt(reason: &str) {
    let was_armed = AUTO_SEARCH_ARMED.swap(false, Ordering::SeqCst);
    // The difficulty survives (a standing choice); the far-half latch belongs to this search.
    crate::invade_difficulty::leave_far_half(reason);
    // The place recital stops with the search, and its latch is forgotten too: it suppresses by
    // ordinal, so it would swallow the next search's `1 of N`.
    search_banner::clear();
    banner::forget_last_announcement();
    PENDING_REINVADE.store(false, Ordering::SeqCst);
    if let Ok(mut backoff) = RESTART_BACKOFF.lock() {
        backoff.stand_down();
    }
    if was_armed {
        crate::standalone_log(format_args!(
            "local-invasion: auto re-search stood down -- {reason}. Nothing here will start \
             another search until you ask for one."
        ));
    }
    cancel_live_search_for_player(reason);
    // After the cancel, not before: `FINGER_REACH_NONE` stops the query narrowing and drops the
    // forced `enabled`, so retiring it while the search still runs would let an unjudged query of
    // the whole population out. The sweep's neighbourhood goes with it.
    set_finger_reach(FINGER_REACH_NONE);
    crate::lobby_preflight::clear_sweep();
}

/// Give the running search back to Seamless, unfiltered and unjudged, and stop touching it. Unlike
/// [`stand_down_hunt`] the search keeps running.
///
/// Dropping the location filter alone is not a handover: [`apply_finger_override`] forces
/// `enabled`, `hunt` and `steam_hooks` on while `FINGER_REACH` is set. `FINGER_REACH_NONE` retires
/// the whole overlay in one store, so the far half is the Lynchpin's own search. Seamless's session
/// is not written, read or cancelled; it stays in `state_searching` and finishes on its own.
#[cfg(windows)]
pub(crate) fn hand_off_to_seamless(reason: &str) {
    let was_armed = AUTO_SEARCH_ARMED.swap(false, Ordering::SeqCst);
    set_finger_reach(FINGER_REACH_NONE);
    // The difficulty is the one thing that applies to the handed-back search. Set before the band
    // ladder resets, so no query reads a rung of one search and the bracket of none.
    crate::invade_difficulty::enter_far_half();
    // The band ladder goes back to the player's own band with the search.
    crate::lobby_preflight::end_search();
    PENDING_REINVADE.store(false, Ordering::SeqCst);
    if let Ok(mut backoff) = RESTART_BACKOFF.lock() {
        backoff.stand_down();
    }
    if was_armed {
        crate::standalone_log(format_args!(
            "local-invasion: handed the search back to Seamless -- {reason}. The filter, the \
             location narrowing and the re-search loop are all retired. The search itself keeps \
             running and its next query goes out with nothing of ours on it, so the whole \
             population answers it; nothing here will judge or cancel what it finds."
        ));
    }
    // No item is used here: the game refuses item use for the whole of a search (measured on
    // br-20260917-031431-f91c with `scripts/frida/use-gate-by-session-state.js`: only from session
    // state `0x01` did `GetSelectedGoodsUseAnim` fire and TAE 65 consume). The near half already
    // started the search; with no reach and no sweep, `hunt_target` answers `None` and Seamless's
    // next query carries only its own four keys.
}

/// Host-side stub.
#[cfg(not(windows))]
pub(crate) fn hand_off_to_seamless(_reason: &str) {}

/// Cancel a search that is running right now, because the player said stop (standing the loop
/// down only stops the next one). Refuses outside the four states where ersc draws its own Cancel
/// row (`0x0e`, `0x0f`, `0x10`, `0x12`): a row the player could not have clicked is outside the
/// action's preconditions.
#[cfg(windows)]
fn cancel_live_search_for_player(reason: &str) {
    let Ok(session) = resolve_session() else {
        return;
    };
    let Some(state) = read_session_state(session.abi, session.session) else {
        return;
    };
    if state == session.abi.state_idle {
        return;
    }
    if !lock_report::cancel_row_offered(state) {
        crate::standalone_log(format_args!(
            "local-invasion: you asked to stop ({reason}) but the session is at {state:#06x}, \
             where Seamless withdraws its own Cancel row -- the attempt is past the point it can \
             be called off and is left alone. The loop is stood down, so nothing follows it."
        ));
        return;
    }
    if actions::cancel_match(er_invasion_warp_core::local_invasion::RejectReason::PlayerStopped) {
        crate::standalone_log(format_args!(
            "local-invasion: cancelled the live search at {state:#06x} because {reason}"
        ));
    }
}

/// The config currently in force, re-reading the file first.
pub(crate) fn current_config() -> Option<LocalInvasionConfig> {
    refresh_config();
    let guard = CONFIG.lock().ok()?;
    let config = guard.as_ref().map(|hot| hot.current().clone())?;
    Some(apply_finger_override(config))
}

/// Whether Seamless has a session object the module could drive through (the option-menu object
/// is found by its session-shaped `+0x58`). Asked before a handoff so a run that cannot search says
/// so before the item is used.
#[cfg(windows)]
pub(crate) fn session_is_resolvable() -> bool {
    let Some(abi) = resolve_ersc_abi() else {
        return false;
    };
    let Some(base) = ersc_module_base() else {
        return false;
    };
    session_scan::cached_scan_for_session(base, abi).is_some()
}

/// Host-side stub.
#[cfg(not(windows))]
pub(crate) fn session_is_resolvable() -> bool {
    false
}

// ---------------------------------------------------------------------------------------------
// Which Seamless build is loaded
// ---------------------------------------------------------------------------------------------

/// The recognised build, as `index + 1` into [`ersc::SUPPORTED`]. `0` = not resolved yet;
/// [`ABI_REFUSED`] = resolved to "none of the builds we know".
static ABI: AtomicUsize = AtomicUsize::new(0);
/// Distinct from "not resolved yet" so the refusal is reported once and not retried.
const ABI_REFUSED: usize = usize::MAX;

/// Which Seamless Co-op build is loaded, or `None` if it is one this module cannot drive. Exactly
/// one [`ersc::SUPPORTED`] entry has to match; two would mean the invade pin does not
/// discriminate, so that refuses too. Cached (a loaded module cannot change identity), but callers
/// still byte-check the specific function before calling into it.
#[cfg(windows)]
fn resolve_ersc_abi() -> Option<&'static ersc::Abi> {
    match ABI.load(Ordering::SeqCst) {
        0 => {}
        ABI_REFUSED => return None,
        cached => return ersc::SUPPORTED.get(cached - 1),
    }
    let base = ersc_module_base()?;
    let mut matched: Option<usize> = None;
    let mut ambiguous = false;
    for (index, abi) in ersc::SUPPORTED.iter().enumerate() {
        if prologue_matches(base + abi.invade_action_rva, abi.invade_prologue) {
            ambiguous |= matched.is_some();
            matched = Some(index);
        }
    }
    match matched {
        Some(index) if !ambiguous => {
            let abi = &ersc::SUPPORTED[index];
            if ABI.swap(index + 1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "local-invasion: ersc.dll @0x{base:x} recognised as Seamless Co-op v{} -- filter armed \
                     (show=+0x{:x} invade=+0x{:x} cancel=+0x{:x} lobby_key=+0x{:x}, session state \
                     at S+0x{:x}, idle={:#x} searching={:#x} cancelling={:#x})",
                    abi.version,
                    abi.show_rva,
                    abi.invade_action_rva,
                    abi.cancel_action_rva,
                    abi.build_lobby_key_rva,
                    abi.session_state_offset,
                    abi.state_idle,
                    abi.state_searching,
                    abi.state_cancelling,
                ));
            }
            Some(abi)
        }
        outcome => {
            if ABI.swap(ABI_REFUSED, Ordering::SeqCst) == 0 {
                let known: Vec<&str> = ersc::SUPPORTED.iter().map(|abi| abi.version).collect();
                let complaint = if outcome.is_some() {
                    "matches MORE THAN ONE of the builds below, so the discriminator is not \
                     discriminating and none of them can be trusted"
                } else {
                    "is not one of the builds below: the invade action is not at any of their \
                     addresses with any of their bytes"
                };
                crate::standalone_log(format_args!(
                    "local-invasion: ersc.dll @0x{base:x} {complaint}. Known: {}. The filter stays \
                     inert and will NOT cancel anything -- that is the fail-closed direction, \
                     because driving an unrecognised build with these field offsets would cancel \
                     other players' invasions. To measure the new build: uv run --with capstone \
                     python3 scripts/locate-ersc-entry-points.py",
                    known.join(", "),
                ));
            }
            None
        }
    }
}

#[cfg(not(windows))]
fn resolve_ersc_abi() -> Option<&'static ersc::Abi> {
    None
}

// ---------------------------------------------------------------------------------------------
// Resolving Seamless's session, without hooking it
// ---------------------------------------------------------------------------------------------

/// Whether the module at `base` is still the one whose identity was recorded on first use. Reads
/// three PE-header fields and no code: any function it fingerprinted could be hooked (by this
/// module, MinHook or Frida) and read as a stranger. An unreadable module fails.
#[cfg(windows)]
fn module_identity_holds(base: usize) -> bool {
    /// `IMAGE_DOS_HEADER::e_lfanew`.
    const PE_LFANEW: usize = 0x3c;
    /// `IMAGE_NT_HEADERS::FileHeader::TimeDateStamp`.
    const PE_TIME_DATE_STAMP: usize = 8;
    /// `IMAGE_NT_HEADERS::OptionalHeader::AddressOfEntryPoint`.
    const PE_ENTRY_POINT: usize = 24 + 16;
    /// `IMAGE_NT_HEADERS::OptionalHeader::SizeOfImage`.
    const PE_SIZE_OF_IMAGE: usize = 24 + 56;
    /// Recorded identity, or 0 before the first successful read (folded identities are never 0).
    static IDENTITY: AtomicUsize = AtomicUsize::new(0);

    let Some(lfanew) = (unsafe { er_game_base::mem::safe_read_usize(base + PE_LFANEW) }) else {
        return false;
    };
    let nt = base + (lfanew & 0xffff_ffff);
    let read = |offset: usize| unsafe { er_game_base::mem::safe_read_usize(nt + offset) };
    let (Some(stamp), Some(entry), Some(size)) = (
        read(PE_TIME_DATE_STAMP),
        read(PE_ENTRY_POINT),
        read(PE_SIZE_OF_IMAGE),
    ) else {
        return false;
    };
    // Folded into one word so it fits one atomic.
    let identity =
        (stamp & 0xffff_ffff) ^ ((entry & 0xffff_ffff) << 16) ^ ((size & 0xffff_ffff) << 32);
    let identity = if identity == 0 { 1 } else { identity };
    match IDENTITY.compare_exchange(0, identity, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => true,
        Err(recorded) => recorded == identity,
    }
}

/// Host-side stub: there is no module to identify.
#[cfg(not(windows))]
fn module_identity_holds(_base: usize) -> bool {
    false
}

/// The option-menu object and its session, resolved by reading, plus the build they belong to.
#[derive(Clone, Copy)]
struct SeamlessSession {
    osm: usize,
    session: usize,
    abi: &'static ersc::Abi,
}

/// Whether the no-session refusal has been reported once.
static NO_SESSION_SAID: AtomicUsize = AtomicUsize::new(0);
/// The option-menu object, observed once when Seamless builds its menu. Zero until then.
static OSM: AtomicUsize = AtomicUsize::new(0);
/// Trampoline for the one ERSC observer.
static ORIG_SHOW: AtomicUsize = AtomicUsize::new(0);
static SHOW_HOOK_INSTALLED: AtomicUsize = AtomicUsize::new(0);

/// `ersc!show(OSM, groupId)` -- Seamless building its option menu. Pure observation: it copies the
/// first argument and runs the original with every argument untouched, because OSM has no static
/// to read it from.
#[cfg(windows)]
unsafe extern "system" fn show_observer(a: usize, b: usize, c: usize, d: usize) -> usize {
    // Stamp the thread, so `report_lock_preconditions` can name the owner.
    let _scope = enter_handler(HANDLER_ERSC_SHOW);
    let _ersc = enter_ersc_callback();
    // `a` is `show`'s first parameter, the option-menu object (prologue byte-checked before the
    // hook). Not gated on the `seamless` tag at `+0x68`: that tag once failed to match and
    // silently disabled cancelling (2026-08-05).
    //
    // Opening Seamless's menu stands the auto-search down. Inferring a user cancel from state
    // `0x22` was wrong: seven sites in ersc.dll write `0x22` to `S+0x110` and only one is the
    // Cancel-search action. `IN_OUR_CALL` excludes the rebuild our own cancel can cause.
    if a != 0
        && !IN_OUR_CALL.load(Ordering::SeqCst)
        && AUTO_SEARCH_ARMED.swap(false, Ordering::SeqCst)
    {
        PENDING_REINVADE.store(false, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "local-invasion: you opened Seamless's menu -- auto re-search stood down, the options \
             you see are Seamless's own and nothing here will act while you decide"
        ));
    }
    let first_capture = menu_object::capture_osm(a, &format!("its option menu (group={b})"));
    let orig = ORIG_SHOW.load(Ordering::SeqCst);
    if orig == 0 {
        return 0;
    }
    let result = unsafe { core::mem::transmute::<usize, ErscActionFn>(orig)(a, b, c, d) };
    // After the original: `show` clears and appends the option vector, so on entry
    // `+0x108`/`+0x110` still describe the previous (empty) menu (rows are 0x90 bytes).
    if first_capture {
        menu_seams::report_menu_seams(a);
    }
    result
}

/// Why a session could not be resolved, so a failed cancel names its cause.
#[derive(Clone, Copy, Debug)]
enum NoSession {
    /// Seamless is not loaded.
    ErscAbsent,
    /// Loaded, but not the build these offsets were measured against.
    ErscUnrecognised,
    /// Neither the shape scan nor the differential scan has a single answer yet; each invasion
    /// narrows them. (Opening Seamless's menu does not help: the `show` observer is off by default
    /// since MinHook's patch into `ersc.dll` faulted at `0x140010043`.)
    SessionNotIdentified,
    /// OSM is held but `+0x58` does not lead to a session-shaped object -- a stale pointer.
    SessionUnreadable,
}

impl NoSession {
    /// Which of the four it was, for the `join-progress` trace.
    fn label(self) -> &'static str {
        match self {
            Self::ErscAbsent => "<absent>",
            Self::ErscUnrecognised => "<unmeasured-build>",
            Self::SessionNotIdentified => "<session-not-identified>",
            Self::SessionUnreadable => "<session-unreadable>",
        }
    }
}

/// Resolve the option-menu object and its session, validating the shape a cancel depends on
/// (`OSM+0x58` reads as a pointer, the state field holds a small state). Only OSM and the build
/// are cached, and OSM is re-validated on every use: the session is a heap allocation this module
/// does not own.
fn resolve_session() -> Result<SeamlessSession, NoSession> {
    let base = ersc_module_base().ok_or(NoSession::ErscAbsent)?;
    let abi = resolve_ersc_abi().ok_or(NoSession::ErscUnrecognised)?;
    // Re-proved on every use from the PE header (`SizeOfImage`, `TimeDateStamp`,
    // `AddressOfEntryPoint`), which MinHook and Frida leave alone. Reading a function's opening
    // bytes broke this three times (`show`, `invade`, `cancel`), each when something hooked it.
    if !module_identity_holds(base) {
        return Err(NoSession::ErscUnrecognised);
    }
    let osm = OSM.load(Ordering::SeqCst);
    if osm == 0 {
        // No detour supplied it. Seamless's item-handler closure names the owner outright and
        // lives on the game heap, which `cached_scan_for_session` (writable ersc sections only)
        // cannot reach (run br-20260917-024109-9973: seven heartbeats of `SessionNotIdentified`
        // with Seamless healthy). Tried first: its needle is a pointer only Seamless writes.
        if let Some((session, owner)) =
            session_scan::cached_owner_from_item_handler_closure(base, abi)
        {
            if OSM_REPORTED.swap(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "local-invasion: session resolved from Seamless's item-handler closure -- \
                     session 0x{session:x}, owner 0x{owner:x}, with no dialog opened and nothing \
                     hooked inside ersc.dll. This is the path that works before any of Seamless's \
                     own items has been used."
                ));
            }
            return Ok(SeamlessSession {
                abi,
                session,
                osm: owner,
            });
        }
        let Some((slot, session, owner)) = cached_scan_for_session(base, abi) else {
            // Said once: otherwise this looks exactly like a run that found no hosts.
            if NO_SESSION_SAID.swap(1, Ordering::SeqCst) == 0 {
                crate::standalone_log(format_args!(
                    "local-invasion: no session resolved -- the scan crossed ersc.dll's writable                      data and found no pointer to one, so every drive will decline and no search                      can start. A silent run after this line is this, not `no hosts were found`.                      Printed once."
                ));
            }
            return Err(NoSession::SessionNotIdentified);
        };
        if OSM_REPORTED.swap(1, Ordering::SeqCst) == 0 {
            crate::standalone_log(format_args!(
                "local-invasion: session resolved WITHOUT hooking Seamless -- found at \
                 0x{session:x} via a pointer in ersc's own writable data at 0x{slot:x}, owner \
                 0x{owner:x}. This is the path that keeps the filter alive now that detouring \
                 ersc.dll with MinHook's five bytes faults at 0x140010043. An owner of 0 means the \
                 pointer WAS the session and nothing implies an owner -- the filter then judges \
                 and logs but declines to drive cancel/invade, because passing 0 as their first \
                 argument dereferences null inside ersc.dll."
            ));
        }
        // Gated on an owner: the report reads OSM-relative offsets, and the sweeper can supply
        // the owner seconds after the session resolves.
        #[cfg(windows)]
        if owner != 0 && MENU_SEAMS_REPORTED.swap(1, Ordering::SeqCst) == 0 {
            menu_seams::report_menu_seams(owner);
        }
        return Ok(SeamlessSession {
            osm: owner,
            session,
            abi,
        });
    }
    let session = unsafe { er_game_base::mem::safe_read_usize(osm + ersc::NEXT_OBJECT_OFFSET) }
        .filter(|session| *session != 0)
        .filter(|session| read_session_state(abi, *session).is_some())
        .ok_or(NoSession::SessionUnreadable)?;
    if OSM_REPORTED.swap(1, Ordering::SeqCst) == 0 {
        crate::standalone_log(format_args!(
            "local-invasion: Seamless session resolved -- OSM=0x{osm:x} session=0x{session:x}"
        ));
    }
    #[cfg(windows)]
    if MENU_SEAMS_REPORTED.swap(1, Ordering::SeqCst) == 0 {
        menu_seams::report_menu_seams(osm);
    }
    Ok(SeamlessSession { osm, session, abi })
}

/// Install the one ERSC observer. Idempotent; returns 1 on success. Runs from the game task: ERSC
/// is injected after this DLL, and MinHook must not run under the loader lock.
#[cfg(windows)]
fn install_show_observer() -> usize {
    if SHOW_HOOK_INSTALLED.load(Ordering::SeqCst) != 0 {
        return 0;
    }
    let Some(base) = ersc_module_base() else {
        return 0; // Seamless not loaded (yet) -- retry next tick
    };
    let Some(abi) = resolve_ersc_abi() else {
        SHOW_HOOK_INSTALLED.store(1, Ordering::SeqCst);
        return 0;
    };
    let address = base + abi.show_rva;
    // Reading `show` is safe here: this runs once, before the hook exists.
    if !prologue_matches(address, abi.show_prologue) {
        if SHOW_HOOK_INSTALLED.swap(1, Ordering::SeqCst) == 0 {
            // The generated constant, so the message names the build the pins describe.
            let supported = ersc::SUPPORTED_VERSION;
            crate::standalone_log(format_args!(
                "local-invasion: ersc.dll @0x{base:x} was recognised as Seamless Co-op v{} but does not carry \
                 that build's `show` at ersc+0x{:x} -- NOT touching it. The filter stays inert. \
                 This mod is measured against Seamless Co-op v{supported} and no other version: \
                 update to it, or, if yours is already newer, this mod has not been re-measured \
                 against your build yet. To see where the entry points went: uv run --with \
                 capstone python3 scripts/locate-ersc-entry-points.py",
                abi.version, abi.show_rva,
            ));
        }
        return 0;
    }
    if SHOW_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return 0;
    }
    match unsafe {
        er_hook::register_union_hook(address, show_observer as er_hook::UnionFn, &ORIG_SHOW)
    } {
        Ok(()) => {
            crate::standalone_log(format_args!(
                "local-invasion: observing ersc show @0x{address:x} (read-only; it is the only \
                 thing this DLL touches in Seamless, and only to learn the menu object's address)"
            ));
            1
        }
        Err(status) => {
            crate::standalone_log(format_args!(
                "local-invasion: union registration for ersc show failed: {status:?} -- the filter \
                 cannot find Seamless's session, so it will never cancel anything"
            ));
            0
        }
    }
}

/// The `seamless` ASCII tag at `OSM+0x68`. Without it any pointer-shaped value would pass.
pub(super) fn osm_tag_matches(osm: usize) -> bool {
    ersc::OSM_TAG.iter().enumerate().all(|(index, byte)| {
        unsafe { er_game_base::mem::safe_read_u8(osm + ersc::OSM_TAG_OFFSET + index) }
            .is_some_and(|got| got == *byte)
    })
}

/// The session state, or `None` when the value is not one a session would hold. The offset comes
/// from the [`ersc::Abi`] because a Seamless update has moved this field before.
fn read_session_state(abi: &ersc::Abi, session: usize) -> Option<u32> {
    let raw =
        unsafe { er_game_base::mem::safe_read_i32(session + abi.session_state_offset) }? as u32;
    (raw <= ersc::SESSION_STATE_MAX).then_some(raw)
}

/// [`read_session_state`], but strong enough to identify an object rather than merely read one.
/// `SESSION_STATE_MAX` is a range check, not an identity: the scan has latched onto zeroed memory
/// (every read `0x00`, so an attempt looked permanently in flight and `map_confirm` refused every
/// warp) and onto a UTF-16 text buffer (`0x61`, `0x62`, `0x63`), both 2026-09-04. So the state must
/// be one of the codes this ABI reverses (a session caught in another state is found on a later
/// pass), and the address must pass [`plausible_session_pointer`] first.
fn identifies_a_session(abi: &ersc::Abi, session: usize, discovering: bool) -> bool {
    // Cheapest first: the scan asks this of every qword in ersc's writable data (10.98 MB), and
    // `plausible_session_pointer`'s `VirtualQuery` is a kernel call.
    addressable_session_pointer(session)
        && read_session_state(abi, session).is_some_and(|state| {
            // While a join is in flight the real session is never idle: the invade action at
            // ersc+0x25850 opens `cmp dword [rdi+0x150], 1` / `jne` and then writes `0xe` there.
            // Six candidates latched while idle (0x3dfadb, 0x860f90f8, 0x451200, 0x45e00cb0,
            // 0xa2760038, 0xd2c0038) all sat at `0x01`, one of the commonest dwords. Only while
            // discovering: re-checking the cached session during the join it is cancelling would
            // refuse the pointer that performs the cancel (run br-20260908-212740-ea7c).
            if discovering && JOIN_IN_FLIGHT.load(Ordering::SeqCst) && state == abi.state_idle {
                return false;
            }
            // The mirror: with no join in flight a real session reads idle. Run
            // br-20260909-213454-2c38 latched `0x11500038` reading `0x23` with no search anywhere.
            if discovering && !JOIN_IN_FLIGHT.load(Ordering::SeqCst) && state != abi.state_idle {
                return false;
            }
            state == abi.state_idle
                || state == abi.state_searching
                || state == abi.state_cancelling
                || state == abi.state_offer_received
                // In an invasion, accepted only when re-checking. Without it the session stops
                // resolving once a join completes, `invasion_warp_policy()` stops answering
                // `MarkersOnly`, and the map pin and F7/F8/F9 warps go live mid-invasion.
                || (!discovering && state == abi.state_in_world)
        })
        // The `_Mtx_internal_imp_t` at `session+0x100`; the state alone false-positived live four
        // times.
        && mutex_shape_identifies_a_session(abi, session)
        && plausible_session_pointer(session)
}

/// The smallest address worth testing; below it is the null page and low reservations.
const MIN_PLAUSIBLE_SESSION_POINTER: usize = 0x1_0000;

/// Whether an address lies inside a loaded module's image rather than on the heap. The session is
/// allocated, never static: the scan once accepted `0x143c0cdc0` (`eldenring.exe+0x3c0cdc0`, game
/// `.data`) whose bytes passed every shape test, and Seamless's invade action locked that "mutex"
/// at `ersc+0x25871` until the stall watchdog fired (run br-20260908-191656-17a9, main thread
/// blocked at `ersc.dll+0x25876`).
fn inside_a_loaded_module(candidate: usize) -> bool {
    module_backing(candidate).is_some()
}

/// The module an address belongs to and its offset within it, or `None` for heap and other
/// non-image memory, so a refusal can name `eldenring.exe+0x3c0cdc0`.
fn module_backing(candidate: usize) -> Option<(String, usize)> {
    er_game_base::mem::module_backing(candidate)
}

/// The free half of [`plausible_session_pointer`]: nonzero-page and 8-aligned. A real session is at
/// least pointer-aligned (MSVC `operator new` gives 16); the 2026-09-06 false positive `0x3dfadb`
/// was a 3-byte-misaligned window into Wine pointers whose `+0x150` read `01 00 00 00`. Split from
/// the `VirtualQuery` half because the scan asks about every qword in 10.98 MB, and a kernel call
/// per candidate put the main thread at 100% of a core. Not `cfg`-gated, so host tests pin it.
fn addressable_session_pointer(candidate: usize) -> bool {
    candidate >= MIN_PLAUSIBLE_SESSION_POINTER && candidate.is_multiple_of(align_of::<usize>())
}

fn plausible_session_pointer(candidate: usize) -> bool {
    addressable_session_pointer(candidate) && !inside_a_loaded_module(candidate)
}

/// Why the session's own guard says not to drive an action through it, or `None`. Every Seamless
/// option action takes the mutex at `session+0x100`, then `cmp dword [rdi+0x14c], 0x7fffffff` and
/// bails on equal; that arm is parity with the callee (the field is MSVC's recursion count, so it
/// needs 2^31 nested locks). The arm that fires in practice is an unreadable, stale pointer.
fn session_guard_refuses(abi: &ersc::Abi, session: usize) -> Option<&'static str> {
    match unsafe { er_game_base::mem::safe_read_i32(session + abi.session_guard_offset) } {
        None => Some("the session pointer did not read, so it is stale or was never a session"),
        Some(raw) if raw as u32 == ersc::SESSION_GUARD_POISON => Some(
            "the lock-recursion field holds the sentinel ERSC's own actions bail on, so calling \
             one would do nothing",
        ),
        Some(_) => None,
    }
}

/// Log every session-state transition, and arm the auto re-search when the user starts one.
///
/// Arming happens only on a transition into searching, never on "not idle" (that re-armed the
/// frame after a stand-down). Searching is written to the state field at exactly one site in the
/// unpacked `.text`, the invade action (`0x150 = 0x0e`, one of 4903 functions, 2026-09-06), and ours
/// are claimed by [`note_state_after_our_action`] first, so an unclaimed one is the user's press.
fn trace_session_state(session: SeamlessSession) {
    let abi = session.abi;
    let Some(state) = read_session_state(abi, session.session) else {
        return;
    };
    let previous = LAST_SESSION_STATE.swap(state as usize, Ordering::SeqCst);
    if previous == state as usize {
        return;
    }
    log_transition(abi, previous, state, None);
    note_attempt_progress(abi, previous, state);
    if state == abi.state_searching {
        // A new hunt is a new question; whatever the last one turned into is spent.
        INVASION_ACTUALLY_HAPPENED.store(false, Ordering::SeqCst);
    }
    // `previous == usize::MAX` is the first reading, not a transition: a search this mod did not
    // watch begin is not one it manages (arming off a first read of `0x0e` once cancelled a search
    // and parked the session at `0x23`, run br-20260908-212740-ea7c).
    if state == abi.state_searching
        && previous != usize::MAX
        && !AUTO_SEARCH_ARMED.swap(true, Ordering::SeqCst)
    {
        crate::standalone_log(format_args!(
            "local-invasion: you started a search -- rejected matches will be cancelled and the \
             search restarted until one lands somewhere you want, or you cancel it yourself"
        ));
    }
}

/// Record the state our own call produced, so the transition tracer does not mistake it for the
/// user acting: our restart writes `0x0e` exactly as the option does (`mov dword [rdi+0x150], 0xe`
/// at `ersc+0x25886`, the only such site in the plaintext `.text`).
fn note_state_after_our_action(session: SeamlessSession, what: &str) {
    let Some(state) = read_session_state(session.abi, session.session) else {
        return;
    };
    let previous = LAST_SESSION_STATE.swap(state as usize, Ordering::SeqCst);
    if previous == state as usize {
        return;
    }
    log_transition(session.abi, previous, state, Some(what));
    // Start the clock for `release_a_search_nothing_is_running` here, the one place that knows the
    // action landed (the drive may block).
    if state == session.abi.state_searching {
        OUR_SEARCH_SET_AT_MS.store(now_ms().max(1), Ordering::SeqCst);
        // An unreadable baseline stores zero; at worst a clock at zero looks unmoved and releases.
        OUR_SEARCH_SET_CLOCK.store(session_clock(session).unwrap_or(0), Ordering::SeqCst);
    }
}

/// Seamless's own per-frame clock on the session, `session+0x238`, advanced once a frame while
/// Seamless services the session (established in [`session_field_trace`]).
#[cfg(windows)]
fn session_clock(session: SeamlessSession) -> Option<usize> {
    unsafe { er_game_base::mem::safe_read_usize(session.session + SESSION_COOLDOWN_OFFSET) }
}

/// Host-side stub: no session memory to read, so no evidence either way.
#[cfg(not(windows))]
fn session_clock(_session: SeamlessSession) -> Option<usize> {
    None
}

/// Put the session back to idle when the search we asked for was never picked up.
///
/// The invade action (`ersc+0x25850`) only takes the lock, returns unless idle, stores
/// `state_searching` and unlocks; a consumer of that state runs the search. If the consumer never
/// picks it up the session stays parked, and every later invade is refused, the player's own
/// Lynchpin included (run br-20260916-193045-979a: `0x0e` from tick 11400 for twenty minutes).
///
/// The oracle is the per-frame clock at `session+0x238`: moved since the invade means the search
/// is running. A `RequestLobbyList` delta cannot be the oracle: Seamless never calls it (five
/// connected runs, `hunt_hooked` true, `hunt_filters` 0, 30 `SetLobbyData` writes through the same
/// `SteamMatchMaking009` vtable). The field is written rather than cancel (`ersc+0x258d0`) driven,
/// because `state_cancelling` needs the same missing consumer to unwind.
fn release_a_search_nothing_is_running(session: SeamlessSession) {
    let set_at = OUR_SEARCH_SET_AT_MS.load(Ordering::SeqCst);
    if set_at == 0 {
        return;
    }
    if now_ms().saturating_sub(set_at) < SEARCH_MUST_REACH_STEAM_WITHIN_MS {
        return;
    }
    if read_session_state(session.abi, session.session) != Some(session.abi.state_searching) {
        OUR_SEARCH_SET_AT_MS.store(0, Ordering::SeqCst);
        return;
    }
    // An unreadable clock releases anyway: a parked session is worse than a cancelled healthy
    // search (run br-20260917-010514-40be never ended its search).
    let Some(clock) = session_clock(session) else {
        if RELEASE_BLIND_SAID.swap(1, Ordering::SeqCst) == 0 {
            crate::standalone_log(format_args!(
                "local-invasion: a search has held the searching state for \
                 {SEARCH_MUST_REACH_STEAM_WITHIN_MS}ms and `session+0x{SESSION_COOLDOWN_OFFSET:x}` \
                 could not be read at all, so this releases on the deadline alone. Leaving it \
                 parked would refuse every later invade, including the player's own Lynchpin. \
                 Printed once."
            ));
        }
        release_parked_search(session);
        return;
    };
    if clock != OUR_SEARCH_SET_CLOCK.load(Ordering::SeqCst) {
        // A real search. Re-arm rather than clear: a consumer that stops later still parks it.
        OUR_SEARCH_SET_AT_MS.store(now_ms().max(1), Ordering::SeqCst);
        OUR_SEARCH_SET_CLOCK.store(clock, Ordering::SeqCst);
        if SEARCH_IS_LIVE_SAID.swap(1, Ordering::SeqCst) == 0 {
            crate::standalone_log(format_args!(
                "local-invasion: the search has held the searching state for \
                 {SEARCH_MUST_REACH_STEAM_WITHIN_MS}ms and Seamless's own clock on the session is \
                 still advancing, so it is running the search and this leaves it alone. Printed \
                 once per search."
            ));
        }
        return;
    }
    release_parked_search(session);
}

/// Put the session back to idle and tell the player, for a search nothing picked up. Both deadline
/// paths (frozen clock, unreadable clock) end here.
#[cfg(windows)]
fn release_parked_search(session: SeamlessSession) {
    OUR_SEARCH_SET_AT_MS.store(0, Ordering::SeqCst);
    AUTO_SEARCH_ARMED.store(false, Ordering::SeqCst);
    PENDING_REINVADE.store(false, Ordering::SeqCst);
    // SAFETY: the session resolved this tick and `read_session_state` above proved this address
    // holds a readable state field for the supported build. The value written is the same constant
    // `ersc` itself stores through `mov dword ptr [rdi+0x150], imm`.
    unsafe {
        core::ptr::write_volatile(
            (session.session + session.abi.session_state_offset) as *mut u32,
            session.abi.state_idle,
        );
    }
    LAST_SESSION_STATE.store(session.abi.state_idle as usize, Ordering::SeqCst);
    let count = SEARCHES_RELEASED.fetch_add(1, Ordering::SeqCst) + 1;
    SEARCH_IS_LIVE_SAID.store(0, Ordering::SeqCst);
    crate::standalone_log(format_args!(
        "local-invasion: released the search (#{count}) -- the session held the searching state \
         for {SEARCH_MUST_REACH_STEAM_WITHIN_MS}ms and nothing inside Seamless picked the request \
         up. The state is back to idle because the invade action refuses to run while it reads \
         anything else, and leaving it parked would have blocked the Challenger's Lynchpin too."
    ));
    // SAFETY: the game's menu thread, which is this surface's stated contract. A refusal is not an
    // error here -- the release has already happened and only the notice would be missing.
    unsafe {
        crate::announce::show("No invasion found -- you can use the item again");
    }
}

/// Host-side stub: no session memory to write.
#[cfg(not(windows))]
fn release_parked_search(_session: SeamlessSession) {}

/// Feed the restart backoff the shape of the attempt, from transitions it already sees.
///
/// Three facts are all it needs, and each is a single transition:
///   * leaving idle  -> an attempt began, start the clock
///   * reaching [`ersc::Abi::state_offer_received`] -> this one is a real search, so clear any
///     accumulated penalty
///   * reaching idle -> the attempt is over; how long it lasted decides the delay
///
/// That state is the first step past the fast-fail path: the measured spin ran four states back to
/// idle without touching it, while every healthy attempt passed through it within ~150 ms. `INFERRED`:
/// its value was carried across the last update's `+1` renumber, not read out of an instruction.
fn note_attempt_progress(abi: &ersc::Abi, previous: usize, state: u32) {
    let Ok(mut backoff) = RESTART_BACKOFF.lock() else {
        return;
    };
    if previous == abi.state_idle as usize && state != abi.state_idle {
        backoff.attempt_started(now_ms());
    }
    if state == abi.state_offer_received {
        backoff.attempt_made_progress();
    }
}

/// The destination of the match in flight, remembered so the success banner can name it at the
/// moment the join actually lands rather than when the server first offered it. `usize::MAX` = no
/// match pending.
static PENDING_SUCCESS_BLOCK: AtomicUsize = AtomicUsize::new(usize::MAX);

/// This attempt actually became an invasion: the engine reported `LobbyState::Client`, written
/// only when the join RPC succeeded and the P2P session exists. Measured 2026-08-17: every real
/// join reached it 0.57-3.5s after join data; none of eleven rejected matches did (those go
/// `Joining(4) -> Closing(7) -> None(0)`).
static INVASION_ACTUALLY_HAPPENED: AtomicBool = AtomicBool::new(false);

/// When `SetMultiplayJoinData` last fired, in [`now_ms`]. `0` = not since launch.
static JOIN_DATA_AT_MS: AtomicU64 = AtomicU64::new(0);
/// Packed last-logged engine reading, so the trace prints on change instead of every frame.
/// `u64::MAX` is "nothing logged yet", which is distinct from any real packing.
static JOIN_PROGRESS_LAST: AtomicU64 = AtomicU64::new(u64::MAX);
/// Frames sampled where the engine had nothing in flight while ERSC still claimed an attempt.
static JOIN_PROGRESS_IDLE_SAMPLES: AtomicUsize = AtomicUsize::new(0);

/// The last in-world refusal, so it is written once rather than every tick.
static IN_WORLD_DROP_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);

/// The last connecting refusal, latched the same way.
static CONNECTING_DROP_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);

/// When the engine first reported a dead join while Seamless still claimed a match, in
/// [`now_ms`]. `0` = not currently reporting one.
static DEAD_JOIN_SINCE_MS: AtomicU64 = AtomicU64::new(0);

/// A match this filter kept whose join has not yet landed or died. Cleared when the engine reaches
/// `lobbyState::CLIENT`; if the join dies first, the hunt is re-armed.
static KEPT_JOIN_PENDING: AtomicBool = AtomicBool::new(false);

/// How many hunts were resumed because an accepted join died before it landed.
static KEPT_JOIN_FAILURES: AtomicUsize = AtomicUsize::new(0);

/// How many stranded matches have been dropped without the player reaching for the item.
static DEAD_JOIN_RECOVERIES: AtomicUsize = AtomicUsize::new(0);

/// How long `lobbyState` must read `CreateFailed`/`JoinFailed` before the match is dropped: enough
/// frames not to act on one sampled across a state change.
const DEAD_JOIN_GRACE_MS: u64 = 650;

/// The same, for a session the engine has torn down. Longer because our own refusal leaves
/// `lobbyState` at `None` for the ~1.3s Seamless takes to walk its state down, and a cancel there
/// would race the first (a stranded one lasted 2029 s on run br-20260910-021456-38bc).
const TORN_DOWN_GRACE_MS: u64 = 8_000;

/// Monotonic milliseconds since the first call.
fn now_ms() -> u64 {
    let start = *PROCESS_START.get_or_init(std::time::Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Write one session-state transition, stamped with how long the previous state was held, in
/// [`tick`] calls and in milliseconds (see [`TICKS`]), with the implied rate.
fn log_transition(abi: &ersc::Abi, previous: usize, state: u32, driven_by: Option<&str>) {
    let now = now_ms();
    let tick = TICKS.load(Ordering::SeqCst);
    let since_tick = tick.saturating_sub(LAST_TRANSITION_TICK.swap(tick, Ordering::SeqCst));
    let since_ms = now.saturating_sub(LAST_TRANSITION_MS.swap(now, Ordering::SeqCst));
    let first = previous == usize::MAX;
    crate::standalone_log(format_args!(
        "local-invasion: session state {} -> {:#04x} {}{}{}",
        if first {
            "(first read)".to_owned()
        } else {
            format!("{previous:#04x} {}", state_name(abi, previous as u32))
        },
        state,
        state_name(abi, state),
        // No dwell on the first line: the "previous state" is the whole process lifetime.
        if first {
            String::new()
        } else {
            format!(
                " -- held {since_tick} ticks / {since_ms}ms{}",
                match implied_fps(since_tick, since_ms) {
                    Some(fps) => format!(" (~{fps} fps)"),
                    None => String::new(),
                }
            )
        },
        match driven_by {
            Some(what) => format!(" (driven by us: {what})"),
            None => String::new(),
        },
    ));
    failed_cycle::advance_place_on_failed_cycle(abi, previous, state);
    failed_cycle::climb_band_on_failed_cycle(abi, previous, state);
    // The far half's latch ends with its search, so the Lynchpin's next search cannot inherit it.
    #[cfg(windows)]
    crate::invade_difficulty::observe_session_transition(
        er_invasion_warp_core::invade_difficulty::SessionTransition {
            previous: (previous != usize::MAX).then_some(previous as u32),
            state,
            idle: abi.state_idle,
            searching: abi.state_searching,
            driven_by_us: driven_by.is_some(),
            finger_armed: finger_reach() != FINGER_REACH_NONE,
        },
    );
    // Only a search starting from idle lifts the post-match quiet; every other arrival at
    // `SEARCHING` is a failed cycle restarting mid-search.
    if state == abi.state_searching && previous as u32 == abi.state_idle {
        banner::allow_search_banners();
    }
}

/// Ticks per second over a dwell, or `None` when the interval is too short to divide meaningfully.
#[must_use]
const fn implied_fps(ticks: u64, ms: u64) -> Option<u64> {
    if ms == 0 || ticks == 0 {
        return None;
    }
    Some(ticks.saturating_mul(1000) / ms)
}

/// Names for the three session states this module has evidence for, read from the loaded
/// [`ersc::Abi`]. Anything else prints unlabelled: the state machine lives in the
/// Themida-virtualised dispatcher and most of it is unknown.
fn state_name(abi: &ersc::Abi, state: u32) -> &'static str {
    match state {
        _ if state == abi.state_idle => "IDLE",
        _ if state == abi.state_searching => "SEARCHING",
        _ if state == abi.state_cancelling => "CANCELLING",
        _ => "(unreversed)",
    }
}

// ---------------------------------------------------------------------------------------------
// The one detour -- on the game
// ---------------------------------------------------------------------------------------------

/// `CS::SosSignMan::SetMultiplayJoinData(this, ServerPushJoinData*)`: the destination is decided
/// and the player has not moved. Judged before the original runs, against the incoming data
/// rather than a `CSGameMan` already written.
#[cfg(windows)]
unsafe extern "system" fn set_join_data_hook(a: usize, b: usize, c: usize, d: usize) -> usize {
    // Stamp the thread for `report_lock_preconditions`; `cancel_match` runs under this handler.
    let _scope = enter_handler(HANDLER_JOIN_DATA);
    // The only "we got a connection" marker (every 2026-08-16 stall, 53-213 s, came after it).
    // ERSC's `0x15` is a published flag bit, not a handshake stage.
    JOIN_DATA_AT_MS.store(now_ms(), Ordering::SeqCst);
    JOIN_PROGRESS_LAST.store(u64::MAX, Ordering::SeqCst);
    judge_incoming_match(b);
    let orig = ORIG_SET_JOIN_DATA.load(Ordering::SeqCst);
    if orig == 0 {
        return 0;
    }
    unsafe { core::mem::transmute::<usize, ErscActionFn>(orig)(a, b, c, d) }
}

/// The user's current config, for [`crate::lobby_publish`]'s hunt mode; the same hot-reloaded
/// snapshot the reject filter judges with.
#[must_use]
pub fn current_config_snapshot() -> Option<LocalInvasionConfig> {
    current_config()
}

/// The advertisement lobby's `CSteamID`, read out of the resolved Seamless session, so
/// [`crate::lobby_publish`] can publish without hooking `CreateLobby`. A host session creates two
/// lobbies; this is the one every `SetLobbyData` call was observed targeting (the other holds the
/// members).
#[cfg(windows)]
#[must_use]
pub fn advertisement_lobby_id() -> Option<u64> {
    let session = resolve_session().ok()?;
    let raw = unsafe {
        er_game_base::mem::safe_read_usize(
            session.session + crate::lobby_publish::SESSION_LOBBY_ID_OFFSET,
        )
    }?;
    // Zero is "no lobby yet".
    (raw != 0).then_some(raw as u64)
}

// ---------------------------------------------------------------------------------------------
// Judgement
// ---------------------------------------------------------------------------------------------

/// Resolve the anchor: where the player is, and what that location is called.
///
/// Returns `None` when the player's block cannot be read, which leaves matches alone.
#[cfg(windows)]
fn current_anchor() -> Option<InvasionAnchor> {
    let base = er_game_base::mem::game_module_base().ok()?;
    let block = unsafe { er_invasion_warp_core::warp::current_block_id(base) }?;
    // Names come from the injected pin registry, empty until the map is opened; name-based modes
    // then fail closed (`RejectReason::NothingToMatchAgainst`) and exact-block mode needs none.
    Some(InvasionAnchor::new(block, place_names_for_block(block)))
}

#[cfg(not(windows))]
fn current_anchor() -> Option<InvasionAnchor> {
    None
}

/// `PlaceName` text ids known for a block, from the injected pin registry.
fn place_names_for_block(block: u32) -> Vec<i32> {
    crate::map_hooks::registry_place_names_for_block(block)
}

/// Judge an incoming match and cancel it if the user's rules say so.
///
/// `join_data` is the `ServerPushJoinData*` from `SetMultiplayJoinData`'s second argument.
pub fn judge_incoming_match(join_data: usize) {
    let Some(config) = current_config() else {
        return;
    };

    // The switch gates the action, not the banner: the destination is announced either way, and
    // these reads are fault-closed and write nothing.

    // The block id is a bit pattern, so the `i32` -> `u32` cast is exact.
    let Some(destination) = (unsafe {
        er_game_base::mem::safe_read_i32(
            join_data + crate::map_seams::JOIN_DATA_DESTINATION_BLOCK_OFFSET,
        )
    })
    .map(|raw| raw as u32) else {
        crate::standalone_log(format_args!(
            "local-invasion: join data unreadable -- match left alone"
        ));
        return;
    };

    let Some(anchor) = current_anchor() else {
        crate::standalone_log(format_args!(
            "local-invasion: anchor unresolved -- match to {destination:#010x} left alone"
        ));
        return;
    };

    if !config.enabled {
        banner::announce_arrival(config.reject_notice, destination);
        // `host_steam_id` logs its own failure.
        if let Some(id) = host_steam_id() {
            crate::standalone_log(format_args!(
                "local-invasion: the host of this match is Steam id {id} ({id:#018x}), read from \
                 the Seamless session"
            ));
        }
        return;
    }

    // A match is when the session is both needed and likely to exist, so the sweeper's budget is
    // refilled here.
    #[cfg(windows)]
    session_scan::request_sweep_now();
    // From here until the join settles a scan refuses an idle candidate (`identifies_a_session`).
    // The cached answer is kept: `cached_scan_for_session` re-checks it on every call, and clearing
    // it here once left the rejection nothing to cancel through (run br-20260908-212740-ea7c).
    JOIN_IN_FLIGHT.store(true, Ordering::SeqCst);
    // The real session just left idle: keep only the recorded addresses that moved
    // (`differential_scan`). Only when nothing identified the session already: a co-op join leaves
    // it at `0x0d`, which `is_active_state` rejects, and run br-20261027-163119-9946 adopted
    // `0x8477c1c8` (state `0xb8171c6e`) over the needle's correct `0x469ac790`.
    #[cfg(windows)]
    if let Some(abi) = resolve_ersc_abi()
        && OSM.load(Ordering::SeqCst) == 0
        && ersc_module_base()
            .and_then(|base| session_scan::cached_owner_from_item_handler_closure(base, abi))
            .is_none()
        && let Some(session) = differential_scan::narrow_to_changed(abi)
    {
        crate::standalone_log(format_args!(
            "local-invasion: session identified by CHANGE at {session:#x} -- it read idle before \
             this join and an active state after it, which is what `ersc+0x25850` does to the \
             field and what nothing else in the address space did. Adopting it over the shape \
             scan's answer."
        ));
        session_scan::adopt_proven_session(session);
    }
    // No match is judged or cancelled here: this is after the connection to the host exists, so a
    // rejection could only tear down a negotiated invasion. `lobby_publish` narrows the query to
    // the wanted locations instead; what remains is the report.
    banner::announce_arrival(config.reject_notice, destination);
    crate::invade_below_penalty::on_match_landed();
    crate::standalone_log(format_args!(
        "local-invasion: match to {destination:#010x} accepted -- this build does not reject a \
         connected invasion by location; the prefilter narrows the query instead. Anchor \
         {:#010x}.",
        anchor.block
    ));
    if let Some(id) = host_steam_id() {
        crate::standalone_log(format_args!(
            "local-invasion: the host of this match is Steam id {id} ({id:#018x}), read from the \
             Seamless session"
        ));
    }
    // A join that then dies re-arms through `KEPT_JOIN_PENDING`.
    KEEPS.fetch_add(1, Ordering::SeqCst);
    KEPT_JOIN_PENDING.store(true, Ordering::SeqCst);
    AUTO_SEARCH_ARMED.store(false, Ordering::SeqCst);
    PENDING_REINVADE.store(false, Ordering::SeqCst);
    PENDING_SUCCESS_BLOCK.store(destination as usize, Ordering::SeqCst);
}

/// `SeamlessSession +0x1d8` -- the Steam id of the host this attempt is negotiating with.
///
/// Measured with the session field-change telemetry, run br-20260910-042516-3b5d: entering state
/// `0x16` writes `+0x1d0` (the lobby, the value `+0x1a8` held one state earlier) and `+0x1d8` (high
/// 32 bits `0x01100001`, an individual SteamID64) in one step, and idle zeroes both. Two invasions
/// gave two ids (`0x011000013cfa853f`, `0x0110000109940bbb`). `SetMultiplayJoinData` fires after
/// that transition, so the id is present when a match is judged.
///
/// Not read through `CSNetMan`: an RTTI sweep of the live process found no `CSBreakInManager`
/// class in this build (break-in state is `FNBreakInImpl@FromNet`, behind the `FNClientImpl` at
/// `CSNetMan+0x00`), so `[netMan+0xa8]` reads 0.
#[cfg(windows)]
const SESSION_HOST_STEAM_ID_OFFSET: usize = 0x1d8;

/// Host-side stub: there is no Seamless session off the game, so no match has a host.
#[cfg(not(windows))]
fn host_steam_id() -> Option<u64> {
    None
}

/// The Steam id of the host this attempt is negotiating with, or `None`.
#[cfg(windows)]
fn host_steam_id() -> Option<u64> {
    let session = match resolve_session() {
        Ok(session) => session,
        Err(cause) => {
            crate::standalone_log(format_args!(
                "local-invasion: the host cannot be named -- no Seamless session ({cause:?})"
            ));
            return None;
        }
    };
    // SAFETY: the fault-closed reader returns None rather than faulting on a bad address.
    let raw = unsafe {
        er_game_base::mem::safe_read_usize(session.session + SESSION_HOST_STEAM_ID_OFFSET)
    };
    match raw {
        Some(id) if id != 0 => Some(id as u64),
        other => {
            crate::standalone_log(format_args!(
                "local-invasion: the host cannot be named -- session={:#x}                  +{SESSION_HOST_STEAM_ID_OFFSET:#x} read {other:?}, so the engine has not written                  the host yet or this is not the session that holds it",
                session.session
            ));
            None
        }
    }
}

/// Whether a match is between its join data and its settlement; while set,
/// [`identifies_a_session`] refuses an idle session.
static JOIN_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// The state a driven cancel settles through on its way back to idle; the derivation is on
/// [`crate::stall_watchdog::state::CANCEL_SETTLING`].
#[cfg(windows)]
const CANCEL_SETTLING_STATE: u32 = crate::stall_watchdog::state::CANCEL_SETTLING;

/// Publish whether an invasion attempt is in flight, for the warp gate and the map's icon choice.
///
/// Anything but [`ersc::Abi::state_idle`] counts, not just searching: the attempt runs `0x0e`,
/// `0x0f`, `0x12`, the `0x13` offer, `0x14`, `0x15`, and a cancel unwinds via `0x23`/`0x24`; most
/// of these are written inside ersc's virtualised middle. An unreadable state counts as none.
#[cfg(windows)]
fn publish_invasion_attempt_state(session: SeamlessSession) {
    // Zero is uninitialised, not an attempt: counting it locked every map marker for a whole
    // session on 2026-09-04.
    let state = read_session_state(session.abi, session.session);
    let binding = state.is_some_and(|state| state != 0 && state != session.abi.state_idle);
    // During the cancel unwind (Seamless's 30.0 s `joinCheck` countdown) no attempt is reported,
    // but the warp is still refused: ersc is unwinding a join.
    let cancelling = state.is_some_and(|state| {
        state == session.abi.state_cancelling || state == CANCEL_SETTLING_STATE
    });
    er_invasion_warp_core::warp::set_invasion_attempt_state(binding && !cancelling, binding);
}

/// The gate the popup skip uses: the state of the session reached from the option-menu object
/// Seamless itself handed over, with no scan or cache in the path ([`session_is_idle`] can ride a
/// scanned look-alike that is later discarded, run `br-20260909-233549-72f5`). `false` before the
/// menu object is seen, which shows the dialog.
#[cfg(windows)]
#[must_use]
pub fn menu_object_session_is_idle() -> bool {
    let osm = OSM.load(Ordering::SeqCst);
    if osm == 0 {
        return false;
    }
    let Some(abi) = resolve_ersc_abi() else {
        return false;
    };
    // SAFETY: fault-closed read of the hop `show`'s own argument leads through.
    let Some(session) =
        (unsafe { er_game_base::mem::safe_read_usize(osm + ersc::NEXT_OBJECT_OFFSET) })
    else {
        return false;
    };
    read_session_state(abi, session).is_some_and(|state| state == abi.state_idle)
}

/// Whether the auto re-search loop is running. The popup skip asks: opening the item mid-hunt is
/// reaching for Cancel.
#[must_use]
pub fn auto_search_armed() -> bool {
    AUTO_SEARCH_ARMED.load(Ordering::SeqCst)
}

/// Stand the auto re-search loop down, because the player asked for the menu.
pub fn stand_down_auto_search() {
    if AUTO_SEARCH_ARMED.swap(false, Ordering::SeqCst) {
        PENDING_REINVADE.store(false, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "local-invasion: you opened the invasion item's own menu -- auto re-search stood down, \
             so the row in front of you is Seamless's and nothing here will act while you decide"
        ));
    }
}

/// The gate the popup skip actually calls: the menu object's own session when Seamless has handed
/// one over, and otherwise [`session_is_idle`], the weaker non-detour source (`OSM` needs the
/// `show` detour, which killed the game 29.5s into run `br-20260909-234159-0a54`). The second
/// value says which source answered.
#[cfg(windows)]
#[must_use]
pub fn popup_skip_gate_is_idle() -> (bool, &'static str) {
    if OSM.load(Ordering::SeqCst) != 0 {
        return (
            menu_object_session_is_idle(),
            "the menu object Seamless handed over",
        );
    }
    // A discard before the menu object arrived says nothing about that object (`OSM` is not a
    // scan result), so it clears the distrust latch.
    if OSM.load(Ordering::SeqCst) != 0 {
        SESSION_EVER_DISCARDED.store(0, Ordering::SeqCst);
    }
    if SESSION_EVER_DISCARDED.load(Ordering::SeqCst) != 0 {
        return (
            false,
            "nothing trustworthy -- no menu object, and the filter has already discarded a scanned \
             session as \"not one\", so its later answers may not suppress a dialog",
        );
    }
    (
        session_is_idle(),
        "the filter's own session (no menu object seen -- weaker, but not yet discarded)",
    )
}

/// How many qwords of the session this module will hand out for diffing: `session+0x00 ..
/// session+0x40`, the rule flags and their neighbours, well short of the state field at `+0x150`.
pub const SESSION_WINDOW_QWORDS: usize = 8;

/// The head of the session and the address it was read from. A window, because the Dried Fingers
/// rule changes a limit (one to three), not just a flag bit; the address, because
/// `resolve_session` can hand out a different allocation and two windows are only comparable at
/// the same address (run `br-20260915-184655-ba0a`).
pub fn seamless_session_head() -> Result<(usize, [u64; SESSION_WINDOW_QWORDS]), &'static str> {
    let session = resolve_session().map_err(NoSession::label)?;
    read_session_state(session.abi, session.session)
        .ok_or_else(|| NoSession::SessionUnreadable.label())?;
    let mut window = [0u64; SESSION_WINDOW_QWORDS];
    for (index, slot) in window.iter_mut().enumerate() {
        // SAFETY: fault-closed, and bounded to the head of an object already proved to be one.
        *slot = unsafe {
            er_game_base::mem::safe_read_usize(session.session + index * size_of::<usize>())
        }
        .ok_or_else(|| NoSession::SessionUnreadable.label())? as u64;
    }
    Ok((session.session, window))
}

/// Seamless's game-rule flags -- the qword at `session+0x00`.
///
/// One bitfield holds every rule the Judicator's Rulebook and its sibling menus toggle. Read out
/// of the three toggle actions, which are byte-identical apart from the mask and the message id:
///
/// ```text
/// ersc+0x25a50:  mov rax,[rcx+0x58]        ; the session, as every option action opens
///                cmp dword [rax+0x150],6   ; refuse unless the session is in this state
///                mov rbx,[rax]             ; the flags
///                mov rcx,rbx
///                xor rcx,0x10000           ; 0x20000 at +0x25c0c, 0x40000 at +0x25d8c
///                mov [rax],rcx
/// ```
///
/// Published raw; [`crate::host_effects`] names the bits that have been measured. Goes through the
/// full resolver (not only the menu object, which needs a menu opened this session), and errs with
/// [`NoSession::label`] so the cause is named.
pub fn seamless_game_rules() -> Result<u64, &'static str> {
    let session = resolve_session().map_err(NoSession::label)?;
    // Prove the object before publishing its first field.
    read_session_state(session.abi, session.session)
        .ok_or_else(|| NoSession::SessionUnreadable.label())?;
    // SAFETY: fault-closed read of the field every option action writes its rule bit into.
    let flags = unsafe { er_game_base::mem::safe_read_usize(session.session) }
        .ok_or_else(|| NoSession::SessionUnreadable.label())?;
    Ok(flags as u64)
}

/// Host-side stub: there is no Seamless to read a session out of.
#[cfg(not(windows))]
#[must_use]
pub fn menu_object_session_is_idle() -> bool {
    false
}

/// Host-side stub, as [`menu_object_session_is_idle`].
#[cfg(not(windows))]
#[must_use]
pub fn popup_skip_gate_is_idle() -> (bool, &'static str) {
    (false, "not windows")
}

/// True once the session has settled back to idle after a cancel.
#[must_use]
pub fn session_is_idle() -> bool {
    resolve_session()
        .ok()
        .and_then(|session| read_session_state(session.abi, session.session).zip(Some(session)))
        .is_some_and(|(state, session)| state == session.abi.state_idle)
}

// ---------------------------------------------------------------------------------------------
// ERSC resolution
// ---------------------------------------------------------------------------------------------

/// ERSC's runtime base (it is relocatable), or `None` when Seamless is not loaded.
#[cfg(windows)]
fn ersc_module_base() -> Option<usize> {
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const u8) -> isize;
    }
    let handle = unsafe { GetModuleHandleA(c"ersc.dll".as_ptr().cast()) };
    (handle != 0).then_some(handle as usize)
}

#[cfg(not(windows))]
fn ersc_module_base() -> Option<usize> {
    None
}

/// Action rvas whose byte check has already been reported as failing, so the per-tick caller logs
/// each refusal and each recovery once.
static REFUSED_ACTION_RVAS: std::sync::Mutex<std::collections::BTreeSet<usize>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Record that `rva` refuses, and answer whether this is the first time since it last worked.
fn first_refusal_of(rva: usize) -> bool {
    match REFUSED_ACTION_RVAS.lock() {
        Ok(mut refused) => refused.insert(rva),
        // A poisoned latch must not silence the refusal.
        Err(poisoned) => poisoned.into_inner().insert(rva),
    }
}

/// Forget a refusal, and answer whether one was standing.
fn clear_refusal_of(rva: usize) -> bool {
    match REFUSED_ACTION_RVAS.lock() {
        Ok(mut refused) => refused.remove(&rva),
        Err(poisoned) => poisoned.into_inner().remove(&rva),
    }
}

/// Resolve one ERSC action, refusing a pointer whose bytes are not the recognised build's. The
/// `prologue` runs through the action's state write: five functions share the first fourteen
/// bytes, and calling the wrong one cancels other players' invasions.
fn ersc_action(abi: &ersc::Abi, rva: usize, prologue: &[u8]) -> Option<ErscActionFn> {
    if inside_ersc_callback() {
        crate::standalone_log(format_args!(
            "local-invasion: refusing to hand out ersc+{rva:#x} -- this thread is inside a callback \
             ersc.dll made, so calling back into it would run its code from a frame it entered, \
             with whatever locks and half-finished state that call left behind. The action is \
             declined, not queued: the tick will reach it on a frame of the game's own."
        ));
        return None;
    }
    let base = ersc_module_base().or_else(|| {
        crate::standalone_log(format_args!(
            "local-invasion: ersc.dll not loaded -- nothing to filter"
        ));
        None
    })?;
    let address = base + rva;
    if !prologue_matches(address, prologue) {
        if first_refusal_of(rva) {
            crate::standalone_log(format_args!(
                "local-invasion: ersc+{rva:#x} does not hold the {} bytes this module measured for \
                 {} -- refusing to call it. The filter is disarmed until the RVAs are re-read \
                 against this ersc.dll: uv run --with capstone python3 \
                 scripts/locate-ersc-entry-points.py. This line is printed once per change, not \
                 once per tick.",
                prologue.len(),
                abi.version,
            ));
        }
        return None;
    }
    if clear_refusal_of(rva) {
        crate::standalone_log(format_args!(
            "local-invasion: ersc+{rva:#x} reads as itself again -- the action is callable"
        ));
    }
    Some(unsafe { core::mem::transmute::<usize, ErscActionFn>(address) })
}

fn prologue_matches(address: usize, expected: &[u8]) -> bool {
    expected.iter().enumerate().all(|(index, byte)| {
        unsafe { er_game_base::mem::safe_read_u8(address + index) }.is_some_and(|got| got == *byte)
    })
}

// ---------------------------------------------------------------------------------------------
// Installation
// ---------------------------------------------------------------------------------------------

/// `CS::CSSessionManager::JoinSession(this, MultiplayType, FnVector<byte>* lobbyIds, int limit)`.
///
/// Returns `false` without issuing the Steam join RPC when the match was just rejected (after the
/// original runs, a rejection waits out the RPC), and calls the original otherwise.
#[cfg(windows)]
unsafe extern "system" fn join_session_hook(a: usize, b: usize, c: usize, d: usize) -> usize {
    if REFUSE_NEXT_JOIN.swap(false, Ordering::SeqCst) {
        let refused = JOINS_REFUSED.fetch_add(1, Ordering::SeqCst) + 1;
        crate::standalone_log(format_args!(
            "local-invasion: refused the join before the RPC was sent (#{refused}) -- the engine \
             stays at its current lobby state with nothing outstanding, so the search resumes \
             without the 30s the parked disconnect would have cost"
        ));
        return 0;
    }
    let orig = ORIG_JOIN_SESSION.load(Ordering::SeqCst);
    if orig == 0 {
        return 0;
    }
    // SAFETY: the union stored the trampoline for this exact target.
    unsafe { core::mem::transmute::<usize, er_hook::UnionFn>(orig)(a, b, c, d) }
}

/// Hook `CS::CSSessionManager::JoinSession`. Idempotent; returns 1 on success. Without it a
/// rejection still cancels, at the cost of the engine's 30s wait.
#[cfg(windows)]
fn install_join_session_hook() -> usize {
    if JOIN_SESSION_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return 0;
    }
    let seam = crate::map_seams::CS_SESSION_MANAGER_JOIN_SESSION;
    let address = match unsafe { crate::map_seams::verify_seam(&seam) } {
        Ok(address) => address,
        Err(error) => {
            crate::standalone_log(format_args!(
                "local-invasion: {error} -- rejections will still cancel, but each one costs the \
                 engine's own 30s join wait"
            ));
            return 0;
        }
    };
    match unsafe {
        er_hook::register_union_hook(
            address,
            join_session_hook as er_hook::UnionFn,
            &ORIG_JOIN_SESSION,
        )
    } {
        Ok(()) => {
            crate::standalone_log(format_args!(
                "local-invasion: refusing rejected joins at {} @0x{address:x} (the seam's own \
                 2.7.2.0 address, which is where the detour went)",
                seam.name
            ));
            1
        }
        Err(status) => {
            crate::standalone_log(format_args!(
                "local-invasion: union registration for {} failed: {status:?} -- rejections fall \
                 back to cancelling after the join, which costs 30s when the RPC does not resolve",
                seam.name
            ));
            0
        }
    }
}

/// Hook `CS::SosSignMan::SetMultiplayJoinData`. Idempotent; returns 1 on success. Without it the
/// filter never sees a match.
#[cfg(windows)]
fn install_join_hook() -> usize {
    if JOIN_HOOK_INSTALLED.swap(1, Ordering::SeqCst) != 0 {
        return 0;
    }
    let seam = crate::map_seams::SET_MULTIPLAY_JOIN_DATA;
    let address = match unsafe { crate::map_seams::verify_seam(&seam) } {
        Ok(address) => address,
        Err(error) => {
            crate::standalone_log(format_args!(
                "local-invasion: {error} -- WITHOUT THIS HOOK THE FILTER NEVER SEES A MATCH"
            ));
            return 0;
        }
    };
    match unsafe {
        er_hook::register_union_hook(
            address,
            set_join_data_hook as er_hook::UnionFn,
            &ORIG_SET_JOIN_DATA,
        )
    } {
        Ok(()) => {
            crate::standalone_log(format_args!(
                "local-invasion: judging matches at {} @0x{address:x} (the seam's own 2.7.2.0 \
                 address, which is where the detour went)",
                seam.name
            ));
            1
        }
        Err(status) => {
            crate::standalone_log(format_args!(
                "local-invasion: union registration for {} failed: {status:?} -- THE FILTER IS \
                 INERT; every match will land wherever the server sends it",
                seam.name
            ));
            0
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Per-frame entry point
// ---------------------------------------------------------------------------------------------

/// One tick of the filter, called from the DLL's recurring game task. Cheap and idempotent.
///
/// # Safety
///
/// Game task thread, with the runtime up.
#[cfg(windows)]
pub unsafe fn tick(keys: &mut MarkKeys, game_has_focus: bool) {
    // Stamp the thread for `report_lock_preconditions`; `drive_pending_reinvade` and
    // `cancel_stalled_attempt` run under this handler.
    let _scope = enter_handler(HANDLER_GAME_TASK);
    // Before any early return, so dwells count every frame.
    TICKS.fetch_add(1, Ordering::SeqCst);
    install_join_hook();
    install_join_session_hook();
    crate::lobby_publish::report_persona_plumbing_once();
    // The detours inside `ersc.dll`, read per tick so the switch takes effect without a restart.
    // Default on before the first config read, so the `show` observer is not withheld at launch.
    struct ErscObservers {
        show: bool,
        lobby_key: bool,
        invade: bool,
    }
    let ersc_observers = current_config_snapshot().map(|config| ErscObservers {
        show: config.ersc_observers && config.ersc_show_observer,
        lobby_key: config.ersc_observers && config.ersc_lobby_key_observer,
        invade: config.ersc_observers && config.ersc_invade_observer,
    });
    // Both observe the same pointer, from different player actions (opening Seamless's menu,
    // using an invasion item), so each has its own key.
    if ersc_observers.as_ref().map(|c| c.invade).unwrap_or(true) {
        menu_object::install_invade_observer();
    }
    if ersc_observers.as_ref().map(|c| c.show).unwrap_or(true) {
        install_show_observer();
    }
    // Retries until the menu system exists; one byte-check per tick until then.
    crate::announce::install();
    // Outside the Seamless early return: a notice can be on screen while the session is
    // unresolvable.
    crate::announce::poll_measurement();
    // A diagnostic only, behind the config gate: installing it crashed the game 33 s later with
    // `STATUS_ILLEGAL_INSTRUCTION` at `eldenring.exe+0x10043` (run br-20260917-222254-be6f, builder
    // at `0x1800ad6e0`). The filter reads the key from `lobby_publish::seamless_match_key`, where
    // Seamless hands it to Steam, with nothing in `ersc.dll` touched.
    if ersc_observers.as_ref().map(|c| c.lobby_key).unwrap_or(true) {
        lobby_key_observer::install_lobby_key_observer();
    }
    if game_has_focus {
        keys.poll();
    } else {
        keys.forget();
    }
    // Engine fields, above the Seamless gate: they do not depend on ERSC, and the ordinary-play
    // baseline is part of the measurement.
    trace_join_progress(match resolve_session() {
        Ok(s) => read_session_state(s.abi, s.session)
            .map(|state| (state, s.abi.state_idle))
            .ok_or("<state-unreadable>"),
        Err(reason) => Err(reason.label()),
    });
    // Above the early return: a parked search blocks every later invade.
    if let Ok(session) = resolve_session() {
        release_a_search_nothing_is_running(session);
    }
    let Ok(session) = resolve_session() else {
        // No session is a definite "no attempt"; publishing it keeps a vanished session from
        // stranding the map dimmed and the warp refused.
        er_invasion_warp_core::warp::set_invasion_attempt_in_flight(false);
        report_armed_search_that_cannot_start();
        return;
    };
    ARMED_WITHOUT_SESSION_TICKS.store(0, Ordering::SeqCst);
    ARMED_WITHOUT_SESSION_SAID.store(false, Ordering::SeqCst);
    publish_invasion_attempt_state(session);
    trace_session_state(session);
    // Which session fields the Themida VM writes, and when: the only way left to learn the state
    // machine (ersc's .themida is 99.68% identical on disk and in memory, entropy unchanged, so no
    // plaintext x86 exists at runtime).
    trace_session_field_writes(session);
    // Order matters: the stall detector and the connect deadline may cancel (landing at idle),
    // self-recovery then arms the restart, and `drive_pending_reinvade` fires it, all in one tick.
    watch_for_stall(session);
    watch_for_failed_connect(session);
    arm_self_recovery(session);
    drive_pending_reinvade(session);
}

/// How many consecutive ticks an armed search has waited for a session that never resolved.
#[cfg(windows)]
static ARMED_WITHOUT_SESSION_TICKS: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
/// Whether the player has been told about it.
#[cfg(windows)]
static ARMED_WITHOUT_SESSION_SAID: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Roughly ten seconds at sixty ticks a second: past the moment a session is legitimately
/// unresolvable after a map change or first load, while the player is still looking.
#[cfg(windows)]
const ARMED_WITHOUT_SESSION_GRACE_TICKS: usize = 600;

/// Tell the player when a search they armed cannot start, instead of letting it sit silent. The
/// drive needs a session, and Seamless parks that pointer conditionally (bd memory
/// `session-pointer-not-always-parked-in-ersc-data-2026-09-16`: three runs, three slots, one found
/// nowhere in ersc's writable data).
#[cfg(windows)]
fn report_armed_search_that_cannot_start() {
    if !AUTO_SEARCH_ARMED.load(Ordering::SeqCst) {
        ARMED_WITHOUT_SESSION_TICKS.store(0, Ordering::SeqCst);
        return;
    }
    let waited = ARMED_WITHOUT_SESSION_TICKS.fetch_add(1, Ordering::SeqCst) + 1;
    if waited < ARMED_WITHOUT_SESSION_GRACE_TICKS
        || ARMED_WITHOUT_SESSION_SAID.swap(true, Ordering::SeqCst)
    {
        return;
    }
    crate::standalone_log(format_args!(
        "local-invasion: an armed search has waited {waited} tick(s) and Seamless's session has \
         never once been resolvable, so the invade action cannot be driven and this search has \
         not started. Telling the player, because the banner has been describing a search that \
         is not running."
    ));
    let notice = current_config_snapshot().is_none_or(|config| config.reject_notice);
    banner::announce_cannot_search(notice);
}

/// Host-side stub: no session to fail to resolve.
#[cfg(not(windows))]
fn report_armed_search_that_cannot_start() {}

/// Discard a cached session whose state cannot move while the engine's join demonstrably does. A
/// real session walks `0x0e, 0x0f, 0x12, 0x13, ...` through a join; five scanned candidates
/// (`0x3dfadb`, `0x860f90f8`, `0x451200`, `0x45e00cb0`, `0xa2760038`) sat at one value for a whole
/// invasion while `lobby` and `proto` advanced (run br-20260908-210559-6f26: nine readings of
/// `0x01` across 14.3 s of join). Unlike the static checks, a look-alike cannot pass this.
fn note_session_liveness(ersc_state: Option<u32>, lobby: u32, protocol: u32) {
    let Some(state) = ersc_state else {
        LIVENESS_STALE_SAMPLES.store(0, Ordering::SeqCst);
        return;
    };
    // A session Seamless handed over (`OSM`, set only by `capture_osm`) is not a guess and is
    // exempt: the real session holds `0x16` for a whole invasion (run `br-20260910-003946-b9b0`,
    // `OSM=0x466ad518 session=0x466ac930`, held 5995 and 8873 ticks; Frida saw it enter the `0x24`
    // writer with `state_on_entry=0x16`).
    if OSM.load(Ordering::SeqCst) != 0 {
        LIVENESS_STALE_SAMPLES.store(0, Ordering::SeqCst);
        return;
    }
    let engine = ((lobby as usize) << 16) | (protocol as usize);
    let previous_engine = LIVENESS_LAST_ENGINE.swap(engine, Ordering::SeqCst);
    let previous_state = LIVENESS_LAST_STATE.swap(state as usize, Ordering::SeqCst);
    // Only samples where the engine moved are evidence; quiet ones would discard an idle session.
    if previous_engine == engine || previous_engine == usize::MAX {
        return;
    }
    if previous_state != state as usize {
        LIVENESS_STALE_SAMPLES.store(0, Ordering::SeqCst);
        return;
    }
    let stale = LIVENESS_STALE_SAMPLES.fetch_add(1, Ordering::SeqCst) + 1;
    if stale < LIVENESS_STALE_LIMIT {
        return;
    }
    LIVENESS_STALE_SAMPLES.store(0, Ordering::SeqCst);
    log_refusal_once(
        &LIVENESS_REFUSAL_SAID,
        format_args!(
            "local-invasion: DISCARDING the cached session -- its state has read {state:#x} \
             across {stale} samples in which the engine's own join advanced (lobby/proto changed \
             every time). A real session moves through 0x0e/0x0f/0x12/0x13 during a join, so this \
             pointer is not one; five earlier candidates failed exactly this way while passing \
             every static check. Re-scanning."
        ),
    );
    #[cfg(windows)]
    session_scan::invalidate_cached_session();
    // The popup skip's scan fallback stops for this session: a false idle swallows the dialog
    // that leaves an invasion (bd auto-dismiss-must-be-scoped-not-every-dialog-2026-09-09).
    SESSION_EVER_DISCARDED.store(1, Ordering::SeqCst);
}

/// Whether any cached session has been discarded as "not a session" this run. Cleared only when a
/// menu object arrives.
static SESSION_EVER_DISCARDED: AtomicUsize = AtomicUsize::new(0);

/// `session+0x238` -- an f64 in the upper half of the qword, advancing once per frame while the
/// session sits in a state. Measured climbing 0.386s -> 14.1s across one stuck `0x23` on run
/// br-20260910-012230-666e.
const SESSION_COOLDOWN_OFFSET: usize = 0x238;
/// The last whole second reported for that clock, so it is logged once a second.
static COOLDOWN_LAST_WHOLE_SECOND: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Engine samples with an unchanged session state before the cache is discarded (the measured
/// look-alikes showed nine in a row).
const LIVENESS_STALE_LIMIT: usize = 4;
static LIVENESS_STALE_SAMPLES: AtomicUsize = AtomicUsize::new(0);
static LIVENESS_LAST_ENGINE: AtomicUsize = AtomicUsize::new(usize::MAX);
static LIVENESS_LAST_STATE: AtomicUsize = AtomicUsize::new(usize::MAX);
static LIVENESS_REFUSAL_SAID: Mutex<Option<String>> = Mutex::new(None);

/// Re-arm the hunt when a join this filter accepted dies before it lands. A join that lands
/// clears `KEPT_JOIN_PENDING` at `lobbyState::CLIENT` first, so it is never re-armed here.
#[cfg(windows)]
fn resume_the_hunt_if_an_accepted_join_died(
    progress: &er_invasion_warp_core::join_progress::JoinProgress,
) {
    if !progress.is_finished() || !KEPT_JOIN_PENDING.swap(false, Ordering::SeqCst) {
        return;
    }
    let count = KEPT_JOIN_FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
    if !actions::rearm_reinvade(true) {
        return;
    }
    crate::standalone_log(format_args!(
        "local-invasion: the match this filter accepted never landed (#{count}) -- {progress}. \
         Accepting stands the hunt down, so without this the player is left with no search running \
         after an invasion they never got to play."
    ));
}

// Must stay last: `tests::product_code` truncates scanned source at the first test-configuration
// attribute. Not spelled out here, because
// `the_only_cfg_test_in_scanned_source_is_the_trailing_test_module` counts literal occurrences.
#[cfg(test)]
mod tests;
