//! The world-map detours: the ctor handler, the row-filter handler, the injection they drive, and
//! the row/list layout those three agree on. [`install`] places the detours (once, from the game
//! task); [`msb_catalog`] holds the session-lifetime caches (MSB invasion points, block -> place
//! names).
//!
//! # The injection
//!
//! The seam is the `CS::WorldMapViewModel` constructor: the pin-row list at `+0x2d8` is populated
//! there and nowhere else. Appending anywhere else is unsafe -- `CS::WorldMapWarpData+0x08` holds
//! raw pointers into this buffer, and the reserve relocates it. At the ctor epilogue no dialog
//! exists yet.
//!
//! The ViewModel is built once per world entry, not once per session (measured `ctor #1
//! this=0x2d41be80` then `ctor #2 this=0x8400a580`, each with a fresh 420-row list), so injection
//! runs on every constructor call and remembers nothing per instance. The catalog-derived registry
//! and the synthetic param rows are built once and shared (a 7073-point catalog walk).
//!
//! First measurement before any write: rows=420, capacity=474, 54 spare, vftable `0x142ad82a8`,
//! `356160 / 0x350` dividing exactly. So the append reserves rather than assuming room.
//!
//! Every step is fail-closed:
//!
//! * allocation failure inside the reserve is a hard `DLPanic`, not a null return, and both
//!   buffers are alive during it -- so the pin set is capped per-block (365, ~310 KB) rather
//!   than per-point (7073, ~5.8 MB);
//! * the reserve happens **once** with the final count; per-row reserves copy-construct every
//!   existing element each time;
//! * rows are built by the engine's own ctor and placed with the engine's own copy-ctor -- never
//!   `memcpy`, which would double-free the row's two owned heap regions at teardown;
//! * the temp row is destroyed with the engine's dtor, never `free`;
//! * `end` is re-read every iteration and written back, exactly as the ctor's own append does.
//!
//! If any check fails the append is skipped and the reason is logged.
//!
//! # Hooking rules
//!
//! * Every detour goes through the `er_hook` union: two MinHook instances patching one prologue
//!   corrupt each other's trampolines, and `er_quickload.dll` may be loaded alongside.
//! * Nothing is patched until [`crate::map_seams::verify_seam`] has re-read the live prologue.
//! * A handler that finds no trampoline does not invent a return value -- see
//!   [`worldmap_viewmodel_ctor_hook`].
//!
//! # Open hazard
//!
//! The ctor prologue is `mov rax, rsp`, so the RE contract says enter its trampoline by JMP. This
//! handler CALLs it and that worked live, `INFERRED` because the ctor takes <= 4 register args and
//! builds its own frame with `sub rsp, 0x170`. A fifth stack argument or a caller-frame-relative
//! read in this ctor would break the call form.
//!
//! # Addresses
//!
//! The `FUN_`/instruction/vftable addresses quoted in this file's comments are 1.16.2 dump
//! addresses, where this was reversed, unless labelled 2.7.2.0.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use er_game_base::fnv1a::{fnv1a64, fnv1a64_mix};

use crate::map_seams::WORLDMAP_VIEWMODEL_CTOR;
// Gated like the item, or the host test build fails.
#[cfg(windows)]
use crate::map_seams::verify_seam;

mod install;
mod msb_catalog;

#[cfg(windows)]
pub use install::install_map_observers;
use msb_catalog::msb_has_observed;
pub use msb_catalog::{
    block_area_is_legacy, msb_coverage, registry_named_block_count, registry_place_names_for_block,
};
#[cfg(windows)]
pub(crate) use msb_catalog::{harvest_resident_msb_points, refresh_msb_catalog};
pub(crate) use msb_catalog::{msb_block_targets, record_place_name};

/// Offsets into `CS::WorldMapViewModel` for the pin-row list, from the RE
/// (docs/plans/world-map-invasion-warp.md section 5.3).
pub const PIN_LIST_VFTABLE_OFFSET: usize = 0x2d8;
/// `+0x2e0` -- the list's allocator.
pub const PIN_LIST_ALLOCATOR_OFFSET: usize = 0x2e0;
/// `+0x2e8` -- first row.
pub const PIN_LIST_BEGIN_OFFSET: usize = 0x2e8;
/// `+0x2f0` -- one past the last row.
pub const PIN_LIST_END_OFFSET: usize = 0x2f0;
/// `+0x2f8` -- one past the last allocated row.
pub const PIN_LIST_CAPACITY_OFFSET: usize = 0x2f8;
/// `CS::WorldMapWarpPinData` stride. `(end - begin)` must divide by this or the layout is wrong.
pub const PIN_ROW_STRIDE: usize = 0x350;

/// Trampoline to the original ViewModel ctor, installed by the union.
static ORIG_WORLDMAP_VIEWMODEL_CTOR: AtomicUsize = AtomicUsize::new(0);

/// How many times the ctor hook has fired: one ViewModel per world entry, destroyed with
/// `MoveMapStep` (static call graph), so this counts map moves, not opens or layer toggles.
static VIEWMODEL_CTOR_HITS: AtomicUsize = AtomicUsize::new(0);
/// The ViewModel the last injection wrote into, kept only to recognise the object the recorded
/// span belongs to; [`authoritative_view_model`] is the authority.
pub(crate) static LIVE_VIEW_MODEL: AtomicUsize = AtomicUsize::new(0);

/// `CSPopupMenu+0x250` -- `CS::WorldMapViewModel*`, the engine's single authoritative slot.
/// Allocated by `FUN_1407ed840` only when null, freed and nulled by `FUN_1407ed790` from
/// `~MoveMapStep`, so reading it live cannot return a destroyed ViewModel. A stored pointer can:
/// MenuHeap recycles a freed 0x450 block and its pages stay mapped (456 rows written inside other
/// objects, 2026-08-05).
pub const POPUP_MENU_WORLD_MAP_VIEW_MODEL_OFFSET: usize = 0x250;

/// `WorldMapViewModel+0x08` -- the currently attached `CS::WorldMapDialog`, or null.
/// `FUN_140886750(viewModel, dialog)` compare-and-clears it from the dialog's destructor, so the
/// slot is the engine's own "is the map open" answer (the obvious hook, `FUN_1409cef10`, takes
/// seven arguments; the union forwards four).
pub const VIEW_MODEL_ATTACHED_DIALOG_OFFSET: usize = 0x08;

/// The live ViewModel, read from the engine's own slot. `None` means no world map right now.
#[cfg(windows)]
pub(crate) fn authoritative_view_model() -> Option<usize> {
    use fromsoftware_shared::FromStatic;
    let menu_man = unsafe { eldenring::cs::CSMenuManImp::instance() }.ok()?;
    let popup = menu_man.popup_menu?;
    let view_model = unsafe {
        er_game_base::mem::safe_read_usize(
            popup.as_ptr() as usize + POPUP_MENU_WORLD_MAP_VIEW_MODEL_OFFSET,
        )
    }?;
    (view_model != 0).then_some(view_model)
}

#[cfg(not(windows))]
pub(crate) fn authoritative_view_model() -> Option<usize> {
    None
}

/// Whether a world-map dialog is currently attached to `view_model`. A dialog holds raw row
/// pointers (`CS::WorldMapWarpData+0x08`) and its clip pool caches the list base, so rows must not
/// be retargeted while one is alive.
///
/// Written by exactly two functions (1.16.2 image): attach `0x140886540` (`MOV [RCX+0x8],RDX` at
/// `0x14088654a`, only caller `CS::WorldMapDialogBase`'s ctor at `0x1409beeba`) and detach
/// `0x140886750` (`MOV [RCX+0x8],0`) from its destructor; the `WorldMapViewModel` ctor (2.7.2.0
/// `0x140886a50`, 1.16.2 `0x1408855b0`) zeroes it four instructions in. An unreadable slot fails
/// closed (`true`), as the host stub does.
#[cfg(windows)]
pub(crate) fn map_dialog_is_attached(view_model: usize) -> bool {
    unsafe { er_game_base::mem::safe_read_usize(view_model + VIEW_MODEL_ATTACHED_DIALOG_OFFSET) }
        .is_none_or(|dialog| dialog != 0)
}

#[cfg(not(windows))]
pub(crate) fn map_dialog_is_attached(_view_model: usize) -> bool {
    true
}
/// Choice signature the live rows were last restyled for.
pub(crate) static LIVE_RESTYLE_SIGNATURE: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Row count observed on the last ctor return, or `usize::MAX` when never read.
static OBSERVED_ROW_COUNT: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Set when `(end - begin)` did not divide by [`PIN_ROW_STRIDE`] -- i.e. the list is not the
/// shape the RE describes and nothing should be appended to it.
static ROW_STRIDE_MISMATCH: AtomicUsize = AtomicUsize::new(0);

/// A read-back of the pin-row list, as observed on the game thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinListGeometry {
    pub vftable: usize,
    pub begin: usize,
    pub end: usize,
    pub capacity: usize,
}

impl PinListGeometry {
    /// Bytes currently occupied by rows.
    #[must_use]
    pub const fn used_bytes(&self) -> usize {
        self.end.saturating_sub(self.begin)
    }

    /// Bytes the allocation spans.
    #[must_use]
    pub const fn capacity_bytes(&self) -> usize {
        self.capacity.saturating_sub(self.begin)
    }

    /// Row count, or `None` when the span does not divide by the stride -- which means the
    /// layout is not what we reversed and no append may be attempted.
    #[must_use]
    pub const fn row_count(&self) -> Option<usize> {
        let used = self.used_bytes();
        if !used.is_multiple_of(PIN_ROW_STRIDE) {
            return None;
        }
        Some(used / PIN_ROW_STRIDE)
    }

    /// Rows that would fit without growing the allocation.
    #[must_use]
    pub const fn spare_rows(&self) -> usize {
        let spare = self.capacity.saturating_sub(self.end);
        spare / PIN_ROW_STRIDE
    }

    /// Cheap sanity: a plausible, ordered, non-null span.
    #[must_use]
    pub const fn is_plausible(&self) -> bool {
        self.begin != 0
            && self.begin <= self.end
            && self.end <= self.capacity
            && self.row_count().is_some()
    }
}

/// Read the pin-row list out of a `CS::WorldMapViewModel`.
///
/// # Safety
///
/// `view_model` must point at a live ViewModel. Every read goes through the fault-tolerant
/// primitive, so a bad pointer yields `None` rather than a fault.
#[cfg(windows)]
#[must_use]
pub unsafe fn read_pin_list(view_model: usize) -> Option<PinListGeometry> {
    if view_model == 0 {
        return None;
    }
    let read = |offset: usize| unsafe { er_game_base::mem::safe_read_usize(view_model + offset) };
    Some(PinListGeometry {
        vftable: read(PIN_LIST_VFTABLE_OFFSET)?,
        begin: read(PIN_LIST_BEGIN_OFFSET)?,
        end: read(PIN_LIST_END_OFFSET)?,
        capacity: read(PIN_LIST_CAPACITY_OFFSET)?,
    })
}

/// `viewModel + 0x2E0` -- the `Vector*` every list helper takes. Not `+0x2d8`.
pub const PIN_VECTOR_OFFSET: usize = 0x2e0;
/// Within the vector: `begin` at `+0x08`, `end` at `+0x10`, `capacity` at `+0x18`.
pub const VECTOR_END_OFFSET: usize = 0x10;
/// `viewModel + 0xF8` -- `DLFixedVector<WorldMapAreaConverter, 8>`.
pub const AREA_CONVERTERS_OFFSET: usize = 0xf8;
/// Stride of one `WorldMapAreaConverter`.
pub const AREA_CONVERTER_STRIDE: usize = 0x30;
/// `viewModel + 0x280` -- converter count (8).
pub const AREA_CONVERTER_COUNT_OFFSET: usize = 0x280;
/// Row field `+0x240` -- the `BonfireWarpParam*` a row was built from.
pub const ROW_PARAM_POINTER_OFFSET: usize = 0x240;
/// Row field `+0x50` -- the bonfire entity id the ctor copies from param `+0x08`.
pub const ROW_ENTITY_ID_OFFSET: usize = 0x50;
/// Row field `+0x248` -- the icon id (a GFx frame number), copied from param `+0x1C` when the row
/// is built. Writing live rows is the only way to change an existing pin: reopening the map does
/// not re-run the ctor (2026-08-05, `opens=2` with no `ctor #3`). One of four; see
/// [`ROW_ICON_DESCRIPTOR_OFFSETS`].
pub const ROW_ICON_ID_OFFSET: usize = 0x248;

