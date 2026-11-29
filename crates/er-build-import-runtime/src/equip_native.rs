//! Putting the granted items on the character, through the menu's own equip handler.
//!
//! `EquipItemToChrAsmSlot` is what the inventory UI calls: it resolves the gaitem handle, clears
//! the slot's previous occupant, writes the equipment entry and fires `BroadCastEquipmentChange`.
//!
//! # Traps
//!
//! * It takes an **inventory index**, not a param id, valid only after the item is granted.
//! * Equipping an item into the slot it **already occupies toggles it off**, so every equip is
//!   preceded by `GetSlotIndexByItemIndex` and skipped when the item is already there.
//! * An item id cannot name one copy. An ash of war lives on the gaitem instance, so four
//!   Miséricordes differing only by ash share item id `0x000FB9C8`.
//!   `EquipInventoryData::GetItemInventoryIdx` (`0x14024c560`) is `GetItemIndex` by id, and
//!   `InventoryItemsData::InsertItemIntoLookupMap` keeps the lowest index for a repeated id, so it
//!   returns the same copy for all four. The grant therefore hands each minted armament's
//!   `GaItemHandle` forward and the equip resolves the index through
//!   `GET_ITEM_INDEX_BY_GAITEM_HANDLE_RVA`; the id lookup remains only as a fall back, recorded in
//!   [`EquipOutcome::by_item_id`].

use er_build_import_core::equip::{
    CHR_ASM_SLOT_QUICK_BASE, EquipLedger, EquipRef, PlannedPosition, PlannedVacancy, PositionKind,
    PositionResult,
};
use er_build_import_core::plan::ArmamentSkill;

/// `EquipItemToChrAsmSlot(ChrAsmSlot slot, MenuGaitem *item)`.
const EQUIP_ITEM_TO_CHR_ASM_SLOT_RVA: usize = 0x788f60;
/// `UnequipItem(ChrAsmSlot slot, bool removeItem)` -- the engine's own "take this off", the path
/// `EquipItemToChrAsmSlot` takes for a gaitem whose `itemId` is `-1`.
///
/// `IsSlotLessThen40_` splits it: quickbar, pouch and great-rune slots go through
/// `ConvertChrAsmSlotToQuickItemOrPouchSlot`, everything else through
/// `FUN_140247160(egd, slot, true)`, which restores the slot's own empty (the unarmed fist for a
/// hand, `GetDefaultItemIdForEmptyProtectorSlot` for armour, null for ammunition and talismans).
/// Both branches end in `BroadCastEquipmentChange`.
///
/// `removeItem` is always `false` here: `true` routes through `CS::EquipGameData::RemoveItem` and
/// destroys the item.
///
/// It reads `GLOBAL_CSMenuMan`, `GLOBAL_GameDataMan->mainPlayerGameData` and `GLOBAL_WorldChrMan`
/// itself and takes the `DLPanic` path on a null first or third, so [`vacate_all`] proves the
/// player is in the world first.
const UNEQUIP_ITEM_RVA: usize = 0x78b190;
// Declared once in `er-game-base::rva`, shared with `er-better-refills`.
use er_game_base::rva::{
    GET_EQUIP_INVENTORY_DATA_RVA as GET_EQUIP_INVENTORY_DATA,
    GET_EQUIPPED_GREATRUNE_RVA as GET_EQUIPPED_GREATRUNE,
    GET_ITEM_INVENTORY_IDX_RVA as GET_ITEM_INVENTORY_IDX,
    GET_PARAM_ID_IN_SLOT_RVA as GET_PARAM_ID_IN_SLOT,
    GET_PHYSIC_TEAR_BY_SLOT_RVA as GET_PHYSIC_TEAR_BY_SLOT,
};
/// `CS::EquipGameData::GetSlotIndexByItemIndex(egd, itemIdx) -> ChrAsmSlot`.
const GET_SLOT_INDEX_BY_ITEM_INDEX_RVA: usize = 0x248440;
/// `0x140789dc0(ChrAsmSlot) -> bool` -- the permission gate `EquipItemToChrAsmSlot` consults.
/// Probed only: when it says no, that function silently does nothing.
const EQUIP_PERMISSION_GATE_RVA: usize = 0x789dc0;
/// `CS::EquipInventoryData::GetGaItemHandleByIndex(inv, uint *out, uint itemIdx) -> uint*`.
const GET_GAITEM_HANDLE_BY_INDEX_RVA: usize = 0x24c7b0;
/// `CS::EquipInventoryData::GetItemIndexByGaitemHandle(EquipInventoryData*, uint *gaitemHandle)
/// -> int` -- tells two copies of one armament apart.
///
/// Byte-checked in `eldenring-deobf-1.17.2.bin` (`41 56 48 83 EC 40 48 C7 44 24 20 FE FF FF FF`).
/// Stackable ids fall back to `GetItemIndex`; everything else walks `0..=itemEntriesCount` for the
/// entry whose `InventoryItemEntry::GetGaitemHandle` equals the handle, `-1` when none. The
/// ash-mounting path `FUN_140248670` uses it the same way. The first argument is
/// `&egd->equipInventoryData`, which is what `GetEquipInventoryData` returns.
const GET_ITEM_INDEX_BY_GAITEM_HANDLE_RVA: usize = 0x24c460;
/// `CS::EquipGameData::SetEquipmentEntries(egd, slot, uint *gaitemHandle, int itemIdx,
/// bool force, bool writeEntry, bool isArrowOrBolt)` -- the actual equipment writer.
///
/// `isArrowOrBolt` is inert on this path. The body is:
///
/// ```text
/// if (currentHandle != *gaitemHandle || equipmentItemIdxList[slot] != itemIdx || force) {
///     ...the real write...
/// } else if (isArrowOrBolt && writeEntry) {
///     WriteEquipSlot(&equipmentEntries, slot, GetItemIdByIndex(inv, itemIdx));
/// }
/// ```
///
/// Every call here passes `force = true`, so the flag is never read and `false` is correct for
/// ammunition too.
const SET_EQUIPMENT_ENTRIES_RVA: usize = 0x249160;
/// `FUN_140249a90(egd)` -- the post-write refresh the menu path always calls.
const EQUIP_REFRESH_RVA: usize = 0x249a90;
/// `BroadCastEquipmentChange(PlayerIns*)` -- tells the rest of the engine the loadout moved.
const BROADCAST_EQUIPMENT_CHANGE_RVA: usize = 0x659f90;
/// `FUN_140249a50(egd, index, uint *gaitemHandle, uint itemIdx)` -- the single native entry for
/// the quickbar, the pouch and the great rune. It dispatches internally:
/// `index < 10` -> `EquipItemData::SetQuickSlotItem`, `10..16` -> the pouch writer, `16` ->
/// `SetGreatRune`. So all three of those live behind one call, and the index is exactly
/// `ChrAsmSlot - 0x16`, which is what `ConvertChrAsmSlotToQuickItemOrPouchSlot` computes.
const SET_QUICK_OR_POUCH_OR_RUNE_RVA: usize = 0x249a50;
/// `CS::EquipGameData::GetPhysicTearBySlot(egd, slot) -> int` -- the physick read-back.
/// `EquipGameData::physicTears`, `int[3]` (empty == `-1`), from the getter's own addressing
/// `MOV ECX,dword ptr [RCX + RAX*0x4 + 0x3e4]`. Written directly by [`fill_physick`].
const EQUIP_GAME_DATA_PHYSIC_TEARS: usize = 0x3e4;
/// `CS::EquipGameData::GetItemIdByQuickSlotIndex` -- the quickbar read-back.
/// `CS::EquipGameData::GetItemIdByQuickSlotIndex` -- the quickbar read-back. Taken from
/// `er-game-base` (shared with `er-invasion-warp`) so `scripts/check-rva-alias-drift.py` sees one
/// literal.
const GET_ITEM_ID_BY_QUICK_SLOT_INDEX_RVA: usize =
    er_game_base::rva::GET_ITEM_ID_BY_QUICK_SLOT_INDEX_RVA;
