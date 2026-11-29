//! Everything read out of the live game: who else is in the session, where they are, whether you
//! can see them, and where the camera is looking.
//!
//! Read-only throughout: no game memory writes, no param patches (which break Seamless
//! invasions), no detours. The only game functions it calls are the navmesh query in
//! [`crate::navpath`] and the physics raycast below, both queries to the engine.

#![cfg(windows)]

use eldenring::cs::{CSCamera, ChrIns, ChrSet, PlayerIns, WorldChrMan};
use eldenring::position::HavokPosition;
use fromsoftware_shared::FromStatic;

use crate::census::{Census, NPC_CHR_TYPE, is_named_player_kind, is_player_kind};
use crate::geometry::{self, Camera};

/// Height above the physics origin that the "no route" arrow leaves the body at, so it emerges
/// from the character rather than from the dirt they are standing on.
const ARROW_ORIGIN_HEIGHT_METERS: f32 = 1.1;

/// How far above a waypoint the drawn line floats; the navmesh sits on the collision surface, and
/// a line exactly on it z-fights with the ground.
const PATH_LIFT_METERS: f32 = 0.06;

/// One other player in the session, reduced to what the overlay needs. No `ChrIns` pointer: the
/// navmesh agent is always the local player, who has to walk the route.
pub(crate) struct RemotePlayer {
    /// The engine's own name for this character, used to keep a path's colour stable across
    /// frames even as players enter and leave.
    pub(crate) field_ins_handle: u64,
    /// Physics-space position, at the feet.
    pub(crate) position: [f32; 3],
    /// Straight-line distance from the local player, in metres.
    pub(crate) distance_meters: f32,
}

/// The local player, and everyone else worth drawing a path to.
pub(crate) struct Roster {
    pub(crate) local_chr_ins: usize,
    pub(crate) local_field_ins_handle: u64,
    pub(crate) local_position: [f32; 3],
    pub(crate) remotes: Vec<RemotePlayer>,
    /// What the walk saw on its way to `remotes`, for the log.
    pub(crate) census: Census,
}

fn to_array(position: HavokPosition) -> [f32; 3] {
    [position.0, position.1, position.2]
}

/// The `FieldInsHandle`'s eight raw bytes, which is the form the navmesh agent descriptor wants.
///
/// `FieldInsHandle` is `repr(C, align(8))` over a `u32` selector and an `i32` block id, so the
/// little-endian qword the engine copies is `selector | (block_id << 32)`. The block id is cast
/// through `u32`, not sign-extended: a `-1` "no block" would otherwise fill the upper half.
fn handle_bits(chr_ins: &ChrIns) -> u64 {
    let handle = chr_ins.field_ins_handle;
    u64::from(handle.selector.0) | (u64::from(handle.block_id.0 as u32) << 32)
}

/// A character's physics position, or `None` when its physics module is not built yet (a
/// character mid-spawn still sits at the origin).
fn physics_position(chr_ins: &ChrIns) -> Option<[f32; 3]> {
    let position = to_array(chr_ins.modules.physics.position);
    position
        .iter()
        .all(|axis| axis.is_finite())
        .then_some(position)
        .filter(|position| geometry::length(*position) > f32::EPSILON)
}

/// Dead players stay in the ChrSet with a valid position.
fn is_live(chr_ins: &ChrIns) -> bool {
    chr_ins.modules.data.hp > 0
}

/// `ChrIns::chr_type`, read as the raw `i32` the field holds rather than the `ChrType` enum, which
/// names only 0..=22 and `-1`: a Seamless session may hold a value outside that set, and building
/// the enum from it would be undefined behaviour.
fn chr_type_raw(chr_ins: &ChrIns) -> i32 {
    // SAFETY: reads one `i32` field through a pointer to that same field.
    unsafe { *((&raw const chr_ins.chr_type).cast::<i32>()) }
}

/// The live local player, or `None` until one really exists.
///
/// During boot `WorldChrMan` is up long before the world, and `main_player` holds a non-null
/// pointer to nothing; dereferencing it killed the game at ~100ms on 2026-08-25 (`draws=0` in the
/// log). So the pointer is screened first: heap-aligned, with its vtable inside the game image.
///
/// # Safety
///
/// Must be called on the game thread.
unsafe fn live_main_player() -> Option<&'static PlayerIns> {
    // SAFETY: singleton access on the game thread; `Err` before the singleton exists.
    let world_chr_man = unsafe { WorldChrMan::instance() }.ok()?;
    let main_player = world_chr_man.main_player.as_ref()?;
    let address = std::ptr::from_ref::<PlayerIns>(main_player) as usize;
    // SAFETY: a plausibility screen on the raw address; reads nothing through it.
    if !unsafe { er_game_base::mem::is_heap_aligned_ptr(address) } {
        return None;
    }
    let module_base = er_game_base::mem::game_module_base().ok()?;
    // SAFETY: fault-tolerant read of the first qword; returns None rather than faulting.
    let vtable = unsafe { er_game_base::mem::safe_read_usize(address) }?;
    if !er_game_base::mem::vtable_in_game_image(vtable, module_base) {
        return None;
    }
    // SAFETY: the address is heap-plausible and carries a vtable from the game image, which is
    // as much as can be established without the engine's own liveness flag.
    Some(unsafe { &*(address as *const PlayerIns) })
}