/// Every icon descriptor a pin row carries. The drawn frame is the first DWORD of one of them, and
/// the engine decides which.
///
/// `CS::WorldMapWarpPinData` (vftable `0x142ad8228`, `sizeof == 0x350`, which is the row stride)
/// embeds four 0x40-byte icon descriptors, seeded by its constructor (2.7.2.0 `0x14088cc50`,
/// 1.16.2 `0x14088b7b0`) from four separate `BonfireWarpParam` fields:
///
/// | offset  | seeded from             |
/// |---------|-------------------------|
/// | `0x248` | `iconId`                |
/// | `0x288` | `forbiddenIconId`       |
/// | `0x2c8` | `altIconId`             |
/// | `0x308` | `altForbiddenIconId`    |
///
/// `CS::WorldMapPinData::SetTo` (`0x14087ae20`) does not read any of them directly. It calls vtable
/// slot `0xc` — `0x14088bb60` for this class — which returns an interior pointer to whichever
/// descriptor applies, and the drawn frame is that descriptor's first dword. The selection is:
///
/// ```text
///   alt = FUN_140d25b30(this + 0x238, 0)      // over the row's BonfireWarpParam event flags
///   normal-vs-forbidden = *(u8*)(this + 0x348)
///   alt && flag -> 0x2c8 | alt && !flag -> 0x308 | !alt && flag -> 0x248 | else -> 0x288
/// ```
///
/// `FUN_140d25b30` walks slots 0..7 of the row's `BonfireWarpParam*` (`+0x240`), checking an event
/// flag id at `param+0x30/0x3c/0x48/0x54/0x60/0x6c/0x78/0x84` and returning 1 when the matching
/// byte at `param+0x90+i` is 1. Our synthetic param rows do not model those fields, so every icon
/// write goes to all four (the "forbidden" variants grey out unlocked-only warps, meaningless for
/// an injected pin).
pub const ROW_ICON_DESCRIPTOR_OFFSETS: [usize; 4] = [0x248, 0x288, 0x2c8, 0x308];

/// Set every icon descriptor on a row, so the drawn frame changes whichever one the engine picks.
/// A full `u32`: the ctor stores the param's `u16` zero-extended
/// (`*(uint *)&this->field_0x248 = (uint)iconId`) and the consumer reads a dword
/// (`0x140749cf4: mov edx,[rdx]`).
///
/// # Safety
/// `row` must be a pin row this DLL owns, already verified against the param slab.
#[cfg(windows)]
pub(crate) unsafe fn write_row_icon(row: usize, icon: u16) {
    for offset in ROW_ICON_DESCRIPTOR_OFFSETS {
        // SAFETY: the caller established ownership; each offset is the first dword of a descriptor
        // the row constructor itself initialises, so all four are in-bounds of a 0x350-byte row.
        unsafe { *((row + offset) as *mut u32) = u32::from(icon) };
    }
}

/// The icon the engine would draw from the normal descriptor, as a full dword to match the write.
///
/// # Safety
/// `row` must be a readable pin row.
#[cfg(windows)]
pub(crate) unsafe fn read_row_icon(row: usize) -> Option<u32> {
    // `safe_read_u32` does not exist; the sign is meaningless for a frame number.
    unsafe { er_game_base::mem::safe_read_i32(row + ROW_ICON_ID_OFFSET) }
        .map(|value| value.cast_unsigned())
}
/// Row field `+0x60` -- the map-layer visibility bitmask (bit 0 Lands Between, 1 underground,
/// 2 Shadow Lands). `UpdateVisible` clears the draw flag unless the active layer's bit is set, so
/// zero here is an invisible row on every layer.
pub const ROW_LAYER_MASK_OFFSET: usize = 0x60;
/// Row field `+0x08` -- `CS::WorldMapPinDataBase`'s per-row id, from a global counter in the base
/// ctor but copied by the copy-ctor, so injected rows are stamped ([`inject_pins`]). The marker
/// draw uses it as a change-detection token.
pub const ROW_ID_OFFSET: usize = 0x08;
/// First id stamped into an injected row's `+0x08`: far above the engine's counter (from 0, a few
/// hundred pins), and not `-1`, the counter's wrap sentinel.
pub const INJECTED_ROW_ID_BASE: i32 = 0x4000_0000;

/// `WorldMapCoordinates` -- the 8 bytes a pin renders at (`row+0x10`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MapCoordinates {
    pub x: f32,
    pub z: f32,
}

/// `BonfireWarpParamLookupResult` -- `{paramId, pad, BonfireWarpParam*}`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BonfireLookupResult {
    pub param_id: i32,
    pub pad: i32,
    pub param_row: *const u8,
}

/// A 0x350 row buffer, 8-byte aligned as the list allocator guarantees.
#[repr(C, align(8))]
struct TempPinRow([u8; PIN_ROW_STRIDE]);

/// Fields sampled off a real row so synthetic pins behave like shipped ones: the subcategory id
/// picks the tab, the category bits decide the caller's mask, and the label text id is re-resolved
/// from the live param row by vtable `+0x38`.
#[derive(Clone, Copy, Debug)]
struct DonorParamFields {
    subcategory_id: i32,
    category_bits: u8,
    icon_id: u16,
    label_text_id: i32,
    /// Which shipped row it came from, so the log shows whether row 0 was skipped.
    donor_row_index: usize,
}

/// How far to scan for a usable donor (the shipped list is ~420 rows; a grace appears far earlier).
const MAX_DONOR_SCAN_ROWS: usize = 128;

/// Half-open address spans covering the rows we appended, one entry per injection, recorded after
/// the reserve so the test stays correct after relocation. Oldest entries are overwritten once the
/// table is full.
const MAX_INJECTED_SPANS: usize = 16;
static INJECTED_SPANS: [(AtomicUsize, AtomicUsize); MAX_INJECTED_SPANS] =
    [const { (AtomicUsize::new(0), AtomicUsize::new(0)) }; MAX_INJECTED_SPANS];
/// Next span slot to write, monotonically increasing and taken modulo the table size.
static INJECTED_SPAN_CURSOR: AtomicUsize = AtomicUsize::new(0);

/// Write one span into `spans`, wrapping at the end of the table. Takes the table so tests use
/// their own rather than racing on the global.
fn record_span(
    spans: &[(AtomicUsize, AtomicUsize)],
    cursor: &AtomicUsize,
    begin: usize,
    end: usize,
) {
    let slot = cursor.fetch_add(1, Ordering::SeqCst) % spans.len();
    // End first: a reader that sees a non-zero begin must already see a valid end.
    spans[slot].1.store(end, Ordering::SeqCst);
    spans[slot].0.store(begin, Ordering::SeqCst);
}

/// Whether `row` falls inside any recorded span.
fn span_contains(spans: &[(AtomicUsize, AtomicUsize)], row: usize) -> bool {
    spans.iter().any(|(begin, end)| {
        let begin = begin.load(Ordering::SeqCst);
        begin != 0 && row >= begin && row < end.load(Ordering::SeqCst)
    })
}

/// Record the rows one injection appended, so the filter observer can recognise them.
fn record_injected_span(begin: usize, end: usize) {
    record_span(&INJECTED_SPANS, &INJECTED_SPAN_CURSOR, begin, end);
}

/// Whether `row` is one of the rows we appended, in any live view.
fn row_is_ours(row: usize) -> bool {
    span_contains(&INJECTED_SPANS, row)
}

/// The ViewModel whose rows the last injection appended to, and the exact span it appended. One
/// slot: exactly one ViewModel is alive at a time (`CSPopupMenu+0x250`, built in
/// `STEP_MoveMap_Init`, freed in `~MoveMapStep`), and older spans point into freed MenuHeap that
/// still reads fine (456 rows repainted inside other objects once).
pub(crate) static LIVE_LIST_BEGIN: AtomicUsize = AtomicUsize::new(0);
pub(crate) static LIVE_SPAN_BEGIN: AtomicUsize = AtomicUsize::new(0);
pub(crate) static LIVE_SPAN_END: AtomicUsize = AtomicUsize::new(0);

/// Bounds of the leaked synthetic param-row slab, used as the row-ownership test: `row+0x240`
/// inside it is a full 64-bit pointer match against an address only we hand out. (The id stamp
/// range alone accepts about one garbage word in sixteen.)
pub(crate) fn param_slab_bounds() -> Option<(usize, usize)> {
    let begin = SHARED_PARAM_ROWS_PTR.load(Ordering::SeqCst);
    let len = SHARED_PARAM_ROWS_LEN.load(Ordering::SeqCst);
    if begin == 0 || len == 0 {
        return None;
    }
    Some((
        begin,
        begin + len * er_invasion_warp_core::param_row::SYNTHETIC_PARAM_ROW_LEN,
    ))
}

/// Whether `row` is genuinely one of ours: it points into our param slab (safety) and carries our
/// stamp (recoverable index).
pub(crate) fn row_is_verifiably_ours(row: usize, slab: (usize, usize)) -> Option<usize> {
    let param = unsafe { er_game_base::mem::safe_read_usize(row + ROW_PARAM_POINTER_OFFSET) }?;
    if param < slab.0 || param >= slab.1 {
        return None;
    }
    if !(param - slab.0).is_multiple_of(er_invasion_warp_core::param_row::SYNTHETIC_PARAM_ROW_LEN) {
        return None;
    }
    let id = unsafe { er_game_base::mem::safe_read_i32(row + ROW_ID_OFFSET) }?;
    if !id_is_our_stamp(id) {
        return None;
    }
    Some((param - slab.0) / er_invasion_warp_core::param_row::SYNTHETIC_PARAM_ROW_LEN)
}

/// Whether a `+0x08` id is one this module stamped. Not an ownership test on its own -- see
/// [`param_slab_bounds`].
pub(crate) const fn id_is_our_stamp(id: i32) -> bool {
    let delta = id.wrapping_sub(INJECTED_ROW_ID_BASE);
    delta >= 0 && delta < STAMP_SPACE
}

/// The id to stamp into row `index` for restyle generation `generation`. The marker draw rebinds a
/// clip (re-reading the icon and issuing `GotoAndStop(frame)`) only when its cached id for that
/// sprite slot differs from `row+0x08`, so a restyle bumps the generation. Ids are distinct within
/// a generation: duplicates make the draw skip the rebind and put one pin's icon on another's
/// coordinates.
pub(crate) const fn stamped_row_id(generation: u32, index: usize) -> i32 {
    // Low 20 bits index (largest list measured ~1000 rows), next 8 the generation.
    let packed = ((generation as usize & 0xff) << 20) | (index & 0x000f_ffff);
    INJECTED_ROW_ID_BASE.wrapping_add(packed as i32)
}

/// Size of the id space reserved for our stamps: 8 generation bits over 20 index bits.
const STAMP_SPACE: i32 = 1 << 28;

/// The dormant row span in the current ViewModel, and the next unclaimed slot within it.
pub(crate) static DORMANT_SPAN_BEGIN: AtomicUsize = AtomicUsize::new(0);
pub(crate) static DORMANT_SPAN_END: AtomicUsize = AtomicUsize::new(0);
pub(crate) static DORMANT_NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);

/// Rows appended beyond the real pin set, held invisible until a later harvest claims one. The pin
/// row vector can only be grown by `FUN_140888aa0` (2.7.2.0 `0x140889f40`), whose two call sites
/// are both inside the ViewModel ctor, and growing frees the old buffer under every raw row pointer
/// a `CS::WorldMapWarpData` holds. So every row that could be needed exists from the ctor, and a
/// later change is an in-place field write.
///
/// Sized for what becomes resident between two world entries (the ctor runs before the
/// destination's `MsbResCap`s exist): the largest single map is 168 raw points; 512 rows at 0x350
/// bytes is ~424 KiB of MenuHeap beside the ~402 KiB the shipped 420 rows occupy.
pub(crate) const DORMANT_ROW_COUNT: usize = 512;

/// Restyle generation, bumped every time the pin tiers actually change.
pub(crate) static RESTYLE_GENERATION: AtomicUsize = AtomicUsize::new(0);

