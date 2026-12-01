//! Writes to pin rows that already exist -- the live half of the world-map surface.
//!
//! `map_hooks` builds the row list inside the `WorldMapViewModel` constructor, the one moment the
//! buffer may move. This module never appends, reserves or allocates: it writes fields in rows the
//! constructor placed, so no raw row pointer a fast-travel dialog holds can dangle. It re-colors
//! pins when marks change (the list is not rebuilt until the next world entry) and tops up dormant
//! rows with points whose MSB became resident since.
//!
//! A recorded row address is not permission to write: freed MenuHeap pages stay mapped (a
//! four-bit id-range check once repainted 456 rows inside other objects and crashed the game).
//! Every write is gated on the ViewModel read from the engine's `CSPopupMenu+0x250` slot (nulled by
//! the function that frees it), it being the object our span was recorded against, the list
//! beginning where it did, and the row pointing into this DLL's leaked param slab.

use core::sync::atomic::{AtomicUsize, Ordering};

use super::map_hooks::{
    DORMANT_NEXT_SLOT, DORMANT_SPAN_BEGIN, DORMANT_SPAN_END, INJECTED_REGISTRY, LIVE_LIST_BEGIN,
    LIVE_RESTYLE_SIGNATURE, LIVE_SPAN_BEGIN, LIVE_SPAN_END, LIVE_VIEW_MODEL, MapCoordinates,
    PIN_ROW_STRIDE, PinListGeometry, RESTYLE_GENERATION, ROW_ENTITY_ID_OFFSET, ROW_ID_OFFSET,
    ROW_LAYER_MASK_OFFSET, ROW_PARAM_POINTER_OFFSET, authoritative_view_model, block_area,
    layer_bit_for_converter, map_dialog_is_attached, msb_block_targets, nearest_place_name_text_id,
    param_slab_bounds, project_to_map, read_pin_list, read_row_icon, record_place_name,
    record_top_up_target, row_is_verifiably_ours, stamped_row_id, write_row_icon,
};

