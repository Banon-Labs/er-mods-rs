//! A walkable path to every other player in your session, drawn on the ground they would walk.
//!
//! Press the configured key (or use the configured item) during an invasion and every other
//! player in the session gets a coloured route from your feet to theirs, laid along the terrain,
//! bolder the closer they are. A player the navmesh cannot reach from where you stand gets a
//! glowing arrow out of your body pointing straight at them instead. A player who is both close
//! and in plain sight gets nothing -- you can already see them.
//!
//! # What makes the line trustworthy
//!
//! The route is not ours. It is the answer `CSHkAiWorld` gives its own characters when they ask
//! how to walk somewhere, so it goes around the cliff rather than off it. See [`navpath`] for the
//! call chain and where each address came from.
//!
//! # What this DLL does to the game
//!
//! Nothing. No detours, no memory writes, no param edits (which is what breaks Seamless
//! invasions), no input injection, no network traffic. It reads the roster, asks the navmesh a
//! question, and draws. It ships as its own ME3 `[[natives]]` entry and shares no state with any
//! other module in this workspace.

// Ungated on purpose: the config parser, the projection maths and the colour bookkeeping are pure
// and are exercised by `cargo test` on the host, where the game-facing modules compile out.
mod census;
mod config;
mod geometry;
mod log;
mod routes;
mod trail;

#[cfg(windows)]
mod game;
#[cfg(windows)]
mod navpath;
#[cfg(windows)]
mod render;
#[cfg(windows)]
mod sfx;