/// `EquipGameData::equipmentEntries`, a `ChrAsmEquipEntries` -- 39 `int`s of category-tagged item
/// ids indexed by `ChrAsmSlot`; `0x16..0x1F` are `quickItem1..10`, `0x20..0x25` `pouch1..6`. The
/// pouch writer `FUN_14024bb20` stores into it (`*(int *)(entries + (index + 0x20) * 4)`), and
/// no named getter covers the pouch. Corroborated by its neighbour: `physicTears` is at
/// `840 + 156 = 996 = 0x3E4`.
const EQUIP_GAME_DATA_EQUIPMENT_ENTRIES: usize = 0x348;

/// `WorldChrMan::mainPlayerIns`.
const WORLD_CHR_MAN_MAIN_PLAYER_INS: usize = 0x1e508;

/// The bare param row inside a category-tagged item id. `GetParamIdInSlot` masks the category
/// nibble off, so every comparison against it masks the same way.
const ITEM_ROW_MASK: u32 = 0x0FFF_FFFF;

/// `MenuGaitem` is 128 bytes; the equip path reads only two fields.
const MENU_GAITEM_SIZE: usize = 128;
/// `MenuGaitem::itemIdx`.
const MENU_GAITEM_ITEM_IDX: usize = 0x48;
/// `MenuGaitem::itemId`.
const MENU_GAITEM_ITEM_ID: usize = 0x4c;

type EquipFn = unsafe extern "system" fn(i32, *const u8);
type GetInventoryFn = unsafe extern "system" fn(usize) -> usize;
type GetItemIdxFn = unsafe extern "system" fn(usize, *const i32) -> i32;
/// `GetItemIndexByGaitemHandle(EquipInventoryData*, uint *gaitemHandle) -> int`; reads the handle.
type GetItemIdxByHandleFn = unsafe extern "system" fn(usize, *const u32) -> i32;
type GetSlotFn = unsafe extern "system" fn(usize, i32) -> i32;
type GetParamIdInSlotFn = unsafe extern "system" fn(usize, i32) -> i32;
type GateFn = unsafe extern "system" fn(i32) -> u8;
type GetHandleFn = unsafe extern "system" fn(usize, *mut u32, u32) -> *mut u32;
type SetEntriesFn = unsafe extern "system" fn(usize, i32, *const u32, i32, bool, bool, bool);
type RefreshFn = unsafe extern "system" fn(usize);
type BroadcastFn = unsafe extern "system" fn(usize);
type SetQuickFn = unsafe extern "system" fn(usize, u32, *const u32, u32);
/// `UnequipItem(ChrAsmSlot slot, bool removeItem)`. Walks to `EquipGameData` from
/// `GLOBAL_GameDataMan` itself.
type UnequipFn = unsafe extern "system" fn(i32, bool);
/// `CS::EquipGameData::GetItemIdByQuickSlotIndex(egd, int *out, uint index) -> int*`.
type GetQuickIdFn = unsafe extern "system" fn(usize, *mut i32, u32) -> *mut i32;
/// `CS::EquipGameData::GetPhysicTearBySlot(egd, int *out, uint slot) -> int*`. Out-parameter
/// form: the body is `*out = egd->physicTears[slot]`, so a two-argument call stores through the
/// slot index.
type GetTearFn = unsafe extern "system" fn(usize, *mut i32, u32) -> *mut i32;
/// `CS::EquipItemData::GetEquippedGreatrune(EquipItemData*, int *out, int slot)`; the third
/// argument is required, see [`equipped_great_rune`].
type GreatRuneFn = unsafe extern "system" fn(usize, *mut i32, i32) -> *mut i32;

/// Which minted armament instance belongs in which `ChrAsmSlot`.
///
/// The grant produces one [`ArmamentOutcome`](crate::grant::ArmamentOutcome) per armament in plan
/// order; the equip walks `ChrAsmSlot` order. So the join is on (item id, ash), the pair that
/// identifies an armament to a player: two copies agreeing on both are interchangeable. An entry
/// is consumed once claimed, so two positions wanting the same pair get different copies.
///
/// The ash side comes from [`er_build_import_core::plan::equipped_armament_skills`], decoded by
/// [`crate::grant::gem_row_of`].
pub struct WornInstances {
    /// Every armament the grant minted a usable handle for.
    minted: Vec<Minted>,
    /// `ChrAsmSlot` -> the gem row wanted there. An absent slot is not an armament position,
    /// which differs from an armament with no ash.
    wanted: std::collections::BTreeMap<i32, Option<u32>>,
}

/// One minted armament, and whether a position has already claimed it.
struct Minted {
    /// Category-tagged armament id, affinity included.
    item_id: u32,
    /// `EquipParamGem` row the plan asked to mount, or `None` for "no ash".
    gem: Option<u32>,
    /// The `GaItemHandle` the mint produced. Never zero: unusable ones are not kept.
    handle: u32,
    /// Claimed by a position already, so no second position may take it.
    taken: bool,
}

/// How a position's inventory index is going to be found.
enum Resolved {
    /// The handle of the exact instance minted for this position.
    Handle(u32),
    /// No handle; fall back to the ambiguous item-id lookup, for this stated reason.
    ById(&'static str),
}

impl WornInstances {
    /// Build the join from what the grant minted and what each armament slot should wear.
    ///
    /// `wants` may name one slot more than once (several payload rows claiming one position); the
    /// last wins here, while `equip::settle` breaks the tie by `order`. On such a
    /// self-contradicting payload (reported `CONTESTED`) the lookup finds no minted copy with the
    /// ash and degrades to `Resolved::ById` with a reason, never to a wrong handle.
    pub fn new(armaments: &[crate::grant::ArmamentOutcome], wants: &[ArmamentSkill]) -> Self {
        Self {
            minted: armaments
                .iter()
                .filter(|arm| arm.handle != 0)
                .map(|arm| Minted {
                    item_id: arm.item_id,
                    gem: arm.wanted_gem,
                    handle: arm.handle,
                    taken: false,
                })
                .collect(),
            wanted: wants
                .iter()
                .map(|want| (want.slot, crate::grant::gem_row_of(want.weapon_skill)))
                .collect(),
        }
    }

    /// How many minted armaments are available to be claimed.
    pub fn available(&self) -> usize {
        self.minted.len()
    }

    /// Claim the instance that belongs in `slot`, or say why there is none.
    fn claim(&mut self, slot: i32, item_id: u32) -> Resolved {
        let Some(gem) = self.wanted.get(&slot).copied() else {
            return Resolved::ById(
                "this position is not an armament, so the grant minted no instance for it",
            );
        };
        // Matched without the upgrade level (the last two digits): the grant mints at the
        // build's level (`60500125`) while the equip plan names the armament (`60500100`).
        let identity = armament_identity(item_id);
        let Some(found) = self
            .minted
            .iter_mut()
            .find(|arm| !arm.taken && armament_identity(arm.item_id) == identity && arm.gem == gem)
        else {
            return Resolved::ById(
                "no unclaimed minted armament matches this position's item id and ash",
            );
        };
        found.taken = true;
        Resolved::Handle(found.handle)
    }

