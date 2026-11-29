//! Moving items between the player's pockets and their storage box, through the game's own calls.
//!
//! # Why the importer needs the box
//!
//! * A grant reconciles to a target by measuring what is held, and an item in the box counts as
//!   held: it is pulled from the box rather than minted a second time.
//! * The box has no pot cap. A consumable with `EquipParamGoods.potGroupId >= 0` is carried only
//!   up to the Cracked Pots in its group ([`crate::catalog::PotGroups`]).
//!   `EquipInventoryData::EquipInventoryData(this, size, keySize, limitedPots,
//!   unlimitedConsumables)` (2.7.2.0 `0x14024bbf0`) has two callers: the `EquipGameData`
//!   constructor at `0x140245485`
//!   passes `unlimitedConsumables = 0`, the `PlayerGameData` constructor at `0x14025d856` passes
//!   `1`, which makes `UpdatePotsStates` return immediately and routes `GetMaxAmountForItem` to
//!   `GetMaxItemCountForUnlimitedConsumables` (`0x140675bc0`, answering
//!   `EquipParamGoods.maxRepositoryNum`). So depositing an unwanted pot lowers the carried
//!   `potItemsCount` of its group without destroying it.
//!
//! # Resolve everything, then act
//!
//! Every native is resolved in [`Storage::open`] before any runs: a transfer that decrements the
//! source and never credits the destination is worse than none.
//!
//! # Save-corruption hazards
//!
//! 1. **`reassignQuickSlot` is directional.** When set, `TransferItemBetweenInventoryDatas` writes
//!    the destination index into the main player's quick-slot table; set while depositing, the
//!    quickbar points at a box index and that persists into the save. It is `false` for
//!    [`Storage::deposit`] and `true` for [`Storage::pull`].
//! 2. **An index is only valid until the next transfer.** The call ends in `AdjustQuantityBy` and
//!    `RemoveItem` once the stack empties, which reindexes the source, so every method re-resolves
//!    `GetItemInventoryIdx` right before its own transfer.
//!
//! An equipped entry is never deposited: `EquipGameData.equipmentItemIdxList` (`+0x8`, `int[22]`)
//! holds inventory indices, so removing a worn entry leaves the slot naming a shifted or freed one.
//! `Storage::is_equipped_index` is the scan `er-better-refills` runs before its own deposit.

use er_game_base::rva::{
    ADJUST_QUANTITY_BY_RVA, CHANGE_AMOUNT_IN_BOX_RVA, CS_MENU_MAN_GLOBAL_RVA,
    EQUIP_GAME_DATA_REMOVE_ITEM_RVA, GAME_DATA_MAN_GLOBAL_RVA, GET_ADD_OR_REMOVE_AMOUNT_RVA,
    GET_INVENTORY_ITEM_ENTRY_BY_INDEX_RVA, GET_ITEM_INVENTORY_IDX_RVA,
    GET_MAIN_PLAYER_STORAGE_BOX_INVENTORY_RVA, GET_QUANTITY_BY_ITEM_ID_RVA,
    INVENTORY_ITEM_ENTRY_SORT_ID_OFFSET, REMOVE_GEM_FROM_WEAPON_RVA,
    TRANSFER_ITEM_BETWEEN_INVENTORY_DATAS_RVA, UPDATE_TROPHY_STATS_RVA,
};

/// `GameDataMan::main_player_game_data`, read raw because before a character is loaded the slot is
/// null.
///
/// `CS::GameDataMan::GetMainPlayerGameData` (2.7.2.0 `0x140ea3190`) is the leaf
/// `mov rax,[rip+GLOBAL_GameDataMan] ; mov rax,[rax+0x8] ; ret`. Unmoved on 1.17:
/// `CS::GameData::GameData(GameDataMan*)` (2.7.2.0 `0x140254650`) aligned 351/351 instructions
/// with 45 `this`-relative offsets and none moved, and `~GameDataMan` (`0x140254d10`) 359/359.
/// Re-measured by `scripts/check-object-field-offsets.py`. Same value as
/// `grant::GAME_DATA_MAN_PLAYER_OFFSET`; used here as a null check, since
/// `GetMainPlayerStorageBoxInventory` dereferences the slot unchecked.
const GAME_DATA_MAN_PLAYER_OFFSET: usize = 0x08;

/// `EquipGameData.equipmentItemIdxList: int[22]` -- inventory indices of the worn loadout, at
/// offset 8 of the 0x4b0-byte 1.16.2 `EquipGameData`. `er-better-refills` uses the same constant.
const EQUIPMENT_ITEM_IDX_LIST_OFFSET: usize = 0x8;
/// `EquipInventoryData.itemEntriesCount` (1.16.2 layout: `itemsData` `+0x8`, this `+0x80`,
/// `nextSortId` `+0x84`). Every function that indexes the inventory bounds-checks against
/// `count + 1`, so the walk is inclusive.
const EQUIP_INVENTORY_ITEM_ENTRIES_COUNT: usize = 0x80;
/// Length of the list above.
const EQUIPMENT_ITEM_IDX_LIST_LEN: usize = 22;
/// `EquipInventoryData.nextSortId`, the counter `InsertItem` stamps an entry from.
const EQUIP_INVENTORY_NEXT_SORT_ID: usize = 0x84;
/// `EquipInventoryData.itemsData.normalItems.capacity`: `itemsData` `+0x8`, `normalItems`
/// `itemsData+0x4`, `InventoryItemList.capacity` at its `+0x0`.
const INVENTORY_NORMAL_ITEMS_CAPACITY_OFFSET: usize = 0xc;
/// `EquipInventoryData.itemsData.normalItemsAccessor.count`, an `int*`: `normalItemsAccessor` at
/// `itemsData+0x38`, `count` at its `+0x8`. Two reads.
const INVENTORY_NORMAL_ITEMS_COUNT_PTR_OFFSET: usize = 0x48;

type GetQuantityFn = unsafe extern "system" fn(usize, *mut i32) -> i32;
type GetItemIdxFn = unsafe extern "system" fn(usize, *mut i32) -> i32;
type ChangeAmountInBoxFn = unsafe extern "system" fn(usize, *mut i32, i32) -> i32;
type TransferFn = unsafe extern "system" fn(i32, usize, usize, i32, bool) -> bool;
type UpdateTrophyStatsFn = unsafe extern "system" fn(usize, *mut i32);
type GetAddOrRemoveAmountFn = unsafe extern "system" fn(usize, *mut u32, i32) -> i32;
type GetStorageInventoryFn = unsafe extern "system" fn() -> usize;
type GetEntryFn = unsafe extern "system" fn(usize, u32) -> usize;
type RemoveItemFn = unsafe extern "system" fn(usize, i32, u32, bool) -> bool;
type AdjustQuantityFn = unsafe extern "system" fn(usize, u32, i32, *mut i32) -> u32;
type RemoveGemFn = unsafe extern "system" fn(usize, *mut u32);
type DropItemFn = unsafe extern "system" fn(usize, *mut ItemDropData, i32, bool);
type FillDropFromGaitemFn = unsafe extern "system" fn(*mut ItemDropData, *mut u32);