#[cfg(windows)]
use std::sync::{
    Once,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[cfg(windows)]
use eldenring::{
    cs::{CSTaskGroupIndex, CSTaskImp},
    fd4::FD4TaskData,
};
#[cfg(windows)]
use fromsoftware_shared::{FromStatic, SharedTaskImpExt};
#[cfg(windows)]
use windows::Win32::{Foundation::HINSTANCE, System::SystemServices::DLL_PROCESS_ATTACH};

#[cfg(windows)]
use crate::{
    log::{path_log, reset_log_file},
    routes::{Palette, Route, RouteShape, Snapshot},
    trail::Trail,
};

const DLL_MAIN_SUCCESS: i32 = 1;

/// Frames between status lines. At 60fps, roughly every ten seconds.
#[cfg(windows)]
const STATUS_LOG_TICKS: usize = 600;

/// Frames between config re-reads (a filesystem read). At 60fps, about once a second.
#[cfg(windows)]
const CONFIG_RELOAD_TICKS: usize = 60;

/// Frames between roster reads. Each read costs a raycast per player, and a path recomputed every
/// frame flickers as the navmesh answers land one frame apart.
#[cfg(windows)]
const ROSTER_EVERY_TICKS: usize = 10;

/// Frames a completed route is kept before its target is re-asked, and so how often a trail can be
/// torn down and re-laid. At 30 a live run placed over a thousand stones in three minutes.
#[cfg(windows)]
const ROUTE_REFRESH_TICKS: usize = 120;

#[cfg(windows)]
static START: Once = Once::new();
/// Is the overlay switched on?
#[cfg(windows)]
static ENABLED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static TICKS: AtomicUsize = AtomicUsize::new(0);
/// Routes successfully returned by the navmesh, for the status line.
#[cfg(windows)]
static ROUTES_FOUND: AtomicUsize = AtomicUsize::new(0);
/// Targets that fell back to the direction arrow.
#[cfg(windows)]
static ARROWS_DRAWN: AtomicUsize = AtomicUsize::new(0);
/// Targets suppressed by the close-and-visible rule.
#[cfg(windows)]
static SUPPRESSED: AtomicUsize = AtomicUsize::new(0);
/// World-marker effects actually handed to the engine.
#[cfg(windows)]
static MARKERS_SPAWNED: AtomicUsize = AtomicUsize::new(0);
/// World-marker effects taken back off the engine again. If this does not track `markers`, the
/// stones are accumulating and the despawn is not working.
#[cfg(windows)]
static MARKERS_REMOVED: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
unsafe extern "system" {
    fn GetAsyncKeyState(vkey: i32) -> i16;
}

/// `GetAsyncKeyState`'s high bit: the key is down right now.
#[cfg(windows)]
const KEY_DOWN_MASK: i16 = -0x8000;
/// Its low bit: the key was pressed since the previous call on this thread. Both bits are needed
/// -- a press and release entirely inside one frame sets only the low one, and polling the high
/// bit alone would drop it.
#[cfg(windows)]
const KEY_PRESSED_SINCE_MASK: i16 = 0x0001;

/// Edge detector for one virtual key.
#[cfg(windows)]
#[derive(Default)]
struct KeyEdge {
    was_down: bool,
}

#[cfg(windows)]
impl KeyEdge {
    fn pressed(&mut self, vkey: i32) -> bool {
        // SAFETY: a Win32 call taking a virtual-key code and returning a bitfield.
        let state = unsafe { GetAsyncKeyState(vkey) };
        let down = (state & KEY_DOWN_MASK) != 0;
        let pressed_since = (state & KEY_PRESSED_SINCE_MASK) != 0;
        let edge = (down && !self.was_down) || pressed_since;
        self.was_down = down;
        edge
    }
}

/// Whether the configured item was used since the last poll.
///
/// `ChrIns::tae_queued_use_item` (`ChrIns+0x160`) is what the animation system reads to decide
/// which goods row a use-item animation applies, so it names the item at the moment it is used.
/// Watching for a transition to the configured id is what stops holding the item from toggling
/// the overlay on and off sixty times a second.
#[cfg(windows)]
#[derive(Default)]
struct ItemTrigger {
    last_seen: Option<u32>,
}

#[cfg(windows)]
impl ItemTrigger {
    fn used(&mut self, current: Option<u32>, wanted: i32) -> bool {
        let fired =
            wanted > 0 && current == Some(wanted as u32) && self.last_seen != Some(wanted as u32);
        self.last_seen = current;
        fired
    }
}

/// One target's in-flight or completed route.
#[cfg(windows)]
struct TargetState {
    pending: Option<navpath::PendingRequest>,
    /// The last complete route, kept while the next one is computed so the line does not blink
    /// out every time it is refreshed.
    route: Option<Vec<[f32; 3]>>,
    /// Tick the current route was accepted, for [`ROUTE_REFRESH_TICKS`].
    computed_at: usize,
    /// True when the navmesh has said there is no way to walk there.
    unreachable: bool,
    /// The world-marker trail being laid for this target, if any.
    trail: Trail,
}

#[cfg(windows)]
impl Default for TargetState {
    fn default() -> Self {
        Self {
            pending: None,
            route: None,
            computed_at: 0,
            unreachable: true,
            trail: Trail::default(),
        }
    }
}

/// The one-shot proof that the navmesh call chain works, run without a second player.
///
/// A real request is only issued for a remote player, so without this the raw function pointers
/// and container walk in [`navpath`] would first run mid-invasion. On the first enable, one route
/// is requested to the nearest ordinary map character (on the navmesh by construction) and the
/// outcome is logged. Nothing is drawn from it.
#[cfg(windows)]
#[derive(Default)]
enum SelfCheck {
    /// Not yet attempted since the overlay was last switched on.
    #[default]
    Idle,
    /// Asked, waiting for the AI world's job to answer.
    Waiting {
        pending: navpath::PendingRequest,
        distance_meters: f32,
    },
    /// Answered once. It is not retried: the chain either runs or it does not, and repeating a
    /// diagnostic every time the roster is rebuilt is how a log becomes unreadable.
    Done,
}

/// Everything the game task carries between frames.
#[cfg(windows)]
#[derive(Default)]
struct TaskState {
    toggle: KeyEdge,
    item: ItemTrigger,
    palette: Palette,
    targets: std::collections::HashMap<u64, TargetState>,
    self_check: SelfCheck,
    /// Requests nobody wants the answer to any more, kept until the engine answers them anyway.
    draining: Vec<navpath::PendingRequest>,
}

/// Give up on a request's answer without giving up on the request.
///
/// An unfetched request holds a slot in the world's shared request ring forever, and there is no
/// cancel (see [`navpath::PendingRequest`]). So an abandoned request is polled until the engine
/// answers, and the answer is thrown away: one `is_ready` read per frame per abandoned request.
#[cfg(windows)]
fn abandon(draining: &mut Vec<navpath::PendingRequest>, pending: Option<navpath::PendingRequest>) {
    if let Some(pending) = pending {
        draining.push(pending);
    }
}

/// Poll everything in the drain list and discard whatever has answered.
///
/// Runs every frame, including while the overlay is off, because a slot the engine is holding on
/// our behalf is not freed by the player pressing a key.
#[cfg(windows)]
fn drain_abandoned(state: &mut TaskState) {
    if state.draining.is_empty() {
        return;
    }
    state.draining.retain_mut(|pending| {
        // SAFETY: the task runs on the game thread; each request is polled until it answers and
        // is then dropped, which is the contract `poll` documents.
        matches!(unsafe { pending.poll() }, navpath::PollOutcome::Pending)
    });
}

#[cfg(windows)]
fn wait_for_task_instance() -> Option<&'static CSTaskImp> {
    // Bounded: an unbounded spin here starved the wineserver on 1.17 (2026-08-29, measurement in
    // er_game_base::wait).
    er_game_base::wait::poll_until(|| unsafe { CSTaskImp::instance() }.ok())
}

