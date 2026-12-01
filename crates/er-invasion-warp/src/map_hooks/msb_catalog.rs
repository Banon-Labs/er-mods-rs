//! The session-scoped map data this crate accumulates: MSB invasion points, and the place
//! names the pins were given.
//!
//! Nothing here is a detour; these are session-lifetime caches, grown and never reset:
//!
//! * [`MSB_CATALOG`] -- `InvasionPoint` regions from the MSBs of maps resident this session, the
//!   only source of pins outside areas 60/61 (the `.aip` table has none).
//! * [`PLACE_NAMES_BY_BLOCK`] -- block -> `PlaceName` text ids, recorded as pins are named.
//!
//! The harvest reads live memory and is `cfg(windows)`; the accessors are not.

use super::*;

/// Invasion points harvested from the MSBs of maps that have been resident this session.
///
/// Not reset when the `.aip` catalog signature changes.
static MSB_CATALOG: std::sync::Mutex<
    er_invasion_warp_core::msb_invasion_points::MsbInvasionCatalog,
> = std::sync::Mutex::new(er_invasion_warp_core::msb_invasion_points::MsbInvasionCatalog::new());

/// Read every resident map's `InvasionPoint` regions into [`MSB_CATALOG`].
///
/// Returns `(points known, maps read)` after the fold. Skips maps already read.
///
/// # Safety
/// Game task thread, with the world up.
#[cfg(windows)]
pub(crate) unsafe fn refresh_msb_catalog() -> (usize, usize) {
    use er_invasion_warp_core::msb_invasion_points::{read_map_invasion_points, resident_blocks};
    let Ok(base) = er_game_base::mem::game_module_base() else {
        return (0, 0);
    };
    let mut catalog = match MSB_CATALOG.lock() {
        Ok(catalog) => catalog,
        Err(poisoned) => poisoned.into_inner(),
    };
    for (block, cap) in unsafe { resident_blocks() } {
        if catalog.has_observed(block) {
            continue;
        }
        // `None` = not loaded; left unobserved, since most of the static block list's caps are
        // dead on any frame (m15's 88 points were once skipped after a null-cap boot read).
        if let Some(read) = unsafe { read_map_invasion_points(base, block, cap) } {
            // Only regions with shape data yield a position; log the shortfall per map.
            let dropped = read.dropped();
            if dropped > 0 {
                crate::standalone_log(format_args!(
                    "map-msb: block {:#010x} reported {} InvasionPoint region(s) but only {} carried \
                     shape data -- {dropped} produced NO pin. The map will show fewer markers than \
                     the map actually has spawns, and this is the only place that difference is \
                     visible.",
                    block.raw(),
                    read.reported,
                    read.points.len()
                ));
            }
            catalog.absorb(block, read.points);
        }
    }
    (catalog.len(), catalog.observed_block_count())
}

/// Whether the harvest has actually read this block's MSB this session: only an unread block
/// deserves a provisional marker.
#[cfg(windows)]
pub(super) fn msb_has_observed(block: er_invasion_warp_core::invasion_warp::BlockKey) -> bool {
    let catalog = match MSB_CATALOG.lock() {
        Ok(catalog) => catalog,
        Err(poisoned) => poisoned.into_inner(),
    };
    catalog.has_observed(block)
}

#[cfg(not(windows))]
pub(super) fn msb_has_observed(_block: er_invasion_warp_core::invasion_warp::BlockKey) -> bool {
    false
}

#[cfg(windows)]
fn msb_pending_block_count() -> usize {
    use er_invasion_warp_core::msb_invasion_points::resident_blocks;
    let catalog = match MSB_CATALOG.lock() {
        Ok(catalog) => catalog,
        Err(poisoned) => poisoned.into_inner(),
    };
    unsafe { resident_blocks() }
        .into_iter()
        .filter(|(block, _)| !catalog.has_observed(*block))
        .count()
}