/// The request `CS::MapItemManImpl::DropItem` takes: sixteen bytes, four `i32`, no vtable.
///
/// `DropItem` reads it with one `movups`, so this layout is the whole input contract. `-1` in
/// `reinforce` or `gemId` means "nothing known", the filler's starting state; left there, a bare
/// item drops.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemDropData {
    /// Category-tagged item id, carrying an armament's affinity and upgrade level.
    pub item_id: i32,
    /// How many to put on the ground.
    pub quantity: i32,
    /// `GetDurability` off the instance. `-1` for an item that has none.
    pub reinforce: i32,
    /// The mounted Ash of War's own item id, or `-1` when nothing is mounted.
    pub gem_id: i32,
}

impl ItemDropData {
    /// The engine filler's starting state, and what it leaves for an item it cannot look up.
    pub const EMPTY: Self = Self {
        item_id: -1,
        quantity: 0,
        reinforce: -1,
        gem_id: -1,
    };
}

/// The pair a world drop needs: the filler and the drop itself, plus the singleton they act on.
#[derive(Clone, Copy)]
struct DropNatives {
    fill_from_gaitem: FillDropFromGaitemFn,
    drop_item: DropItemFn,
    map_item_man: usize,
}

/// Resolve the drop trio, or `None` when any part has no mapping for the running build.
///
/// All-or-nothing: a drop without the filler puts a bare item on the ground.
///
/// # Safety
///
/// Game thread; the singleton read is fault-checked and answers zero rather than faulting.
unsafe fn drop_natives(module_base: usize) -> Option<DropNatives> {
    let [fill, drop] = crate::native::resolve_all(
        module_base,
        [
            (
                er_game_base::rva::ITEM_DROP_DATA_FROM_GAITEM_RVA,
                "ItemDropData from GaItemHandle (0x14055f6d0)",
            ),
            (
                er_game_base::rva::MAP_ITEM_MAN_DROP_ITEM_RVA,
                "CS::MapItemManImpl::DropItem",
            ),
        ],
    )
    .ok()?;
    // Zero means "no mapping" or "not in the world yet"; either way, do not call.
    // Safety: a fault-checked read of one pointer-sized slot in the loaded image.
    let map_item_man = er_game_base::mem::read_global_ptr(
        module_base,
        er_game_base::rva::GLOBAL_MAP_ITEM_MAN_RVA,
        "GLOBAL_MAP_ITEM_MAN_RVA",
    );
    if map_item_man == 0 {
        return None;
    }
    // Safety: both addresses were resolved for the running build immediately above.
    Some(unsafe {
        DropNatives {
            fill_from_gaitem: core::mem::transmute::<usize, FillDropFromGaitemFn>(fill),
            drop_item: core::mem::transmute::<usize, DropItemFn>(drop),
            map_item_man,
        }
    })
}

/// What one [`Storage::recycle`] did, measured by reading the entry back.
///
/// `deposited` and `retrieved` are carried-quantity differences either side of a transfer; the
/// sort ids are read out of the entry itself.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Recycled {
    /// How many were carried before any of this.
    pub held_before: i32,
    /// How many reached the box.
    pub deposited: i32,
    /// How many came back.
    pub retrieved: i32,
    /// The acquisition order before, when the entry could be read.
    pub sort_id_before: Option<i32>,
    /// The acquisition order after.
    pub sort_id_after: Option<i32>,
    /// Why nothing was moved, when that is the answer. `None` means the round trip was attempted.
    pub declined: Option<&'static str>,
}

impl Recycled {
    /// Whether the game re-acquired the item, proved by a strictly larger acquisition order.
    ///
    /// Not `deposited == retrieved`: after a partial deposit the retrieve merges into the stack
    /// still carried through `AdjustQuantityBy`, which re-stamps nothing.
    pub fn restamped(&self) -> bool {
        matches!(
            (self.sort_id_before, self.sort_id_after),
            (Some(before), Some(after)) if after > before
        )
    }

    /// Whether the player ends up holding as many as they started with.
    ///
    /// The one property a reorder must never break: false means an item was left in the box.
    pub fn count_preserved(&self) -> bool {
        self.declined.is_some() || self.deposited == self.retrieved
    }
}

/// One live row of an inventory, as the entry walk reads it.
///
/// `handle` is the only field naming one copy: armaments differing only by ash share an item id,
/// and the index goes stale at the next reindex.
#[derive(Clone, Copy, Debug)]
pub struct InventoryEntry {
    /// Index at the moment of the walk. Stale as soon as anything is removed.
    pub index: i32,
    /// `InventoryItemEntry.gaItemHandle`, the entry's first field.
    pub handle: u32,
    /// Category-tagged item id, with an armament's affinity and upgrade level included.
    pub item_id: u32,
    /// Stack size; one for anything that does not stack.
    pub quantity: i32,
}

/// The player's two inventories and the calls that move items between them.
///
/// Constructed only by [`Storage::open`].
pub struct Storage {
    /// `EquipGameData*` -- the trophy update and the equipped-index scan both need it.
    egd: usize,
    /// The carried `EquipInventoryData*` (`egd + 0x158`, via `GetEquipInventoryData`).
    carried: usize,
    /// The storage box `EquipInventoryData*` (`PlayerGameData + 0x8d0`).
    box_inventory: usize,
    get_quantity: GetQuantityFn,
    get_item_idx: GetItemIdxFn,
    change_amount_in_box: ChangeAmountInBoxFn,
    transfer: TransferFn,
    update_trophy_stats: UpdateTrophyStatsFn,
    get_add_or_remove_amount: GetAddOrRemoveAmountFn,
    /// Reads the entry itself, so [`Storage::carried_sort_id`] can prove a re-acquisition landed.
    get_entry: GetEntryFn,
    /// The world-drop trio, resolved together and `None` unless all three resolved.
    ///
    /// One `Option` for filler, drop and singleton: the filler carries the upgrade level and Ash
    /// of War onto the ground, and a drop without it puts a bare item there.
    drop: Option<DropNatives>,
    /// The discard pair, resolved together and `None` unless both resolved.
    ///
    /// One `Option` for both: a partial discard decrements and then removes an emptied entry, and
    /// half of that leaves a zero-quantity entry the quickbar may name. The only destructive field,
    /// and the only one allowed to be absent without `Storage` refusing to open.
    discard: Option<DiscardNatives>,
    /// The remove-Ash-of-War action, `None` when it has no mapping for the running build.
    ///
    /// Optional like `discard`; without it an armament is destroyed with its ash, which
    /// [`Storage::strip_ash`] reports.
    remove_gem: Option<RemoveGemFn>,
}