/// Filter verdicts for our rows: how many were asked about, and how many were accepted.
static FILTER_QUERIES_OURS: AtomicUsize = AtomicUsize::new(0);
static FILTER_PASSES_OURS: AtomicUsize = AtomicUsize::new(0);
/// Same for the shipped rows, as a control for the mask.
static FILTER_QUERIES_SHIPPED: AtomicUsize = AtomicUsize::new(0);
static FILTER_PASSES_SHIPPED: AtomicUsize = AtomicUsize::new(0);
/// Log only the first few verdicts; the filter runs once per row per list build.
static FILTER_TRACE_BUDGET: AtomicUsize = AtomicUsize::new(6);

/// Trampoline to the original row filter.
static ORIG_ROW_FILTER: AtomicUsize = AtomicUsize::new(0);

/// Pins appended by the most recent injection.
static PINS_INJECTED: AtomicUsize = AtomicUsize::new(0);
/// Injections that appended at least one pin this session; must stay equal to
/// [`VIEWMODEL_CTOR_HITS`].
static INJECTIONS_PERFORMED: AtomicUsize = AtomicUsize::new(0);
/// Ctor calls that reached [`inject_pins`] and appended nothing (each logs why).
static INJECTIONS_SKIPPED: AtomicUsize = AtomicUsize::new(0);

/// The leaked param rows and registry, built once and shared by every ViewModel (a pin does not
/// own its param row; per-injection copies would leak ~365 rows per world entry).
static SHARED_PARAM_ROWS_PTR: AtomicUsize = AtomicUsize::new(0);
static SHARED_PARAM_ROWS_LEN: AtomicUsize = AtomicUsize::new(0);
/// Icon frame the cached rows currently carry; `usize::MAX` until the first stamp.
static SHARED_PARAM_ROWS_ICON: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Signature of the spawn table the cached registry was built from.
static CATALOG_SIGNATURE: AtomicUsize = AtomicUsize::new(0);

/// A cheap (non-cryptographic) fingerprint of a pin set, used to notice that the loaded spawn
/// table changed. Folds every target's block and position, since a mod can move a spawn without
/// changing the count.
fn catalog_signature(registry: &er_invasion_warp_core::map_surface::InvasionRowRegistry) -> usize {
    let mut hash = fnv1a64(b"");
    let mut mix = |value: u64| {
        hash = fnv1a64_mix(hash, value);
    };
    mix(registry.len() as u64);
    for target in registry.targets() {
        mix(u64::from(target.block.raw()));
        mix(u64::from(target.point_index));
        for axis in target.position {
            mix(u64::from(axis.to_bits()));
        }
    }
    hash as usize
}

// No "already injected" bookkeeping: the ctor builds a fresh row list every time (`rows=420` on
// both observed instances, never 785), and a recycled menu-heap address defeats `this`-keyed
// dedupe.

/// Read the donor fields off the first existing row that would pass the row filter.
///
/// # Safety
/// Game thread; `begin` must point at a constructed row.
#[cfg(windows)]
unsafe fn sample_donor(begin: usize, row_count: usize) -> Option<DonorParamFields> {
    use er_invasion_warp_core::param_row::{
        CATEGORY_BITS_MASK, PARAM_CATEGORY_BITS_OFFSET, PARAM_ICON_ID_OFFSET,
        PARAM_LABEL_TEXT_ID_BASE, PARAM_SUBCATEGORY_ID_OFFSET,
    };
    // Not row 0: it has `category_bits == 0x0`, and FUN_14088be50 requires
    // `(row+0x60 & category_mask) != 0`.
    for index in 0..row_count.min(MAX_DONOR_SCAN_ROWS) {
        let row = begin + index * PIN_ROW_STRIDE;
        let Some(param) =
            (unsafe { er_game_base::mem::safe_read_usize(row + ROW_PARAM_POINTER_OFFSET) })
        else {
            continue;
        };
        if param == 0 {
            continue;
        }
        let Some(category_bits) =
            (unsafe { er_game_base::mem::safe_read_u8(param + PARAM_CATEGORY_BITS_OFFSET) })
        else {
            continue;
        };
        if category_bits & CATEGORY_BITS_MASK == 0 {
            continue;
        }
        let Some(subcategory_id) =
            (unsafe { er_game_base::mem::safe_read_i32(param + PARAM_SUBCATEGORY_ID_OFFSET) })
        else {
            continue;
        };
        let Some(icon_id) =
            (unsafe { er_game_base::mem::safe_read_u16(param + PARAM_ICON_ID_OFFSET) })
        else {
            continue;
        };
        let Some(label_text_id) =
            (unsafe { er_game_base::mem::safe_read_i32(param + PARAM_LABEL_TEXT_ID_BASE) })
        else {
            continue;
        };
        // A negative text id blanks the name when vtable +0x38 re-resolves it later.
        if label_text_id < 0 {
            continue;
        }
        return Some(DonorParamFields {
            subcategory_id,
            category_bits,
            icon_id,
            label_text_id,
            donor_row_index: index,
        });
    }
    None
}

/// Project a block-local `.aip` point into map space by looping the ViewModel's converters,
/// exactly as the engine does. `None` when no converter owns the area -- a free fail-closed
/// filter, so an unplaceable point never becomes a pin. The address is resolved once by
/// [`crate::map_seams::call_target`] in `inject_pins`.
///
/// # Safety
/// Game thread; `view_model` live; `convert_address` must be the resolved address of
/// `CS::WorldMapAreaConverter::ConvertMsbCoordsToMapCoords` on the running build.
#[cfg(windows)]
pub(crate) unsafe fn project_to_map(
    convert_address: usize,
    view_model: usize,
    block_id: u32,
    msb_pos: [f32; 3],
) -> Option<(MapCoordinates, usize, u8)> {
    type ConvertFn =
        unsafe extern "system" fn(usize, *mut MapCoordinates, *const u32, *const [f32; 3]) -> bool;
    // SAFETY: resolved for the running build by the caller; see the doc above.
    let convert: ConvertFn = unsafe { core::mem::transmute(convert_address) };
    let count =
        unsafe { er_game_base::mem::safe_read_usize(view_model + AREA_CONVERTER_COUNT_OFFSET) }?;
    // Bounded: the field is a DLFixedVector<_, 8>, so a larger value is corruption.
    let count = count.min(8);
    let mut out = MapCoordinates::default();
    for index in 0..count {
        let converter = view_model + AREA_CONVERTERS_OFFSET + index * AREA_CONVERTER_STRIDE;
        if unsafe {
            convert(
                converter,
                &raw mut out,
                &raw const block_id,
                &raw const msb_pos,
            )
        } {
            // `refBlock` sits at converter+0x08; its area is byte 3 of the packed BlockId.
            let converter_area = unsafe { er_game_base::mem::safe_read_u8(converter + 0x0b) };
            return Some((out, index, converter_area.unwrap_or(0)));
        }
    }
    None
}

/// Every legacy dungeon this ViewModel's converters can project, deduped across converters.
///
/// Each `WorldMapAreaConverter` owns its own legacy table, and the base-game and DLC converters
/// carry different dungeons, so all of them are walked and the union taken. A converter whose
/// table is unreadable contributes nothing rather than failing the rest.
///
/// # Safety
/// Game thread; `view_model` live.
#[cfg(windows)]
#[must_use]
unsafe fn legacy_map_regions_for_view(
    view_model: usize,
) -> Vec<er_invasion_warp_core::legacy_map_regions::LegacyMapRegion> {
    let Some(count) =
        (unsafe { er_game_base::mem::safe_read_usize(view_model + AREA_CONVERTER_COUNT_OFFSET) })
    else {
        return Vec::new();
    };
    // Same bound as `project_to_map`: the field is a `DLFixedVector<_, 8>`.
    let count = count.min(8);
    let mut regions = Vec::new();
    let mut claimed = 0usize;
    for index in 0..count {
        let converter = view_model + AREA_CONVERTERS_OFFSET + index * AREA_CONVERTER_STRIDE;
        let walked = unsafe {
            er_invasion_warp_core::legacy_map_regions::legacy_regions_for_converter(converter)
        };
        // The container's own count, to check the walk against; bounded like the walk.
        let says = unsafe {
            er_invasion_warp_core::legacy_map_regions::legacy_entry_count_for_converter(converter)
        }
        .filter(|n| *n <= er_invasion_warp_core::legacy_map_regions::MAX_TREE_NODES)
        .unwrap_or(0);
        if says != walked.len() {
            crate::standalone_log(format_args!(
                "map-inject: legacy converter #{index} says it holds {says} entries but the walk \
                 collected {} -- the traversal is losing entries, so some dungeons will have no \
                 marker",
                walked.len()
            ));
        }
        claimed += says;
        regions.extend(walked);
    }
    regions.sort_by_key(|region| region.block.raw());
    regions.dedup_by_key(|region| region.block.raw());
    crate::standalone_log(format_args!(
        "map-inject: legacy converter walk: {} converter(s), {claimed} entries claimed, {} \
         distinct block(s) after dedup",
        count,
        regions.len()
    ));
    regions
}

#[cfg(not(windows))]
#[must_use]
unsafe fn legacy_map_regions_for_view(
    _view_model: usize,
) -> Vec<er_invasion_warp_core::legacy_map_regions::LegacyMapRegion> {
    Vec::new()
}

/// The legacy projection table (one entry per legacy block naming the overworld tile it projects
/// into), read once for the process: it is shipped game data, and `search_ring::ring_with_legacy`
/// needs it from the game task when no ViewModel may exist.
#[cfg(windows)]
static LEGACY_REGIONS: Mutex<
    Option<Vec<er_invasion_warp_core::legacy_map_regions::LegacyMapRegion>>,
> = Mutex::new(None);

/// Every legacy dungeon the world map can place, for the search to build a ring from. Empty while
/// no world map exists or the converter tree is unreadable, which degrades the ring to grid
/// arithmetic.
#[cfg(windows)]
#[must_use]
pub(crate) fn legacy_regions_for_search()
-> Vec<er_invasion_warp_core::legacy_map_regions::LegacyMapRegion> {
    let mut guard = match LEGACY_REGIONS.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(cached) = guard.as_ref() {
        return cached.clone();
    }
    let Some(view_model) = authoritative_view_model() else {
        // Not cached: there is no world map yet, and "not yet" must not be remembered as "none".
        return Vec::new();
    };
    let regions = unsafe { legacy_map_regions_for_view(view_model) };
    if regions.is_empty() {
        return regions;
    }
    crate::standalone_log(format_args!(
        "search-ring: the world map's legacy converter placed {} dungeon block(s), so a search \
         anchored in one of them has a neighbourhood after all -- the overworld tile it projects \
         into, the ring around that tile, and the other dungeons sitting in it. Without this a \
         legacy block is not a grid position and the ring is the one block the player stands in.",
        regions.len()
    ));
    *guard = Some(regions.clone());
    regions
}

/// Host-side stub: there is no world map to read the table out of.
#[cfg(not(windows))]
#[must_use]
pub(crate) fn legacy_regions_for_search()
-> Vec<er_invasion_warp_core::legacy_map_regions::LegacyMapRegion> {
    Vec::new()
}

/// `DAT_142add468` on 2.7.2.0 (1.16.2 `DAT_142ad82f8`) -- the engine's converter-index ->
/// map-layer-id table, `{0, 1, 10}` in both images. Read live and shape-checked, so a reordered
/// table assigns no layer rather than wrong ones.
pub const LAYER_ID_TABLE_RVA: usize = 0x2ad_d468;
/// Converter slots that have a layer entry: the engine gates every use on `(byte)i < 3`.
pub const LAYERED_CONVERTER_COUNT: usize = 3;