/// Re-color the pins that already exist, in place (reopening the map or switching layer does not
/// re-run the constructor: `opens=2`, no `ctor #3`, live 2026-08-05).
///
/// `SetTo` (0x14087c2c0) issues the clip's `GotoAndStop(frame)`, and a clip re-binds only when the
/// draw's cached id differs from `row+0x08`, so each repaint also bumps `row+0x08` to a fresh
/// generation. Only rows this DLL injected are touched. Returns `(examined, rewritten)`.
///
/// # Safety
///
/// Game task thread. Every read is fault-closed; the writes go only to rows inside a span this
/// module appended and still owns.
#[cfg(windows)]
pub unsafe fn restyle_live_pins() -> (usize, usize) {
    let signature = crate::local_invasion_filter::pin_choice_signature();
    if LIVE_RESTYLE_SIGNATURE.load(Ordering::SeqCst) == signature {
        return (0, 0);
    }
    // The marks changed, so every refusal below is visible to the player and is logged, deduped.
    macro_rules! decline {
        ($reason:expr) => {{
            let reason: &'static str = $reason;
            let key = reason.as_ptr() as usize;
            if LAST_RESTYLE_REFUSAL.swap(key, Ordering::SeqCst) != key {
                crate::standalone_log(format_args!(
                    "map-inject: restyle declined, the marks changed but the live map was not \
                     repainted -- {reason}"
                ));
            }
            return (0, 0);
        }};
    }
    // The ViewModel comes from the engine's slot, never a remembered pointer: MenuHeap hands the
    // freed 0x450 block back at the same size class with its pages still mapped.
    let Some(view_model) = authoritative_view_model() else {
        decline!("CSPopupMenu+0x250 is null -- there is no world map to repaint right now")
    };
    if view_model != LIVE_VIEW_MODEL.load(Ordering::SeqCst) {
        decline!(
            "the live ViewModel is not the one the injection wrote into, so the recorded span \
             describes a freed buffer"
        )
    }
    let span_begin = LIVE_SPAN_BEGIN.load(Ordering::SeqCst);
    let span_end = LIVE_SPAN_END.load(Ordering::SeqCst);
    if span_begin == 0 || span_end <= span_begin {
        decline!("no injected span was recorded, so nothing of ours is on this map")
    }
    let Some(geometry) = (unsafe { read_pin_list(view_model) }) else {
        decline!("the pin row list is unreadable through the live ViewModel")
    };
    if !geometry.is_plausible() || geometry.begin != LIVE_LIST_BEGIN.load(Ordering::SeqCst) {
        decline!("the pin row list moved or stopped being plausible since the injection")
    }
    if span_begin < geometry.begin || span_end > geometry.end {
        decline!("the injected span no longer lies inside the live pin row list")
    }
    let Some(slab) = param_slab_bounds() else {
        decline!("the synthetic param slab bounds are not published")
    };
    let registry_ptr = INJECTED_REGISTRY.load(Ordering::SeqCst);
    if registry_ptr == 0 {
        decline!("no injected row registry is published")
    }
    // SAFETY: leaked at injection time, never freed or mutated.
    let registry: &er_invasion_warp_core::map_surface::InvasionRowRegistry =
        unsafe { &*(registry_ptr as *const _) };
    let installed = crate::map_gfx::red_pin_frame_installed();
    let (mut examined, mut rewritten, mut foreign) = (0_usize, 0_usize, 0_usize);
    let mut rows: usize = (span_end - span_begin) / PIN_ROW_STRIDE;
    // One new generation for this whole pass, an id the renderer has not cached.
    let generation = (RESTYLE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1) as u32;
    /// How many disagreeing rows to describe in the summary line.
    const SAMPLE_LIMIT: usize = 4;
    let mut samples: Vec<(i32, Option<u32>, u16, Option<u32>)> = Vec::new();
    let mut param_disagreements = 0_usize;
    // Both spans: a dungeon harvested mid-session has its markers in claimed dormant rows
    // (2026-08-05: `MARKED 0x1c000000` repainted `1 of 467` while nine Haligtree markers sat in
    // dormant rows). Only the claimed prefix is walked; the rest are undrawn blanks.
    let dormant_rows: Vec<usize> = er_invasion_warp_core::map_surface::claimed_dormant_span(
        DORMANT_SPAN_BEGIN.load(Ordering::SeqCst),
        DORMANT_NEXT_SLOT.load(Ordering::SeqCst),
        PIN_ROW_STRIDE,
        geometry.begin,
        geometry.end,
    )
    .map(|(begin, end)| (begin..end).step_by(PIN_ROW_STRIDE).collect())
    .unwrap_or_default();
    let claimed_dormant = dormant_rows.len();
    rows += claimed_dormant;
    for row in (span_begin..span_end)
        .step_by(PIN_ROW_STRIDE)
        .chain(dormant_rows)
    {
        // Ownership by pointer: a param row inside our leaked slab, at an exact slab stride.
        let Some(index) = row_is_verifiably_ours(row, slab) else {
            foreign += 1;
            continue;
        };
        examined += 1;
        let Some(entity_id) =
            (unsafe { er_game_base::mem::safe_read_i32(row + ROW_ENTITY_ID_OFFSET) })
        else {
            continue;
        };
        let block = registry
            .target_for_entity_id(entity_id)
            .copied()
            // A row a live top-up claimed carries an id past the registry's dense range.
            .or_else(|| super::map_hooks::top_up_target_for_entity_id(entity_id))
            .map(|target| target.block.raw());
        let desired = er_invasion_warp_core::param_row::invasion_pin_icon_id_for(
            crate::local_invasion_filter::pin_appearance_for(block),
            installed,
            er_invasion_warp_core::warp::invasion_attempt_in_flight(),
        );
        let current = unsafe { read_row_icon(row) };
        if current == Some(u32::from(desired)) {
            continue;
        }
        // Keep the first few disagreements: counts alone cannot tell a tier change from a write
        // that does not stick (the same 48 rows were rewritten on generations 62-65 once).
        if samples.len() < SAMPLE_LIMIT {
            samples.push((entity_id, block, desired, current));
        }
        // The icon the row's own BonfireWarpParam carries, for the log.
        let param_icon =
            unsafe { er_game_base::mem::safe_read_usize(row + ROW_PARAM_POINTER_OFFSET) }
                .filter(|param| *param != 0)
                .and_then(|param| unsafe {
                    er_game_base::mem::safe_read_u16(
                        param + er_invasion_warp_core::param_row::PARAM_ICON_ID_OFFSET,
                    )
                });
        if param_icon != Some(desired) {
            param_disagreements += 1;
        }
        // SAFETY: `row` is inside a span this module appended and still carries our stamp; both
        // fields are plain scalars the engine only reads. All four icon descriptors are written
        // (see `ROW_ICON_DESCRIPTOR_OFFSETS`), then the re-bind token.
        unsafe { write_row_icon(row, desired) };
        unsafe { *((row + ROW_ID_OFFSET) as *mut i32) = stamped_row_id(generation, index) };
        rewritten += 1;
    }
    LIVE_RESTYLE_SIGNATURE.store(signature, Ordering::SeqCst);
    if rewritten > 0 {
        LAST_RESTYLE_REFUSAL.store(0, Ordering::SeqCst);
    }
    if rewritten > 0 || examined > 0 || foreign > 0 {
        crate::standalone_log(format_args!(
            "map-inject: restyled LIVE pins -- {rewritten} of {examined} repainted at generation \
             {generation}, {foreign} of {rows} span row(s) REFUSED because they do not point into \
             our param slab. foreign>0 means the span and the live list disagree and the refusal is \
             the only thing standing between this and a write into someone else's object. Each \
             repaint bumps the row's +0x08 re-bind token as well as its icon -- if the map STILL \
             looks unchanged with rewritten>0, the re-bind is not reaching the clip. \
             {param_disagreements} of the repainted rows' own BonfireWarpParam still holds a \
             different icon, which is EXPECTED: the live path writes the row's four icon \
             descriptors and never the param, because the param is only read when a row is built. \
             {claimed_dormant} claimed dormant row(s) were walked alongside the injected span -- a \
             dungeon harvested mid-session keeps its markers there, and skipping them is why \
             marking one used to change nothing visible. Disagreeing rows \
             (entity_id, block, wanted, found): {samples:x?}"
        ));
    }
    (examined, rewritten)
}