/// The two calls a discard needs. See [`Storage::discard`].
#[derive(Clone, Copy)]
struct DiscardNatives {
    remove_item: RemoveItemFn,
    adjust_quantity: AdjustQuantityFn,
}

/// Resolve the discard pair, or `None` if either half has no mapping for the running build.
///
/// Optional, unlike `Storage::open`'s all-or-nothing group: its absence costs only the ability to
/// destroy an item.
fn discard_natives(module_base: usize) -> Option<DiscardNatives> {
    let [remove_item, adjust_quantity] = crate::native::resolve_all(
        module_base,
        [
            (
                EQUIP_GAME_DATA_REMOVE_ITEM_RVA,
                "CS::EquipGameData::RemoveItem",
            ),
            (
                ADJUST_QUANTITY_BY_RVA,
                "CS::EquipInventoryData::AdjustQuantityBy",
            ),
        ],
    )
    .ok()?;
    // Safety: both addresses were resolved for the running build immediately above.
    Some(unsafe {
        DiscardNatives {
            remove_item: core::mem::transmute::<usize, RemoveItemFn>(remove_item),
            adjust_quantity: core::mem::transmute::<usize, AdjustQuantityFn>(adjust_quantity),
        }
    })
}

impl Storage {
    /// Whether this session can destroy an item at all. See [`Storage::discard`].
    pub fn can_discard(&self) -> bool {
        self.discard.is_some()
    }

    /// Whether this session can put an item on the ground. See [`Storage::drop_to_ground`].
    ///
    /// `false` also when the world is not up: `MapItemManImpl` is null at the title screen and is
    /// freed by `CS::InGameStep::_Common_Finalize` on the way back to it.
    pub fn can_drop(&self) -> bool {
        self.drop.is_some()
    }

    /// Resolve every native and both inventory pointers, or refuse.
    ///
    /// `None` means the storage rungs are inert this session, not that the grant cannot proceed.
    ///
    /// `GetMainPlayerStorageBoxInventory` takes the non-returning FD4Singleton `DLPanic` path when
    /// `GLOBAL_CSMenuMan` is null, and reads
    /// `GLOBAL_GameDataMan->mainPlayerGameData->storageInventory` without checking the middle
    /// pointer. Both are checked here first.
    ///
    /// # Safety
    ///
    /// Game thread, `egd` a live `EquipGameData*`, `carried` the live carried
    /// `EquipInventoryData*`, `module_base` the loaded image base.
    pub unsafe fn open(module_base: usize, egd: usize, carried: usize) -> Option<Self> {
        if egd == 0 || carried == 0 {
            return None;
        }

        // All seven before any runs: a half-finished move has already decremented the source.
        let resolved = crate::native::resolve_all(
            module_base,
            [
                (
                    GET_MAIN_PLAYER_STORAGE_BOX_INVENTORY_RVA,
                    "GetMainPlayerStorageBoxInventory",
                ),
                (GET_QUANTITY_BY_ITEM_ID_RVA, "GetQuantityByItemId"),
                (GET_ITEM_INVENTORY_IDX_RVA, "GetItemInventoryIdx"),
                (
                    CHANGE_AMOUNT_IN_BOX_RVA,
                    "EquipInventoryData::ChangeAmountInBox",
                ),
                (
                    TRANSFER_ITEM_BETWEEN_INVENTORY_DATAS_RVA,
                    "TransferItemBetweenInventoryDatas",
                ),
                (
                    UPDATE_TROPHY_STATS_RVA,
                    "CS::EquipGameData::UpdateTrophyStats",
                ),
                (
                    GET_ADD_OR_REMOVE_AMOUNT_RVA,
                    "EquipInventoryDat::GetAddOrRemoveAmount",
                ),
                (
                    GET_INVENTORY_ITEM_ENTRY_BY_INDEX_RVA,
                    "EquipInventoryData::GetInventoryItemEntryByIndex",
                ),
            ],
        );
        let Ok(
            [
                get_box,
                get_quantity,
                get_item_idx,
                change_amount_in_box,
                transfer,
                update_trophy_stats,
                get_add_or_remove_amount,
                get_entry,
            ],
        ) = resolved
        else {
            return None;
        };

        // Safety: a fault-checked read of one pointer-sized slot in the loaded image. Null is the
        // getter's DLPanic, so it refuses rather than calls.
        let menu_man = er_game_base::mem::read_global_ptr(
            module_base,
            CS_MENU_MAN_GLOBAL_RVA,
            "CS_MENU_MAN_GLOBAL_RVA",
        );
        if menu_man == 0 {
            crate::log_line(
                "[build-import] storage box unavailable: CSMenuMan is null, and \
                 GetMainPlayerStorageBoxInventory DLPanics on that -- not calling it",
            );
            return None;
        }
        let game_data_man = er_game_base::mem::read_global_ptr(
            module_base,
            GAME_DATA_MAN_GLOBAL_RVA,
            "GAME_DATA_MAN_GLOBAL_RVA",
        );
        // Safety: one fault-checked pointer read at a verified offset inside a live singleton.
        let player_game_data = if game_data_man == 0 {
            0
        } else {
            unsafe {
                er_game_base::mem::safe_read_usize(game_data_man + GAME_DATA_MAN_PLAYER_OFFSET)
            }
            .unwrap_or(0)
        };
        if player_game_data == 0 {
            crate::log_line(
                "[build-import] storage box unavailable: no PlayerGameData, which \
                 GetMainPlayerStorageBoxInventory dereferences without checking",
            );
            return None;
        }

        // Safety: resolved for the running build immediately above, and both singletons the
        // function reads have just been proved non-null.
        let get_box: GetStorageInventoryFn = unsafe { core::mem::transmute(get_box) };
        // Safety: game thread, and the call reads only the two globals checked above.
        let box_inventory = unsafe { get_box() };
        if box_inventory == 0 {
            crate::log_line("[build-import] storage box unavailable: the box inventory is null");
            return None;
        }

        Some(Self {
            egd,
            carried,
            box_inventory,
            // Safety: every address below was resolved for the running build immediately above.
            get_quantity: unsafe { core::mem::transmute::<usize, GetQuantityFn>(get_quantity) },
            // Safety: as above.
            get_item_idx: unsafe { core::mem::transmute::<usize, GetItemIdxFn>(get_item_idx) },
            // Safety: as above.
            change_amount_in_box: unsafe {
                core::mem::transmute::<usize, ChangeAmountInBoxFn>(change_amount_in_box)
            },
            // Safety: as above.
            transfer: unsafe { core::mem::transmute::<usize, TransferFn>(transfer) },
            // Safety: as above.
            update_trophy_stats: unsafe {
                core::mem::transmute::<usize, UpdateTrophyStatsFn>(update_trophy_stats)
            },
            // Safety: as above.
            get_add_or_remove_amount: unsafe {
                core::mem::transmute::<usize, GetAddOrRemoveAmountFn>(get_add_or_remove_amount)
            },
            // Safety: as above.
            get_entry: unsafe { core::mem::transmute::<usize, GetEntryFn>(get_entry) },
            discard: discard_natives(module_base),
            // Safety: game thread; the singleton read inside is fault-checked.
            drop: unsafe { drop_natives(module_base) },
            remove_gem: crate::native::resolve(
                module_base,
                REMOVE_GEM_FROM_WEAPON_RVA,
                "remove Ash of War (FUN_140249e60)",
            )
            // Safety: resolved for the running build on the line above.
            .map(|address| unsafe { core::mem::transmute::<usize, RemoveGemFn>(address) }),
        })
    }