/// The single `row+0x60` bit a pin projected by converter `converter_index` must carry, or `None`
/// when it cannot be drawn anywhere (unlayered slot, or a table that is not `{0, 1, 10}`).
#[cfg(windows)]
#[must_use]
pub(crate) fn layer_bit_for_converter(
    base: usize,
    converter_index: usize,
    block_area: u8,
) -> Option<u8> {
    if converter_index >= LAYERED_CONVERTER_COUNT {
        return None;
    }
    let table: [u8; LAYERED_CONVERTER_COUNT] = core::array::from_fn(|i| {
        unsafe {
            er_game_base::mem::safe_read_u8(er_game_base::mem::game_data_addr_offset(
                base,
                LAYER_ID_TABLE_RVA,
                "LAYER_ID_TABLE_RVA",
                i,
            ))
        }
        .unwrap_or(0xFF)
    });
    // Fail closed on an unexpected table: the layer ids are what the whole mapping rests on.
    if table != [0, 1, 10] {
        return None;
    }
    let mut layer_id = table[converter_index];
    // The underground (area 12) has no converter of its own; the legacy converter rewrites it into
    // an overworld block that slot 0 accepts. The engine corrects it with this test
    // (`FUN_140887870`: `if (mapId == 0 && areaId == 0x0C) mapId = 1`). The shipped catalog has no
    // area-12 points.
    if layer_id == 0 && block_area == er_invasion_warp_core::param_row::AREA_UNDERGROUND {
        layer_id = 1;
    }
    // `FUN_140887e90`: layer 0 -> bit 0, 1 -> bit 1, 10 -> bit 2, anything else -> invisible.
    match layer_id {
        0 => Some(er_invasion_warp_core::param_row::LAYER_BIT_SURFACE),
        1 => Some(er_invasion_warp_core::param_row::LAYER_BIT_UNDERGROUND),
        10 => Some(er_invasion_warp_core::param_row::LAYER_BIT_SHADOW_LANDS),
        _ => None,
    }
}

/// `BonfireWarpParam+0x20` -- the row's own area number, used to keep a base-map pin from
/// borrowing a name whose coordinates live in the DLC's frame.
pub const PARAM_AREA_NO_OFFSET: usize = 0x20;

/// The `PlaceName` text id of the shipped warp row nearest `coords` (225 shipped warp rows in
/// areas 60/61 carry one, already projected into map space), same area first, then anywhere, then
/// `WorldMapPieceParam`. The game has no block-to-place-name function.
///
/// A nameless pin is invisible: `CS::WorldMapPinData::UpdateVisible` (0x14087afa0) computes the
/// visible flag at `row+0x0c` as `A && B && C && D`, and for a warp pin `D` is `FUN_14088bcd0`, a
/// loop over the 8 labels that is false unless some `param+0x30+12i >= 0`. A legacy pin may take
/// a name from another area: `ConvertLegacyDungeonPositionToOverworldPositionForMap` has already
/// rebased it into the 60/61 frame. An id is never invented (one in no FMG renders `?PlaceName?`).
///
/// # Safety
/// Game thread; `begin` must point at the first constructed row. Every read is fault-tolerant.
#[cfg(windows)]
pub(crate) unsafe fn nearest_place_name_text_id(
    begin: usize,
    existing_rows: usize,
    area: u8,
    coords: MapCoordinates,
) -> i32 {
    if let Some(text_id) =
        unsafe { nearest_place_name_in_area(begin, existing_rows, Some(area), coords) }
            .or_else(|| unsafe { nearest_place_name_in_area(begin, existing_rows, None, coords) })
    {
        return text_id;
    }
    // No pin carries a usable name: `WorldMapPieceParam` answers at region granularity.
    unsafe { crate::map_piece_live::place_name_text_id_at(coords.x, coords.z) }
}

/// Nearest shipped `PlaceName` label, restricted to `area` when it is `Some`.
#[cfg(windows)]
unsafe fn nearest_place_name_in_area(
    begin: usize,
    existing_rows: usize,
    area: Option<u8>,
    coords: MapCoordinates,
) -> Option<i32> {
    use er_invasion_warp_core::param_row::{PARAM_LABEL_KIND_BASE, PARAM_LABEL_TEXT_ID_BASE};

    let mut best_text_id = None;
    let mut best_distance = f32::INFINITY;
    for index in 0..existing_rows {
        let row = begin + index * PIN_ROW_STRIDE;
        let Some(param) =
            (unsafe { er_game_base::mem::safe_read_usize(row + ROW_PARAM_POINTER_OFFSET) })
        else {
            continue;
        };
        if param == 0 {
            continue;
        }
        if let Some(area) = area
            && unsafe { er_game_base::mem::safe_read_u8(param + PARAM_AREA_NO_OFFSET) }
                != Some(area)
        {
            continue;
        }
        // Label 0 must be a PlaceName; an NpcName would give the pin a character's name.
        if unsafe { er_game_base::mem::safe_read_u8(param + PARAM_LABEL_KIND_BASE) } != Some(0) {
            continue;
        }
        let Some(text_id) =
            (unsafe { er_game_base::mem::safe_read_i32(param + PARAM_LABEL_TEXT_ID_BASE) })
        else {
            continue;
        };
        if text_id <= 0 {
            continue;
        }
        let Some(x) = (unsafe { er_game_base::mem::safe_read_f32(row + 0x10) }) else {
            continue;
        };
        let Some(z) = (unsafe { er_game_base::mem::safe_read_f32(row + 0x14) }) else {
            continue;
        };
        let distance = (coords.x - x).powi(2) + (coords.z - z).powi(2);
        if distance < best_distance {
            best_distance = distance;
            best_text_id = Some(text_id);
        }
    }
    best_text_id
}

/// Area byte of a packed `BlockId` (byte 3).
#[must_use]
pub const fn block_area(block_id: u32) -> u8 {
    ((block_id >> 24) & 0xFF) as u8
}