/// One game frame.
#[cfg(windows)]
fn tick(state: &mut TaskState) {
    let ticks = TICKS.fetch_add(1, Ordering::Relaxed);

    // Compared by content, not timestamp, so an edit saved in the same second as the previous read
    // is still seen.
    if ticks.is_multiple_of(CONFIG_RELOAD_TICKS)
        && let Some(reloaded) = config::reload_if_changed()
    {
        if let Some(previous) = reloaded.previous_key_text.as_deref() {
            // Whichever key was physically down at the moment of the swap must not count as a
            // press of the new binding, so the edge detector starts over.
            state.toggle = KeyEdge::default();
            path_log(format_args!(
                "config: reloaded -- toggle key {previous} -> {}",
                reloaded.config.toggle_key_text
            ));
        } else {
            path_log(format_args!(
                "config: reloaded -- toggle key unchanged ({})",
                reloaded.config.toggle_key_text
            ));
        }
    }

    let config = config::config();

    let by_key = state.toggle.pressed(config.toggle_key);
    // Read the player only when an item trigger is configured: the pointer chase through a world
    // that may not exist yet killed the game at ~100ms when it ran unconditionally.
    let by_item = if config.trigger_item_id > 0 {
        // SAFETY: the task runs on the game thread; the reader screens the player pointer.
        let used_item = unsafe { game::current_use_item() };
        state.item.used(used_item, config.trigger_item_id)
    } else {
        false
    };
    if by_key || by_item {
        let enabled = !ENABLED.fetch_xor(true, Ordering::SeqCst);
        if !enabled {
            render::clear();
            for (_, mut target) in state.targets.drain() {
                abandon(&mut state.draining, target.pending.take());
                // SAFETY: game thread; every marker was spawned by this module.
                let removed = unsafe { target.trail.clear_placed() };
                MARKERS_REMOVED.fetch_add(removed, Ordering::Relaxed);
            }
            // Re-armed: the navmesh answer depends on where the player now stands.
            if let SelfCheck::Waiting { pending, .. } =
                std::mem::replace(&mut state.self_check, SelfCheck::Idle)
            {
                abandon(&mut state.draining, Some(pending));
            }
        }
        path_log(format_args!(
            "toggle: overlay {} (by {})",
            if enabled { "ON" } else { "OFF" },
            if by_key { "key" } else { "item" }
        ));
    }

    drain_abandoned(state);
    // SAFETY: the task runs on the game thread.
    unsafe { drain_held_marker(ticks) };

    if ENABLED.load(Ordering::SeqCst) && ticks.is_multiple_of(ROSTER_EVERY_TICKS) {
        rebuild(state, ticks, &config);
    }

    if ticks.is_multiple_of(STATUS_LOG_TICKS) {
        path_log(format_args!(
            "status: enabled={} overlay_installed={} draws={} last_segments={} tracked_targets={} \
             routes_found={} arrows={} suppressed={} draining={} markers={} removed={} live={}",
            ENABLED.load(Ordering::SeqCst),
            render::installed(),
            render::draws(),
            render::last_segments(),
            state.targets.len(),
            ROUTES_FOUND.load(Ordering::Relaxed),
            ARROWS_DRAWN.load(Ordering::Relaxed),
            SUPPRESSED.load(Ordering::Relaxed),
            // Should sit near zero; a steady climb puts the world's shared request ring at risk.
            state.draining.len(),
            MARKERS_SPAWNED.load(Ordering::Relaxed),
            MARKERS_REMOVED.load(Ordering::Relaxed),
            // What is in the world right now; unbounded growth means the despawn is broken.
            state
                .targets
                .values()
                .map(|target| target.trail.placed_count())
                .sum::<usize>(),
        ));
    }
}