    /// The levelled item id the grant actually minted for `slot`, if it minted one.
    ///
    /// The fall-back id lookup needs it: the plan's id is unlevelled and names nothing in the
    /// inventory.
    pub fn minted_id_for(&self, slot: i32, item_id: u32) -> Option<u32> {
        let gem = self.wanted.get(&slot).copied()?;
        let identity = armament_identity(item_id);
        self.minted
            .iter()
            .find(|arm| armament_identity(arm.item_id) == identity && arm.gem == gem)
            .map(|arm| arm.item_id)
    }
}

/// An armament's identity without its upgrade level: base row plus affinity.
///
/// The game normalises the same way: `EquipParamWeapon::GetEntry` looks up `(paramId / 100) * 100`.
fn armament_identity(item_id: u32) -> u32 {
    item_id / 100 * 100
}

/// What the equip pass observed while filling the plan.
///
/// Holds evidence, never a score: the score lives in the caller's [`EquipLedger`], so a position
/// the pass never visits stays in the denominator.
#[derive(Debug, Default)]
pub struct EquipOutcome {
    /// What the menu path's permission gate said, for the first few slots.
    pub gate: Vec<(i32, u8)>,
    /// Every quick/pouch/rune dispatch, as `(slot, wanted item id, inventory index, read back)`.
    /// The last element is the read-back, so a line of this trace is self-adjudicating.
    pub dispatch: Vec<(i32, u32, i32, i32)>,
    /// Item ids the inventory could not locate, i.e. the grant did not land.
    pub not_in_inventory: Vec<u32>,
    /// `(slot, the id wanted, what the position holds)` for a quick/pouch/rune position whose
    /// item no row of could be found in the inventory. When the held row is one the build's name
    /// resolves to, the position is recorded as correct instead.
    pub position_holds_instead: Vec<(i32, u32, i32)>,
    /// Positions whose inventory index came from the exact instance the grant minted.
    pub by_handle: usize,
    /// `(kind, slot, item id, why)` for every position that fell back to the item-id lookup.
    ///
    /// Kept in full with its kind: a talisman or consumable has no per-instance identity, but an
    /// armament falling back may have equipped an arbitrary twin.
    pub by_item_id: Vec<(PositionKind, i32, u32, &'static str)>,
    /// `(kind, slot, the id the build named, the id the inventory actually held)` for every
    /// position found under one of [`EquipRef::also_known_as`] -- an upgraded variant, which is a
    /// different row of the same item.
    pub by_upgrade_variant: Vec<(PositionKind, i32, u32, u32)>,
    /// `(slot, expected, actual)` for armament positions holding the right armament at a
    /// different upgrade level. Counted as filled (the level is the grant's job, on its own
    /// `ARMAMENT` line), kept here so the difference stays visible.
    pub level_differences: Vec<(i32, i32, i32)>,
    /// `(slot, item id, inventory index, the slot that already claimed it)` for every position
    /// whose inventory index an earlier position in the same pass already took.
    ///
    /// Equipping one entry twice strips the first slot: `EquipItemToChrAsmSlot` (`0x140788f60`)
    /// calls `FUN_140247160(egd, oldSlot, true)` before writing the new slot, and the earlier
    /// position's read-back has already run.
    pub index_collisions: Vec<(i32, u32, i32, i32)>,
    /// `(slot, expected, actual)` for the first few positions that read back wrong.
    pub mismatches: Vec<(i32, i32, i32)>,
    /// `(slot, expected, actual)` for positions that passed their own read-back and were wrong
    /// again by the end of the pass, i.e. taken back off by something later. A position already
    /// wrong at its own read-back is not evidence of a stripper and is not listed here.
    pub stripped_after_verifying: Vec<(i32, i32, i32)>,
    /// The equip game data pointer was unusable, so nothing at all was attempted.
    pub no_inventory: bool,
    /// Game functions refused on the running build (only 2.7.2.0 is measured), so the positions
    /// that needed them were not attempted. Names, so each can be re-measured. Empty normally.
    pub unresolved_natives: Vec<&'static str>,
}

/// The game functions [`equip_all`] calls, resolved for the build that is actually running.
struct EquipNatives {
    equip: EquipFn,
    get_inventory: GetInventoryFn,
    get_item_idx: GetItemIdxFn,
    get_item_idx_by_handle: GetItemIdxByHandleFn,
    get_slot: GetSlotFn,
    param_in_slot: GetParamIdInSlotFn,
    get_handle: GetHandleFn,
    set_entries: SetEntriesFn,
    refresh: RefreshFn,
    broadcast: BroadcastFn,
    /// The menu path's permission gate. Probe only: its answer picks between two write paths
    /// that are both available. `None` reads as "not permitted", the branch that writes through
    /// the engine's own setters and needs no gate.
    gate: Option<GateFn>,
    /// The quick/pouch/rune family: the dispatcher that writes those positions and the getter
    /// that reads them back. One `Option` for the pair, so no write happens without a read-back;
    /// `None` means those positions are not attempted.
    quick: Option<QuickNatives>,
    /// The engine's own unequip, used by [`vacate_all`]. Optional: without it every vacancy is
    /// reported as not attempted and the rest of the equip still works.
    unequip: Option<SlotClearer>,
}

/// The engine's own "take this off", resolved once. Used by [`vacate_all`] and by the reorder
/// pass, which clears the slot between a worn item and the storage box.
#[derive(Clone, Copy)]
pub struct SlotClearer {
    unequip: UnequipFn,
}

impl SlotClearer {
    /// Resolve `UnequipItem` for the running build, or `None`.
    pub fn open(module_base: usize) -> Option<Self> {
        let address = crate::native::resolve(module_base, UNEQUIP_ITEM_RVA, "UnequipItem")?;
        // Safety: resolved for the running build on the line above.
        Some(Self {
            unequip: unsafe { core::mem::transmute::<usize, UnequipFn>(address) },
        })
    }