/// Append the invasion pins to a freshly-constructed ViewModel's row list, at the ctor epilogue
/// only (see the module docs).
///
/// # Safety
/// Game task thread, immediately after the original ctor returned.
#[cfg(windows)]
unsafe fn inject_pins(base: usize, view_model: usize) {
    use er_invasion_warp_core::map_surface::{InvasionRowRegistry, PinGranularity};
    use er_invasion_warp_core::param_row::{SYNTHETIC_PARAM_ROW_LEN, SyntheticParamSpec};

    let Some(before) = (unsafe { read_pin_list(view_model) }) else {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: pin list unreadable; no pins injected"
        ));
        return;
    };
    if !before.is_plausible() {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: pin list implausible (begin=0x{:x} end=0x{:x} cap=0x{:x}); no pins \
             injected",
            before.begin, before.end, before.capacity
        ));
        return;
    }
    let Some(existing_rows) = before.row_count() else {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: row span does not divide by the 0x350 stride; refusing to append"
        ));
        return;
    };
    if existing_rows == 0 {
        // Nothing to sample a donor from, and a shipped map always has warp rows.
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: list is empty, so there is no donor row to sample; no pins injected"
        ));
        return;
    }
    // Log the icon ids the shipped rows use.
    {
        use er_invasion_warp_core::param_row::PARAM_ICON_ID_OFFSET;
        let mut seen: Vec<u16> = Vec::new();
        for index in 0..existing_rows.min(MAX_DONOR_SCAN_ROWS) {
            let row = before.begin + index * PIN_ROW_STRIDE;
            let Some(param) =
                (unsafe { er_game_base::mem::safe_read_usize(row + ROW_PARAM_POINTER_OFFSET) })
            else {
                continue;
            };
            if param == 0 {
                continue;
            }
            if let Some(icon) =
                unsafe { er_game_base::mem::safe_read_u16(param + PARAM_ICON_ID_OFFSET) }
                && !seen.contains(&icon)
            {
                seen.push(icon);
            }
        }
        seen.sort_unstable();
        let red_installed = crate::map_gfx::red_pin_frame_installed();
        let dimmed = er_invasion_warp_core::warp::invasion_attempt_in_flight();
        crate::standalone_log(format_args!(
            "map-inject: shipped rows use icon frames {seen:?}; invasion pins will use frames \
             chosen={} untouched={} excluded={} (markers installed: {red_installed}, invasion \
             attempt in flight: {dimmed} -- pins are drawn DIMMED and refuse to warp while it is)",
            er_invasion_warp_core::param_row::invasion_pin_icon_id_for(
                er_invasion_warp_core::param_row::PinAppearance::Chosen,
                red_installed,
                dimmed
            ),
            er_invasion_warp_core::param_row::invasion_pin_icon_id_for(
                er_invasion_warp_core::param_row::PinAppearance::Eligible,
                red_installed,
                dimmed
            ),
            er_invasion_warp_core::param_row::invasion_pin_icon_id_for(
                er_invasion_warp_core::param_row::PinAppearance::Rejected,
                red_installed,
                dimmed
            ),
        ));
    }
    let Some(donor) = (unsafe { sample_donor(before.begin, existing_rows) }) else {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: no shipped row among the first {} has non-zero category bits and a \
                 non-negative label text id; without a filter-passing donor the pins would be \
                 discarded, so none were injected",
            MAX_DONOR_SCAN_ROWS.min(existing_rows)
        ));
        return;
    };

    // The catalog is re-read on every injection (`ersc.dll` rewrites the vanilla invasion spawn
    // regions, so `CSAutoInvadePoint` must be read live), and the registry is rebuilt (leaking
    // once more) only when its signature changes. Injection runs per world load.
    let catalog =
        match unsafe { er_invasion_warp_core::invasion_warp::collect_invasion_warp_catalog() } {
            Ok(catalog) => catalog,
            Err(error) => {
                INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
                crate::standalone_log(format_args!(
                    "map-inject: invasion catalog unavailable at ViewModel ctor time ({error}); no \
                 pins injected"
                ));
                return;
            }
        };
    // Shipped table or rewritten in memory? Counts (365 blocks / 7073 points) cannot tell, so every
    // position and yaw is folded into the canonical form the on-disk containers hash to.
    {
        let content: Vec<_> = catalog
            .targets()
            .iter()
            .map(|target| (target.block, target.position, target.yaw))
            .collect();
        let digest = er_invasion_warp_core::aip::catalog_content_digest(&content);
        let vanilla = er_invasion_warp_core::aip::AIP_CATALOG_CONTENT_DIGEST_VANILLA;
        crate::standalone_log(format_args!(
            "map-inject: live spawn table digest {digest:#018x} vs vanilla on-disk \
             {vanilla:#018x} -> {}",
            if digest == vanilla {
                "IDENTICAL (no mod has rewritten the points)"
            } else {
                "DIFFERENT -- a mod has rewritten the spawn points in memory; the pins show the \
                 LIVE data, and any on-disk source would be wrong"
            }
        ));
    }
    // The `.aip` table covers areas 60 and 61 only. Legacy dungeons and caves carry their spawns as
    // MSB `InvasionPoint` regions (the branch `CSBreakInPointManager` takes when
    // `PlayRegionParam.isAutoIntrudePoint` is clear), evicted with the map, so coverage
    // accumulates over the session.
    let (msb_points_now, msb_blocks_now) = unsafe { refresh_msb_catalog() };
    let mut targets = InvasionRowRegistry::from_catalog(&catalog, PinGranularity::PerBlock)
        .targets()
        .to_vec();
    let aip_pins = targets.len();
    // The MSB harvest also covers resident overworld blocks, so `.aip` (the engine's own
    // auto-invasion table there) wins on overworld blocks. Legacy blocks are excluded from the
    // suppression set: their MSB side is per point, and a runtime-rewritten table could otherwise
    // delete a whole dungeon's set.
    let aip_blocks: std::collections::BTreeSet<u32> = targets
        .iter()
        .map(|t| t.block.raw())
        .filter(|raw| !block_area_is_legacy(*raw))
        .collect();
    let msb_targets = msb_block_targets();
    let msb_offered = msb_targets.len();
    targets.extend(
        msb_targets
            .into_iter()
            .filter(|t| !aip_blocks.contains(&t.block.raw())),
    );
    let msb_pins = targets.len() - aip_pins;
    // A legacy dungeon never entered has no readable MSB yet, but the `WorldMapLegacyConverter`
    // tree carries one entry per legacy block, and a warp there needs no coordinate (`MoveMapStep`
    // resolves the destination spawn after the load). So it gets a provisional marker at the block
    // origin, dropped once precise points cover the block.
    let covered: std::collections::BTreeSet<u32> = targets.iter().map(|t| t.block.raw()).collect();
    let legacy_regions = unsafe { legacy_map_regions_for_view(view_model) };
    let legacy_offered = legacy_regions.len();
    let mut already_precise = 0usize;
    let mut read_and_empty = 0usize;
    let provisional: Vec<_> = legacy_regions
        .into_iter()
        .filter(|region| {
            if covered.contains(&region.block.raw()) {
                already_precise += 1;
                return false;
            }
            // Visited and read with no invasion points: no marker.
            if msb_has_observed(region.block) {
                read_and_empty += 1;
                return false;
            }
            true
        })
        .map(|region| {
            er_invasion_warp_core::invasion_warp::InvasionWarpTarget::provisional(region.block)
        })
        .collect();
    let provisional_pins = provisional.len();
    targets.extend(provisional);
    crate::standalone_log(format_args!(
        "map-inject: legacy-dungeon table: {legacy_offered} block(s) known to the world map's \
         legacy converter -> {provisional_pins} whole-dungeon marker(s) for dungeons not yet \
         entered (warping to one needs no coordinate: the engine resolves that map's own spawn \
         after the load), {already_precise} superseded by precise points, {read_and_empty} \
         visited and found to have no invasion points at all. legacy_offered=0 means the \
         converter tree was unreadable and NO dungeon marker was placed."
    ));
    if msb_offered != msb_pins {
        crate::standalone_log(format_args!(
            "map-inject: dropped {} MSB representative(s) whose block already has an .aip pin (no \
             double markers on overworld blocks)",
            msb_offered - msb_pins
        ));
    }
    crate::standalone_log(format_args!(
        "map-inject: pin sources: {aip_pins} from the .aip table (areas 60/61 only) + {msb_pins} \
         from MSB InvasionPoint regions ({msb_points_now} points across {msb_blocks_now} maps \
         seen so far this session -- legacy dungeons, caves and catacombs have no .aip entries at \
         all, so this is the ONLY source that can mark them)"
    ));
    let fresh = InvasionRowRegistry::from_targets(targets);
    // The rows carry a per-location icon, so the cache key includes the user's marks.
    let signature =
        catalog_signature(&fresh) ^ crate::local_invasion_filter::pin_choice_signature();
    let cached_registry = INJECTED_REGISTRY.load(Ordering::SeqCst);
    let registry: &'static InvasionRowRegistry =
        if cached_registry != 0 && CATALOG_SIGNATURE.load(Ordering::SeqCst) == signature {
            // SAFETY: leaked by this function, never freed, and only replaced (never mutated).
            unsafe { &*(cached_registry as *const InvasionRowRegistry) }
        } else {
            if cached_registry != 0 {
                crate::standalone_log(format_args!(
                    "map-inject: the invasion spawn table CHANGED under us (signature \
                     {:#018x} -> {signature:#018x}); rebuilding the pin set so the map shows the \
                     spawns that are actually loaded",
                    CATALOG_SIGNATURE.load(Ordering::SeqCst)
                ));
                // The param rows describe the old set, so they must be rebuilt too.
                SHARED_PARAM_ROWS_PTR.store(0, Ordering::SeqCst);
                SHARED_PARAM_ROWS_LEN.store(0, Ordering::SeqCst);
                SHARED_PARAM_ROWS_ICON.store(usize::MAX, Ordering::SeqCst);
            }
            let leaked: &'static InvasionRowRegistry = Box::leak(Box::new(fresh));
            INJECTED_REGISTRY.store(core::ptr::from_ref(leaked) as usize, Ordering::SeqCst);
            CATALOG_SIGNATURE.store(signature, Ordering::SeqCst);
            leaked
        };
    let wanted = registry.len();
    if wanted == 0 {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: registry is empty; no pins injected"
        ));
        return;
    }

    // Resolve all five native calls before any work and refuse as one unit: the grow helper
    // relocates the buffer, so partial success is worse than none.
    let (
        Some(convert_address),
        Some(grow_address),
        Some(ctor_address),
        Some(copy_ctor_address),
        Some(dtor_address),
    ) = (
        crate::map_seams::call_target(base, &crate::map_seams::CONVERT_MSB_COORDS_TO_MAP_COORDS),
        crate::map_seams::call_target(base, &crate::map_seams::WORLDMAP_PIN_LIST_GROW),
        crate::map_seams::call_target(base, &crate::map_seams::WORLDMAP_PIN_ROW_CTOR),
        crate::map_seams::call_target(base, &crate::map_seams::WORLDMAP_PIN_ROW_COPY_CTOR),
        crate::map_seams::call_target(base, &crate::map_seams::WORLDMAP_PIN_ROW_DTOR),
    )
    else {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: at least one of the five world-map natives has no verified address for \
             the running build (each refusal is logged above); NOTHING is injected and the game \
             is left exactly as it was"
        ));
        return;
    };

    // Project first: the layer bit is decided by which converter accepted the pin.
    let projections: Vec<Option<(MapCoordinates, usize, u8)>> = registry
        .targets()
        .iter()
        .map(|target| unsafe {
            project_to_map(
                convert_address,
                view_model,
                target.block.raw(),
                target.position,
            )
        })
        .collect();

    // One param row per pin, leaked on purpose and shared: the pin does not own it, but IsOpen,
    // the row filter and the label refresh dereference it for the rest of the session.
    let cached = SHARED_PARAM_ROWS_PTR.load(Ordering::SeqCst);
    let param_rows: &'static [[u8; SYNTHETIC_PARAM_ROW_LEN]] = if cached != 0 {
        let len = SHARED_PARAM_ROWS_LEN.load(Ordering::SeqCst);
        // SAFETY: leaked on the first injection and never freed or mutated.
        unsafe { core::slice::from_raw_parts(cached as *const [u8; SYNTHETIC_PARAM_ROW_LEN], len) }
    } else {
        // Pre-sized with dormant headroom and never grown: every row's `+0x240` points into this
        // slab, and `row_is_verifiably_ours` checks containment against its bounds.
        let mut rows: Vec<[u8; SYNTHETIC_PARAM_ROW_LEN]> =
            Vec::with_capacity(wanted + DORMANT_ROW_COUNT);
        let (mut tier_chosen, mut tier_untouched, mut tier_excluded) = (0_usize, 0, 0);
        for index in 0..wanted {
            let Some(entity_id) = registry.entity_id_at(index) else {
                break;
            };
            // The layer bit follows the accepting converter (a row has one coordinate); a pin
            // nothing accepted gets no bit and is dropped below.
            let block_area_byte = registry
                .targets()
                .get(index)
                .map_or(0, |target| block_area(target.block.raw()));
            let projection = projections.get(index).and_then(|p| p.as_ref());
            let layer_bits = projection
                .and_then(|(_, converter_index, _)| {
                    layer_bit_for_converter(base, *converter_index, block_area_byte)
                })
                .unwrap_or(0);
            let place_name_text_id = projection.map_or(-1, |(coords, _, _)| unsafe {
                nearest_place_name_text_id(before.begin, existing_rows, block_area_byte, *coords)
            });
            // Kept for the local-invasion filter, which needs it long after the map is built.
            if let Some(target) = registry.targets().get(index) {
                record_place_name(target.block.raw(), place_name_text_id);
            }
            // Whether the user chose, excluded or ignored this location.
            let appearance = crate::local_invasion_filter::pin_appearance_for(
                registry
                    .targets()
                    .get(index)
                    .map(|target| target.block.raw()),
            );
            match appearance {
                er_invasion_warp_core::param_row::PinAppearance::Chosen => tier_chosen += 1,
                er_invasion_warp_core::param_row::PinAppearance::Eligible => tier_untouched += 1,
                er_invasion_warp_core::param_row::PinAppearance::Rejected => tier_excluded += 1,
            }
            rows.push(
                SyntheticParamSpec {
                    entity_id,
                    subcategory_id: donor.subcategory_id,
                    // Not the donor's icon, which is a Site of Grace frame.
                    icon_id: er_invasion_warp_core::param_row::invasion_pin_icon_id_for(
                        appearance,
                        crate::map_gfx::red_pin_frame_installed(),
                        er_invasion_warp_core::warp::invasion_attempt_in_flight(),
                    ),
                    // One per-map-layer visibility bit: all three drew Shadow Lands pins out in
                    // the sea on the Lands Between map.
                    category_bits: layer_bits,
                    place_name_text_id,
                }
                .to_row_bytes(),
            );
        }
        {
            use er_invasion_warp_core::param_row::PARAM_LABEL_TEXT_ID_BASE;
            let named = rows
                .iter()
                .filter(|row| {
                    i32::from_le_bytes(
                        row[PARAM_LABEL_TEXT_ID_BASE..PARAM_LABEL_TEXT_ID_BASE + 4]
                            .try_into()
                            .unwrap_or([0; 4]),
                    ) > 0
                })
                .count();
            // Unnamed rows here include unprojected targets that are dropped before the append;
            // the undrawable oracle is measured over appended rows instead.
            let unnamed = rows.len() - named;
            crate::standalone_log(format_args!(
                "map-inject: named {named}/{} param rows from the nearest shipped warp row. {unnamed} \
                 carry -1 on all eight labels; those are the targets no converter placed, and they \
                 are dropped rather than appended. The count that matters is the undrawable-pin \
                 oracle below, which is measured over APPENDED rows.",
                rows.len()
            ));
        }
        // The dormant entries, built before the leak (`into_boxed_slice` shrinks capacity to
        // length). No layer bit and no label: `UpdateVisible` hides them on both counts.
        for _ in 0..DORMANT_ROW_COUNT {
            rows.push(
                SyntheticParamSpec {
                    entity_id: 0,
                    subcategory_id: donor.subcategory_id,
                    icon_id: er_invasion_warp_core::param_row::invasion_pin_icon_id_for(
                        er_invasion_warp_core::param_row::PinAppearance::Eligible,
                        crate::map_gfx::red_pin_frame_installed(),
                        er_invasion_warp_core::warp::invasion_attempt_in_flight(),
                    ),
                    category_bits: 0,
                    place_name_text_id: -1,
                }
                .to_row_bytes(),
            );
        }
        let leaked: &'static [[u8; SYNTHETIC_PARAM_ROW_LEN]] = Box::leak(rows.into_boxed_slice());
        crate::local_invasion_filter::log_pin_tier_tally(
            tier_chosen,
            tier_untouched,
            tier_excluded,
        );
        SHARED_PARAM_ROWS_PTR.store(leaked.as_ptr() as usize, Ordering::SeqCst);
        SHARED_PARAM_ROWS_LEN.store(leaked.len(), Ordering::SeqCst);
        leaked
    };
    // Re-stamp each row's icon when the marker frames' availability or the user's lists change.
    // Safe at any time: a pin copies the icon at construction (`param+0x1C` -> `pin+0x248`), so
    // this decides only what the next ViewModel's pins are built with.
    {
        let installed = crate::map_gfx::red_pin_frame_installed();
        let stamp_signature = crate::local_invasion_filter::pin_choice_signature()
            ^ usize::from(installed).wrapping_mul(0x9e37_79b9);
        let stamped = SHARED_PARAM_ROWS_ICON.swap(stamp_signature, Ordering::SeqCst);
        if stamped != stamp_signature {
            // SAFETY: this slice was leaked by this function and is never freed; the game only
            // ever reads it, and this runs on the game thread inside the ctor.
            let rows: &mut [[u8; SYNTHETIC_PARAM_ROW_LEN]] = unsafe {
                core::slice::from_raw_parts_mut(
                    SHARED_PARAM_ROWS_PTR.load(Ordering::SeqCst)
                        as *mut [u8; SYNTHETIC_PARAM_ROW_LEN],
                    SHARED_PARAM_ROWS_LEN.load(Ordering::SeqCst),
                )
            };
            let (mut chosen, mut untouched, mut excluded) = (0_usize, 0_usize, 0_usize);
            for (index, row) in rows.iter_mut().enumerate() {
                let appearance = crate::local_invasion_filter::pin_appearance_for(
                    registry
                        .targets()
                        .get(index)
                        .map(|target| target.block.raw()),
                );
                match appearance {
                    er_invasion_warp_core::param_row::PinAppearance::Chosen => chosen += 1,
                    er_invasion_warp_core::param_row::PinAppearance::Eligible => untouched += 1,
                    er_invasion_warp_core::param_row::PinAppearance::Rejected => excluded += 1,
                }
                let desired = er_invasion_warp_core::param_row::invasion_pin_icon_id_for(
                    appearance,
                    installed,
                    er_invasion_warp_core::warp::invasion_attempt_in_flight(),
                );
                // All four icon slots (see `ROW_ICON_DESCRIPTOR_OFFSETS`).
                er_invasion_warp_core::param_row::stamp_icon_id(row, desired);
            }
            crate::standalone_log(format_args!(
                "map-inject: re-stamped {} param rows -- chosen={chosen} untouched={untouched} \
                 excluded={excluded} (markers_installed={installed})",
                rows.len()
            ));
        }
    }
    if param_rows.len() < wanted {
        crate::standalone_log(format_args!(
            "map-inject: cached param rows hold {} entries but {wanted} pins were wanted; \
             injecting only what is backed",
            param_rows.len()
        ));
    }
    let wanted = wanted.min(param_rows.len());

    // Reserve once with the final count, dormant rows included: each reserve copy-constructs every
    // element, and this is the buffer's only safe relocation (no dialog exists yet).
    type ReserveFn = unsafe extern "system" fn(usize, usize);
    // SAFETY: resolved for the running build at the top of this function.
    let reserve: ReserveFn = unsafe { core::mem::transmute(grow_address) };
    let vector = view_model + PIN_VECTOR_OFFSET;
    unsafe { reserve(vector, wanted + DORMANT_ROW_COUNT) };

    // Re-read: the reserve moved the buffer.
    let Some(after_reserve) = (unsafe { read_pin_list(view_model) }) else {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: pin list unreadable after reserve; NOT appending"
        ));
        return;
    };
    if after_reserve.spare_rows() < wanted + DORMANT_ROW_COUNT {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
        crate::standalone_log(format_args!(
            "map-inject: reserve gave {} spare rows for {wanted} pins; NOT appending",
            after_reserve.spare_rows()
        ));
        return;
    }

    type MakeRowFn = unsafe extern "system" fn(
        *mut u8,
        *const MapCoordinates,
        *const BonfireLookupResult,
    ) -> *mut u8;
    type CopyCtorFn = unsafe extern "system" fn(*mut u8, *const u8) -> *mut u8;
    type DtorFn = unsafe extern "system" fn(*mut u8);
    // SAFETY: all three resolved for the running build at the top of this function.
    let make_row: MakeRowFn = unsafe { core::mem::transmute(ctor_address) };
    let copy_ctor: CopyCtorFn = unsafe { core::mem::transmute(copy_ctor_address) };
    let dtor: DtorFn = unsafe { core::mem::transmute(dtor_address) };

    let mut injected = 0_usize;
    let mut unplaceable = 0_usize;
    // Per-converter tallies: area 60 covers both surface and underground, so only the accepting
    // converter tells a Siofra block from a Limgrave one.
    let mut per_area: [usize; 2] = [0, 0]; // [area 60, area 61]
    let mut per_converter: [usize; 8] = [0; 8];
    // Pins accepted by a converter of another area: drawn in the wrong map's coordinate space.
    let mut cross_area_projections = 0_usize;
    let mut cross_area_trace = 4_usize;
    let mut area_trace = 4_usize;
    // Legacy-dungeon accounting, separate from `.aip`: "MSB never read" and "converter refused"
    // need different fixes.
    let mut legacy_seen = 0_usize;
    let mut legacy_placed = 0_usize;
    // Which blocks were refused (bounded by the ~245-entry legacy converter tree).
    let mut refused_blocks: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    let mut refused_points = 0_usize;
    // Rows abandoned by the append itself, so `injected + unplaceable + aborted == wanted` (targets
    // are ordered .aip, legacy points, provisional, so a lost suffix is the legacy pins).
    let mut aborted = 0_usize;
    // Appended rows that cannot draw for want of a label. Must be zero.
    let mut undrawable = 0_usize;
    for (index, target) in registry.targets().iter().enumerate() {
        // The projection from above, so the layer bit and coordinate share one converter decision.
        let is_legacy = !matches!(
            block_area(target.block.raw()),
            er_invasion_warp_core::param_row::AREA_SHADOW_LANDS | 60
        );
        if is_legacy {
            legacy_seen += 1;
        }
        let Some((coords, converter_index, converter_area)) =
            projections.get(index).copied().flatten()
        else {
            unplaceable += 1;
            if is_legacy {
                refused_blocks.insert(target.block.raw());
                refused_points += 1;
            }
            continue;
        };
        // `legacy_placed` counts appended rows, not converter acceptance. A converter with no
        // layer entry can never draw the pin, so it is dropped here.
        if layer_bit_for_converter(base, converter_index, block_area(target.block.raw())).is_none()
        {
            unplaceable += 1;
            if is_legacy {
                refused_blocks.insert(target.block.raw());
                refused_points += 1;
            }
            continue;
        }
        let target_area = block_area(target.block.raw());
        if target_area == er_invasion_warp_core::param_row::AREA_SHADOW_LANDS {
            per_area[1] += 1;
        } else {
            per_area[0] += 1;
        }
        if let Some(slot) = per_converter.get_mut(converter_index) {
            *slot += 1;
        }
        // A legacy pin accepted by a 60/61 converter is not cross-area:
        // `ConvertMsbCoordsToMapCoords` calls `ConvertLegacyDungeonPositionToOverworldPositionForMap`
        // first and area-matches the remapped block (`m15_00_00_00 (area 15) accepted by converter
        // #0 (area 60)` renders on the Haligtree warp point).
        let legacy_remap_expected = is_legacy
            && matches!(
                converter_area,
                60 | er_invasion_warp_core::param_row::AREA_SHADOW_LANDS
            );
        if converter_area != target_area && !legacy_remap_expected {
            cross_area_projections += 1;
            if cross_area_trace > 0 {
                cross_area_trace -= 1;
                crate::standalone_log(format_args!(
                    "map-inject: CROSS-AREA projection: block {} (area {target_area}) accepted by \
                     converter #{converter_index} (area {converter_area}) -> map[{:.1}, {:.1}]",
                    target.block, coords.x, coords.z
                ));
            }
        } else if area_trace > 0 {
            area_trace -= 1;
            crate::standalone_log(format_args!(
                "map-inject: sample: block {} area={target_area} converter=#{converter_index} \
                 map[{:.1}, {:.1}] aip[{:.1}, {:.1}, {:.1}]",
                target.block,
                coords.x,
                coords.z,
                target.position[0],
                target.position[1],
                target.position[2]
            ));
        }
        // `get`, not indexing: this loop iterates `registry.targets()`, not `wanted`.
        let Some(param_row) = param_rows.get(index) else {
            aborted += registry.targets().len() - index;
            break;
        };
        let lookup = BonfireLookupResult {
            param_id: registry.entity_id_at(index).unwrap_or(0),
            pad: 0,
            param_row: param_row.as_ptr(),
        };
        let mut temp = TempPinRow([0_u8; PIN_ROW_STRIDE]);
        unsafe { make_row(temp.0.as_mut_ptr(), &raw const coords, &raw const lookup) };

        // Re-read `end` every iteration and write it back, exactly as the ctor's own append does.
        let Some(end) = (unsafe { er_game_base::mem::safe_read_usize(vector + VECTOR_END_OFFSET) })
        else {
            unsafe { dtor(temp.0.as_mut_ptr()) };
            aborted += registry.targets().len() - index;
            break;
        };
        if end != 0 {
            unsafe { copy_ctor(end as *mut u8, temp.0.as_ptr()) };
            // Stamp a distinct row id: the copy-ctor copies `+0x8` verbatim (the counter lives in
            // `CS::WorldMapPinDataBase::WorldMapPinDataBase`), and `SetTo` re-binds a clip only
            // when `idCache[slot] != row+0x8` (see `stamped_row_id`).
            unsafe {
                *((end + ROW_ID_OFFSET) as *mut i32) =
                    stamped_row_id(RESTYLE_GENERATION.load(Ordering::SeqCst) as u32, index);
            }
            unsafe { *((vector + VECTOR_END_OFFSET) as *mut usize) = end + PIN_ROW_STRIDE };
            injected += 1;
            if is_legacy {
                legacy_placed += 1;
            }
            // An appended row with no non-negative label occupies a slot and never draws.
            {
                use er_invasion_warp_core::param_row::PARAM_LABEL_TEXT_ID_BASE;
                if i32::from_le_bytes(
                    param_row[PARAM_LABEL_TEXT_ID_BASE..PARAM_LABEL_TEXT_ID_BASE + 4]
                        .try_into()
                        .unwrap_or([0; 4]),
                ) <= 0
                {
                    undrawable += 1;
                }
            }
        } else {
            aborted += 1;
        }
        // Must use the engine dtor: the temp owns its MenuString and up to 8 label DLStrings.
        unsafe { dtor(temp.0.as_mut_ptr()) };
    }

    // Append the dormant rows the same way, into the capacity already reserved; invisible until a
    // top-up claims one.
    let mut dormant = 0_usize;
    let dormant_first = unsafe { er_game_base::mem::safe_read_usize(vector + VECTOR_END_OFFSET) };
    for slot in 0..DORMANT_ROW_COUNT {
        let Some(param_row) = param_rows.get(wanted + slot) else {
            break;
        };
        let lookup = BonfireLookupResult {
            param_id: 0,
            pad: 0,
            param_row: param_row.as_ptr(),
        };
        // A top-up overwrites `+0x10` before showing the row; zero makes a stray draw obvious.
        let coords = MapCoordinates { x: 0.0, z: 0.0 };
        let mut temp = TempPinRow([0_u8; PIN_ROW_STRIDE]);
        unsafe { make_row(temp.0.as_mut_ptr(), &raw const coords, &raw const lookup) };
        let Some(end) = (unsafe { er_game_base::mem::safe_read_usize(vector + VECTOR_END_OFFSET) })
        else {
            unsafe { dtor(temp.0.as_mut_ptr()) };
            break;
        };
        if end != 0 {
            unsafe { copy_ctor(end as *mut u8, temp.0.as_ptr()) };
            unsafe {
                *((end + ROW_ID_OFFSET) as *mut i32) = stamped_row_id(
                    RESTYLE_GENERATION.load(Ordering::SeqCst) as u32,
                    wanted + slot,
                );
            }
            unsafe { *((vector + VECTOR_END_OFFSET) as *mut usize) = end + PIN_ROW_STRIDE };
            dormant += 1;
        }
        unsafe { dtor(temp.0.as_mut_ptr()) };
    }
    // The previous world entry's top-up claims describe rows that no longer exist.
    clear_top_up_targets();
    if let Some(first) = dormant_first
        && dormant > 0
    {
        DORMANT_SPAN_BEGIN.store(first, Ordering::SeqCst);
        DORMANT_SPAN_END.store(first + dormant * PIN_ROW_STRIDE, Ordering::SeqCst);
        DORMANT_NEXT_SLOT.store(0, Ordering::SeqCst);
        record_injected_span(first, first + dormant * PIN_ROW_STRIDE);
    } else {
        DORMANT_SPAN_BEGIN.store(0, Ordering::SeqCst);
        DORMANT_SPAN_END.store(0, Ordering::SeqCst);
    }
    crate::standalone_log(format_args!(
        "map-inject: reserved {dormant}/{DORMANT_ROW_COUNT} dormant row(s) for later top-ups. These \
         are appended here because the list can only GROW inside this constructor -- a later append \
         would relocate the buffer and dangle every raw row pointer a fast-travel dialog holds. A \
         dungeon harvested mid-session claims one of these in place instead."
    ));

    PINS_INJECTED.store(injected, Ordering::SeqCst);
    if injected > 0 {
        INJECTIONS_PERFORMED.fetch_add(1, Ordering::SeqCst);
    } else {
        INJECTIONS_SKIPPED.fetch_add(1, Ordering::SeqCst);
    }
    // Record the span after the appends, at the final addresses.
    if injected > 0
        && let Some(final_geometry) = unsafe { read_pin_list(view_model) }
    {
        let first = final_geometry.begin + existing_rows * PIN_ROW_STRIDE;
        record_injected_span(first, first + injected * PIN_ROW_STRIDE);
        // The current span, separate from the wrap-around table: the restyle writes through it,
        // so it must never be stale.
        LIVE_LIST_BEGIN.store(final_geometry.begin, Ordering::SeqCst);
        LIVE_SPAN_BEGIN.store(first, Ordering::SeqCst);
        LIVE_SPAN_END.store(first + injected * PIN_ROW_STRIDE, Ordering::SeqCst);
        LIVE_VIEW_MODEL.store(view_model, Ordering::SeqCst);
    }
    crate::standalone_log(format_args!(
        "map-inject: layer split: area60(surface bit)={} area61(shadow-lands bit)={}; converter \
         usage={per_converter:?} -- a pin is drawn ONLY on the layer whose bit it carries, \
         because its single coordinate is only valid in that converter's space",
        per_area[0], per_area[1]
    ));
    // Emitted even at zero (no dungeon map resident yet).
    er_invasion_warp_core::oracles::publish_legacy_pin_oracles(legacy_seen, legacy_placed);
    er_invasion_warp_core::oracles::publish_undrawable_pin_count(undrawable);
    if undrawable > 0 {
        crate::standalone_log(format_args!(
            "map-inject: {undrawable} APPENDED pin(s) carry -1 on all eight labels and therefore \
             CANNOT DRAW -- UpdateVisible gates the clip's visible flag on having some label with a \
             non-negative text id. These occupy a row and never appear. This must be zero."
        ));
    }
    crate::standalone_log(format_args!(
        "map-inject: legacy-dungeon pins: {legacy_placed}/{legacy_seen} placed on the map. These \
         are the ONLY markers possible for Leyndell, Stormveil, Farum Azula, the Haligtree and \
         every cave/catacomb/tunnel -- the .aip table has no entries outside areas 60 and 61. \
         seen=0 means no such map has been resident this session yet (coverage accumulates as \
         maps load); seen>0 with placed=0 means the converters refused them."
    ));
    // Name every refused dungeon, once (168 refused points can be one dungeon or eight).
    if !refused_blocks.is_empty() {
        let names: Vec<String> = refused_blocks
            .iter()
            .map(|raw| format!("{:#010x}", raw))
            .collect();
        crate::standalone_log(format_args!(
            "map-inject: {refused_points} legacy point(s) across {} distinct block(s) were placed \
             by NO converter: [{}]. ConvertMsbCoordsToMapCoords remaps a legacy block to overworld \
             space itself when its converter has a legacyConverter, and the lookup needs an EXACT \
             block-id key -- so refusal is per block and total, and a multi-block dungeon can lose \
             one whole sub-block while its sibling places fine.",
            refused_blocks.len(),
            names.join(", ")
        ));
    }
    let settled = unsafe { read_pin_list(view_model) };
    crate::standalone_log(format_args!(
        "map-inject: appended {injected} invasion pins ({unplaceable} unplaceable, {aborted} \
         abandoned mid-append, {cross_area_projections} CROSS-AREA (wrong map's coordinate space), \
         {wanted} wanted, {existing_rows} shipped rows before; accounted={} -- if that does not \
         equal `wanted`, pins were lost on a path with no counter) -> list now rows={} spare={} \
         plausible={} donor[row={} subcategory={} category_bits=0x{:x} icon={} label_text_id={}]",
        injected + unplaceable + aborted,
        settled
            .and_then(|g| g.row_count())
            .map_or_else(|| "UNREADABLE".to_string(), |r| r.to_string()),
        settled.map_or(0, |g| g.spare_rows()),
        settled.is_some_and(|g| g.is_plausible()),
        donor.donor_row_index,
        donor.subcategory_id,
        donor.category_bits,
        donor.icon_id,
        donor.label_text_id,
    ));
}