/// Why the last restyle refused, deduped on the message address (separate from [`LAST_REFUSAL`]).
#[cfg(windows)]
static LAST_RESTYLE_REFUSAL: AtomicUsize = AtomicUsize::new(0);

/// Why the last top-up attempt did nothing, deduped on the message's address.
#[cfg(windows)]
static LAST_REFUSAL: AtomicUsize = AtomicUsize::new(0);

/// Log a refusal reason once per distinct reason, and report "claimed nothing".
#[cfg(windows)]
fn refuse(reason: &'static str) -> usize {
    let key = reason.as_ptr() as usize;
    if LAST_REFUSAL.swap(key, Ordering::SeqCst) != key {
        crate::standalone_log(format_args!("map-inject: top-up declined -- {reason}"));
    }
    0
}

/// Clear the deduplication latch after a successful top-up.
#[cfg(windows)]
fn clear_refusal_latch() {
    LAST_REFUSAL.store(0, Ordering::SeqCst);
}

/// Make points harvested since the last world entry visible, by retargeting dormant rows in place.
///
/// The constructor runs during the loading screen, before the destination's `MsbResCap`s exist, so
/// the place being arrived at lands in the catalog a second too late. This writes fields in dormant
/// rows the constructor appended:
///   `+0x10` position   -- read per frame through vtable slot `+0x20` (`0x14087d6b0`, 1.16.2
///                          `FUN_14087c210`, is literally `return this+0x10`), so a live write
///                          is seen.
///   `+0x50` entity id  -- what the confirm interceptor maps back to a warp target.
///   `+0x60` layer mask -- 0 while dormant; the converter's bit once claimed. This is the field
///                          `UpdateVisible` gates the draw flag on.
///   `+0x248` icon      -- the tier frame.
///   `+0x08` id         -- bumped last, to force the clip re-bind that makes the rest visible.
/// The param row's label is written too: a row whose eight label text ids are all negative is not
/// drawn at all, so an unnamed claim would be an invisible pin.
///
/// # Safety
/// Game task thread. Refuses unless the engine's own slots say it is safe.
#[cfg(windows)]
pub unsafe fn top_up_live_pins() -> usize {
    use er_invasion_warp_core::param_row::{
        PARAM_CATEGORY_BITS_OFFSET, PARAM_ENTITY_ID_OFFSET, PARAM_ICON_ID_OFFSET,
        PARAM_LABEL_TEXT_ID_BASE, SYNTHETIC_PARAM_ROW_LEN,
    };
    let Ok(base) = er_game_base::mem::game_module_base() else {
        return refuse("the game module base is unreadable");
    };
    // Gate 1: the ViewModel from the engine's slot, and it must be the one our span describes.
    let Some(view_model) = authoritative_view_model() else {
        // `+0x250` is written only from `MoveMapStep`'s constructor (1.16.2 `FUN_1407ed840`, store
        // at 0x1407ed8d9) and nulled only from `~MoveMapStep` (1.16.2 `FUN_1407ed790`, null-store
        // at 0x1407ed821), so this also covers an area change's loading screen.
        return refuse(
            "CSPopupMenu+0x250 is null -- no WorldMapViewModel exists right now (no world loaded, \
             or an area change is mid-flight)",
        );
    };
    if view_model != LIVE_VIEW_MODEL.load(Ordering::SeqCst) {
        return refuse(
            "the live ViewModel is not the one the last injection wrote into, so the recorded \
             dormant span describes a buffer that has been freed",
        );
    }
    // Gate 2: no map dialog attached (it holds raw row pointers in `CS::WorldMapWarpData+0x08` and
    // its clip pool caches the list base).
    if map_dialog_is_attached(view_model) {
        return refuse(
            "a world-map dialog is attached (ViewModel+0x08 is non-null); it holds raw row pointers, \
             so retargeting waits until the map is closed",
        );
    }
    let span_begin = DORMANT_SPAN_BEGIN.load(Ordering::SeqCst);
    let span_end = DORMANT_SPAN_END.load(Ordering::SeqCst);
    if span_begin == 0 || span_end <= span_begin {
        return refuse("the last injection recorded no dormant span to claim from");
    }
    // Gate 3: the list must still begin where it did.
    let Some(geometry) = (unsafe { read_pin_list(view_model) }) else {
        return refuse("the pin row list is unreadable through the live ViewModel");
    };
    if !geometry.is_plausible() || geometry.begin != LIVE_LIST_BEGIN.load(Ordering::SeqCst) {
        return refuse(
            "the pin row list moved or stopped being plausible since the injection -- the buffer was \
             reallocated and every recorded address is meaningless",
        );
    }
    if span_begin < geometry.begin || span_end > geometry.end {
        return refuse("the dormant span no longer lies inside the live pin row list");
    }
    let registry_ptr = INJECTED_REGISTRY.load(Ordering::SeqCst);
    if registry_ptr == 0 {
        return refuse("no injected row registry is published, so nothing has been injected yet");
    }
    // SAFETY: leaked at injection time, never freed.
    let registry: &er_invasion_warp_core::map_surface::InvasionRowRegistry =
        unsafe { &*(registry_ptr as *const _) };
    let Some(slab) = param_slab_bounds() else {
        return refuse("the synthetic param slab bounds are not published");
    };
    // `project_to_map` calls this address, so it must be the converter itself. Passing `base` here
    // called `eldenring.exe+0` and faulted at `+0x5` on the first top-up after a character switch
    // (run br-20261023-180817-0f2a).
    let Some(convert_address) =
        crate::map_seams::call_target(base, &crate::map_seams::CONVERT_MSB_COORDS_TO_MAP_COORDS)
    else {
        return refuse("ConvertMsbCoordsToMapCoords has no verified address on the running build");
    };

    // Identity is (block, point): a legacy dungeon's real points share the block of its
    // whole-dungeon marker (2026-08-05: block 0x1c000000's 9 Haligtree markers refused for ~35,900
    // frames when keyed on block). Claim a row per real point, then hide the marker they replace.
    let mut injected_points: std::collections::BTreeSet<(u32, u32)> = registry
        .targets()
        .iter()
        .map(|t| (t.block.raw(), t.point_index))
        .collect();
    // Claims and per-ViewModel refusals leave no trace in the registry, so fold them in.
    injected_points.extend(super::map_hooks::top_up_claimed_points());
    injected_points.extend(super::map_hooks::top_up_refused_points());
    let fresh = er_invasion_warp_core::map_surface::points_not_yet_shown(
        &msb_block_targets(),
        &injected_points,
    );
    if fresh.is_empty() {
        return refuse(
            "nothing new to show: every point the MSB harvest knows about already has an injected \
             pin. This is the ordinary steady state, not a fault.",
        );
    }
    // The whole-dungeon marker each fresh block is about to outgrow, by registry index.
    let superseded: std::collections::BTreeMap<u32, usize> = registry
        .targets()
        .iter()
        .enumerate()
        .filter(|(_, t)| t.is_provisional())
        .map(|(index, t)| (t.block.raw(), index))
        .collect();

    let installed = crate::map_gfx::red_pin_frame_installed();
    let mut claimed = 0_usize;
    // Per-target refusals, reported.
    let (mut unprojectable, mut unlayered, mut unnamed) = (0_usize, 0_usize, 0_usize);
    let candidates = fresh.len();
    // Points, not places: 48 markers can be one markable block.
    let candidate_blocks = fresh
        .iter()
        .map(|t| t.block.raw())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let mut replaced_blocks: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    let slots = (span_end - span_begin) / PIN_ROW_STRIDE;
    for target in fresh {
        let slot = DORMANT_NEXT_SLOT.load(Ordering::SeqCst);
        if slot >= slots {
            crate::standalone_log(format_args!(
                "map-inject: top-up ran out of dormant rows ({slots} reserved, all claimed). The \
                 remaining points appear at the next world entry, which rebuilds the list properly. \
                 Raise DORMANT_ROW_COUNT if this is common."
            ));
            break;
        }
        let row = span_begin + slot * PIN_ROW_STRIDE;
        let Some(param_index) = row_is_verifiably_ours(row, slab) else {
            crate::standalone_log(format_args!(
                "map-inject: dormant row {slot} does not point into our param slab; refusing the \
                 whole top-up rather than writing into something we do not own"
            ));
            break;
        };
        // Project through the ViewModel's own converters, exactly as the constructor does.
        let Some((coords, converter_index, _)) = (unsafe {
            project_to_map(
                convert_address,
                view_model,
                target.block.raw(),
                target.position,
            )
        }) else {
            unprojectable += 1;
            super::map_hooks::record_top_up_refusal(target.block.raw(), target.point_index);
            continue;
        };
        let block_area_byte = block_area(target.block.raw());
        let Some(layer_bits) = layer_bit_for_converter(base, converter_index, block_area_byte)
        else {
            unlayered += 1;
            super::map_hooks::record_top_up_refusal(target.block.raw(), target.point_index);
            continue;
        };
        let place_name_text_id = unsafe {
            nearest_place_name_text_id(
                geometry.begin,
                existing_row_count(&geometry),
                block_area_byte,
                coords,
            )
        };
        if place_name_text_id <= 0 {
            // An unnamed row is never drawn.
            unnamed += 1;
            super::map_hooks::record_top_up_refusal(target.block.raw(), target.point_index);
            continue;
        }
        let entity_id = er_invasion_warp_core::map_surface::INVASION_ENTITY_ID_BASE
            + (registry.len() + claimed) as i32;
        let appearance = crate::local_invasion_filter::pin_appearance_for(Some(target.block.raw()));
        let icon = er_invasion_warp_core::param_row::invasion_pin_icon_id_for(
            appearance,
            installed,
            er_invasion_warp_core::warp::invasion_attempt_in_flight(),
        );

        // SAFETY: the slab is ours, leaked, never freed, and sized to include this index.
        let param = slab.0 + param_index * SYNTHETIC_PARAM_ROW_LEN;
        unsafe {
            *((param + PARAM_ENTITY_ID_OFFSET) as *mut i32) = entity_id;
            *((param + PARAM_ICON_ID_OFFSET) as *mut u16) = icon;
            *((param + PARAM_CATEGORY_BITS_OFFSET) as *mut u8) = layer_bits;
            *((param + PARAM_LABEL_TEXT_ID_BASE) as *mut i32) = place_name_text_id;
        }
        // SAFETY: `row` is a row this module appended and still owns, verified above. Every field
        // is a plain scalar the engine only reads.
        unsafe {
            *((row + 0x10) as *mut MapCoordinates) = coords;
            *((row + ROW_ENTITY_ID_OFFSET) as *mut i32) = entity_id;
            *((row + ROW_LAYER_MASK_OFFSET) as *mut u32) = u32::from(layer_bits);
            write_row_icon(row, icon);
        }
        record_place_name(target.block.raw(), place_name_text_id);
        // The id is past the registry's dense range; recorded so the confirm hook resolves it
        // rather than taking its "registry and rows disagree" path.
        record_top_up_target(entity_id, target);
        // Last: the re-bind token.
        let generation = (RESTYLE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1) as u32;
        unsafe { *((row + ROW_ID_OFFSET) as *mut i32) = stamped_row_id(generation, param_index) };
        DORMANT_NEXT_SLOT.store(slot + 1, Ordering::SeqCst);
        replaced_blocks.insert(target.block.raw());
        claimed += 1;
    }
    // Hide what the new rows replaced, only for blocks that got a replacement.
    let mut hidden = 0_usize;
    for block in &replaced_blocks {
        let Some(index) = superseded.get(block).copied() else {
            continue;
        };
        if unsafe { hide_injected_row_for_param_index(geometry.begin, index, slab) } {
            hidden += 1;
        }
    }
    if claimed > 0 {
        clear_refusal_latch();
        crate::standalone_log(format_args!(
            "map-inject: TOP-UP claimed {claimed} of {candidates} fresh POINT(s) into dormant rows \
             -- these markers are now visible WITHOUT a fast travel, which is the gap the map had. \
             Nothing was appended and nothing moved; only fields in rows the constructor already \
             built were written; they sit in {candidate_blocks} distinct block(s), which is how \
             many separately markable places they represent. {hidden} whole-dungeon marker(s) \
             hidden because their real points \
             now stand in for them. Skipped: {unprojectable} unprojectable, {unlayered} with no map \
             layer, {unnamed} with no place name."
        ));
    } else {
        refuse(if unnamed == candidates {
            "every fresh block projected onto the map but none is near a named place, and a row              with no label text id is never drawn -- a claimed slot would be an invisible pin"
        } else if unprojectable == candidates {
            "every fresh block failed to project through the ViewModel's own converters"
        } else if unlayered == candidates {
            "every fresh block projected but no map layer bit could be resolved for its converter"
        } else {
            "fresh blocks existed and all gates passed, but each candidate was individually              refused (mixed projection / layer / place-name failures)"
        });
    }
    claimed
}