    /// How many of `item_id` the carried inventory would actually accept right now.
    ///
    /// A pot cap answers `0` here while every other signal says the add will work.
    /// `EquipInventoryDat::GetAddOrRemoveAmount` is a pure query (`HasSpaceForItem` /
    /// `GetMaxAmountForItem` / `GetMaxQuantityForItemEntry`).
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn carried_headroom(&self, item_id: u32, wanted: i32) -> i32 {
        let mut id = item_id;
        // Safety: engine-owned inventory pointer, read only; the id outlives the call.
        unsafe { (self.get_add_or_remove_amount)(self.carried, &raw mut id, wanted) }
    }

    /// How many of `item_id` the carried inventory holds. Negative answers mean "cannot say".
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn carried_quantity(&self, item_id: u32) -> i32 {
        let mut id = item_id as i32;
        // Safety: engine-owned inventory pointer, read only.
        unsafe { (self.get_quantity)(self.carried, &raw mut id) }.max(0)
    }

    /// How many of `item_id` the storage box holds.
    ///
    /// `GetQuantityByItemId` takes any `EquipInventoryData*`.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn stored_quantity(&self, item_id: u32) -> i32 {
        let mut id = item_id as i32;
        // Safety: engine-owned inventory pointer, read only.
        unsafe { (self.get_quantity)(self.box_inventory, &raw mut id) }.max(0)
    }

    /// Destroy up to `wanted` of `item_id`, and answer with how many really went.
    ///
    /// The only irreversible call here. `grant.rs` checks the preconditions: the item is not one
    /// the build asks for, the box already refused it, and it is a pot-group member blocking the
    /// build's own pot.
    ///
    /// No unequip is needed first: `CS::EquipGameData::RemoveItem` asks `GetSlotIndexByItemIndex`
    /// and unequips, clears the quickbar and pouch references, then removes the entry.
    ///
    /// `RemoveItem`'s third argument is a flag tested against zero (in
    /// `EquipInventoryData::RemoveItem`), so it always destroys the whole entry. A partial discard
    /// is `AdjustQuantityBy(-n)` (clamps at zero, answers the new quantity), and an entry reaching
    /// zero is then removed so no quickbar slot names it.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn discard(&self, item_id: u32, wanted: i32) -> i32 {
        let Some(discard) = self.discard else {
            return 0;
        };
        if wanted <= 0 {
            return 0;
        }
        // Safety: game thread, read only.
        let before = unsafe { self.carried_quantity(item_id) };
        let wanted = wanted.min(before);
        if wanted <= 0 {
            return 0;
        }
        // Re-resolved immediately before the destructive call.
        // Safety: game thread, read only.
        let index = unsafe { self.carried_index(item_id) };
        if index < 0 {
            return 0;
        }

        if wanted >= before {
            // The whole entry, also taken off the character and the quickbar. `true` is the equip
            // refresh the menu's own discard passes.
            // Safety: game thread, `egd` live, index resolved on the line above.
            unsafe { (discard.remove_item)(self.egd, index, 1, true) };
        } else {
            let mut clamped = 0i32;
            // Safety: game thread, engine-owned inventory, index resolved above; the out-parameter
            // is ours and outlives the call.
            let left = unsafe {
                (discard.adjust_quantity)(self.carried, index as u32, -wanted, &raw mut clamped)
            };
            if left == 0 {
                // A zero-quantity entry still exists and the quickbar may name it; remove it
                // through the `EquipGameData` call, as `TransferItemBetweenInventoryDatas` does.
                // Safety: as above; `AdjustQuantityBy` changes a quantity and does not reindex.
                unsafe { (discard.remove_item)(self.egd, index, 1, true) };
            }
        }

        let mut id = item_id as i32;
        // Safety: keeps achievement state in step with the inventory, as every mutation here does.
        unsafe { (self.update_trophy_stats)(self.egd, &raw mut id) };
        // The difference the inventory reports.
        // Safety: game thread, read only.
        (before - unsafe { self.carried_quantity(item_id) }).max(0)
    }

    /// Put up to `quantity` of the entry at `index` on the ground and take it out of the
    /// inventory. Returns how many actually left.
    ///
    /// Unlike [`Storage::discard`] this spawns a world object: the filler reads the gaitem
    /// instance, so an armament keeps its upgrade level and Ash of War.
    ///
    /// # Order: fill, remove, drop
    ///
    /// * **Fill first**: the filler reads the instance through its handle, and `RemoveItem` may
    ///   destroy that instance.
    /// * **Remove second**: the inner drop reaches `SaveRequest_Profile`, so dropping first can
    ///   save the item in both places. The spawn is queued anyway: `DropItem` pushes onto
    ///   `MapItemManImpl.broadcastQueue` and `STEP_MoveMap` drains it on the next world step.
    /// * **Drop last, for exactly what left**: the measured carried difference, so a removal that
    ///   took nothing drops nothing.
    ///
    /// Refuses a handle the filler (`0x14055f6d0`) cannot resolve, which leaves `itemId` at `-1`.
    ///
    /// # Safety
    ///
    /// Game thread, player in the world, `index` a live carried entry.
    pub unsafe fn drop_to_ground(&self, index: i32, quantity: i32) -> i32 {
        let Some(natives) = self.drop else {
            return 0;
        };
        if quantity <= 0 {
            return 0;
        }
        let Ok(slot) = u32::try_from(index) else {
            return 0;
        };
        // Safety: engine-owned inventory and an index it bounds-checks; a freed slot answers null.
        let entry = unsafe { (self.get_entry)(self.carried, slot) };
        if entry == 0 {
            return 0;
        }
        // The gaitem handle is the entry's first field; the level and ash live on the instance.
        // Safety: two fault-checked reads at confirmed offsets in a live 24-byte entry.
        let handle = unsafe { er_game_base::mem::safe_read_i32(entry) };
        let item_id = unsafe { er_game_base::mem::safe_read_i32(entry + 4) };
        let (Some(handle), Some(item_id)) = (handle, item_id) else {
            return 0;
        };
        if handle == 0 || item_id == -1 {
            return 0;
        }

        let mut request = ItemDropData::EMPTY;
        let mut handle = handle as u32;
        // Safety: resolved for the running build; the filler writes only the four fields of the
        // request, and both it and the handle are ours and outlive the call.
        unsafe { (natives.fill_from_gaitem)(&raw mut request, &raw mut handle) };
        if request.item_id == -1 {
            // The filler could not resolve the instance; the entry stays.
            return 0;
        }

        // Out of the pockets, measured either side.
        // Safety: game thread, read only.
        let before = unsafe { self.carried_quantity(item_id as u32) };
        // Safety: delegated -- `discard` re-resolves the index immediately before its own call and
        // refuses when the pair has no mapping for this build.
        unsafe { self.discard(item_id as u32, quantity) };
        // Safety: game thread, read only.
        let after = unsafe { self.carried_quantity(item_id as u32) };
        let removed = (before - after).max(0);
        if removed <= 0 {
            // Nothing left the inventory, so nothing goes on the ground.
            return 0;
        }
        request.quantity = removed;

        // `FALSE, false`, as four of the five vanilla callers pass (`AddOrRemoveItem`, the
        // overflow drop, among them). `isNetworked` only sets a bit on the drop record the local
        // path does not read; network versus local spawn comes from the item's param row.
        // `spawnInRadiusAroundPlayer` false lands every item on one point rather than a 0.8-unit
        // disc.
        // Safety: resolved for the running build, called on the game thread with the player in the
        // world, and `map_item_man` was null-checked when it was resolved.
        unsafe { (natives.drop_item)(natives.map_item_man, &raw mut request, 0, false) };
        removed
    }

    /// Every live entry the carried inventory holds, as `(inventory index, item id, quantity)`.
    ///
    /// The only way to find items the build did not ask for. `GetInventoryItemEntryByIndex`
    /// bounds-checks against `itemEntriesCount` and answers null for a freed slot: `RemoveItem`
    /// puts the index on a free list without decrementing the count, so the range has holes.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn carried_entries(&self) -> Vec<InventoryEntry> {
        // Safety: delegated; `self.carried` is the inventory this `Storage` opened over.
        unsafe { self.entries_of(self.carried) }
    }

    /// The same walk over the storage box.
    ///
    /// Take it once and reuse it: a full box is close to two thousand entries, one call each.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn box_entries(&self) -> Vec<InventoryEntry> {
        // Safety: delegated; `self.box_inventory` was proved non-null in `open`.
        unsafe { self.entries_of(self.box_inventory) }
    }

    /// How many entries the carried inventory holds right now.
    ///
    /// Behind [`Storage::strip_ash`]: a removed ash is inserted as its own entry.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn carried_entry_count(&self) -> i32 {
        // Safety: a fault-checked read of one int in a live inventory.
        unsafe {
            er_game_base::mem::safe_read_i32(self.carried + EQUIP_INVENTORY_ITEM_ENTRIES_COUNT)
        }
        .unwrap_or(0)
    }

    /// `(index, item id, quantity)` for every live entry of one inventory.
    ///
    /// # Safety
    ///
    /// Game thread, `inventory` a live `EquipInventoryData*`.
    unsafe fn entries_of(&self, inventory: usize) -> Vec<InventoryEntry> {
        // Safety: a fault-checked read of one int in a live inventory.
        let count = unsafe {
            er_game_base::mem::safe_read_i32(inventory + EQUIP_INVENTORY_ITEM_ENTRIES_COUNT)
        }
        .unwrap_or(0);
        if count <= 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for index in 0..=count {
            let Ok(slot) = u32::try_from(index) else {
                continue;
            };
            // Safety: engine-owned inventory and an index the callee bounds-checks; a freed slot
            // answers null rather than faulting.
            let entry = unsafe { (self.get_entry)(inventory, slot) };
            if entry == 0 {
                continue;
            }
            // Safety: three fault-checked reads at confirmed offsets in a live 24-byte entry.
            let handle = unsafe { er_game_base::mem::safe_read_i32(entry) };
            let item_id = unsafe { er_game_base::mem::safe_read_i32(entry + 4) };
            let quantity = unsafe { er_game_base::mem::safe_read_i32(entry + 8) };
            if let (Some(handle), Some(item_id), Some(quantity)) = (handle, item_id, quantity)
                && item_id != -1
            {
                out.push(InventoryEntry {
                    index,
                    handle: handle as u32,
                    item_id: item_id as u32,
                    quantity,
                });
            }
        }
        out
    }

    /// The acquisition counter the game will stamp the next inserted entry from.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn next_sort_id(&self) -> Option<i32> {
        // Safety: a fault-checked read of one int in a live inventory.
        unsafe { er_game_base::mem::safe_read_i32(self.carried + EQUIP_INVENTORY_NEXT_SORT_ID) }
    }

    /// Move the counter on, so later acquisitions sort above everything this pass stamped.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn set_next_sort_id(&self, value: i32) -> bool {
        // Safety: a fault-checked store of one int in a live inventory.
        unsafe {
            er_game_base::mem::safe_write_i32(self.carried + EQUIP_INVENTORY_NEXT_SORT_ID, value)
        }
    }

    /// Stamp one carried entry's acquisition order directly.
    ///
    /// `InventoryItemEntry.sortId` is the order key; [`Storage::recycle`] earns a new one through a
    /// box round trip, which needs a free box entry. Measured 2026-09-10 on a box at
    /// `1920 of 1920`: 131 of 137 items declined. Writing the field is what `InsertItem` does minus
    /// the transfers, and no item moves.
    ///
    /// # Safety
    ///
    /// Game thread, `index` a live carried entry.
    pub unsafe fn restamp(&self, index: i32, sort_id: i32) -> bool {
        let Ok(slot) = u32::try_from(index) else {
            return false;
        };
        // Safety: engine-owned inventory and an index it bounds-checks; null means no entry.
        let entry = unsafe { (self.get_entry)(self.carried, slot) };
        if entry == 0 {
            return false;
        }
        // Safety: a fault-checked store at a confirmed offset in a live 24-byte entry.
        unsafe {
            er_game_base::mem::safe_write_i32(entry + INVENTORY_ITEM_ENTRY_SORT_ID_OFFSET, sort_id)
        }
    }

    /// The item id filed at one carried index, or `None` when nothing is there.
    ///
    /// An item id is not stable across [`Storage::strip_ash`]: removing the ash resets the
    /// affinity, which is part of the id. The index survives.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn carried_item_id_at(&self, index: i32) -> Option<u32> {
        let slot = u32::try_from(index).ok()?;
        // Safety: engine-owned inventory and an index it bounds-checks; null means no entry.
        let entry = unsafe { (self.get_entry)(self.carried, slot) };
        if entry == 0 {
            return None;
        }
        // Safety: a fault-checked read at a confirmed offset in a live 24-byte entry.
        let item_id = unsafe { er_game_base::mem::safe_read_i32(entry + 4) }?;
        (item_id != -1).then_some(item_id as u32)
    }

    /// Take the Ash of War off the carried entry at `index`, so destroying it does not destroy the
    /// ash with it.
    ///
    /// The ash comes back out only through the engine's own action, which this calls. Answers
    /// whether it came off, measured; a no-op on a weapon with no ash.
    ///
    /// # Safety
    ///
    /// Game thread, `index` a live carried entry, and the player in the world -- the native reads
    /// `GLOBAL_GameDataMan->gaitemGameData` for itself.
    pub unsafe fn strip_ash(&self, index: i32) -> bool {
        let Some(remove_gem) = self.remove_gem else {
            return false;
        };
        let Ok(slot) = u32::try_from(index) else {
            return false;
        };
        // Safety: engine-owned inventory and an index it bounds-checks; null means no entry.
        let entry = unsafe { (self.get_entry)(self.carried, slot) };
        if entry == 0 {
            return false;
        }
        // `InventoryItemEntry.gaItemHandle` is the first field (`itemId` `+0x4`, `quantity` `+0x8`)
        // Safety: a fault-checked read of one int at the start of a live 24-byte entry.
        let Some(handle) = (unsafe { er_game_base::mem::safe_read_i32(entry) }) else {
            return false;
        };
        let mut handle = handle as u32;
        if handle == 0 {
            return false;
        }
        // Measured by the armament's own id, not the entry count: the gem may merge into an
        // existing stack. `FUN_140249310` resets the affinity during removal, so a Magic armament
        // comes back Standard.
        // Safety: game thread, read only.
        let before_id = unsafe { self.carried_item_id_at(index) };
        // Safety: game thread, read only.
        let before_count = unsafe { self.carried_entry_count() };
        // Safety: game thread, `egd` live, the handle outlives the call; the native returns
        // immediately on a weapon with no gem.
        unsafe { remove_gem(self.egd, &raw mut handle) };
        // Safety: game thread, read only.
        let after_id = unsafe { self.carried_item_id_at(index) };
        // Safety: game thread, read only.
        let after_count = unsafe { self.carried_entry_count() };
        before_id != after_id || after_count > before_count
    }

    /// Take up to `wanted` of `item_id` out of the box. Returns how many actually arrived,
    /// measured from the carried quantity before and after.
    ///
    /// `reassignQuickSlot` is `true`: the item moves into the pockets (the engine skips it when the
    /// destination already holds a stack of the id).
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn pull(&self, item_id: u32, wanted: i32) -> i32 {
        if wanted <= 0 {
            return 0;
        }
        // Safety: game thread; all three are reads.
        let available = unsafe { self.stored_quantity(item_id) };
        let headroom = unsafe { self.carried_headroom(item_id, wanted) };
        let before = unsafe { self.carried_quantity(item_id) };
        let take = wanted.min(available).min(headroom.max(0));
        if take <= 0 {
            return 0;
        }
        let mut id = item_id as i32;
        // Re-resolved here: any transfer since the last lookup may have reindexed the box.
        // Safety: engine-owned inventory pointer, read only.
        let index = unsafe { (self.get_item_idx)(self.box_inventory, &raw mut id) };
        if index < 0 {
            return 0;
        }
        // Safety: game thread, both inventories engine-owned, index resolved on the line above.
        unsafe { (self.transfer)(index, self.box_inventory, self.carried, take, true) };
        // Safety: what the engine's own acquisition path calls once an item has landed.
        unsafe { (self.update_trophy_stats)(self.egd, &raw mut id) };
        // Safety: game thread, read only.
        (unsafe { self.carried_quantity(item_id) } - before).max(0)
    }

    /// Put up to `wanted` of `item_id` into the box. Returns how many actually moved, measured
    /// from the carried quantity before and after.
    ///
    /// * The box is asked first with `ChangeAmountInBox`, a pure query applying the
    ///   `CanDepositItemToStorageBox` gate and `maxRepositoryNum`; its answer is honoured exactly.
    /// * An equipped entry is left alone (see the module header).
    /// * `reassignQuickSlot` is `false`, or the quickbar would name a box index in the save.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn deposit(&self, item_id: u32, wanted: i32) -> i32 {
        if wanted <= 0 {
            return 0;
        }
        // Safety: game thread, read only.
        let before = unsafe { self.carried_quantity(item_id) };
        let wanted = wanted.min(before);
        if wanted <= 0 {
            return 0;
        }
        let mut id = item_id as i32;
        // Safety: pure query -- `ChangeAmountInBox` moves nothing, it only answers.
        let accepted =
            unsafe { (self.change_amount_in_box)(self.box_inventory, &raw mut id, wanted) };
        if accepted <= 0 {
            return 0;
        }
        // Re-resolved immediately before the transfer, as in `pull`.
        // Safety: engine-owned inventory pointer, read only.
        let index = unsafe { (self.get_item_idx)(self.carried, &raw mut id) };
        if index < 0 {
            return 0;
        }
        // Safety: a bounded read of 22 ints inside a live `EquipGameData`.
        if unsafe { self.is_equipped_index(index) } {
            return 0;
        }
        // Safety: game thread, both inventories engine-owned, index resolved two lines above;
        // `false` because the destination is the box.
        unsafe { (self.transfer)(index, self.carried, self.box_inventory, accepted, false) };
        // Safety: keeps achievement state in step, as `er-better-refills` does after its deposit.
        unsafe { (self.update_trophy_stats)(self.egd, &raw mut id) };
        // Safety: game thread, read only.
        (before - unsafe { self.carried_quantity(item_id) }).max(0)
    }

    /// The inventory index of the carried `item_id`, or a negative number when it is not held.
    ///
    /// Ambiguous like `EquipInventoryData::GetItemInventoryIdx`: copies differing only by ash share
    /// an id and `InsertItemIntoLookupMap` keeps the lowest index, so this names a copy.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn carried_index(&self, item_id: u32) -> i32 {
        let mut id = item_id as i32;
        // Safety: engine-owned inventory pointer, read only.
        unsafe { (self.get_item_idx)(self.carried, &raw mut id) }
    }

    /// The acquisition order stamped on the carried `item_id`, or `None` when it is not held.
    ///
    /// The number the menu's `Order of Acquisition` sort reads. `InsertItem` stamps it from
    /// `nextSortId` and increments, so a re-acquired entry has a strictly larger one
    /// ([`Recycled::restamped`]).
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn carried_sort_id(&self, item_id: u32) -> Option<i32> {
        // Safety: game thread, read only.
        let index = unsafe { self.carried_index(item_id) };
        // Safety: delegated; the index came from the inventory on the line above.
        unsafe { self.sort_id_at(index) }
    }

    /// The acquisition order stamped on one inventory entry, by index.
    ///
    /// For a caller that already walked [`Storage::carried_entries`]: the id names the lowest copy
    /// and cannot express an armament's upgrade level.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn sort_id_at(&self, index: i32) -> Option<i32> {
        let index = u32::try_from(index).ok()?;
        // Safety: engine-owned inventory pointer and an index it bounds-checks itself; it answers
        // null rather than faulting when nothing is filed there.
        let entry = unsafe { (self.get_entry)(self.carried, index) };
        if entry == 0 {
            return None;
        }
        // Safety: a fault-checked read of one int at a confirmed offset inside a live entry.
        unsafe { er_game_base::mem::safe_read_i32(entry + INVENTORY_ITEM_ENTRY_SORT_ID_OFFSET) }
    }

    /// Put the whole carried stack of `item_id` in the box and take it straight back out, so the
    /// game re-acquires it and stamps it at the top of the acquisition order.
    ///
    /// Not a direct write of `InventoryItemEntry.sortId`: a real acquisition (`InsertItem`) also
    /// advances `nextSortId`, updates the lookup map, pushes the recent-item index and runs
    /// `SpecialItemUpdate`.
    ///
    /// # Declines, all reported
    ///
    /// * The entry is worn (see the module header).
    /// * `deposited < held_before`: the box was full or `CanDepositItemToStorageBox` refused. The
    ///   remainder stays carried, the retrieve merges into it and nothing re-stamps.
    /// * `distinct_instances`: copies of one armament share an id and every question here is by id,
    ///   so a retrieve can hand back the box's copy, and with several carried copies it cannot say
    ///   which moves. `GetQuantityByItemId` counts entries for a non-stackable (four Misericordes
    ///   answer `4`, each entry holding one), and `TransferItemBetweenInventoryDatas` refuses a
    ///   quantity above the entry's.
    ///
    /// # Safety
    ///
    /// Game thread.
    pub unsafe fn recycle(&self, item_id: u32, distinct_instances: bool) -> Recycled {
        // Safety: game thread, all reads.
        let held_before = unsafe { self.carried_quantity(item_id) };
        let mut out = Recycled {
            held_before,
            // Safety: game thread, read only.
            sort_id_before: unsafe { self.carried_sort_id(item_id) },
            ..Recycled::default()
        };
        if held_before <= 0 {
            out.declined = Some("not carried");
            return out;
        }
        // Safety: game thread, read only.
        let index = unsafe { self.carried_index(item_id) };
        if index < 0 {
            out.declined = Some("no inventory entry");
            return out;
        }
        // Safety: a bounded read of 22 ints inside a live `EquipGameData`.
        if unsafe { self.is_equipped_index(index) } {
            out.declined = Some("worn, and an entry a ChrAsm slot names must not be removed");
            return out;
        }
        // Safety: game thread, read only.
        if distinct_instances {
            if held_before > 1 {
                out.declined = Some(
                    "the character holds more than one copy of this armament, and the item id \
                     cannot name one of them",
                );
                return out;
            }
            // Safety: game thread, read only.
            if unsafe { self.stored_quantity(item_id) } > 0 {
                out.declined = Some(
                    "the box already holds this id, and copies of an armament cannot be told \
                     apart by id",
                );
                return out;
            }
        }

        // Safety: game thread; deposits the whole stack, so the entry is removed and the retrieve
        // is a fresh insert.
        out.deposited = unsafe { self.deposit(item_id, held_before) };
        if out.deposited <= 0 {
            out.declined = Some("the box would not take it");
            return out;
        }
        // Safety: game thread; takes back exactly what went in, never more.
        out.retrieved = unsafe { self.pull(item_id, out.deposited) };
        // Safety: game thread, read only.
        out.sort_id_after = unsafe { self.carried_sort_id(item_id) };
        out
    }

    /// Whether a ChrAsm slot names this inventory index.
    ///
    /// The scan `er-better-refills::is_equipped_item_idx` runs.
    ///
    /// # Safety
    ///
    /// Game thread, `self.egd` a live `EquipGameData*`.
    pub unsafe fn is_equipped_index(&self, index: i32) -> bool {
        // Safety: delegated to the scan that answers the same question with the slot number.
        unsafe { self.equipped_slot_of_index(index) }.is_some()
    }

    /// Whether the storage box has a free entry slot, and the two numbers behind the answer.
    ///
    /// For a non-stackable add, `CS::EquipInventoryDat::GetAddOrRemoveAmount` (1.16.2
    /// `0x14024c630`) answers only `*normalItemsAccessor.count < normalItems.capacity`, so a full
    /// box and a refusing box are the same zero out of `ChangeAmountInBox`. Gear is never a key
    /// item, so the ordinary list is the one read. `None` when a read faults, which is not a full
    /// box.
    ///
    /// # Safety
    ///
    /// Game thread, the box inventory live.
    pub unsafe fn box_free_slots(&self) -> Option<(i32, i32)> {
        // Safety: fault-checked reads inside a live engine object.
        let capacity = unsafe {
            er_game_base::mem::safe_read_i32(
                self.box_inventory + INVENTORY_NORMAL_ITEMS_CAPACITY_OFFSET,
            )
        }?;
        let count_ptr = unsafe {
            er_game_base::mem::safe_read_usize(
                self.box_inventory + INVENTORY_NORMAL_ITEMS_COUNT_PTR_OFFSET,
            )
        }?;
        if count_ptr == 0 {
            return None;
        }
        // Safety: the engine's own count pointer, read only.
        let count = unsafe { er_game_base::mem::safe_read_i32(count_ptr) }?;
        Some((count, capacity))
    }

    /// Which `ChrAsmSlot` names this inventory index, if any.
    ///
    /// A scan rather than `CS::EquipGameData::GetSlotIndexByItemIndex` (`0x140248440`), whose
    /// not-found `None` and `WeaponLeft1` are both zero, so a worn first off-hand
    /// (`armament_slot(3)`) would read as not worn.
    ///
    /// # Safety
    ///
    /// Game thread, `self.egd` a live `EquipGameData*`.
    pub unsafe fn equipped_slot_of_index(&self, index: i32) -> Option<i32> {
        (0..EQUIPMENT_ITEM_IDX_LIST_LEN).find_map(|slot| {
            let addr = self.egd + EQUIPMENT_ITEM_IDX_LIST_OFFSET + slot * size_of::<i32>();
            // Safety: a fault-checked read inside a live object; a failed read is not a match.
            let equipped = unsafe { er_game_base::mem::safe_read_i32(addr) };
            (equipped == Some(index)).then(|| i32::try_from(slot).unwrap_or(-1))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses this module calls, pinned to their 2.7.2.0 values.
    ///
    /// Declared in `er-game-base::rva`, shared with `er-better-refills`.
    #[test]
    fn rvas_match_the_2720_static_re() {
        assert_eq!(GET_MAIN_PLAYER_STORAGE_BOX_INVENTORY_RVA, 0x787b40);
        assert_eq!(GET_QUANTITY_BY_ITEM_ID_RVA, 0x24c1b0);
        assert_eq!(GET_ITEM_INVENTORY_IDX_RVA, 0x24c560);
        assert_eq!(CHANGE_AMOUNT_IN_BOX_RVA, 0x24e3d0);
        assert_eq!(TRANSFER_ITEM_BETWEEN_INVENTORY_DATAS_RVA, 0x24db90);
        assert_eq!(UPDATE_TROPHY_STATS_RVA, 0x24a1a0);
        assert_eq!(GET_ADD_OR_REMOVE_AMOUNT_RVA, 0x24c630);
        assert_eq!(GET_INVENTORY_ITEM_ENTRY_BY_INDEX_RVA, 0x24e770);
        assert_eq!(EQUIP_GAME_DATA_REMOVE_ITEM_RVA, 0x248ad0);
        assert_eq!(ADJUST_QUANTITY_BY_RVA, 0x24bfe0);
    }

    /// The world-drop trio, pinned to its 2.7.2.0 values.
    ///
    /// 1.16.2 static RE `0x14055aba0`, `0x14055e3d0`, `0x3d67a50`, mapped to 2.7.2.0 through the
    /// verified ledger.
    #[test]
    fn the_drop_trio_matches_the_2720_static_re() {
        assert_eq!(er_game_base::rva::MAP_ITEM_MAN_DROP_ITEM_RVA, 0x55bea0);
        assert_eq!(er_game_base::rva::ITEM_DROP_DATA_FROM_GAITEM_RVA, 0x55f6d0);
        assert_eq!(er_game_base::rva::GLOBAL_MAP_ITEM_MAN_RVA, 0x3d6eae0);
    }

    /// The request is sixteen bytes of four ints, which is the whole input contract.
    ///
    /// `DropItem` copies all sixteen bytes with a single `movups`.
    #[test]
    fn the_drop_request_is_four_ints_and_nothing_else() {
        assert_eq!(core::mem::size_of::<ItemDropData>(), 16);
        assert_eq!(core::mem::align_of::<ItemDropData>(), 4);
        // `-1` is the engine's own "nothing known"; an `item_id` still holding it is never dropped.
        assert_eq!(ItemDropData::EMPTY.item_id, -1);
        assert_eq!(ItemDropData::EMPTY.quantity, 0);
        assert_eq!(ItemDropData::EMPTY.reinforce, -1);
        assert_eq!(ItemDropData::EMPTY.gem_id, -1);
    }

    /// The discard pair is the only optional group here, and the two halves move together.
    ///
    /// A decrement without a removal leaves a zero-quantity entry a quickbar slot may name.
    #[test]
    fn the_discard_pair_is_all_or_nothing() {
        // `resolve_all` returns `Err` rather than a partial array, and `.ok()?` makes it `None`.
        let source = include_str!("storage.rs");
        assert!(
            source.contains("fn discard_natives(module_base: usize) -> Option<DiscardNatives>"),
            "the discard pair must resolve as one Option"
        );
        assert!(
            source.contains("let Some(discard) = self.discard else {"),
            "`discard` must refuse outright when the pair is absent"
        );
    }

    /// `InventoryItemEntry` is 24 bytes and `sortId` is the fourth int in it.
    #[test]
    fn sort_id_sits_where_the_1162_structure_puts_it() {
        assert_eq!(INVENTORY_ITEM_ENTRY_SORT_ID_OFFSET, 0xc);
    }

    /// A round trip proves itself with the entry's own acquisition order, never with its own
    /// return value.
    #[test]
    fn a_recycle_is_restamped_only_when_the_order_actually_moved() {
        let moved = Recycled {
            held_before: 3,
            deposited: 3,
            retrieved: 3,
            sort_id_before: Some(12),
            sort_id_after: Some(140),
            declined: None,
        };
        assert!(moved.restamped());
        assert!(moved.count_preserved());

        // The partial deposit: the retrieve merged into the carried stack, which re-stamps nothing.
        let merged = Recycled {
            sort_id_after: Some(12),
            ..moved
        };
        assert!(!merged.restamped());
        assert!(merged.count_preserved());
    }

    /// The one failure that costs the player an item rather than a sort order.
    #[test]
    fn an_item_left_in_the_box_is_not_a_preserved_count() {
        let stranded = Recycled {
            held_before: 5,
            deposited: 5,
            retrieved: 2,
            sort_id_before: Some(4),
            sort_id_after: Some(90),
            declined: None,
        };
        assert!(!stranded.count_preserved());

        // A decline moved nothing at all, so the count is trivially intact.
        let declined = Recycled {
            held_before: 5,
            declined: Some("the box would not take it"),
            ..Recycled::default()
        };
        assert!(declined.count_preserved());
        assert!(!declined.restamped());
    }

    /// An entry that could not be read is not evidence either way.
    #[test]
    fn an_unreadable_sort_id_never_counts_as_a_restamp() {
        let unread = Recycled {
            held_before: 1,
            deposited: 1,
            retrieved: 1,
            sort_id_before: None,
            sort_id_after: Some(90),
            declined: None,
        };
        assert!(!unread.restamped());
        let unread_after = Recycled {
            sort_id_before: Some(1),
            sort_id_after: None,
            ..unread
        };
        assert!(!unread_after.restamped());
    }

    /// `EquipGameData` field offsets, from the 1.16.2 dump's structure (0x4b0 bytes).
    #[test]
    fn equip_game_data_offsets_match_the_1162_structure() {
        assert_eq!(EQUIPMENT_ITEM_IDX_LIST_OFFSET, 0x8);
        assert_eq!(EQUIPMENT_ITEM_IDX_LIST_LEN, 22);
        assert_eq!(GAME_DATA_MAN_PLAYER_OFFSET, 0x08);
    }
}