/// The item the local player is using this frame, if any.
///
/// # Safety
///
/// Must be called on the game thread.
pub(crate) unsafe fn current_use_item() -> Option<u32> {
    // SAFETY: game thread; the player pointer is screened before any field is read.
    let player = unsafe { live_main_player() }?;
    player
        .chr_ins
        .tae_queued_use_item
        .as_valid()
        .map(|item| item.param_id())
}

/// The local player's feet, or `None` before there is a player.
///
/// # Safety
///
/// Must be called on the game thread.
pub(crate) unsafe fn local_position() -> Option<[f32; 3]> {
    // SAFETY: game thread; the reader screens the player pointer before any field is read.
    let main_player = unsafe { live_main_player() }?;
    physics_position(&main_player.chr_ins)
}

/// Read the session roster.
///
/// Returns `None` before the world exists -- at the title screen, during a load, and in any menu
/// state where there is no local player to draw from.
///
/// # Safety
///
/// Must be called on the game thread.
pub(crate) unsafe fn roster(max_targets: usize) -> Option<Roster> {
    // SAFETY: singleton access on the game thread; `Err` before the world is up.
    let world_chr_man = unsafe { WorldChrMan::instance() }.ok()?;
    // SAFETY: game thread; screened before any field is read.
    let main_player = unsafe { live_main_player() }?;
    let local_position = physics_position(&main_player.chr_ins)?;
    let local_chr_ins = std::ptr::from_ref(&main_player.chr_ins) as usize;

    let mut census = Census::default();
    let mut remotes = Vec::new();

    census.sets += 1;
    for player in world_chr_man.player_chr_set.characters() {
        let player: &PlayerIns = player;
        collect(
            &player.chr_ins,
            local_chr_ins,
            local_position,
            Origin::PlayerSet,
            &mut census,
            &mut remotes,
        );
    }

    // A Seamless session may put other players in a set other than `player_chr_set` (the same
    // hedge `er-enemynpc-effects` makes), so an empty player set widens to every ChrSet, picking
    // by kind. Only as a fallback: the per-block sets hold the map's hundreds of enemies.
    if remotes.is_empty() {
        census.widened = true;
        let inline_sets = [
            (&raw const world_chr_man.player_chr_set) as usize,
            (&raw const world_chr_man.ghost_chr_set) as usize,
            (&raw const world_chr_man.summon_buddy_chr_set) as usize,
            (&raw const world_chr_man.debug_chr_set) as usize,
        ];
        let mut walked: Vec<usize> = Vec::with_capacity(16);
        for chr_set in world_chr_man.chr_sets.iter().flatten() {
            let address = chr_set.as_ptr() as usize;
            if inline_sets.contains(&address) || walked.contains(&address) {
                continue;
            }
            walked.push(address);
            census.sets += 1;
            // SAFETY: an address the world itself stores in `chr_sets`, typed as the game types
            // it. This is the same walk `er-enemynpc-effects` performs every sweep.
            let chr_set = unsafe { &*(address as *const ChrSet<ChrIns>) };
            for chr_ins in chr_set.characters() {
                collect(
                    chr_ins,
                    local_chr_ins,
                    local_position,
                    Origin::WideSweep,
                    &mut census,
                    &mut remotes,
                );
            }
        }
    }

    // Nearest first, so the cap keeps the closest players.
    remotes.sort_by(|a, b| {
        a.distance_meters
            .partial_cmp(&b.distance_meters)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    remotes.truncate(max_targets);

    Some(Roster {
        local_chr_ins,
        local_field_ins_handle: handle_bits(&main_player.chr_ins),
        local_position,
        remotes,
        census,
    })
}

/// Where a character was found, which decides how much its `chr_type` is trusted (see
/// [`crate::census::is_named_player_kind`] for the measurement behind the asymmetry).
#[derive(Clone, Copy)]
enum Origin {
    /// `WorldChrMan::player_chr_set`. Membership is the evidence; an unfamiliar type here is
    /// accepted, because a session kind this build has not seen is likelier than a mistake.
    PlayerSet,
    /// Every other ChrSet in the world, walked only when the player set came back empty. An
    /// unfamiliar type here is map furniture, so only named player kinds are accepted.
    WideSweep,
}

impl Origin {
    fn accepts(self, chr_type: i32) -> bool {
        match self {
            Self::PlayerSet => is_player_kind(chr_type),
            Self::WideSweep => is_named_player_kind(chr_type),
        }
    }
}

/// Consider one character for the roster, counting it in the census either way.
fn collect(
    chr_ins: &ChrIns,
    local_chr_ins: usize,
    local_position: [f32; 3],
    origin: Origin,
    census: &mut Census,
    remotes: &mut Vec<RemotePlayer>,
) {
    let chr_type = chr_type_raw(chr_ins);
    census.count(chr_type);
    if std::ptr::from_ref(chr_ins) as usize == local_chr_ins {
        return;
    }
    if !origin.accepts(chr_type) || !is_live(chr_ins) {
        return;
    }
    let Some(position) = physics_position(chr_ins) else {
        return;
    };
    remotes.push(RemotePlayer {
        field_ins_handle: handle_bits(chr_ins),
        position,
        distance_meters: geometry::length(geometry::sub(position, local_position)),
    });
}

/// The nearest ordinary map character, as the self-check's navmesh destination. The map authored
/// an `Npc` standing on the navmesh, so a route to one exercises the whole chain rather than
/// stopping at a refusal.
///
/// # Safety
///
/// Must be called on the game thread.
pub(crate) unsafe fn npc_probe_target(local_position: [f32; 3]) -> Option<([f32; 3], f32)> {
    // SAFETY: singleton access on the game thread; `Err` before the world is up.
    let world_chr_man = unsafe { WorldChrMan::instance() }.ok()?;
    let mut best: Option<([f32; 3], f32)> = None;
    let mut consider = |chr_ins: &ChrIns| {
        if chr_type_raw(chr_ins) != NPC_CHR_TYPE || !is_live(chr_ins) {
            return;
        }
        let Some(position) = physics_position(chr_ins) else {
            return;
        };
        let distance = geometry::length(geometry::sub(position, local_position));
        if distance < MIN_PROBE_DISTANCE_METERS {
            return;
        }
        if best.is_none_or(|(_, closest)| distance < closest) {
            best = Some((position, distance));
        }
    };
    for chr_ins in world_chr_man.open_field_chr_set.base.characters() {
        consider(chr_ins);
    }
    for chr_set in world_chr_man.chr_sets.iter().flatten() {
        // SAFETY: an address the world itself stores in `chr_sets`, typed as the game types it.
        let chr_set = unsafe { &*(chr_set.as_ptr() as *const ChrSet<ChrIns>) };
        for chr_ins in chr_set.characters() {
            consider(chr_ins);
        }
    }
    best
}

/// Closest an NPC may be and still be a probe target: nearer, both endpoints may land in the same
/// navmesh face and exercise none of the search.
const MIN_PROBE_DISTANCE_METERS: f32 = 8.0;

/// The live camera, in the form [`crate::geometry`] projects with.
///
/// Read from `CSCamera::pers_cam_1`, whose `matrix` is the camera-to-world transform: rows 0..2
/// are the right/up/forward basis and row 3 is the eye. Returns `None` whenever the camera is not
/// up or its numbers are not finite, which is every frame before the world exists.
///
/// # Safety
///
/// Reads live game memory. Called from the render callback, where a torn read costs one frame's
/// worth of wrong geometry and nothing worse.
pub(crate) unsafe fn camera() -> Option<Camera> {
    // SAFETY: singleton access; `Err` before the camera exists.
    let cameras = unsafe { CSCamera::instance() }.ok()?;
    let cam = &cameras.pers_cam_1;
    let matrix = cam.matrix;
    let raw = [
        [matrix.0.0, matrix.0.1, matrix.0.2],
        [matrix.1.0, matrix.1.1, matrix.1.2],
        [matrix.2.0, matrix.2.1, matrix.2.2],
    ];
    let eye = [matrix.3.0, matrix.3.1, matrix.3.2];
    if raw
        .iter()
        .flatten()
        .chain(eye.iter())
        .any(|axis| !axis.is_finite())
        || !cam.fov.is_finite()
        || !cam.aspect_ratio.is_finite()
    {
        return None;
    }
    // Normalised, because the projection inverts this basis by transposing it, which is exact only
    // for an orthonormal basis (the engine's own tag path calls a general `Invert`). A zero-length
    // axis is the struct before the first real frame.
    let (Some(right), Some(up), Some(forward)) = (
        geometry::normalize(raw[0]),
        geometry::normalize(raw[1]),
        geometry::normalize(raw[2]),
    ) else {
        return None;
    };
    Some(Camera {
        right,
        up,
        forward,
        eye,
        fov_y: cam.fov,
        aspect: cam.aspect_ratio,
    })
}

/// Where the "no route" arrow leaves the player's body.
pub(crate) fn arrow_origin(local_position: [f32; 3]) -> [f32; 3] {
    [
        local_position[0],
        local_position[1] + ARROW_ORIGIN_HEIGHT_METERS,
        local_position[2],
    ]
}

/// Lift a navmesh waypoint clear of the surface it describes.
pub(crate) fn lift_waypoint(point: [f32; 3]) -> [f32; 3] {
    [point[0], point[1] + PATH_LIFT_METERS, point[2]]
}