/// Read the roster, advance every in-flight navmesh request, and publish the frame's routes.
#[cfg(windows)]
fn rebuild(state: &mut TaskState, ticks: usize, config: &config::PathConfig) {
    // SAFETY: the task runs on the game thread.
    let Some(roster) = (unsafe { game::roster(config.max_targets) }) else {
        // No world: no local player to draw from. Not an error, just the title screen.
        render::clear();
        return;
    };

    advance_self_check(state, &roster, config);

    // Separates "nobody in the roster" from the other causes of an empty screen (every request
    // refused, every segment dropped in projection).
    if ticks.is_multiple_of(STATUS_LOG_TICKS) {
        path_log(format_args!(
            "roster: remotes={} {}",
            roster.remotes.len(),
            roster.census
        ));
    }

    let present: Vec<u64> = roster
        .remotes
        .iter()
        .map(|remote| remote.field_ins_handle)
        .collect();
    state.palette.retain(&present);
    let departed: Vec<u64> = state
        .targets
        .keys()
        .filter(|handle| !present.contains(handle))
        .copied()
        .collect();
    for handle in departed {
        if let Some(mut target) = state.targets.remove(&handle) {
            abandon(&mut state.draining, target.pending.take());
            // SAFETY: game thread; every marker was spawned by this module.
            let removed = unsafe { target.trail.clear_placed() };
            MARKERS_REMOVED.fetch_add(removed, Ordering::Relaxed);
        }
    }

    let mut snapshot = Snapshot::default();
    for remote in &roster.remotes {
        // The game's own compass rule -- `MenuCommonParam` row 0 `compassEnemyHostInnerDistance`
        // at `+0xa4` is 30.0 m, squared at runtime in 1.16.2 `FUN_140775f30`, with no
        // line-of-sight test -- except that the compass compares in 2D (map-plane `dx`/`dy`, no
        // vertical term) and this compares in 3D, so a player far straight below still gets a
        // route.
        if remote.distance_meters < config.near_suppress_meters {
            SUPPRESSED.fetch_add(1, Ordering::Relaxed);
            // A target crosses into this distance with a request in flight on every approach.
            if let Some(mut target) = state.targets.remove(&remote.field_ins_handle) {
                abandon(&mut state.draining, target.pending.take());
                // SAFETY: game thread; every marker was spawned by this module.
                let removed = unsafe { target.trail.clear_placed() };
                MARKERS_REMOVED.fetch_add(removed, Ordering::Relaxed);
            }
            continue;
        }

        let target = state.targets.entry(remote.field_ins_handle).or_default();

        // Collect a finished search before starting another, or the ring fills with requests
        // nobody ever drains.
        if let Some(pending) = target.pending.as_mut() {
            // SAFETY: game thread; each request is polled until it answers and then dropped.
            match unsafe { pending.poll() } {
                navpath::PollOutcome::Pending => {}
                navpath::PollOutcome::Route(points) => {
                    ROUTES_FOUND.fetch_add(1, Ordering::Relaxed);
                    target.route = Some(points.into_iter().map(game::lift_waypoint).collect());
                    target.unreachable = false;
                    target.computed_at = ticks;
                    target.pending = None;
                }
                navpath::PollOutcome::NoRoute => {
                    target.route = None;
                    target.unreachable = true;
                    target.computed_at = ticks;
                    target.pending = None;
                }
            }
        }

        let stale = ticks.saturating_sub(target.computed_at) >= ROUTE_REFRESH_TICKS;
        if target.pending.is_none() && (stale || (target.route.is_none() && !target.unreachable)) {
            // SAFETY: game thread; both `ChrIns` pointers came from this frame's roster walk.
            match unsafe {
                navpath::request(
                    roster.local_chr_ins,
                    roster.local_field_ins_handle,
                    navpath::SearchLimits::new(config.search_range_meters, config.search_budget),
                    roster.local_position,
                    remote.position,
                )
            } {
                Ok(pending) => target.pending = Some(pending),
                Err(refusal) => {
                    // A refusal is a fact about the world (no navmesh here, that player is stood
                    // somewhere no character can walk), not a transient error to retry hard.
                    target.unreachable = true;
                    target.computed_at = ticks;
                    if ticks.is_multiple_of(STATUS_LOG_TICKS) {
                        path_log(format_args!(
                            "navmesh: no route request for target at {:.0}m -- {refusal:?}",
                            remote.distance_meters
                        ));
                    }
                }
            }
        }

        // The palette slot is stable across frames, so a player keeps the same stones.
        let slot = state.palette.slot_for(remote.field_ins_handle);
        let marker_fxr = config.marker_fxr_for(slot);
        let shape = match target.route.as_ref() {
            Some(points) if points.len() >= 2 => {
                if let Some(marker_fxr) = marker_fxr {
                    // Retarget first: an unmoved route keeps its trail, a moved one tears its old
                    // stones down before laying new ones.
                    let marker_variant = sfx::SpawnVariant {
                        a: config.marker_variant.0,
                        b: config.marker_variant.1,
                        c: config.marker_variant.2,
                    };
                    let spots = geometry::resample(
                        points,
                        config.marker_spacing_meters,
                        config.max_markers,
                    );
                    if target.trail.retarget(spots) {
                        // SAFETY: game thread; every marker was spawned by this module.
                        let removed = unsafe { target.trail.clear_placed() };
                        MARKERS_REMOVED.fetch_add(removed, Ordering::Relaxed);
                    }
                    // SAFETY: game thread; every marker was spawned by this module.
                    let behind = unsafe {
                        target
                            .trail
                            .prune_behind(roster.local_position, config.marker_keep_behind_meters)
                    };
                    MARKERS_REMOVED.fetch_add(behind, Ordering::Relaxed);
                    if !target.trail.finished() {
                        // SAFETY: as above.
                        let placed = unsafe {
                            target.trail.lay_next(
                                marker_fxr,
                                marker_variant,
                                config.markers_per_pass,
                            )
                        };
                        MARKERS_SPAWNED.fetch_add(placed, Ordering::Relaxed);
                    }
                }
                RouteShape::Walk(points.clone())
            }
            _ => {
                ARROWS_DRAWN.fetch_add(1, Ordering::Relaxed);
                let origin = game::arrow_origin(roster.local_position);
                // The head opens towards world up: the camera belongs to the render thread.
                let Some(arrow) = geometry::arrow(
                    origin,
                    remote.position,
                    config.arrow_meters,
                    [0.0, 1.0, 0.0],
                ) else {
                    continue;
                };
                RouteShape::Arrow(arrow)
            }
        };
        // A walk with world markers is already drawn by the engine; an arrow has no trail, so it
        // always draws.
        let markers_own_this_route = marker_fxr.is_some() && matches!(shape, RouteShape::Walk(_));
        if !markers_own_this_route {
            snapshot.routes.push(Route::new(
                shape,
                slot,
                remote.distance_meters,
                config.bold_at_meters,
                config.faint_at_meters,
            ));
        }
    }
    render::publish(snapshot);
}