#[cfg(not(windows))]
pub unsafe fn top_up_live_pins() -> usize {
    0
}

/// Stop drawing the injected row that carries `param_index`, and report whether one was found.
///
/// Retires a whole-dungeon marker by clearing its layer mask, which
/// `WorldMapPinData::UpdateVisible` (0x14087c440) ANDs into the draw flag (removal would move every
/// later row). Found by param index, since the injection drops targets no converter placed.
///
/// # Safety
/// Game task thread; the span is the one this module appended and every row is re-verified as ours
/// before it is written.
#[cfg(windows)]
unsafe fn hide_injected_row_for_param_index(
    list_begin: usize,
    param_index: usize,
    slab: (usize, usize),
) -> bool {
    let span_begin = LIVE_SPAN_BEGIN.load(Ordering::SeqCst);
    let span_end = LIVE_SPAN_END.load(Ordering::SeqCst);
    if span_begin == 0 || span_end <= span_begin || span_begin < list_begin {
        return false;
    }
    for row in (span_begin..span_end).step_by(PIN_ROW_STRIDE) {
        if row_is_verifiably_ours(row, slab) != Some(param_index) {
            continue;
        }
        // SAFETY: the row carries our own param pointer at the exact slab stride, so it is one this
        // module appended. Both fields are plain scalars the engine only reads.
        unsafe { *((row + ROW_LAYER_MASK_OFFSET) as *mut u32) = 0 };
        let generation = (RESTYLE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1) as u32;
        unsafe { *((row + ROW_ID_OFFSET) as *mut i32) = stamped_row_id(generation, param_index) };
        return true;
    }
    false
}