    /// Take whatever is in `slot` off, leaving it in the inventory.
    ///
    /// # Safety
    ///
    /// Game thread, and the player must be in the world: `UnequipItem` reads `GLOBAL_CSMenuMan`
    /// and `GLOBAL_WorldChrMan` for itself and takes the `DLPanic` path on either being null.
    pub unsafe fn clear(&self, slot: i32) {
        // Safety: delegated to the caller's contract; `false` keeps the item in the inventory.
        unsafe { (self.unequip)(slot, false) };
    }
}

/// The quick/pouch/rune writer and its read-back, resolved together. See [`EquipNatives::quick`].
#[derive(Clone, Copy)]
struct QuickNatives {
    set_quick: SetQuickFn,
    get_quick_id: GetQuickIdFn,
    /// The great rune is not in the quickbar array -- index 16 writes `equipItemData+0x88` -- so
    /// its read-back is a third function.
    get_great_rune: GreatRuneFn,
}

impl EquipNatives {
    /// Resolve every function the equip pass calls, or say which ones have no mapping.
    ///
    /// The required ten are the ones both write paths need; `Err` names every missing one.
    fn resolve(module_base: usize) -> Result<Self, Vec<&'static str>> {
        let [
            equip,
            get_inventory,
            get_item_idx,
            get_item_idx_by_handle,
            get_slot,
            param_in_slot,
            get_handle,
            set_entries,
            refresh,
            broadcast,
        ] = crate::native::resolve_all(
            module_base,
            [
                (EQUIP_ITEM_TO_CHR_ASM_SLOT_RVA, "EquipItemToChrAsmSlot"),
                (
                    GET_EQUIP_INVENTORY_DATA,
                    "CS::EquipGameData::GetEquipInventoryData",
                ),
                (
                    GET_ITEM_INVENTORY_IDX,
                    "CS::EquipInventoryData::GetItemInventoryIdx",
                ),
                (
                    GET_ITEM_INDEX_BY_GAITEM_HANDLE_RVA,
                    "CS::EquipInventoryData::GetItemIndexByGaitemHandle",
                ),
                (
                    GET_SLOT_INDEX_BY_ITEM_INDEX_RVA,
                    "CS::EquipGameData::GetSlotIndexByItemIndex",
                ),
                (GET_PARAM_ID_IN_SLOT, "CS::EquipGameData::GetParamIdInSlot"),
                (
                    GET_GAITEM_HANDLE_BY_INDEX_RVA,
                    "CS::EquipInventoryData::GetGaItemHandleByIndex",
                ),
                (
                    SET_EQUIPMENT_ENTRIES_RVA,
                    "CS::EquipGameData::SetEquipmentEntries",
                ),
                (
                    EQUIP_REFRESH_RVA,
                    "EquipGameData equip refresh (FUN_140249a90)",
                ),
                (BROADCAST_EQUIPMENT_CHANGE_RVA, "BroadCastEquipmentChange"),
            ],
        )?;
        let quick = match crate::native::resolve_all(
            module_base,
            [
                (
                    SET_QUICK_OR_POUCH_OR_RUNE_RVA,
                    "quick/pouch/rune dispatcher (FUN_140249a50)",
                ),
                (
                    GET_ITEM_ID_BY_QUICK_SLOT_INDEX_RVA,
                    "CS::EquipGameData::GetItemIdByQuickSlotIndex",
                ),
                (
                    GET_EQUIPPED_GREATRUNE,
                    "CS::EquipItemData::GetEquippedGreatrune",
                ),
            ],
        ) {
            // Safety: all three addresses were resolved for the running build immediately above.
            Ok([set_quick, get_quick_id, get_great_rune]) => Some(unsafe {
                QuickNatives {
                    set_quick: core::mem::transmute::<usize, SetQuickFn>(set_quick),
                    get_quick_id: core::mem::transmute::<usize, GetQuickIdFn>(get_quick_id),
                    get_great_rune: core::mem::transmute::<usize, GreatRuneFn>(get_great_rune),
                }
            }),
            Err(_) => None,
        };
        // Asked separately: its `false` answer and its absence lead to the same write path.
        let gate = crate::native::resolve(
            module_base,
            EQUIP_PERMISSION_GATE_RVA,
            "equip permission gate (0x140789dc0)",
        )
        // Safety: resolved for the running build immediately above.
        .map(|address| unsafe { core::mem::transmute::<usize, GateFn>(address) });
        // Separately again: only `vacate_all` needs it, so its absence must not stop the equip.
        let unequip = SlotClearer::open(module_base);
        // Safety: every address below was resolved for the running build by `resolve_all`.
        Ok(unsafe {
            Self {
                equip: core::mem::transmute::<usize, EquipFn>(equip),
                get_inventory: core::mem::transmute::<usize, GetInventoryFn>(get_inventory),
                get_item_idx: core::mem::transmute::<usize, GetItemIdxFn>(get_item_idx),
                get_item_idx_by_handle: core::mem::transmute::<usize, GetItemIdxByHandleFn>(
                    get_item_idx_by_handle,
                ),
                get_slot: core::mem::transmute::<usize, GetSlotFn>(get_slot),
                param_in_slot: core::mem::transmute::<usize, GetParamIdInSlotFn>(param_in_slot),
                get_handle: core::mem::transmute::<usize, GetHandleFn>(get_handle),
                set_entries: core::mem::transmute::<usize, SetEntriesFn>(set_entries),
                refresh: core::mem::transmute::<usize, RefreshFn>(refresh),
                broadcast: core::mem::transmute::<usize, BroadcastFn>(broadcast),
                gate,
                quick,
                unequip,
            }
        })
    }
}

/// Read what a quick/pouch/rune position currently holds. `-1` means empty.
///
/// Returns the category-tagged item id these positions store, so compare against
/// [`EquipRef::item_id`], never `param_id`.
///
/// # Safety
///
/// Game thread, `egd` live, `index` in `0..=16`.
unsafe fn read_quick_position(
    quick: QuickNatives,
    egd: usize,
    kind: PositionKind,
    index: u32,
) -> i32 {
    match kind {
        // The native getter, which covers exactly the ten quickbar positions.
        PositionKind::Quickbar => {
            let mut out = -1i32;
            // Safety: out-parameter getter, resolved for the running build; `out` outlives it.
            unsafe { (quick.get_quick_id)(egd, &raw mut out, index) };
            out
        }
        // No named getter reaches the pouch, so read the array the pouch writer stores into.
        PositionKind::Pouch => {
            let entry = egd
                + EQUIP_GAME_DATA_EQUIPMENT_ENTRIES
                + (CHR_ASM_SLOT_QUICK_BASE as usize + index as usize) * 4;
            // Safety: one int inside a fixed-size array of a live struct, at a verified offset.
            unsafe { *(entry as *const i32) }
        }
        // The rune is not in that array at all: the dispatcher's `index == 16` branch writes
        // `equipItemData + 0x88`, which is what GetEquippedGreatrune reads.
        PositionKind::GreatRune => {
            let mut out = -1i32;
            // Safety: the three-argument out-parameter form, resolved for the running build;
            // `out` outlives the call.
            unsafe { (quick.get_great_rune)(egd, &raw mut out, 0) };
            out
        }
        // Every other kind is a ChrAsm equipment entry, answered by GetParamIdInSlot instead.
        _ => -1,
    }
}

/// What a hand reads back as once it holds nothing: the Unarmed fist.
///
/// `GetDefaultUnarmedParamId` (`0x140248270`) is the leaf
/// `mov dword ptr [rcx], 0x1adb0 ; mov rax, rcx ; ret`, so the value is a constant, taken from the
/// core crate's tagged id.
const UNARMED_PARAM_ID: i32 = (er_build_import_core::sweep::UNARMED_ITEM_ID
    & er_build_import_core::sweep::ITEM_ID_ROW_MASK) as i32;

/// What each armour slot reads back as once it holds nothing, in `ChrAsmSlot` order from
/// [`CHR_ASM_SLOT_PROTECTOR_HEAD`]: head, chest, arms, legs.
///
/// `GetDefaultItemIdForEmptyProtectorSlot` (`0x140d4a620`) is a four-way constant switch over the
/// core crate's tagged ids; `GetParamIdInSlot` answers with the param row, so the category nibble
/// comes off: `10000`, `10100`, `10200`, `10300`.
const EMPTY_PROTECTOR_PARAM_IDS: [i32; 4] = {
    let tagged = er_build_import_core::sweep::EMPTY_PROTECTOR_ITEM_IDS;
    let mask = er_build_import_core::sweep::ITEM_ID_ROW_MASK;
    [
        (tagged[0] & mask) as i32,
        (tagged[1] & mask) as i32,
        (tagged[2] & mask) as i32,
        (tagged[3] & mask) as i32,
    ]
};

/// The value a vacated position of this kind reads back as.
///
/// A bare hand reads back as the Unarmed fist and a bare armour slot as its empty-piece row, not
/// `-1`.
fn empty_value(kind: PositionKind, index: usize) -> i32 {
    match kind {
        PositionKind::Armament => UNARMED_PARAM_ID,
        PositionKind::Protector => EMPTY_PROTECTOR_PARAM_IDS
            .get(index)
            .copied()
            // Not a body part the game has; `-1` reads as empty.
            .unwrap_or(-1),
        _ => -1,
    }
}

/// What one vacate pass did, measured by reading each position back rather than by counting calls.
#[derive(Debug, Default)]
pub struct VacateOutcome {
    /// Positions the plan asked to be empty.
    pub attempted: usize,
    /// Positions that held something and hold nothing now, proved by reading them back.
    pub cleared: usize,
    /// Positions that were already empty, so nothing was called for them.
    pub already_empty: usize,
    /// `(kind, slot, the id still there)` for a position the clear did not empty.
    pub still_occupied: Vec<(PositionKind, i32, i32)>,
    /// `(kind, slot)` for a position that could not be read, so its clear is unproven.
    ///
    /// A quickbar or pouch vacancy on a build whose quick natives have no mapping lands here.
    pub unproven: Vec<(PositionKind, i32)>,
    /// Why nothing at all was attempted, when that is the answer.
    pub unavailable: Option<&'static str>,
}

impl VacateOutcome {
    /// One line for the import log.
    pub fn summary(&self) -> String {
        match self.unavailable {
            Some(why) => format!(
                "VACATE: {} position(s) the build leaves empty were not cleared -- {why}",
                self.attempted
            ),
            None => format!(
                "VACATE: {}/{} position(s) the build leaves empty are empty ({} were already,                  {} still hold something, {} could not be read back)",
                self.cleared + self.already_empty,
                self.attempted,
                self.already_empty,
                self.still_occupied.len(),
                self.unproven.len()
            ),
        }
    }
}

/// Take off everything the build does not ask the character to wear.
///
/// Equipping writes the positions the build fills and says nothing about the ones it leaves
/// empty, so importing build B over build A would leave the union of both. The denominator is
/// [`er_build_import_core::equip::EquipPlan::vacancies`] and the numerator a read-back of each.
/// `removeItem` is `false`, so vacated items stay in the inventory.
///
/// # Ordering
///
/// Run it before the equip pass: clearing a slot the equip is about to fill would undo the
/// equip, and a vacated slot's entry is no longer named by
/// `EquipGameData.equipmentItemIdxList`, which is what lets
/// [`crate::storage::Storage::deposit`] move it for the reorder pass.
///
/// # Safety
///
/// Game thread, character in the world (`UnequipItem` reads `GLOBAL_WorldChrMan->mainPlayerIns`
/// and `GLOBAL_CSMenuMan` and takes the non-returning `DLPanic` path on a null one), `egd` a live
/// `EquipGameData*`.
pub unsafe fn vacate_all(
    module_base: usize,
    egd: usize,
    vacancies: &[PlannedVacancy],
) -> VacateOutcome {
    let mut outcome = VacateOutcome {
        attempted: vacancies.len(),
        ..VacateOutcome::default()
    };
    if vacancies.is_empty() {
        return outcome;
    }

    let natives = match EquipNatives::resolve(module_base) {
        Ok(natives) => natives,
        Err(_) => {
            outcome.unavailable = Some("the equip natives are refused on the running build");
            return outcome;
        }
    };
    let Some(unequip) = natives.unequip else {
        outcome.unavailable = Some("`UnequipItem` is refused on the running build");
        return outcome;
    };

    // Checked here, not trusted from the caller: `UnequipItem` takes the non-returning `DLPanic`
    // path when either singleton is null. `storage::Storage::open` opens with the same pair.
    // Safety: game thread; the helper is fault-checked and answers false at the title screen.
    if !unsafe { crate::grant::player_present() } {
        outcome.unavailable =
            Some("the player is not in the world, and `UnequipItem` dereferences `mainPlayerIns`");
        return outcome;
    }
    // Safety: a fault-checked read of one pointer-sized slot in the loaded image.
    if er_game_base::mem::read_global_ptr(
        module_base,
        er_game_base::rva::CS_MENU_MAN_GLOBAL_RVA,
        "CS_MENU_MAN_GLOBAL_RVA",
    ) == 0
    {
        outcome.unavailable =
            Some("`CSMenuMan` is null, and `UnequipItem` takes the DLPanic path on that");
        return outcome;
    }

    for vacancy in vacancies {
        let empty = empty_value(vacancy.kind, vacancy.index);
        // Safety: game thread, `egd` live, and the index is the plan's own position number.
        let Some(before) = (unsafe { read_position(&natives, egd, vacancy.kind, vacancy.slot) })
        else {
            outcome.unproven.push((vacancy.kind, vacancy.slot));
            continue;
        };
        if before == empty {
            outcome.already_empty += 1;
            continue;
        }
        // Safety: resolved for the running build, called on the game thread with the player in
        // the world; the item returns to the inventory instead of being destroyed.
        unsafe { unequip.clear(vacancy.slot) };
        // Safety: as the read above.
        let Some(after) = (unsafe { read_position(&natives, egd, vacancy.kind, vacancy.slot) })
        else {
            outcome.unproven.push((vacancy.kind, vacancy.slot));
            continue;
        };
        if after == empty {
            outcome.cleared += 1;
        } else {
            outcome
                .still_occupied
                .push((vacancy.kind, vacancy.slot, after));
        }
    }

    outcome
}

/// What a position holds right now, or `None` when nothing on this build can read it.
///
/// The family split matches [`read_quick_position`].
///
/// # Safety
///
/// Game thread, `egd` live, `natives` resolved for the running build.
unsafe fn read_position(
    natives: &EquipNatives,
    egd: usize,
    kind: PositionKind,
    slot: i32,
) -> Option<i32> {
    if kind.is_quick_dispatch() {
        let quick = natives.quick?;
        // `read_quick_position` wants the dispatcher index (quickbar 0..9, pouch 10..15, rune 16),
        // derived from the slot, not `vacancy.index`: for the pouch they differ. Measured
        // 2026-09-10: `pouch (slot 33) holds 1073743574` was quickbar 1 read through kind index 1.
        let index = u32::try_from(slot - CHR_ASM_SLOT_QUICK_BASE).ok()?;
        if index > QUICK_DISPATCH_MAX_INDEX {
            return None;
        }
        // Safety: delegated to the reader that owns the three quick families.
        return Some(unsafe { read_quick_position(quick, egd, kind, index) });
    }
    // Safety: resolved for the running build; a plain two-argument getter over a live struct.
    Some(unsafe { (natives.param_in_slot)(egd, slot) })
}

/// Equip everything the ledger's plan asks for, recording each position's read-back into it.
///
/// Each armament position claims its own minted handle from `instances`, so copies differing
/// only by ash reach the right hands.
///
/// # Safety
///
/// Game thread, character in the world, items already granted.
pub unsafe fn equip_all(
    module_base: usize,
    egd: usize,
    ledger: &mut EquipLedger,
    instances: &mut WornInstances,
) -> EquipOutcome {
    let mut outcome = EquipOutcome::default();
    // `(slot, inventory index)` already equipped this pass; see the collision guard below.
    let mut claimed: Vec<(i32, i32)> = Vec::new();
    // What each position was left holding and whether its own read-back agreed, indexed like
    // `planned`. The final sweep re-compares against it; `None` is a position never reached.
    let mut placements: Vec<Option<Placement>> = vec![None; ledger.planned().len()];
    // Cloned so the ledger stays writable while the pass walks it (at most ~20 entries).
    let planned: Vec<PlannedPosition> = ledger.planned().to_vec();

    // `crate::native::resolve` passes 2.7.2.0 RVAs through and refuses them on any other build.
    // A refusal costs only the equip pass; every planned position is recorded as not attempted.
    let natives = match EquipNatives::resolve(module_base) {
        Ok(natives) => natives,
        Err(missing) => {
            outcome.unresolved_natives = missing;
            for (at, position) in planned.iter().enumerate() {
                if position.kind == PositionKind::Physick {
                    continue;
                }
                ledger.record(
                    at,
                    PositionResult::NotAttempted(
                        "the equip natives are refused on the running build",
                    ),
                );
            }
            return outcome;
        }
    };
    let EquipNatives {
        equip,
        get_inventory,
        get_item_idx,
        get_item_idx_by_handle,
        get_slot,
        param_in_slot,
        get_handle,
        set_entries,
        refresh,
        broadcast,
        gate,
        quick,
        // Clearing positions is `vacate_all`'s job, before this pass.
        unequip: _,
    } = natives;

    // BroadCastEquipmentChange wants the live PlayerIns.
    let main_player = {
        use eldenring::cs::WorldChrMan;
        use fromsoftware_shared::FromStatic;
        match WorldChrMan::instance_ptr() {
            Ok(wcm) if !wcm.is_null() => {
                // Safety: one pointer read at a verified offset in a live singleton.
                unsafe { *((wcm as usize + WORLD_CHR_MAN_MAIN_PLAYER_INS) as *const usize) }
            }
            _ => 0,
        }
    };

    // Safety: engine-owned pointer, read only.
    let inventory = unsafe { get_inventory(egd) };
    if inventory == 0 {
        outcome.no_inventory = true;
        for (at, position) in planned.iter().enumerate() {
            if position.kind == PositionKind::Physick {
                continue;
            }
            outcome.not_in_inventory.push(position.item.item_id);
            ledger.record(
                at,
                PositionResult::NotAttempted("the inventory pointer was null"),
            );
        }
        return outcome;
    }

    for (at, position) in planned.iter().enumerate() {
        // The physick is not a ChrAsmSlot; `fill_physick` writes and records it.
        if position.kind == PositionKind::Physick {
            continue;
        }
        let Some(slot) = position.slot else {
            ledger.record(
                at,
                PositionResult::NotAttempted("the plan gave this position no native slot"),
            );
            continue;
        };

        // For an armament, the levelled id the grant minted, not the plan's unlevelled one.
        let lookup_id = instances
            .minted_id_for(slot, position.item.item_id)
            .unwrap_or(position.item.item_id);
        let id = lookup_id as i32;

        // The minted handle first (see the module header); the id fall back is recorded.
        let mut fell_back_to_id = None;
        let mut item_idx = match instances.claim(slot, position.item.item_id) {
            Resolved::Handle(handle) => {
                // Safety: the handle outlives the call and the inventory pointer is live; the
                // native reads the handle through the pointer and never writes it.
                let found = unsafe { get_item_idx_by_handle(inventory, &raw const handle) };
                if found < 0 {
                    // Minted but not in this inventory: the id lookup is the better remaining
                    // answer, and is recorded.
                    fell_back_to_id =
                        Some("the minted handle names no entry in this inventory any more");
                }
                found
            }
            Resolved::ById(why) => {
                fell_back_to_id = Some(why);
                -1
            }
        };
        if item_idx < 0 {
            // Safety: `id` outlives the call; the inventory pointer is live.
            item_idx = unsafe { get_item_idx(inventory, &raw const id) };
        } else {
            outcome.by_handle += 1;
        }
        if let Some(why) = fell_back_to_id {
            outcome
                .by_item_id
                .push((position.kind, slot, lookup_id, why));
        }

        // An upgraded flask or talisman is a different `EquipParamGoods` row (name suffix
        // ` +N`), so a character who used a Sacred Tear holds none of the build's ids
        // (`NOT-IN-INVENTORY 0x400003E8` / `0x4000041A`, the Crimson and Cerulean flasks). Only
        // reached when the named id is absent.
        let mut placed_id = lookup_id;
        if item_idx < 0 {
            for candidate in &position.item.also_known_as {
                let candidate_id = *candidate as i32;
                // Safety: `candidate_id` outlives the call; the inventory pointer is live.
                let found = unsafe { get_item_idx(inventory, &raw const candidate_id) };
                if found >= 0 {
                    item_idx = found;
                    placed_id = *candidate;
                    outcome
                        .by_upgrade_variant
                        .push((position.kind, slot, lookup_id, placed_id));
                    break;
                }
            }
        }
        let placed = placed_id as i32;

        if item_idx < 0 {
            // Before giving up, ask the position. See `position_holds_instead`.
            let mut holds = None;
            if position.kind.is_quick_dispatch()
                && let Some(quick) = quick
                && let Ok(index) = u32::try_from(slot - CHR_ASM_SLOT_QUICK_BASE)
                && index <= QUICK_DISPATCH_MAX_INDEX
            {
                // Safety: resolved natives, bounded index, live `egd`.
                let actual = unsafe { read_quick_position(quick, egd, position.kind, index) };
                outcome
                    .position_holds_instead
                    .push((slot, lookup_id, actual));
                holds = (actual >= 0).then_some(actual);
            }
            let wanted_row = holds.is_some_and(|actual| {
                actual == placed || position.item.also_known_as.contains(&actual.unsigned_abs())
            });
            if wanted_row {
                let actual = holds.unwrap_or(placed);
                placements[at] = Some(Placement {
                    expected: actual,
                    verified: true,
                });
                ledger.record(at, PositionResult::Already);
            } else {
                outcome.not_in_inventory.push(lookup_id);
                ledger.record(at, PositionResult::NotInInventory);
            }
            continue;
        }

        // Quickbar, pouch and great-rune positions are not ChrAsm equipment entries; the engine
        // routes them to a different writer, a plain assignment rather than a toggle.
        if position.kind.is_quick_dispatch() {
            // Bounded first: the pouch read-back indexes a fixed-size array with it.
            let index = match u32::try_from(slot - CHR_ASM_SLOT_QUICK_BASE) {
                Ok(index) if index <= QUICK_DISPATCH_MAX_INDEX => index,
                _ => {
                    ledger.record(
                        at,
                        PositionResult::NotAttempted(
                            "the slot is outside the quick/pouch/rune dispatcher's range",
                        ),
                    );
                    continue;
                }
            };
            // Write and read-back resolve together or not at all.
            let Some(quick) = quick else {
                ledger.record(
                    at,
                    PositionResult::NotAttempted(
                        "the quick/pouch/rune natives are refused on the running build",
                    ),
                );
                continue;
            };
            let mut handle = [0u32; 2];
            // Safety: engine-owned inventory, validated index, our own handle buffer.
            unsafe { get_handle(inventory, handle.as_mut_ptr(), item_idx as u32) };
            // Safety: the native dispatcher for quick/pouch/rune, resolved for this build.
            unsafe { (quick.set_quick)(egd, index, handle.as_ptr(), item_idx as u32) };
            // The dispatcher fills the slot only. `EquipItemData::selectedQuickSlot` (`+0xa0`) is
            // the position the pouch widget draws and `FUN_140249a90` reconciles it; while it is
            // `-1`, `GetSelectedQuickslotItemIndex` returns `-1` and the widget draws nothing.
            // Measured 2026-09-23 from `/proc/<pid>/mem` (`scripts/er-quickbar-state.py`):
            // after `vacate_all` it was `-1`, and six writes later still `-1`. The reconcile takes
            // `FUN_14024f7e0(eid, -1)` -> `FUN_1402501a0(eid, 9)`, which scans forward from slot 9
            // and wraps onto slot 0. `EquipItemToChrAsmSlot` calls it, then the broadcast, after
            // this same dispatcher.
            //
            // Safety: the post-write reconcile, resolved for this build, on the game thread.
            unsafe { refresh(egd) };
            if main_player != 0 {
                // Safety: a live `PlayerIns`, read once above out of the `WorldChrMan` singleton.
                unsafe { broadcast(main_player) };
            }
            // Safety: same context. The reconcile moves only the selection, never
            // `ChrAsmEquipEntries`, so this reads what the dispatcher wrote.
            let actual = unsafe { read_quick_position(quick, egd, position.kind, index) };
            outcome.dispatch.push((slot, placed_id, item_idx, actual));
            let result = verdict(&mut outcome, position.kind, slot, placed, actual);
            placements[at] = Some(Placement {
                expected: placed,
                verified: result.is_success(),
            });
            ledger.record(at, result);
            continue;
        }

        // One inventory entry, one slot: `EquipItemToChrAsmSlot` unequips an entry from its
        // earlier slot first (`FUN_140247160(egd, oldSlot, true)`), silently stripping a position
        // whose read-back already passed. Refused and recorded as a failure.
        if let Some((held_by, _)) = claimed
            .iter()
            .copied()
            .find(|(_, claimed_idx)| *claimed_idx == item_idx)
        {
            outcome
                .index_collisions
                .push((slot, position.item.item_id, item_idx, held_by));
            ledger.record(
                at,
                PositionResult::NotAttempted(
                    "another position in this pass is already wearing this exact inventory entry; \
                     equipping it here would strip that slot instead of filling this one",
                ),
            );
            continue;
        }
        claimed.push((slot, item_idx));

        // Safety: same context. Asking where the item currently sits.
        let current = unsafe { get_slot(egd, item_idx) };
        if current == slot {
            // Calling the handler here would toggle the item off.
            placements[at] = Some(Placement {
                expected: (placed_id & ITEM_ROW_MASK) as i32,
                verified: true,
            });
            ledger.record(at, PositionResult::Already);
            continue;
        }

        // Asked only to record it; unresolved reads as "not permitted", the setter branch.
        // Safety: a pure predicate over engine singletons, already known non-null here.
        let permitted = match gate {
            Some(gate) => unsafe { gate(slot) },
            None => 0,
        };
        if outcome.gate.len() < GATE_ANSWERS_KEPT {
            outcome.gate.push((slot, permitted));
        }

        if permitted != 0 {
            let mut gaitem = [0u8; MENU_GAITEM_SIZE];
            gaitem[MENU_GAITEM_ITEM_IDX..MENU_GAITEM_ITEM_IDX + 4]
                .copy_from_slice(&item_idx.to_le_bytes());
            gaitem[MENU_GAITEM_ITEM_ID..MENU_GAITEM_ITEM_ID + 4]
                .copy_from_slice(&placed.to_le_bytes());
            // Safety: the handler reads only itemIdx and itemId on this path.
            unsafe { equip(slot, gaitem.as_ptr()) };
        } else {
            // The menu handler refuses outside its own context, so write through the engine
            // setters it uses once its gate passes.
            let mut handle = [0u32; 2];
            // Safety: engine-owned inventory, validated index, our own handle buffer.
            unsafe { get_handle(inventory, handle.as_mut_ptr(), item_idx as u32) };
            // Safety: the flags are the ones the menu path passes.
            unsafe { set_entries(egd, slot, handle.as_ptr(), item_idx, true, true, false) };
            // Safety: the refresh and broadcast the menu path always runs after a write.
            unsafe { refresh(egd) };
            if main_player != 0 {
                unsafe { broadcast(main_player) };
            }
        }

        // The handler returns void and declines silently; the read-back is the only proof. The
        // ChrAsm getter masks the category nibble, so compare bare param ids, against the levelled
        // row that was equipped (`7100010`), not the plan's (`7100000`).
        // Safety: same context; a plain read of the slot's current param id.
        let actual = unsafe { param_in_slot(egd, slot) };
        let expected = (placed_id & ITEM_ROW_MASK) as i32;
        let result = verdict(&mut outcome, position.kind, slot, expected, actual);
        placements[at] = Some(Placement {
            expected,
            verified: result.is_success(),
        });
        ledger.record(at, result);
    }

    // The final sweep. Each read-back above ran before later positions were written; a position
    // stripped by a later equip passes its own check and fails this one. A position already wrong
    // at its own read-back keeps that failure and is not reported as stripped.
    for (at, position) in planned.iter().enumerate() {
        // The same exclusions as the pass: physick, and the quick/pouch/rune dispatcher positions.
        if position.kind == PositionKind::Physick || position.kind.is_quick_dispatch() {
            continue;
        }
        let Some(slot) = position.slot else {
            continue;
        };
        // Never placed: no expectation, and its failure is already recorded.
        let Some(placement) = placements[at] else {
            continue;
        };
        // Safety: same context; a plain read of the slot's current param id.
        let actual = unsafe { param_in_slot(egd, slot) };
        if holds_expected(position.kind, placement.expected, actual) {
            continue;
        }
        if !placement.verified {
            continue;
        }
        if outcome.stripped_after_verifying.len() < MISMATCHES_KEPT {
            outcome
                .stripped_after_verifying
                .push((slot, placement.expected, actual));
        }
        ledger.record(
            at,
            PositionResult::Mismatch {
                expected: placement.expected,
                actual,
            },
        );
    }

    outcome
}

/// The dispatcher's highest index: 0..9 quickbar, 10..15 pouch, 16 great rune. `FUN_140249a50`
/// does nothing past it, and the pouch read-back indexes a fixed-size array.
const QUICK_DISPATCH_MAX_INDEX: u32 = 16;
/// How many gate answers to keep for the log.
const GATE_ANSWERS_KEPT: usize = 8;
/// How many read-back mismatches to keep for the log.
const MISMATCHES_KEPT: usize = 8;

/// What one position was left holding, and whether its own read-back agreed.
#[derive(Clone, Copy)]
struct Placement {
    /// The id the position should read back as: the equipped row, bare for a `ChrAsm` slot and
    /// category-tagged for a quick/pouch/rune one.
    expected: i32,
    /// Whether the read-back taken immediately after the write agreed.
    verified: bool,
}

/// Whether `actual` is the item the pass placed.
///
/// Exact except for an armament, whose upgrade level (last two digits) is not part of which
/// armament it is (`EquipParamWeapon::GetEntry` looks up `(paramId / 100) * 100`). A match only
/// after normalising is recorded in [`EquipOutcome::level_differences`].
fn holds_expected(kind: PositionKind, expected: i32, actual: i32) -> bool {
    if expected == actual {
        return true;
    }
    kind == PositionKind::Armament
        && expected > 0
        && actual > 0
        && armament_identity(expected.unsigned_abs()) == armament_identity(actual.unsigned_abs())
}

/// Turn one read-back into a verdict, recording the failing ones for the log.
fn verdict(
    outcome: &mut EquipOutcome,
    kind: PositionKind,
    slot: i32,
    expected: i32,
    actual: i32,
) -> PositionResult {
    if actual == expected {
        return PositionResult::Verified;
    }
    if holds_expected(kind, expected, actual) {
        if outcome.level_differences.len() < MISMATCHES_KEPT {
            outcome.level_differences.push((slot, expected, actual));
        }
        return PositionResult::Verified;
    }
    if outcome.mismatches.len() < MISMATCHES_KEPT {
        outcome.mismatches.push((slot, expected, actual));
    }
    PositionResult::Mismatch { expected, actual }
}

/// What the final independent read of the character's equipment found.
///
/// Every number is a read-back taken after the whole import, not a count of calls made.
#[derive(Debug, Default)]
pub struct PlacementAudit {
    /// Positions the plan has an opinion about: the ones it fills plus the ones it clears.
    pub examined: usize,
    /// Positions holding exactly what the plan named for them, empty ones included.
    pub correct: usize,
    /// `(kind, slot, expected, actual)` for a position holding something the build did not put
    /// there.
    ///
    /// A leftover in a position the build wanted bare lands here too.
    pub misplaced: Vec<(PositionKind, i32, i32, i32)>,
    /// `(kind, slot)` for a position nothing on this build can read back, so whether it is right
    /// is unknown. Never counted as correct.
    pub unreadable: Vec<(PositionKind, i32)>,
    /// `(slot, mirror id, equipment id)` for an armament whose two readers disagree.
    ///
    /// `ChrAsm.equipmentGaItemHandles` and `EquipGameData`'s equipment entries describe the same
    /// slot and the mirror lags. Measured 2026-09-11: right after the equip the mirror reported all
    /// three armaments wrong while `GetParamIdInSlot` and a portrait record 7 ms later agreed they
    /// were right, so a disagreement is named as itself, not as a wrong weapon.
    pub mirror_disagreements: Vec<(i32, i32, i32)>,
    /// Why nothing was read, when that is the answer.
    pub unavailable: Option<&'static str>,
}

impl PlacementAudit {
    /// One line for the import log.
    pub fn summary(&self) -> String {
        match self.unavailable {
            Some(why) => format!("PLACEMENT: nothing could be read back -- {why}"),
            None => format!(
                "PLACEMENT: {}/{} position(s) hold what the build asks for on a final \
                 independent read; {} hold something the build did not put there, {} could not \
                 be read back{}",
                self.correct,
                self.examined,
                self.misplaced.len(),
                self.unreadable.len(),
                if self.mirror_disagreements.is_empty() {
                    String::new()
                } else {
                    format!(
                        ". {} armament slot(s) read differently through `ChrAsm` than through \
                         the equipment entries, which is the mirror lagging rather than a wrong \
                         weapon",
                        self.mirror_disagreements.len()
                    )
                }
            ),
        }
    }