/// Resident blocks that have answered "no invasion points" at least once but are not believed yet.
///
/// Separates a block mid-confirmation from one whose cap was never live.
#[cfg(windows)]
fn msb_confirming_block_count() -> usize {
    use er_invasion_warp_core::msb_invasion_points::resident_blocks;
    let catalog = match MSB_CATALOG.lock() {
        Ok(catalog) => catalog,
        Err(poisoned) => poisoned.into_inner(),
    };
    unsafe { resident_blocks() }
        .into_iter()
        .filter(|(block, _)| catalog.pending_empty_reads(*block) > 0)
        .count()
}

#[cfg(not(windows))]
pub(crate) unsafe fn refresh_msb_catalog() -> (usize, usize) {
    (0, 0)
}

/// How many frames between resident-map harvests.
///
/// A cost/latency choice: the resident set changes only across a load boundary.
#[cfg(windows)]
const MSB_HARVEST_FRAME_STRIDE: u64 = 60;

/// The area byte of a packed `BlockId`: `area.block.region.index`, one byte each, area highest.
const BLOCK_ID_AREA_SHIFT: u32 = 24;

/// Areas 50..89 are the open world, matching upstream `BlockId::is_overworld`.
///
fn is_overworld_block(raw: u32) -> bool {
    let area = (raw >> BLOCK_ID_AREA_SHIFT) & 0xff;
    (50..89).contains(&area)
}

#[cfg(windows)]
unsafe fn log_msb_cap_census() {
    use er_invasion_warp_core::msb_invasion_points::resident_blocks;
    let Ok(base) = er_game_base::mem::game_module_base() else {
        return;
    };
    let blocks = unsafe { resident_blocks() };
    let total = blocks.len();
    let non_null = blocks.iter().filter(|(_, cap)| *cap != 0).count();
    let live = blocks
        .iter()
        .filter(|(_, cap)| unsafe {
            er_invasion_warp_core::msb_invasion_points::msb_res_cap_looks_live(base, *cap)
        })
        .count();

    // The block the player is actually in, and whether the list can see it. `None` means the world
    // does not list it at all, which would make retrying pointless and send the fix elsewhere.
    let player_block = unsafe { current_player_block() };

    // The dedup signature must include the player's block. Keying it on the population counts alone
    // meant one block going live while another died -- equal totals -- printed nothing, so walking
    // into the Haligtree could be silent, which is the one event this census exists to capture.
    static LAST: AtomicUsize = AtomicUsize::new(usize::MAX);
    let signature =
        (total << 44) | (non_null << 34) | (live << 24) | (player_block.unwrap_or(0) as usize >> 8);
    if LAST.swap(signature, Ordering::SeqCst) == signature {
        return;
    }
    let player_entry = player_block.and_then(|raw| {
        blocks
            .iter()
            .find(|(block, _)| block.raw() == raw)
            .map(|(_, cap)| *cap)
    });
    let player_desc = match (player_block, player_entry) {
        (None, _) => "player block UNKNOWN".to_owned(),
        // `world_block_info()` holds non-overworld blocks only (upstream
        // `WorldInfo::world_block_info_by_map` searches `world_grid_area_info()` for areas 50..89),
        // so an overworld block's absence is expected. `WORLD_BLOCK_INFO_MSB_RES_CAP_OFFSET = 0x48`
        // is witnessed for 1.17 by `scripts/check-object-field-offsets.py` (55/55 aligned) and by
        // Ghidra's 1.16.2 `msbResCap` at 0x48.
        (Some(raw), None) if is_overworld_block(raw) => format!(
            "player block {raw:#010x} is an OVERWORLD tile (area {}), which this list does not \
             carry by design -- overworld blocks live in world_grid_area_info(). Not a miss.",
            (raw >> BLOCK_ID_AREA_SHIFT) & 0xff
        ),
        (Some(raw), None) => {
            format!("player block {raw:#010x} is NOT IN the world block list at all")
        }
        (Some(raw), Some(cap)) => {
            let live = unsafe {
                er_invasion_warp_core::msb_invasion_points::msb_res_cap_looks_live(base, cap)
            };
            format!("player block {raw:#010x} listed with cap {cap:#x} live={live}")
        }
    };
    crate::standalone_log(format_args!(
        "map-msb-census: {total} blocks listed, {non_null} with a non-null cap, {live} passing the \
         vtable-in-image liveness test -- {player_desc}"
    ));
}