/// Drive [`SelfCheck`] one step. Costs one navmesh request, once per enable, and draws nothing.
#[cfg(windows)]
fn advance_self_check(state: &mut TaskState, roster: &game::Roster, config: &config::PathConfig) {
    match std::mem::replace(&mut state.self_check, SelfCheck::Done) {
        SelfCheck::Done => {}
        SelfCheck::Idle => {
            // SAFETY: the task runs on the game thread.
            let Some((target, distance_meters)) =
                (unsafe { game::npc_probe_target(roster.local_position) })
            else {
                // No character to route to here; try again in the next place.
                state.self_check = SelfCheck::Idle;
                return;
            };
            // SAFETY: game thread; the local `ChrIns` came from this frame's roster walk and the
            // destination from a live physics module.
            match unsafe {
                navpath::request(
                    roster.local_chr_ins,
                    roster.local_field_ins_handle,
                    navpath::SearchLimits::new(config.search_range_meters, config.search_budget),
                    roster.local_position,
                    target,
                )
            } {
                Ok(pending) => {
                    path_log(format_args!(
                        "selfcheck: asked the navmesh for a route to a map character {distance_meters:.0}m away"
                    ));
                    state.self_check = SelfCheck::Waiting {
                        pending,
                        distance_meters,
                    };
                }
                Err(refusal) => {
                    path_log(format_args!(
                        "selfcheck: REFUSED at {distance_meters:.0}m -- {refusal:?}"
                    ));
                }
            }
        }
        SelfCheck::Waiting {
            mut pending,
            distance_meters,
        } => {
            // SAFETY: game thread; polled until it answers and then dropped.
            match unsafe { pending.poll() } {
                navpath::PollOutcome::Pending => {
                    state.self_check = SelfCheck::Waiting {
                        pending,
                        distance_meters,
                    };
                }
                navpath::PollOutcome::Route(points) => {
                    path_log(format_args!(
                        "selfcheck: PASS -- {} waypoints over {distance_meters:.0}m",
                        points.len()
                    ));
                    // SAFETY: game thread.
                    unsafe { marker_selfcheck(config) };
                }
                navpath::PollOutcome::NoRoute => {
                    path_log(format_args!(
                        "selfcheck: no route to a map character {distance_meters:.0}m away -- the \
                         chain ran and answered, which is what this checks"
                    ));
                }
            }
        }
    }
}