/// The injected registry, leaked so the confirm hook can map a synthetic entity id back to its
/// target for the rest of the session. 0 until the injection runs.
pub(crate) static INJECTED_REGISTRY: AtomicUsize = AtomicUsize::new(0);

/// The last `(raw << 32 | merged)` point tally the merge report printed, so it prints once per
/// distinct harvest outcome instead of once per frame.
static MERGE_REPORTED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);

/// Warp destinations for pins a live top-up claimed. [`InvasionRowRegistry::target_for_entity_id`]
/// is a dense index (`BASE + i`), and top-up ids lie past its end; the confirm hook refuses an
/// unresolvable synthetic id (it would hang the loading screen), so without this a topped-up pin
/// draws and does nothing. Cleared when the dormant span is re-established.
pub(crate) static TOP_UP_TARGETS: Mutex<
    Vec<(
        i32,
        er_invasion_warp_core::invasion_warp::InvasionWarpTarget,
    )>,
> = Mutex::new(Vec::new());

/// Remember what a topped-up row's synthetic entity id must warp to.
pub(crate) fn record_top_up_target(
    entity_id: i32,
    target: er_invasion_warp_core::invasion_warp::InvasionWarpTarget,
) {
    let mut table = match TOP_UP_TARGETS.lock() {
        Ok(table) => table,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(slot) = table.iter_mut().find(|(id, _)| *id == entity_id) {
        slot.1 = target;
    } else {
        table.push((entity_id, target));
    }
}

/// The destination for a synthetic id the registry could not resolve, if a top-up claimed it.
pub(crate) fn top_up_target_for_entity_id(
    entity_id: i32,
) -> Option<er_invasion_warp_core::invasion_warp::InvasionWarpTarget> {
    let table = match TOP_UP_TARGETS.lock() {
        Ok(table) => table,
        Err(poisoned) => poisoned.into_inner(),
    };
    table
        .iter()
        .find(|(id, _)| *id == entity_id)
        .map(|(_, target)| *target)
}

/// Points a top-up examined and could not place, for this ViewModel (every refusal reason is fixed
/// for its lifetime), so the freshness test empties out. Cleared with the claims.
static TOP_UP_REFUSED: Mutex<std::collections::BTreeSet<(u32, u32)>> =
    Mutex::new(std::collections::BTreeSet::new());

/// Remember that a point could not be placed on the live map.
pub(crate) fn record_top_up_refusal(block: u32, point_index: u32) {
    let mut refused = match TOP_UP_REFUSED.lock() {
        Ok(refused) => refused,
        Err(poisoned) => poisoned.into_inner(),
    };
    refused.insert((block, point_index));
}

/// The points already found unplaceable against the live map.
pub(crate) fn top_up_refused_points() -> std::collections::BTreeSet<(u32, u32)> {
    let refused = match TOP_UP_REFUSED.lock() {
        Ok(refused) => refused,
        Err(poisoned) => poisoned.into_inner(),
    };
    refused.clone()
}

/// The `(block, point_index)` pairs a top-up has already placed on the live map (the leaked
/// registry cannot record a claim, so without this every frame would burn a dormant row).
pub(crate) fn top_up_claimed_points() -> std::collections::BTreeSet<(u32, u32)> {
    let table = match TOP_UP_TARGETS.lock() {
        Ok(table) => table,
        Err(poisoned) => poisoned.into_inner(),
    };
    table
        .iter()
        .map(|(_, target)| (target.block.raw(), target.point_index))
        .collect()
}

/// Forget every top-up claim. Called where the dormant span is re-established: the rows those ids
/// were written into no longer exist, and the fresh registry describes those blocks itself.
pub(crate) fn clear_top_up_targets() {
    let mut table = match TOP_UP_TARGETS.lock() {
        Ok(table) => table,
        Err(poisoned) => poisoned.into_inner(),
    };
    table.clear();
    let mut refused = match TOP_UP_REFUSED.lock() {
        Ok(refused) => refused,
        Err(poisoned) => poisoned.into_inner(),
    };
    refused.clear();
}

/// Union handler for the fast-travel list filter `FUN_14088be50` (2.7.2.0 `0x14088d2f0`).
///
/// Observation only -- it forwards the original verdict untouched. Not the map-marker visibility
/// gate: its callers build the fast-travel list and the bookmark dialog, so its counters say
/// whether our rows were offered to the warp list, not whether pins are drawn.
///
/// # Safety
/// Installed by the union on a byte-verified prologue; ABI is `(row, mask, allowUnvisited)`.
#[cfg(windows)]
unsafe extern "system" fn worldmap_row_filter_hook(
    row: usize,
    mask: usize,
    allow_unvisited: usize,
    d: usize,
) -> usize {
    let orig = ORIG_ROW_FILTER.load(Ordering::SeqCst);
    if orig == 0 {
        // Claiming a verdict we did not compute would silently change what the map shows.
        return 0;
    }
    type FilterFn = unsafe extern "system" fn(usize, usize, usize, usize) -> usize;
    let original: FilterFn = unsafe { core::mem::transmute(orig) };
    let verdict = unsafe { original(row, mask, allow_unvisited, d) };

    let ours = row_is_ours(row);
    // The verdict is a `char`; only the low byte is meaningful.
    let passed = (verdict & 0xFF) != 0;
    if ours {
        FILTER_QUERIES_OURS.fetch_add(1, Ordering::SeqCst);
        if passed {
            FILTER_PASSES_OURS.fetch_add(1, Ordering::SeqCst);
        }
    } else {
        FILTER_QUERIES_SHIPPED.fetch_add(1, Ordering::SeqCst);
        if passed {
            FILTER_PASSES_SHIPPED.fetch_add(1, Ordering::SeqCst);
        }
    }
    if ours && FILTER_TRACE_BUDGET.fetch_sub(1, Ordering::SeqCst) > 0 {
        let bits = unsafe { er_game_base::mem::safe_read_u8(row + 0x60) };
        let entity = unsafe { er_game_base::mem::safe_read_i32(row + ROW_ENTITY_ID_OFFSET) };
        crate::standalone_log(format_args!(
            "map-filter: OUR row 0x{row:x} verdict={passed} mask=0x{:x} allow_unvisited={} \
             row+0x60=0x{:02x} entity_id={:?}",
            mask as u32,
            allow_unvisited & 0xFF,
            bits.unwrap_or(0),
            entity
        ));
    }
    verdict
}

/// Filter verdict tallies: `(ours_queried, ours_passed, shipped_queried, shipped_passed)`.
#[must_use]
pub fn filter_verdicts() -> (usize, usize, usize, usize) {
    (
        FILTER_QUERIES_OURS.load(Ordering::SeqCst),
        FILTER_PASSES_OURS.load(Ordering::SeqCst),
        FILTER_QUERIES_SHIPPED.load(Ordering::SeqCst),
        FILTER_PASSES_SHIPPED.load(Ordering::SeqCst),
    )
}

/// Union handler for `CS::WorldMapViewModel::WorldMapViewModel`.
///
/// Calls the original first -- the list does not exist until the ctor has run -- then reads the
/// list back. Observation only: nothing is written into the engine here.
///
/// # Safety
///
/// Installed by the union on a byte-verified prologue; the ABI is the ctor's own
/// `(this) -> this`.
#[cfg(windows)]
unsafe extern "system" fn worldmap_viewmodel_ctor_hook(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    let orig = ORIG_WORLDMAP_VIEWMODEL_CTOR.load(Ordering::SeqCst);
    if orig == 0 {
        // The original never ran; `a` (the `this` the ctor returns) is the least-wrong value.
        crate::standalone_log(format_args!(
            "map-hooks: BUG -- WorldMapViewModel ctor handler ran with no trampoline; the \
             ViewModel was NOT constructed"
        ));
        return a;
    }
    type CtorFn = unsafe extern "system" fn(usize, usize, usize, usize) -> usize;
    let original: CtorFn = unsafe { core::mem::transmute(orig) };
    let result = unsafe { original(a, b, c, d) };

    let hits = VIEWMODEL_CTOR_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    // `this` is in RCX and the ctor returns it; prefer the return value, fall back to the arg.
    let view_model = if result != 0 { result } else { a };
    match unsafe { read_pin_list(view_model) } {
        Some(geometry) => {
            let rows = geometry.row_count();
            if rows.is_none() {
                ROW_STRIDE_MISMATCH.fetch_add(1, Ordering::SeqCst);
            }
            OBSERVED_ROW_COUNT.store(rows.unwrap_or(usize::MAX), Ordering::SeqCst);
            crate::standalone_log(format_args!(
                "map-hooks: WorldMapViewModel ctor #{hits} this=0x{view_model:x} \
                 list[vftable=0x{:x} begin=0x{:x} end=0x{:x} capacity=0x{:x}] \
                 used={} capacity_bytes={} rows={} spare_rows={} plausible={}",
                geometry.vftable,
                geometry.begin,
                geometry.end,
                geometry.capacity,
                geometry.used_bytes(),
                geometry.capacity_bytes(),
                rows.map_or_else(|| "STRIDE-MISMATCH".to_string(), |r| r.to_string()),
                geometry.spare_rows(),
                geometry.is_plausible(),
            ));
        }
        None => {
            crate::standalone_log(format_args!(
                "map-hooks: WorldMapViewModel ctor #{hits} this=0x{view_model:x} -- pin list \
                 unreadable; NOT safe to inject rows"
            ));
        }
    }
    // SAFETY: ctor epilogue on the game thread -- the only moment no dialog can be holding a
    // raw pointer into the row buffer that the reserve is about to relocate.
    unsafe { inject_pins(base_for_inject(), view_model) };
    result
}

/// Module base for the injection's native calls; 0 makes every transmute obviously wrong, so
/// injection is skipped rather than jumping into nowhere.
#[cfg(windows)]
fn base_for_inject() -> usize {
    er_game_base::mem::game_module_base().unwrap_or(0)
}

/// Pins appended by the most recent injection.
#[must_use]
pub fn pins_injected() -> usize {
    PINS_INJECTED.load(Ordering::SeqCst)
}

/// `(ctor_hits, injections_performed, injections_skipped)`. A healthy session has
/// `injections_performed == ctor_hits` and `injections_skipped == 0`.
#[must_use]
pub fn injection_tallies() -> (usize, usize, usize) {
    (
        VIEWMODEL_CTOR_HITS.load(Ordering::SeqCst),
        INJECTIONS_PERFORMED.load(Ordering::SeqCst),
        INJECTIONS_SKIPPED.load(Ordering::SeqCst),
    )
}

/// Observed row count, or `None` if the ctor has not fired or the stride did not divide.
#[must_use]
pub fn observed_row_count() -> Option<usize> {
    match OBSERVED_ROW_COUNT.load(Ordering::SeqCst) {
        usize::MAX => None,
        count => Some(count),
    }
}

/// How many times the ViewModel ctor fired. Above 1 refutes the once-per-session lifetime.
#[must_use]
pub fn viewmodel_ctor_hits() -> usize {
    VIEWMODEL_CTOR_HITS.load(Ordering::SeqCst)
}

/// Times the row span did not divide by the stride. Non-zero means do not append.
#[must_use]
pub fn row_stride_mismatches() -> usize {
    ROW_STRIDE_MISMATCH.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(block: u32, point: u32) -> er_invasion_warp_core::invasion_warp::InvasionWarpTarget {
        er_invasion_warp_core::invasion_warp::InvasionWarpTarget {
            block: er_invasion_warp_core::invasion_warp::BlockKey::from_raw(block),
            point_index: point,
            position: [1.0, 2.0, 3.0],
            yaw: 0.0,
        }
    }

    /// The top-up table is one process-wide map, and the tests that clear and fill it run in
    /// parallel: without this, one test's `clear_top_up_targets` lands between another's record
    /// and its lookup.
    static TOP_UP_TABLE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn top_up_table() -> std::sync::MutexGuard<'static, ()> {
        TOP_UP_TABLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A top-up id past the registry's dense index still resolves.
    #[test]
    fn an_id_past_the_registrys_range_is_still_resolvable_after_a_top_up_records_it() {
        let _table = top_up_table();
        clear_top_up_targets();
        let id = er_invasion_warp_core::map_surface::INVASION_ENTITY_ID_BASE + 4_000;
        assert_eq!(top_up_target_for_entity_id(id), None);
        record_top_up_target(id, target(0x2800_0000, 7));
        assert_eq!(
            top_up_target_for_entity_id(id),
            Some(target(0x2800_0000, 7))
        );
        clear_top_up_targets();
    }

    /// Re-claiming an id must RETARGET it, not leave two answers where the first one wins.
    #[test]
    fn recording_the_same_id_twice_replaces_the_destination() {
        let _table = top_up_table();
        clear_top_up_targets();
        let id = er_invasion_warp_core::map_surface::INVASION_ENTITY_ID_BASE + 4_001;
        record_top_up_target(id, target(0x2800_0000, 1));
        record_top_up_target(id, target(0x2900_0000, 2));
        assert_eq!(
            top_up_target_for_entity_id(id),
            Some(target(0x2900_0000, 2))
        );
        clear_top_up_targets();
    }

    /// A re-established dormant span inherits no stale destination.
    #[test]
    fn clearing_forgets_every_claim_so_a_rebuilt_span_cannot_inherit_a_stale_destination() {
        let _table = top_up_table();
        clear_top_up_targets();
        let id = er_invasion_warp_core::map_surface::INVASION_ENTITY_ID_BASE + 4_002;
        record_top_up_target(id, target(0x2800_0000, 3));
        clear_top_up_targets();
        assert_eq!(top_up_target_for_entity_id(id), None);
    }

    fn geometry(begin: usize, rows: usize, cap_rows: usize) -> PinListGeometry {
        PinListGeometry {
            vftable: 0x1_42ad_82a8,
            begin,
            end: begin + rows * PIN_ROW_STRIDE,
            capacity: begin + cap_rows * PIN_ROW_STRIDE,
        }
    }

    #[test]
    fn the_list_offsets_match_the_reverse_engineered_layout() {
        // {vfptr, allocator, begin, end, capacity} at 8-byte steps from +0x2d8.
        assert_eq!(PIN_LIST_VFTABLE_OFFSET, 0x2d8);
        assert_eq!(PIN_LIST_ALLOCATOR_OFFSET, PIN_LIST_VFTABLE_OFFSET + 8);
        assert_eq!(PIN_LIST_BEGIN_OFFSET, PIN_LIST_ALLOCATOR_OFFSET + 8);
        assert_eq!(PIN_LIST_END_OFFSET, PIN_LIST_BEGIN_OFFSET + 8);
        assert_eq!(PIN_LIST_CAPACITY_OFFSET, PIN_LIST_END_OFFSET + 8);
        assert_eq!(PIN_ROW_STRIDE, 0x350);
    }

    #[test]
    fn a_clean_span_reports_its_row_count() {
        let g = geometry(0x1000, 365, 400);
        assert_eq!(g.row_count(), Some(365));
        assert_eq!(g.used_bytes(), 365 * PIN_ROW_STRIDE);
        assert_eq!(g.spare_rows(), 35);
        assert!(g.is_plausible());
    }

    #[test]
    fn a_span_that_does_not_divide_by_the_stride_refuses_to_report_a_count() {
        // The check that stops an append into a list whose layout is not what we reversed.
        let g = PinListGeometry {
            vftable: 1,
            begin: 0x1000,
            end: 0x1000 + PIN_ROW_STRIDE + 1,
            capacity: 0x9000,
        };
        assert_eq!(g.row_count(), None);
        assert!(!g.is_plausible());
    }

    #[test]
    fn a_full_list_has_no_spare_rows() {
        let g = geometry(0x1000, 365, 365);
        assert_eq!(g.spare_rows(), 0);
        assert!(g.is_plausible(), "full is still a valid layout");
    }

    #[test]
    fn an_empty_list_is_plausible_and_reports_zero_rows() {
        let g = geometry(0x1000, 0, 0);
        assert_eq!(g.row_count(), Some(0));
        assert_eq!(g.spare_rows(), 0);
        assert!(g.is_plausible());
    }

    #[test]
    fn a_null_or_inverted_span_is_not_plausible() {
        assert!(!geometry(0, 10, 20).is_plausible(), "null begin");
        let inverted = PinListGeometry {
            vftable: 1,
            begin: 0x9000,
            end: 0x1000,
            capacity: 0x9000,
        };
        assert!(!inverted.is_plausible(), "end before begin");
        let over = PinListGeometry {
            vftable: 1,
            begin: 0x1000,
            end: 0x9000,
            capacity: 0x2000,
        };
        assert!(!over.is_plausible(), "end past capacity");
    }

    /// A private span table, so these tests never race the process-wide one.
    fn span_table() -> (
        [(AtomicUsize, AtomicUsize); MAX_INJECTED_SPANS],
        AtomicUsize,
    ) {
        (
            [const { (AtomicUsize::new(0), AtomicUsize::new(0)) }; MAX_INJECTED_SPANS],
            AtomicUsize::new(0),
        )
    }

    #[test]
    fn our_stamp_is_recognised_and_the_engines_own_pin_ids_are_not() {
        // The engine's counter starts at 0 and climbs a few hundred per map. None of that may be
        // mistaken for our stamp, or the restyle would write into shipped rows.
        for engine_id in [0_i32, 1, 419, 420, 1006, 12_345] {
            assert!(
                !id_is_our_stamp(engine_id),
                "engine pin id {engine_id} must not look like our stamp"
            );
        }
        // `-1` is the engine's wrap sentinel and is explicitly not our base.
        assert!(!id_is_our_stamp(-1));
        for generation in [0_u32, 1, 255] {
            for index in [0_usize, 1, 586, 1006] {
                assert!(
                    id_is_our_stamp(stamped_row_id(generation, index)),
                    "our own stamp at generation {generation} index {index} must be recognised"
                );
            }
        }
        // Just past the reserved space is rejected, so a garbage read cannot drift into the range.
        assert!(!id_is_our_stamp(
            INJECTED_ROW_ID_BASE.wrapping_add(STAMP_SPACE)
        ));
    }

    #[test]
    fn the_id_stamp_is_far_too_weak_to_be_an_ownership_test_on_its_own() {
        // It accepts any high byte in 0x40..0x4F, one word in sixteen; ownership is
        // `row_is_verifiably_ours`.
        let accepted = (0..=u8::MAX)
            .filter(|high| id_is_our_stamp(i32::from_be_bytes([*high, 0x11, 0x22, 0x33])))
            .count();
        assert!(
            accepted >= 8,
            "the stamp was expected to be a weak, wide filter; if this ever tightens to a real \
             ownership test, say so explicitly rather than letting callers assume it"
        );
    }

    #[test]
    fn a_restyle_generation_changes_every_rows_id_while_keeping_rows_distinct() {
        // See `stamped_row_id` for why both halves matter.
        let before: Vec<i32> = (0..1000).map(|index| stamped_row_id(3, index)).collect();
        let after: Vec<i32> = (0..1000).map(|index| stamped_row_id(4, index)).collect();
        for (index, (b, a)) in before.iter().zip(after.iter()).enumerate() {
            assert_ne!(b, a, "row {index} kept its id across a generation bump");
        }
        let distinct: std::collections::BTreeSet<i32> = after.iter().copied().collect();
        assert_eq!(
            distinct.len(),
            after.len(),
            "ids collided within a generation"
        );
    }

    #[test]
    fn the_index_survives_a_round_trip_through_the_stamp() {
        // The restyle recovers a row's index from its id rather than from its offset in the span.
        for generation in [0_u32, 7, 255] {
            for index in [0_usize, 1, 419, 1006] {
                let id = stamped_row_id(generation, index);
                let recovered = (id.wrapping_sub(INJECTED_ROW_ID_BASE) as usize) & 0x000f_ffff;
                assert_eq!(recovered, index, "generation {generation} lost the index");
            }
        }
    }

    #[test]
    fn a_row_in_any_recorded_span_is_recognised_as_ours() {
        let (spans, cursor) = span_table();
        record_span(&spans, &cursor, 0x1000, 0x2000);
        record_span(&spans, &cursor, 0x9000, 0xA000);
        assert!(span_contains(&spans, 0x1000), "first span, first row");
        assert!(span_contains(&spans, 0x1FFF), "first span, last byte");
        assert!(
            span_contains(&spans, 0x9500),
            "second span still recognised"
        );
        assert!(
            !span_contains(&spans, 0x2000),
            "one past the end is not ours"
        );
        assert!(
            !span_contains(&spans, 0x8FFF),
            "between the spans is not ours"
        );
        assert!(!span_contains(&spans, 0), "a null row is never ours");
    }

    #[test]
    fn the_span_table_wraps_instead_of_growing_without_bound() {
        // Runs on the game thread inside a ctor, so it must stay allocation-free and bounded.
        let (spans, cursor) = span_table();
        for index in 0..MAX_INJECTED_SPANS * 2 {
            let begin = 0x10_0000 + index * 0x1000;
            record_span(&spans, &cursor, begin, begin + 0x800);
        }
        let newest = 0x10_0000 + (MAX_INJECTED_SPANS * 2 - 1) * 0x1000;
        assert!(
            span_contains(&spans, newest),
            "the newest span survives the wrap"
        );
        let oldest = 0x10_0000;
        assert!(
            !span_contains(&spans, oldest),
            "the oldest span was evicted rather than the table growing"
        );
        assert_eq!(INJECTED_SPANS.len(), MAX_INJECTED_SPANS);
    }

    #[test]
    fn saturating_arithmetic_keeps_a_garbage_span_from_wrapping() {
        let g = PinListGeometry {
            vftable: 0,
            begin: usize::MAX,
            end: 0,
            capacity: 0,
        };
        assert_eq!(g.used_bytes(), 0);
        assert_eq!(g.capacity_bytes(), 0);
        assert_eq!(g.spare_rows(), 0);
        assert!(!g.is_plausible());
    }
}