#[cfg(not(windows))]
unsafe fn log_msb_cap_census() {}

/// The block id the player is currently in, read the same way the warp path reads it.
#[cfg(windows)]
unsafe fn current_player_block() -> Option<u32> {
    let base = er_game_base::mem::game_module_base().ok()?;
    unsafe { er_invasion_warp_core::warp::current_block_id(base) }
}

#[cfg(not(windows))]
unsafe fn current_player_block() -> Option<u32> {
    None
}

#[cfg(windows)]
pub(crate) unsafe fn harvest_resident_msb_points(frame: u64) {
    if !frame.is_multiple_of(MSB_HARVEST_FRAME_STRIDE) {
        return;
    }
    unsafe { log_msb_cap_census() };
    let before = msb_coverage();
    let after = unsafe { refresh_msb_catalog() };
    if after.1 != before.1 {
        crate::standalone_log(format_args!(
            "map-msb: read {} newly resident map(s) -- MSB InvasionPoint coverage is now {} points \
             across {} maps, {} block(s) still unread (a block stays unread until the player is \
             actually in it, so this falls as you travel; the .aip table has no entries outside \
             areas 60/61, making this the ONLY source for a legacy dungeon, cave or catacomb), {} \
             of them mid-confirmation (answered zero at least once; a zero is not believed until it \
             repeats, because a constructed-but-unparsed MsbResCap also answers zero and latching \
             that used to cost the map both its pins and its standby marker for the session)",
            after.1 - before.1,
            after.0,
            after.1,
            msb_pending_block_count(),
            msb_confirming_block_count()
        ));
    }
}

/// Pin targets from the MSB catalog: per block in the overworld, merged per separable marker in a
/// legacy dungeon.
pub(crate) fn msb_block_targets() -> Vec<er_invasion_warp_core::invasion_warp::InvasionWarpTarget> {
    let catalog = match MSB_CATALOG.lock() {
        Ok(catalog) => catalog,
        Err(poisoned) => poisoned.into_inner(),
    };
    // An overworld block is one tile (the `.aip` table's 7073 points collapse to 365 markers); a
    // legacy dungeon's block is the whole dungeon (m15 Haligtree 88 points, m11 Leyndell 168).
    let mut targets: Vec<_> = catalog
        .block_representatives()
        .into_iter()
        .filter(|point| !block_area_is_legacy(point.block.raw()))
        .map(|point| {
            er_invasion_warp_core::invasion_warp::InvasionWarpTarget::new(
                point.block,
                point.index,
                point.position,
                point.yaw,
            )
        })
        .collect();
    // One row per separable marker: the map drops Y, so the Haligtree's 88 points draw as ~39 icons
    // and Volcano Manor's 115 as ~21. Merged per block.
    let mut legacy_points: std::collections::BTreeMap<u32, Vec<_>> =
        std::collections::BTreeMap::new();
    for point in catalog
        .points()
        .iter()
        .filter(|point| block_area_is_legacy(point.block.raw()))
    {
        legacy_points
            .entry(point.block.raw())
            .or_default()
            .push(*point);
    }
    let legacy_raw: usize = legacy_points.values().map(Vec::len).sum();
    let mut legacy_merged = 0_usize;
    for points in legacy_points.values() {
        let merged = er_invasion_warp_core::msb_invasion_points::merge_coincident_points(
            points,
            er_invasion_warp_core::msb_invasion_points::MARKER_MERGE_RADIUS_METRES,
        );
        legacy_merged += merged.len();
        targets.extend(merged.into_iter().map(|point| {
            er_invasion_warp_core::invasion_warp::InvasionWarpTarget::new(
                point.block,
                point.index,
                point.position,
                point.yaw,
            )
        }));
    }
    // Once per (raw, merged) outcome: the per-frame top-up once wrote 35,900 duplicates (11.8 MB).
    let outcome = ((legacy_raw as u64) << 32) | legacy_merged as u64;
    if legacy_raw != legacy_merged && MERGE_REPORTED.swap(outcome, Ordering::SeqCst) != outcome {
        crate::standalone_log(format_args!(
            "map-msb: {legacy_raw} legacy invasion point(s) across {} map(s) -> {legacy_merged} \
             separable marker(s) after merging anything closer than {:.0}m. The map projects 1:1 in \
             metres and discards height, so points nearer than that cannot draw as separate icons \
             -- injecting them anyway would stack rows on the same pixel, not add markers.",
            legacy_points.len(),
            er_invasion_warp_core::msb_invasion_points::MARKER_MERGE_RADIUS_METRES
        ));
    }
    targets
}