/// Prove the SFX spawn/despawn round-trip without a second player.
///
/// The marker path otherwise first runs for a remote player's route; on 2026-08-25 it took a live
/// Seamless session down right after `selfcheck: PASS`. So each configured effect is spawned at the
/// player's feet, held [`MARKER_SELFCHECK_HOLD_TICKS`], and removed, with a log line on each side.
///
/// # Safety
///
/// Must be called on the game thread.
#[cfg(windows)]
unsafe fn marker_selfcheck(config: &config::PathConfig) {
    if config.marker_fxr_ids.is_empty() {
        return;
    }
    // SAFETY: game thread; the reader screens the player pointer before touching it.
    let Some(at) = (unsafe { game::local_position() }) else {
        return;
    };
    let variant = sfx::SpawnVariant {
        a: config.marker_variant.0,
        b: config.marker_variant.1,
        c: config.marker_variant.2,
    };
    // The settings the DLL actually read, to check against the file on disk.
    path_log(format_args!(
        "marker-selfcheck: variant=({},{},{}) spacing={}m per_pass={} keep_behind={}m max={} \
         effects={:?}",
        variant.a,
        variant.b,
        variant.c,
        config.marker_spacing_meters,
        config.markers_per_pass,
        config.marker_keep_behind_meters,
        config.max_markers,
        config.marker_fxr_ids
    ));

    // One of every configured effect in a line at the player's feet, so candidates compare at a
    // glance; `bound=` separates "the engine refused this id" from "spawned but invisible". The
    // effects are local-only (confirmed live: another player present saw none of them).
    for (index, fxr_id) in config.marker_fxr_ids.iter().enumerate() {
        let offset = index as f32 * SELFCHECK_LINEUP_SPACING_METERS;
        let spot = [at[0] + offset, at[1], at[2]];
        // SAFETY: game thread.
        let Some(marker) = (unsafe { sfx::spawn_tracked(*fxr_id, spot, variant) }) else {
            path_log(format_args!(
                "marker-selfcheck: fxr {fxr_id} NOT SPAWNED -- the SFX manager is not up"
            ));
            continue;
        };
        path_log(format_args!(
            "marker-selfcheck: fxr {fxr_id} at +{offset:.0}m bound={} {}",
            marker.bound(),
            if marker.bound() {
                "-- the engine accepted it; whether you can SEE it is the other question"
            } else {
                "-- the engine REJECTED it: not resident, or out of range. Nothing was spawned."
            }
        ));
        HELD_MARKERS.with(|held| held.borrow_mut().push(marker));
    }
    HELD_UNTIL.store(
        TICKS.load(Ordering::Relaxed) + MARKER_SELFCHECK_HOLD_TICKS,
        Ordering::Relaxed,
    );
}

#[cfg(windows)]
const SELFCHECK_LINEUP_SPACING_METERS: f32 = 2.0;

/// Frames the self-check holds its markers, so the round-trip spans a gap like a real trail's.
#[cfg(windows)]
const MARKER_SELFCHECK_HOLD_TICKS: usize = 300;