/// Show or hide every invasion pin on the live map, by its layer mask.
///
/// The map's own Map Functions row reaches the screen this way (see [`crate::map_pin_toggle`]).
/// `Ok(n)` is the number of rows repainted; `Err` is why nothing was written. Hiding writes zero to
/// every row; showing restores each row's own mask from its synthetic param row at `param+0x1E`,
/// since a coordinate means something only in the converter that produced it.
///
/// # Safety
///
/// Game task thread. Gated exactly as [`restyle_live_pins`] is, and for the same reason: a
/// recorded row address is not permission to write to it.
#[cfg(windows)]
pub unsafe fn set_pin_rows_visible(visible: bool) -> Result<usize, &'static str> {
    use er_invasion_warp_core::param_row::{PARAM_CATEGORY_BITS_OFFSET, SYNTHETIC_PARAM_ROW_LEN};

    let Some(view_model) = authoritative_view_model() else {
        return Err("CSPopupMenu+0x250 is null -- there is no world map right now");
    };
    if view_model != LIVE_VIEW_MODEL.load(Ordering::SeqCst) {
        return Err(
            "the live ViewModel is not the one the injection wrote into, so the recorded span \
             describes a freed buffer",
        );
    }
    let span_begin = LIVE_SPAN_BEGIN.load(Ordering::SeqCst);
    let span_end = LIVE_SPAN_END.load(Ordering::SeqCst);
    if span_begin == 0 || span_end <= span_begin {
        return Err("no injected span was recorded, so nothing of ours is on this map");
    }
    let Some(geometry) = (unsafe { read_pin_list(view_model) }) else {
        return Err("the pin row list is unreadable through the live ViewModel");
    };
    if !geometry.is_plausible() || geometry.begin != LIVE_LIST_BEGIN.load(Ordering::SeqCst) {
        return Err("the pin row list moved or stopped being plausible since the injection");
    }
    if span_begin < geometry.begin || span_end > geometry.end {
        return Err("the injected span no longer lies inside the live pin row list");
    }
    let Some(slab) = param_slab_bounds() else {
        return Err("the synthetic param slab bounds are not published");
    };

    let mut repainted = 0usize;
    for row in (span_begin..span_end).step_by(PIN_ROW_STRIDE) {
        let Some(param_index) = row_is_verifiably_ours(row, slab) else {
            continue;
        };
        let mask = if visible {
            let param = slab.0 + param_index * SYNTHETIC_PARAM_ROW_LEN;
            // SAFETY: the slab is ours, leaked, never freed, and `row_is_verifiably_ours` proved
            // this index lies inside it.
            u32::from(unsafe { *((param + PARAM_CATEGORY_BITS_OFFSET) as *const u8) })
        } else {
            crate::map_pin_toggle::HIDDEN_LAYER_MASK
        };
        // SAFETY: `row` points into our own span, carries our param pointer at the exact slab
        // stride and our stamp. The field is a plain scalar the engine only reads.
        unsafe { *((row + ROW_LAYER_MASK_OFFSET) as *mut u32) = mask };
        repainted += 1;
    }
    Ok(repainted)
}

#[cfg(not(windows))]
pub unsafe fn set_pin_rows_visible(_visible: bool) -> Result<usize, &'static str> {
    Err("not a windows build")
}

/// Rows the shipped list held before our span began.
fn existing_row_count(geometry: &PinListGeometry) -> usize {
    let span_begin = LIVE_SPAN_BEGIN.load(Ordering::SeqCst);
    if span_begin <= geometry.begin {
        return 0;
    }
    (span_begin - geometry.begin) / PIN_ROW_STRIDE
}