/// Whether a block belongs to a legacy dungeon rather than the open world.
///
/// Areas 60 and 61 are the overworlds the `.aip` table covers.
#[must_use]
pub const fn block_area_is_legacy(block_id: u32) -> bool {
    let area = block_area(block_id);
    area != 60 && area != er_invasion_warp_core::param_row::AREA_SHADOW_LANDS
}

/// MSB invasion-point coverage so far: `(points, maps read)`, for the heartbeat.
#[must_use]
pub fn msb_coverage() -> (usize, usize) {
    let catalog = match MSB_CATALOG.lock() {
        Ok(catalog) => catalog,
        Err(poisoned) => poisoned.into_inner(),
    };
    (catalog.len(), catalog.observed_block_count())
}

/// Block -> `PlaceName` text ids, recorded as the pins are named.
///
/// Outlives injection, for callers that judge by area name. A block can carry several names.
static PLACE_NAMES_BY_BLOCK: std::sync::Mutex<
    Option<std::collections::BTreeMap<u32, std::collections::BTreeSet<i32>>>,
> = std::sync::Mutex::new(None);

/// Record a resolved place name for a block. `-1` (unresolved) is dropped: an unnamed pin
/// contributes no name, and storing the sentinel would make "no name" look like a name.
pub(crate) fn record_place_name(block: u32, place_name_text_id: i32) {
    if place_name_text_id < 0 {
        return;
    }
    let Ok(mut guard) = PLACE_NAMES_BY_BLOCK.lock() else {
        return;
    };
    guard
        .get_or_insert_with(std::collections::BTreeMap::new)
        .entry(block)
        .or_default()
        .insert(place_name_text_id);
}

/// `PlaceName` text ids known for a block. Empty when the map has not been opened this session --
/// which the filter treats as "no names", failing closed in the name-based modes rather than
/// matching everything.
#[must_use]
pub fn registry_place_names_for_block(block: u32) -> Vec<i32> {
    let Ok(guard) = PLACE_NAMES_BY_BLOCK.lock() else {
        return Vec::new();
    };
    guard
        .as_ref()
        .and_then(|map| map.get(&block))
        .map(|names| names.iter().copied().collect())
        .unwrap_or_default()
}

/// How many blocks have at least one recorded `PlaceName`.
///
/// Zero means the map has never been opened, as opposed to one block having no named pin.
#[must_use]
pub fn registry_named_block_count() -> usize {
    let Ok(guard) = PLACE_NAMES_BY_BLOCK.lock() else {
        return 0;
    };
    guard.as_ref().map_or(0, std::collections::BTreeMap::len)
}