#[cfg(windows)]
thread_local! {
    /// Only ever touched from the game thread.
    static HELD_MARKERS: std::cell::RefCell<Vec<sfx::Marker>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Tick at which the held line-up is torn down. Zero means nothing is held.
#[cfg(windows)]
static HELD_UNTIL: AtomicUsize = AtomicUsize::new(0);

/// # Safety
///
/// Must be called on the game thread.
#[cfg(windows)]
unsafe fn drain_held_marker(ticks: usize) {
    let until = HELD_UNTIL.load(Ordering::Relaxed);
    if until == 0 || ticks < until {
        return;
    }
    HELD_UNTIL.store(0, Ordering::Relaxed);
    let due = HELD_MARKERS.with(|held| std::mem::take(&mut *held.borrow_mut()));
    if due.is_empty() {
        return;
    }
    let count = due.len();
    path_log(format_args!(
        "marker-selfcheck: despawning {count} after {MARKER_SELFCHECK_HOLD_TICKS} frames held"
    ));
    for marker in due {
        // SAFETY: game thread; every handle came from `sfx::spawn_tracked`.
        unsafe { sfx::despawn(marker) };
    }
    path_log(format_args!(
        "marker-selfcheck: PASS -- {count} held marker(s) spawned and despawned without faulting"
    ));
}

#[cfg(windows)]
fn spawn_game_task() {
    let _ = std::thread::Builder::new()
        .name("er-invasion-path-task".to_owned())
        .spawn(move || {
            path_log(format_args!("game task thread waiting for CSTaskImp"));
            let Some(task) = wait_for_task_instance() else {
                path_log(format_args!(
                    "CSTaskImp never appeared; this shell stays inert rather than spinning"
                ));
                return;
            };
            path_log(format_args!("game task registering FrameBegin tick"));
            let mut state = TaskState::default();
            task.run_recurring(
                move |_data: &FD4TaskData| tick(&mut state),
                CSTaskGroupIndex::FrameBegin,
            );
        });
}

#[cfg(windows)]
fn install(module_base: usize) {
    reset_log_file();
    let config = config::init_config();
    ENABLED.store(config.start_enabled, Ordering::SeqCst);
    path_log(format_args!(
        "er-invasion-path attach: toggle_key={:?} trigger_item_id={} near_suppress={}m \
         bold_at={}m faint_at={}m max_targets={} config={}",
        config.toggle_key_text,
        config.trigger_item_id,
        config.near_suppress_meters,
        config.bold_at_meters,
        config.faint_at_meters,
        config.max_targets,
        config.config_path.display()
    ));
    render::install(module_base);
    spawn_game_task();
}

#[cfg(windows)]
#[unsafe(no_mangle)]
/// # Safety
///
/// Called by the Windows loader. On attach it only starts an installer thread -- hudhook's
/// install takes locks and enumerates modules, neither of which belongs under the loader lock.
pub unsafe extern "system" fn DllMain(
    module: HINSTANCE,
    reason: u32,
    _reserved: *mut core::ffi::c_void,
) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // First, before anything that can panic: a panic across `extern "system"` aborts with no
        // crash record, and this writes its file:line to the log. Per-DLL, since every cdylib
        // links its own `er-game-base`.
        er_game_base::panic_report::report_panics_to("er-invasion-path", crate::log::path_log);

        let module_base = module.0 as usize;
        START.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-invasion-path-install".to_owned())
                .spawn(move || install(module_base));
        });
    }
    DLL_MAIN_SUCCESS
}

#[cfg(not(windows))]
#[unsafe(no_mangle)]
pub extern "C" fn er_invasion_path_host_stub() -> i32 {
    DLL_MAIN_SUCCESS
}

// If this module wins the imgui context, every other overlay in the process has to be able to
// find it by name.
#[cfg(windows)]
er_build_watermark_core::export_overlay_host!();

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn holding_the_trigger_item_fires_once_not_every_frame() {
        let mut trigger = ItemTrigger::default();
        assert!(trigger.used(Some(2110), 2110));
        assert!(!trigger.used(Some(2110), 2110));
        assert!(!trigger.used(Some(2110), 2110));
        // Putting it away and using it again is a second toggle.
        assert!(!trigger.used(None, 2110));
        assert!(trigger.used(Some(2110), 2110));
    }

    #[test]
    fn a_different_item_never_fires_the_trigger() {
        let mut trigger = ItemTrigger::default();
        assert!(!trigger.used(Some(1000), 2110));
        assert!(!trigger.used(Some(9999), 2110));
    }

    #[test]
    fn the_item_trigger_is_off_when_no_item_is_configured() {
        let mut trigger = ItemTrigger::default();
        // Zero means "hotkey only"; no item use may toggle the overlay.
        assert!(!trigger.used(Some(0), 0));
        assert!(!trigger.used(Some(2110), 0));
    }
}