    /// Whether every position the plan has an opinion about holds what it asked for.
    pub fn reconciles(&self) -> bool {
        self.unavailable.is_none()
            && self.misplaced.is_empty()
            && self.unreadable.is_empty()
            && self.correct == self.examined
    }
}

/// Read every position the plan has an opinion about, and say what it holds.
///
/// The ledger records what each write saw immediately after it, and the vacate pass ran before
/// the equip, so neither was measured last. This is, over both halves, from the plan. A vacancy
/// should hold [`empty_value`]; a filled position the id the equip writes for its kind (bare
/// param id for `ChrAsm`, category-tagged for quick, pouch or rune).
///
/// # Safety
///
/// Game thread, `egd` a live `EquipGameData*`, player in the world.
pub unsafe fn audit_placement(
    module_base: usize,
    egd: usize,
    positions: &[PlannedPosition],
    vacancies: &[PlannedVacancy],
) -> PlacementAudit {
    let mut audit = PlacementAudit {
        examined: positions.len() + vacancies.len(),
        ..PlacementAudit::default()
    };
    let natives = match EquipNatives::resolve(module_base) {
        Ok(natives) => natives,
        Err(_) => {
            audit.unavailable = Some("the equip natives are refused on the running build");
            return audit;
        }
    };

    for position in positions {
        let Some(slot) = position.slot else {
            // The physick is a field, read back by `read_physick` on its own line.
            audit.examined -= 1;
            continue;
        };
        let expected = if position.kind.is_quick_dispatch() {
            position.item.item_id as i32
        } else {
            position.item.param_id as i32
        };
        // Safety: game thread, `egd` live, natives resolved above.
        let Some(actual) = (unsafe { read_position(&natives, egd, position.kind, slot) }) else {
            audit.unreadable.push((position.kind, slot));
            continue;
        };
        if holds_expected(position.kind, expected, actual) {
            audit.correct += 1;
        } else {
            audit
                .misplaced
                .push((position.kind, slot, expected, actual));
        }
        if position.kind == PositionKind::Armament {
            // Safety: game thread, player in the world -- the caller's own precondition.
            let mirror = unsafe { crate::read_character::worn_armament(module_base, slot) };
            if let Some(worn) = mirror
                && let Ok(mirror_id) = i32::try_from(worn.item_id)
                && !holds_expected(position.kind, actual, mirror_id)
            {
                audit.mirror_disagreements.push((slot, mirror_id, actual));
            }
        }
    }

    for vacancy in vacancies {
        let empty = empty_value(vacancy.kind, vacancy.index);
        // Safety: as above.
        let Some(actual) = (unsafe { read_position(&natives, egd, vacancy.kind, vacancy.slot) })
        else {
            audit.unreadable.push((vacancy.kind, vacancy.slot));
            continue;
        };
        if actual == empty {
            audit.correct += 1;
        } else {
            audit
                .misplaced
                .push((vacancy.kind, vacancy.slot, empty, actual));
        }
    }

    audit
}

/// Fill the Flask of Wondrous Physick.
///
/// `EquipGameData::physicTears` is `int[3]` at `+0x3e4` (empty == `-1`), from the getter's
/// addressing `MOV ECX,[RCX + RAX*4 + 0x3e4]`. No native setter was found, so this writes the
/// field. It holds the **category-tagged** id (a game-filled flask reads `0x40001FC1`); a bare
/// param id (`11003` for `0x40002AFB`) shows an error icon, so the read-back compares tagged ids.
///
/// # Safety
///
/// Game thread, `egd` live.
pub unsafe fn fill_physick(
    module_base: usize,
    egd: usize,
    tears: &[Option<EquipRef>],
) -> Option<usize> {
    // The store is a struct field (drift owned by `scripts/detect-struct-field-drift.py`); only
    // the read-back is a game function. An unresolvable getter means the tears are written but
    // unverified, hence `None` rather than `0`, which would read as "held something else".
    let get_tear = crate::native::resolve(
        module_base,
        GET_PHYSIC_TEAR_BY_SLOT,
        "CS::EquipGameData::GetPhysicTearBySlot",
    );
    let mut verified = 0;
    for (index, tear) in tears.iter().enumerate().take(2) {
        let Some(tear) = tear else { continue };
        // The tagged id, not param_id.
        let wanted = tear.item_id as i32;
        // Safety: one int of an int[3] at a verified offset in live save data.
        unsafe { *((egd + EQUIP_GAME_DATA_PHYSIC_TEARS + index * 4) as *mut i32) = wanted };
        let Some(get_tear) = get_tear else { continue };
        // Safety: resolved for the running build immediately above.
        let get_tear: GetTearFn = unsafe { core::mem::transmute(get_tear) };
        let mut got = -1i32;
        // Safety: the native out-parameter getter.
        unsafe { get_tear(egd, &raw mut got, index as u32) };
        if got == wanted {
            verified += 1;
        }
    }
    get_tear.map(|_| verified)
}

/// Read what the flask currently holds, for the log.
///
/// # Safety
///
/// Game thread, `egd` live.
pub unsafe fn read_physick(module_base: usize, egd: usize) -> Option<[i32; 2]> {
    // `None`, not `[-1, -1]`: `-1` means empty in this field.
    let get_tear = crate::native::resolve(
        module_base,
        GET_PHYSIC_TEAR_BY_SLOT,
        "CS::EquipGameData::GetPhysicTearBySlot",
    )?;
    // Safety: resolved for the running build immediately above.
    let get_tear: GetTearFn = unsafe { core::mem::transmute(get_tear) };
    let mut out = [-1i32; 2];
    for (index, slot) in out.iter_mut().enumerate() {
        let mut got = -1i32;
        // Safety: the native out-parameter getter.
        unsafe { get_tear(egd, &raw mut got, index as u32) };
        *slot = got;
    }
    Some(out)
}

/// Read back the equipped great rune. `-1` means none.
///
/// Out-parameter getter: `ADD RCX,0x288 / MOV RBX,RDX / CALL ... / MOV RAX,RBX`, so RDX is the
/// destination and RAX the same pointer returned.
///
/// # Safety
///
/// Game thread, `egd` live.
pub unsafe fn equipped_great_rune(module_base: usize, egd: usize) -> Option<i32> {
    // Three arguments. The wrapper at 0x140247900 never writes R8, so the slot passes straight
    // into `CS::EquipItemData::GetEquippedGreatrune(EquipItemData*, int *out, int slot)`, whose
    // body begins `*out = -1; if (slot == 0 && ...)`; with two arguments R8 is garbage and it
    // always reports -1. `None` for a refusal because `-1` already means "no rune".
    let get = crate::native::resolve(
        module_base,
        GET_EQUIPPED_GREATRUNE,
        "CS::EquipItemData::GetEquippedGreatrune",
    )?;
    // Safety: resolved for the running build; the out slot is ours and outlives the call.
    let get: GreatRuneFn = unsafe { core::mem::transmute(get) };
    let mut out = -1i32;
    // Safety: as above.
    unsafe { get(egd, &raw mut out, 0) };
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two addresses the vacate pass adds, pinned to their 2.7.2.0 values.
    #[test]
    fn the_unequip_rva_matches_the_2720_static_re() {
        assert_eq!(UNEQUIP_ITEM_RVA, 0x78b190);
        assert_eq!(EQUIP_ITEM_TO_CHR_ASM_SLOT_RVA, 0x788f60);
    }

    /// Clearing a slot does not leave it holding nothing, and two of the four families say so.
    ///
    ///
    /// `FUN_140247160` fills a bare hand with the Unarmed fist and a bare armour slot with its
    /// empty-piece row -- ten of the twenty-two `ChrAsm` positions.
    #[test]
    fn a_cleared_hand_holds_the_fist_and_cleared_armour_holds_its_empty_piece() {
        assert_eq!(empty_value(PositionKind::Armament, 0), 0x1adb0);
        assert_eq!(empty_value(PositionKind::Protector, 0), 10000);
        assert_eq!(empty_value(PositionKind::Protector, 1), 10100);
        assert_eq!(empty_value(PositionKind::Protector, 2), 10200);
        assert_eq!(empty_value(PositionKind::Protector, 3), 10300);
    }

    /// Everything else does read back as `-1`.
    #[test]
    fn the_other_families_are_empty_at_minus_one() {
        for kind in [
            PositionKind::Ammo,
            PositionKind::Talisman,
            PositionKind::Quickbar,
            PositionKind::Pouch,
            PositionKind::GreatRune,
        ] {
            assert_eq!(empty_value(kind, 0), -1, "{kind:?}");
        }
    }

    /// A body part the game does not have cannot be wearing anything.
    #[test]
    fn a_protector_index_past_the_four_body_parts_is_empty_at_minus_one() {
        assert_eq!(empty_value(PositionKind::Protector, 4), -1);
    }

    /// The empty-protector ids the engine returns are category-tagged; `GetParamIdInSlot` is not.
    #[test]
    fn the_empty_protector_rows_are_the_engines_ids_with_the_category_dropped() {
        const TAGGED: [i32; 4] = [0x10002710, 0x10002774, 0x100027d8, 0x1000283c];
        for (tagged, row) in TAGGED.into_iter().zip(EMPTY_PROTECTOR_PARAM_IDS) {
            assert_eq!(tagged & 0x0fff_ffff, row);
        }
    }
}
