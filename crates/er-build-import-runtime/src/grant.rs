//! Handing the build's items to the player, through the game's own inventory call.
//!
//! `CS::EquipGameData::AddInventoryEquipByItemId` is what the engine itself uses: it resolves the
//! gaitem handle through `CSGaitemImp` and takes the category-tagged item id the catalog produces.
//!
//! # Armaments take a different path
//!
//! Two thirds of an armament are not in its item id:
//!
//! * `AddInventoryEquipByItemId` -> `GetGaitemHandleByItemId` mints a bare weapon gaitem with no
//!   gem, so it carries whatever skill its `EquipParamWeapon` row names (often none when infused).
//! * `AddInventoryEquip` -> `EquipInventoryData::InsertItem(..., reinforcement = 0)` writes a
//!   hard-coded zero onto the instance through `GaitemLookupResult::SetReinforcement`.
//!
//! So an armament is minted like an `EquipParamCustomWeapon` drop, through
//! `CSGaitemImp::GetGaItemHandleWeaponWithGem(csGaitem, &handle, weaponId, gemId)`, and its level
//! goes in both places the engine keeps it: folded into the item id
//! (`er_build_import_core::plan::armament_item_id`) and written to the instance afterwards through
//! the virtual `InsertItem` uses.
//!
//! # Game thread only
//!
//! It mutates the inventory and touches `CSGaitemImp`, so [`grant_all`] runs from a `CSTaskImp`
//! task.
//!
//! # Every grant is read back
//!
//! The call's return is not evidence. Each grant is confirmed with
//! `EquipInventoryData::GetQuantityByItemId`; armaments also have their instance asked for its arts
//! id and reinforcement (`GetSwordArtsParamForWeapon` / `GaitemLookupResult::GetReinforcement`).

use er_build_import_core::plan::{Grant, NO_SKILL, armament_item_id};

/// `CS::EquipGameData::AddInventoryEquipByItemId(egd, int *itemId, u32 amount,
/// bool updateTrophyStats, bool updateAutoEquip) -> int`.
const ADD_INVENTORY_EQUIP_BY_ITEM_ID_RVA: usize = 0x246840;
/// `CS::EquipGameData::AddInventoryEquip(egd, uint *gaItemHandle, u32 amount,
/// bool updateTrophyStats, bool updateAutoEquip) -> int` -- returns the inventory index.
///
/// Takes a handle someone else minted: the only way to insert an instance that carries a gem.
pub const ADD_INVENTORY_EQUIP_RVA: usize = 0x246480;
/// `CS::CSGaitemImp::GetGaItemHandleWeaponWithGem(CSGaitemImp*, uint *out, int weaponId,
/// int gemId)` (1.16.2 Ghidra `FUN_140671ce0`).
///
/// Mints a weapon gaitem and, when `gemId >= 0`, a gem gaitem mounted in its slot 0 -- the pair
/// `EquipParamCustomWeapon` drops use. A negative `gemId` skips the gem.
const GET_GAITEM_HANDLE_WEAPON_WITH_GEM_RVA: usize = 0x672fe0;
/// `GaItemHandle::~GaItemHandle(uint *handle)`.
///
/// Releases the mint's reference. `CSGaitemImp` is a bounded refcounted table (0x1400 entries);
/// every native caller destructs its local handle once the inventory holds its own, and skipping it
/// leaks entries until the free queue is exhausted.
const GAITEM_HANDLE_DTOR_RVA: usize = 0x683780;
/// `CS::GaitemLookupResult::SetReinforcement(GaitemLookupResult*, int)` -- `vtable + 0x20` on the
/// resolved instance, the same virtual `EquipInventoryData::InsertItem` calls.
const SET_REINFORCEMENT_RVA: usize = 0x674100;
/// `CS::GaitemLookupResult::GetReinforcement(GaitemLookupResult*) -> int` -- `vtable + 0x18`.
const GET_REINFORCEMENT_RVA: usize = 0x673a40;
// Declared once in `er-game-base::rva`, shared with `er-better-refills` and `equip_native`.
use er_game_base::rva::{
    GET_EQUIP_INVENTORY_DATA_RVA as GET_EQUIP_INVENTORY_DATA,
    GET_QUANTITY_BY_ITEM_ID_RVA as GET_QUANTITY_BY_ITEM_ID, GLOBAL_CSGAITEM_RVA,
};

use crate::gaitem::GaitemLookupResult;

/// `GameDataMan::main_player_game_data`, read raw because it is null before a character loads
/// (the upstream `OwnedPtr` asserts non-null). Witness in `storage::GAME_DATA_MAN_PLAYER_OFFSET`.
const GAME_DATA_MAN_PLAYER_OFFSET: usize = 0x08;
/// `PlayerGameData::equipGameData`, held by value.
const PLAYER_GAME_DATA_EQUIP_OFFSET: usize = 0x2b0;

/// The high nibble every item id carries its category in.
const ITEM_CATEGORY_MASK: u32 = 0xF000_0000;
/// The row id under that nibble.
const ITEM_ROW_MASK: u32 = 0x0FFF_FFFF;
/// The category nibble that means "armament", the only kind with a gem or a level.
const WEAPON_CATEGORY: u32 = 0x0000_0000;
/// The category nibble of an `EquipParamProtector` row (armour).
const PROTECTOR_CATEGORY: u32 = 0x1000_0000;
/// The category nibble of an `EquipParamAccessory` row (talismans).
const ACCESSORY_CATEGORY: u32 = 0x2000_0000;

/// Whether the engine files a repeat of this id as an inventory entry of its own.
///
/// The negation of `IsStackable` (`0x14068f0c0`) for the categories a plan grants: it answers false
/// for both nibbles below, so `AddInventoryEquip` (`0x140246480`) skips its existing-entry lookup
/// and `EquipInventoryData::InsertItem` (`0x14024cfd0`) calls `InsertNormalItem` with no same-id
/// scan. N calls make N entries.
///
/// One call for N does not work: `InsertItem` clamps to `GetMaxQuantityForItemEntry` ->
/// `GetMaxItemQuantity` (`0x140675980`), whose protector and accessory branches return a literal 1.
fn entry_per_copy(item_id: u32) -> bool {
    matches!(
        item_id & ITEM_CATEGORY_MASK,
        PROTECTOR_CATEGORY | ACCESSORY_CATEGORY
    )
}

type AddInventoryFn = unsafe extern "system" fn(usize, *const i32, u32, bool, bool) -> i32;
type AddInventoryByHandleFn = unsafe extern "system" fn(usize, *mut u32, u32, bool, bool) -> i32;
type MintWeaponFn = unsafe extern "system" fn(usize, *mut u32, i32, i32) -> *mut u32;
type HandleDtorFn = unsafe extern "system" fn(*mut u32);
type GetInventoryFn = unsafe extern "system" fn(usize) -> usize;
type GetQuantityFn = unsafe extern "system" fn(usize, *const i32) -> i32;
type SetReinforcementFn = unsafe extern "system" fn(*mut GaitemLookupResult, i32);
type GetReinforcementFn = unsafe extern "system" fn(*mut GaitemLookupResult) -> i32;

/// What one armament actually came out as, read off the instance the grant minted.
///
/// Measured: `arts_id` is what `GetSwordArtsParamForWeapon` reports, not what the plan asked for.
#[derive(Debug, Clone)]
pub struct ArmamentOutcome {
    /// The armament's display name.
    pub label: String,
    /// Category-tagged armament id, affinity included.
    pub item_id: u32,
    /// `EquipParamGem` row the plan asked to mount, or `None` for "no ash".
    pub wanted_gem: Option<u32>,
    /// `SwordArtsParam` row the minted instance reports, or `None` when it reports nothing.
    pub arts_id: Option<u32>,
    /// Upgrade level actually requested of the game: the build's level, clamped to one this
    /// armament has a `ReinforceParamWeapon` row for.
    pub wanted_level: u16,
    /// Upgrade level read back off the instance.
    pub level: i32,
    /// Inventory index the game filed it under; `-1` when the insert was refused.
    pub inventory_index: i32,
    /// The `GaItemHandle` this armament was minted as, or `0` when nothing usable was minted.
    ///
    /// The only name that distinguishes this copy from twins carrying other ashes:
    /// `EquipInventoryData::GetItemInventoryIdx` (0x14024c560) keys on the id alone and
    /// `InventoryItemsData::InsertItemIntoLookupMap` keeps the lowest index, while
    /// `GetItemIndexByGaitemHandle` (0x14024c460) scans for the matching handle.
    ///
    /// Valid after our own release: `AddInventoryEquip` took the inventory's reference first. When
    /// the insert is refused the release frees the entry, so this is zero; `RemoveCSGaitemIns`
    /// bumps the generation bits on free, so a stale handle fails the lookup closed.
    pub handle: u32,
}

impl ArmamentOutcome {
    /// Whether the instance came out carrying an ash at all.
    pub fn has_ash(&self) -> bool {
        self.arts_id.is_some()
    }
}

/// One grant that landed, but at fewer than the number the build asked for.
///
/// Unlike `missing`, the add ran and the engine reported nothing: `EquipInventoryData::InsertItem`
/// and `UpdateQuantity` clamp with `if (max < amount) amount = max;`.
#[derive(Debug, Clone)]
pub struct Short {
    /// The id the read-back asked about.
    pub item_id: u32,
    /// What the item is, for the log line.
    pub label: String,
    /// How many the build asked for.
    pub requested: u32,
    /// How many the inventory actually holds, counting every id under the same name.
    pub held: u32,
    /// The pot group that capped this, when one did.
    ///
    /// A pot-capped shortfall is correct and permanent (the ceiling is the player's Cracked Pots),
    /// unlike one the engine refused.
    pub pot_group: Option<u8>,
}

/// One grant's demand, kept so the read-back can compare rather than merely look.
struct Requested {
    /// The id the inventory will file it under, which for an armament includes its level.
    item_id: u32,
    /// Other ids the same name resolves to; empty for an armament (see the call site).
    also_known_as: Vec<u32>,
    /// How many the build asked for.
    requested: u32,
    /// What the item is, for the log line.
    label: String,
    /// The pot group capping it, carried so a shortfall can name its cause. See [`Short`].
    pot_group: Option<u8>,
}

impl Requested {
    /// The demand a minted armament satisfies, keyed on the id it actually came out under.
    fn armament(outcome: &ArmamentOutcome, requested: u32) -> Self {
        Self {
            item_id: outcome.item_id,
            also_known_as: Vec::new(),
            requested,
            label: outcome.label.clone(),
            // Not a goods row, so no pot group.
            pot_group: None,
        }
    }
}

/// `EquipGameData.lastItemAddResult`, at `+0x3fc` in a `0x4b0`-byte `EquipGameData`.
///
/// The 1.16.2 dump names the field there, and `AddInventoryEquip`'s entry writes it as
/// `XOR ESI,ESI / MOV dword ptr [RCX + 0x3fc],ESI` (`33 f6 89 b1 fc 03 00 00`) at `0x1402464bc` in
/// both `eldenring-deobf.bin` (1.16.2) and `eldenring-deobf-1.17.2.bin`.
const LAST_ITEM_ADD_RESULT_OFFSET: usize = 0x3fc;

/// `lastItemAddResult` when the engine flagged nothing.
///
/// Not a delivery receipt: `AddInventoryEquip` zeroes it on entry and writes it only to refuse; the
/// pot clamp in `InsertItem` / `UpdateQuantity` returns normally. Only the quantity read-back
/// proves the amount arrived.
const ADD_RESULT_OK: i32 = 0;
/// `lastItemAddResult` when the stackable merge was refused: the item is unique and one is
/// already held, or `EquipInventoryData::AdjustQuantityBy` reported failure. Nothing was added.
const ADD_RESULT_MERGE_REFUSED: i32 = 2;
/// `lastItemAddResult` when `EquipInventoryData::InsertItem` returned a negative index -- no free
/// entry, or the insert was rejected. Nothing was added.
const ADD_RESULT_INSERT_FAILED: i32 = 4;

/// Read `EquipGameData.lastItemAddResult`.
///
/// # Safety
///
/// `egd` must be a live `EquipGameData*`; the read itself is fault-checked.
unsafe fn last_item_add_result(egd: usize) -> Option<i32> {
    // Safety: a fault-checked four-byte read at a verified offset inside a live object.
    unsafe { er_game_base::mem::safe_read_i32(egd + LAST_ITEM_ADD_RESULT_OFFSET) }
}

/// The engine's meaning for a `lastItemAddResult` value, for the log.
fn describe_add_result(result: i32) -> &'static str {
    match result {
        ADD_RESULT_OK => "no refusal recorded",
        ADD_RESULT_MERGE_REFUSED => {
            "the stack merge was refused -- unique item already held, or AdjustQuantityBy failed"
        }
        ADD_RESULT_INSERT_FAILED => "InsertItem refused: no inventory entry was taken",
        _ => "an undocumented result code",
    }
}

/// What actually ended up in the inventory.
#[derive(Debug, Default)]
pub struct GrantOutcome {
    /// Grants the plan asked for.
    pub attempted: usize,
    /// Grants confirmed present at the requested quantity (`Grant::quantity`, not merely non-zero)
    /// by reading the inventory back.
    pub confirmed: usize,
    /// Item ids that were requested but could not be found afterwards at all.
    pub missing: Vec<u32>,
    /// Grants that landed at fewer than the requested number. See [`Short`].
    pub short: Vec<Short>,
    /// Items moved out of the storage box back into the inventory, rather than minted anew.
    pub pulled_from_storage: u32,
    /// Items moved into the storage box to free a pot group's capacity.
    pub deposited_to_storage: u32,
    /// Consumables destroyed to free a pot group, because the storage box refused them.
    ///
    /// The only irreversible number here, kept apart from
    /// [`GrantOutcome::deposited_to_storage`], which the player can walk back.
    pub discarded_to_free_pots: u32,
    /// Whether the storage box was reachable. `false` means both storage rungs were inert.
    pub storage_available: bool,
    /// Grants skipped because the character already had at least the quantity asked for.
    ///
    /// Distinguishes "already satisfied" from "the grant silently did nothing".
    pub already_held: usize,
    /// Per-armament read-back, in grant order.
    pub armaments: Vec<ArmamentOutcome>,
    /// How many of those were already in the pockets and were adopted rather than minted.
    ///
    /// The number that makes a re-import idempotent.
    pub armaments_adopted: usize,
}

impl GrantOutcome {
    /// Armaments that asked for an ash and came out without one.
    pub fn armaments_missing_their_ash(&self) -> impl Iterator<Item = &ArmamentOutcome> {
        self.armaments
            .iter()
            .filter(|arm| arm.wanted_gem.is_some() && !arm.has_ash())
    }
}

/// The live `EquipGameData*`, or `None` before a character is loaded.
///
/// # Safety
///
/// Must be called on the game thread; the pointers it walks are engine-owned.
pub unsafe fn equip_game_data() -> Option<usize> {
    use eldenring::cs::GameDataMan;
    use fromsoftware_shared::FromStatic;

    let gdm = GameDataMan::instance_ptr().ok()? as usize;
    if gdm == 0 {
        return None;
    }
    // Safety: `GameDataMan + 0x08 -> PlayerGameData*`, checked for null (it is null at the title
    // screen).
    let pgd = unsafe { *((gdm + GAME_DATA_MAN_PLAYER_OFFSET) as *const usize) };
    if pgd == 0 {
        return None;
    }
    Some(pgd + PLAYER_GAME_DATA_EQUIP_OFFSET)
}

/// `WorldChrMan::mainPlayerIns`.
const WORLD_CHR_MAN_MAIN_PLAYER_INS: usize = 0x1e508;

/// Whether the player exists **in the world**, not merely in save data.
///
/// Stricter than "PlayerGameData is non-null": that goes live during the loading screen, before a
/// `PlayerIns` exists, and the equip gate (`0x140789dc0`) dereferences `WorldChrMan->mainPlayerIns`
/// unconditionally (access violation at 1.16.2 game+0x788adb, 2026-08-22; 2.7.2.0 `0x789e0b`).
///
/// # Safety
///
/// Game thread only.
pub unsafe fn player_present() -> bool {
    use eldenring::cs::WorldChrMan;
    use fromsoftware_shared::FromStatic;

    // Safety: delegated; the helper is itself fault-checked.
    if unsafe { equip_game_data() }.is_none() {
        return false;
    }
    let Ok(wcm) = WorldChrMan::instance_ptr() else {
        return false;
    };
    let wcm = wcm as usize;
    if wcm == 0 {
        return false;
    }
    // Safety: one pointer at a verified offset inside a live singleton, checked for null.
    let player = unsafe { *((wcm + WORLD_CHR_MAN_MAIN_PLAYER_INS) as *const usize) };
    player != 0
}

/// Whether a grant is an armament, i.e. the only kind that can carry a gem or a level.
///
/// The nibble is necessary, not sufficient: arrows and bolts are `EquipParamWeapon` rows with the
/// same [`WEAPON_CATEGORY`] nibble, and [`grant_armament`] (one handle, a level, a gem) is wrong
/// for a stack of 99. So [`Grant::armament`], set where the catalog kind is known, decides, and
/// the nibble must agree (a mismatch is a plan bug).
fn is_armament(grant: &Grant) -> bool {
    grant.armament && grant.item_id & ITEM_CATEGORY_MASK == WEAPON_CATEGORY
}

/// The `EquipParamGem` row a grant's `weapon_skill` names, or `None` for "no ash".
///
/// A `weapon_skill` that is neither [`NO_SKILL`] nor gem-tagged is not mounted.
fn gem_row(grant: &Grant) -> Option<u32> {
    gem_row_of(grant.weapon_skill)
}

/// The `EquipParamGem` row a `weapon_skill` field names, or `None` for "no ash".
///
/// Shared with the equip side, so the grant and the equip agree on the encoding.
pub fn gem_row_of(weapon_skill: u32) -> Option<u32> {
    if weapon_skill == NO_SKILL {
        return None;
    }
    if weapon_skill & ITEM_CATEGORY_MASK != er_build_import_core::plan::GEM_ITEM_CATEGORY {
        return None;
    }
    Some(weapon_skill & ITEM_ROW_MASK)
}

/// Give the player every item in `grants`, then read the inventory back to confirm.
///
/// # Safety
///
/// Must run on the game thread, with a character loaded (see [`player_present`]) and
/// `module_base` the loaded image base.
pub unsafe fn grant_all(module_base: usize, grants: &[Grant]) -> GrantOutcome {
    let mut outcome = GrantOutcome {
        attempted: grants.len(),
        ..GrantOutcome::default()
    };

    let Some(egd) = (unsafe { equip_game_data() }) else {
        outcome.missing = grants.iter().map(|grant| grant.item_id).collect();
        return outcome;
    };

    // `crate::native::resolve_all` refuses 2.7.2.0 RVAs on any other build; that takes the same
    // path as a null EquipGameData, every item reported missing.
    let natives = crate::native::resolve_all(
        module_base,
        [
            (
                ADD_INVENTORY_EQUIP_BY_ITEM_ID_RVA,
                "AddInventoryEquipByItemId",
            ),
            (
                GET_EQUIP_INVENTORY_DATA,
                "CS::EquipGameData::GetEquipInventoryData",
            ),
            (GET_QUANTITY_BY_ITEM_ID, "GetQuantityByItemId"),
        ],
    );
    let Ok([add, get_inventory, get_quantity]) = natives else {
        outcome.missing = grants.iter().map(|grant| grant.item_id).collect();
        return outcome;
    };
    // Safety: all three addresses were resolved for the running build immediately above.
    let add: AddInventoryFn = unsafe { core::mem::transmute(add) };
    // Safety: as above.
    let get_inventory: GetInventoryFn = unsafe { core::mem::transmute(get_inventory) };
    // Safety: as above.
    let get_quantity: GetQuantityFn = unsafe { core::mem::transmute(get_quantity) };

    // Read once: every armament asks the same `ReinforceParamWeapon` id set.
    let levels = crate::catalog::ReinforceLevels::read();

    // What each grant asked for, and the ids to ask about afterwards. For an armament the level is
    // in the id's last two digits, so the read-back asks about the levelled id. The requested
    // quantity is kept because confirmation is a comparison, not a presence test.
    let mut confirms: Vec<Requested> = Vec::with_capacity(grants.len());

    // How many copies of each id the build has asked for so far.
    //
    // The exporter emits one listing per inventory entry and armour and talismans are one entry
    // per copy (`entry_per_copy`), so nine listings of one helm are nine grants of one. Each
    // reconciles against the live inventory, so without a running total every listing after the
    // first reads `ALREADY HELD`. Per-copy categories only: a consumable reconciles to its own
    // `maxNum`.
    let mut demanded: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();

    // Read the inventory before granting: a build says what the character has, not what to add,
    // so re-importing must not duplicate (the unique Flask of Wondrous Physick included). Zero
    // means the quantity cannot be measured, and then the grant is unconditional.
    // Safety: game thread, live EquipGameData.
    let inventory_before = unsafe { get_inventory(egd) };

    // The storage box and the pot groups are optional; without them the ladder loses a rung and
    // says so.
    //
    // Safety: game thread, `egd` live, `inventory_before` the carried inventory it owns.
    let storage = if inventory_before == 0 {
        None
    } else {
        unsafe { crate::storage::Storage::open(module_base, egd, inventory_before) }
    };
    outcome.storage_available = storage.is_some();
    let pots = crate::catalog::PotGroups::read();
    if storage.is_none() {
        crate::log_line(
            "[build-import] no storage box this session: an item already in the box cannot be \
             moved back, so it will be granted as a new copy, and a pot-group conflict cannot be \
             cleared",
        );
    }

    // Every id the build wants, alternates included, so the pot rung never deposits one.
    let wanted_ids: std::collections::BTreeSet<u32> = grants
        .iter()
        .flat_map(|grant| std::iter::once(grant.item_id).chain(grant.also_known_as.iter().copied()))
        .collect();

    // Armaments already carried, adopted instead of minted again on a re-import.
    //
    // Safety: game thread, character in the world; the pool is read once, from held entries.
    let mut pool = unsafe { CarriedArmaments::read(module_base, storage.as_ref()) };

    for grant in grants {
        let armament = is_armament(grant);
        if armament {
            let full_id = armament_item_id(
                grant.item_id,
                levels.game_level_for(
                    grant.item_id & ITEM_ROW_MASK,
                    grant.reinforce_lv,
                    grant.upgrade_is_character_default,
                ),
            );
            // The skill the build wants, as the row the instance will report. `None`: the build
            // named no ash, so any copy at the right id qualifies.
            let wanted_arts =
                gem_row_of(grant.weapon_skill).and_then(crate::catalog::arts_row_for_gem);
            if let Some(adopted) = pool.claim(module_base, full_id, wanted_arts) {
                let outcome_of_adoption = ArmamentOutcome {
                    label: grant.label.clone(),
                    item_id: full_id,
                    wanted_gem: gem_row_of(grant.weapon_skill),
                    arts_id: adopted.arts,
                    wanted_level: grant.reinforce_lv,
                    level: (full_id % er_build_import_core::plan::ARMAMENT_LEVEL_STEP) as i32,
                    inventory_index: adopted.index,
                    handle: adopted.handle,
                };
                confirms.push(Requested::armament(&outcome_of_adoption, grant.quantity));
                outcome.armaments.push(outcome_of_adoption);
                outcome.armaments_adopted += 1;
                continue;
            }
            // Safety: same context; the armament path is documented on the helper.
            if let Some(outcome_of_mint) =
                unsafe { grant_armament(module_base, egd, grant, &levels) }
            {
                confirms.push(Requested::armament(&outcome_of_mint, grant.quantity));
                outcome.armaments.push(outcome_of_mint);
                continue;
            }
            // The mint declined (no `CSGaitemImp`, or the table is full): fall through to the
            // plain call for a bare weapon, still at the right level.
        }
        let full_id = if armament {
            armament_item_id(
                grant.item_id,
                levels.game_level_for(
                    grant.item_id & ITEM_ROW_MASK,
                    grant.reinforce_lv,
                    grant.upgrade_is_character_default,
                ),
            )
        } else {
            grant.item_id
        };
        // An armament's alternates are other weapons sharing its name, not its upgrade rows, so
        // only the plain categories use them.
        let also_known_as: Vec<u32> = if armament {
            Vec::new()
        } else {
            grant.also_known_as.clone()
        };
        let target = if entry_per_copy(full_id) {
            let running = demanded.entry(full_id).or_default();
            *running = running.saturating_add(grant.quantity);
            *running
        } else {
            grant.quantity
        };
        confirms.push(Requested {
            item_id: full_id,
            also_known_as: also_known_as.clone(),
            requested: target,
            label: grant.label.clone(),
            pot_group: grant.pot_group,
        });
        // Reconcile to the target: only the shortfall is granted.
        //
        // Count every id the name resolves to: each upgrade level of a flask is its own goods row
        // under one name, so asking about one row reports a held flask as missing. `None` is "the
        // inventory could not be read", not "holds none".
        let held: Option<u32> = (inventory_before != 0).then(|| {
            let mut held: i32 = 0;
            for candidate in std::iter::once(full_id).chain(also_known_as.iter().copied()) {
                let candidate = candidate as i32;
                // Safety: engine-owned inventory pointer, read only; the id outlives the call.
                // A negative answer means "cannot say".
                held = held.saturating_add(
                    unsafe { get_quantity(inventory_before, &raw const candidate) }.max(0),
                );
            }
            held.unsigned_abs()
        });
        // `target`, not `grant.quantity`: for per-copy categories it is the running total, and
        // `GetQuantityByItemId` (`0x14024c1b0`) counts matching entries when `IsStackable` is
        // false, so `held` rises by one per copy granted.
        let mut shortfall: u32 = target.saturating_sub(held.unwrap_or(0));
        // Logged before the ladder for any quantity above one, with the field it came from.
        if grant.quantity > 1 {
            crate::log_line(&format!(
                "[build-import]   STACK {:?} item 0x{full_id:08X}: build wants {} ({}), character \
                 holds {}, granting {shortfall}{}",
                grant.label,
                grant.quantity,
                // `EquipParamGoods.maxNum` clamped to 99 for a consumable,
                // `EquipParamWeapon.maxArrowQuantity` (no clamp) for an arrow.
                if grant.item_id & ITEM_CATEGORY_MASK == WEAPON_CATEGORY {
                    "the item's own EquipParamWeapon.maxArrowQuantity"
                } else {
                    "the item's own EquipParamGoods.maxNum, capped at 99"
                },
                match held {
                    Some(count) => count.to_string(),
                    None => "an unreadable number of".to_owned(),
                },
                match grant.pot_group {
                    Some(group) =>
                        format!(" -- pot group {group} will clamp this to the group's headroom"),
                    None => String::new(),
                }
            ));
        }
        if shortfall == 0 {
            // Logged, so a skipped grant is distinguishable from one that never ran.
            outcome.already_held += 1;
            crate::log_line(&format!(
                "[build-import]   ALREADY HELD, not granted: item 0x{full_id:08X}{} \
                 (build wants {}, character has at least that many)",
                if also_known_as.is_empty() {
                    String::new()
                } else {
                    format!(" (+{} id(s) under the same name)", also_known_as.len())
                },
                target
            ));
            continue;
        }

        // The ladder, cheapest and least destructive first:
        //
        //   1 ask       -- how many would the carried inventory accept? Only a pot cap says fewer.
        //   2 pull      -- the player's own copy, out of the storage box.
        //   3 make room -- deposit pot-group members the build does not want (pot-capped only).
        //   4 GIB       -- mint the rest.
        if !armament && let Some(storage) = storage.as_ref() {
            // Safety for every call in this block: game thread, and `storage` holds only
            // engine-owned pointers resolved for the running build.
            let headroom = unsafe { storage.carried_headroom(full_id, shortfall as i32) };
            if headroom < shortfall as i32 {
                crate::log_line(&format!(
                    "[build-import]   CAPPED {:?} item 0x{full_id:08X}: the inventory will accept \
                     {headroom} of the {shortfall} still needed{}",
                    grant.label,
                    match grant.pot_group {
                        Some(group) => format!(" (pot group {group})"),
                        None => String::new(),
                    }
                ));
            }

            // Rung 2 -- pull. Whenever the box holds one, not only when rung 1 said full: the
            // shortfall above cannot see into the box.
            let mut pulled = 0u32;
            for candidate in std::iter::once(full_id).chain(also_known_as.iter().copied()) {
                if shortfall == 0 {
                    break;
                }
                // Safety: as above.
                if unsafe { storage.stored_quantity(candidate) } <= 0 {
                    continue;
                }
                // Safety: as above; `pull` re-resolves the index itself and re-measures.
                let got = unsafe { storage.pull(candidate, shortfall as i32) }.max(0) as u32;
                if got > 0 {
                    pulled += got;
                    shortfall = shortfall.saturating_sub(got);
                    crate::log_line(&format!(
                        "[build-import]   FROM STORAGE {:?} item 0x{candidate:08X}: {got} moved \
                         back into the inventory, {shortfall} still needed",
                        grant.label
                    ));
                }
            }
            outcome.pulled_from_storage += pulled;

            // Rung 3 -- make room. The box has no pot cap (`unlimitedConsumables`), so a deposit
            // frees the group.
            if shortfall > 0
                && let Some(group) = grant.pot_group
                // Safety: as above.
                && unsafe { storage.carried_headroom(full_id, shortfall as i32) } < shortfall as i32
            {
                let mut deposited = 0u32;
                let mut discarded = 0u32;
                for other in pots.members(group) {
                    if wanted_ids.contains(other) {
                        continue;
                    }
                    // Move only the deficit: headroom is `potItemsCapacity[g] - potItemsCount[g]`
                    // and each deposited consumable lowers the count by one.
                    // Safety: as above.
                    let deficit = shortfall as i32
                        - unsafe { storage.carried_headroom(full_id, shortfall as i32) };
                    if deficit <= 0 {
                        break;
                    }
                    // Safety: as above.
                    let carried = unsafe { storage.carried_quantity(*other) };
                    if carried <= 0 {
                        continue;
                    }
                    // Safety: as above. `deposit` asks the box what it will take, refuses an
                    // equipped entry, re-resolves the index, and passes reassignQuickSlot=false.
                    let wanted_out = carried.min(deficit);
                    let moved = unsafe { storage.deposit(*other, wanted_out) }.max(0) as u32;
                    if moved > 0 {
                        deposited += moved;
                        crate::log_line(&format!(
                            "[build-import]   TO STORAGE item 0x{other:08X}: {moved} deposited to \
                             free pot group {group} for {:?}",
                            grant.label
                        ));
                    }

                    // Rung 3b -- destroy, only here.
                    //
                    // `ChangeAmountInBox` also enforces `EquipParamGoods.maxRepositoryNum`, so
                    // a box full of Hefty Rock Pots refuses another while those pots block a
                    // Hefty Fire Pot. At this line the id is not in `wanted_ids`, it is a member
                    // of the group being freed, the deposit was refused for what is still needed,
                    // and the count is the group's deficit. `CS::EquipGameData::RemoveItem`
                    // unequips and clears the quickbar itself.
                    let still_out = wanted_out - moved.min(wanted_out as u32) as i32;
                    if still_out > 0 {
                        // Safety: as above. `discard` re-resolves the index, decrements rather
                        // than deleting when part of a stack will do, and measures the result.
                        let destroyed = unsafe { storage.discard(*other, still_out) }.max(0) as u32;
                        if destroyed > 0 {
                            discarded += destroyed;
                            crate::log_line(&format!(
                                "[build-import]   DISCARDED item 0x{other:08X}: {destroyed} \
                                 DESTROYED to free pot group {group} for {:?}. The storage box \
                                 refused them -- it is already at this item's maxRepositoryNum -- \
                                 and the group had no other way to make room. This is the one \
                                 thing the importer does that the player cannot undo",
                                grant.label
                            ));
                        } else if !storage.can_discard() {
                            crate::log_line(&format!(
                                "[build-import]   STUCK item 0x{other:08X}: the box refused it and \
                                 the discard natives are refused on this build, so \
                                 pot group {group} cannot be freed for {:?}",
                                grant.label
                            ));
                        }
                    }
                }
                outcome.deposited_to_storage += deposited;
                outcome.discarded_to_free_pots += discarded;

                // Retry the pull before minting: a deposit or a discard may have made room for a
                // boxed copy.
                if (deposited > 0 || discarded > 0) && shortfall > 0 {
                    for candidate in std::iter::once(full_id).chain(also_known_as.iter().copied()) {
                        if shortfall == 0 {
                            break;
                        }
                        // Safety: as above.
                        let got =
                            unsafe { storage.pull(candidate, shortfall as i32) }.max(0) as u32;
                        if got > 0 {
                            outcome.pulled_from_storage += got;
                            shortfall = shortfall.saturating_sub(got);
                            crate::log_line(&format!(
                                "[build-import]   FROM STORAGE {:?} item 0x{candidate:08X}: \
                                 {got} moved back after freeing pot group {group}, {shortfall} \
                                 still needed",
                                grant.label
                            ));
                        }
                    }
                }
            }
        }

        if shortfall == 0 {
            continue;
        }

        // Rung 4 -- GIB. `updateTrophyStats` and `updateAutoEquip` true, as the engine's pickup
        // path passes.
        let id = full_id as i32;
        // Safety: game thread, live EquipGameData, and `id` outlives the call.
        unsafe { add(egd, &raw const id, shortfall, true, true) };
        // The verdict is in `EquipGameData.lastItemAddResult`, not the call's return.
        // Safety: a fault-checked read at a verified offset inside a live object.
        if let Some(result) = unsafe { last_item_add_result(egd) }
            && result != ADD_RESULT_OK
        {
            crate::log_line(&format!(
                "[build-import]   ADD REFUSED {:?} item 0x{full_id:08X}: \
                 EquipGameData.lastItemAddResult = {result} ({})",
                grant.label,
                describe_add_result(result)
            ));
        }
    }

    // Safety: same context; the inventory pointer is engine-owned and only read.
    let inventory = unsafe { get_inventory(egd) };
    if inventory == 0 {
        outcome.missing = grants.iter().map(|grant| grant.item_id).collect();
        return outcome;
    }
    for want in &confirms {
        let mut held: i32 = 0;
        for candidate in std::iter::once(want.item_id).chain(want.also_known_as.iter().copied()) {
            let candidate = candidate as i32;
            // Safety: as above.
            held = held
                .saturating_add(unsafe { get_quantity(inventory, &raw const candidate) }.max(0));
        }
        let held = held.unsigned_abs();
        // Confirmed means at the requested quantity: five of five, three of five (silently
        // clamped) and zero of five (refused) are reported distinctly.
        if held >= want.requested {
            outcome.confirmed += 1;
        } else if held == 0 {
            outcome.missing.push(want.item_id);
        } else {
            outcome.short.push(Short {
                item_id: want.item_id,
                label: want.label.clone(),
                requested: want.requested,
                held,
                pot_group: want.pot_group,
            });
        }
    }

    // The pot-group sweep, after everything else: what the character should not carry.
    //
    // A pot group is one shared allowance (`potItemsCapacity[g]`, the Cracked Pots). `Roped Fetid
    // Pot` (row 430) and `Sleep Pot` (row 640) are both `potGroupId 1`, so unwanted Sleep Pots
    // spend the group while rungs 3 and 3b never fire. It cannot push a pot past
    // `EquipParamGoods.maxNum` (10 for the family, clamped in `GetMaxQuantityForItemEntry`).
    //
    // Only groups the build names a member of are touched; unnamed members are deposited first and
    // discarded only where the box refuses, as rungs 3 and 3b decide.
    if let Some(storage) = storage.as_ref() {
        // Groups at least one granted item belongs to.
        let mut claimed: Vec<u8> = grants.iter().filter_map(|grant| grant.pot_group).collect();
        claimed.sort_unstable();
        claimed.dedup();
        for group in claimed {
            for other in pots.members(group) {
                if wanted_ids.contains(other) {
                    continue;
                }
                // Safety: game thread, engine-owned inventory pointers.
                let carried = unsafe { storage.carried_quantity(*other) };
                if carried <= 0 {
                    continue;
                }
                // Safety: as above.
                let moved = unsafe { storage.deposit(*other, carried) }.max(0) as u32;
                if moved > 0 {
                    outcome.deposited_to_storage += moved;
                    crate::log_line(&format!(
                        "[build-import]   TO STORAGE item 0x{other:08X}: {moved} deposited -- the                          build claims pot group {group} and does not name this item, so it was                          spending the group's capacity on something unasked for"
                    ));
                }
                let left = carried - moved as i32;
                if left <= 0 {
                    continue;
                }
                // Safety: as above.
                let destroyed = unsafe { storage.discard(*other, left) }.max(0) as u32;
                if destroyed > 0 {
                    outcome.discarded_to_free_pots += destroyed;
                    crate::log_line(&format!(
                        "[build-import]   DISCARDED item 0x{other:08X}: {destroyed} destroyed --                          the build claims pot group {group}, does not name this item, and the                          storage box is already at its maxRepositoryNum. Irreversible"
                    ));
                }
            }
        }
    }

    outcome
}

/// One armament the character already carries, as a candidate for a build that names it.
#[derive(Clone, Copy)]
struct Adopted {
    index: i32,
    handle: u32,
    item_id: u32,
    /// The `SwordArtsParam` row this instance reports, or `None` when it could not be read.
    arts: Option<u32>,
    claimed: bool,
}

/// The armaments already in the pockets, so a re-import does not mint a second of each.
///
/// Armaments were the one category minted unconditionally (the ash lives on the instance), so a
/// re-import duplicated every weapon. Comparing the instance's skill too makes "do I hold it"
/// answer the build's question.
struct CarriedArmaments {
    entries: Vec<Adopted>,
}

impl CarriedArmaments {
    /// Read every carried armament and the skill its instance reports.
    ///
    /// Empty when the storage box could not be opened; the grant then mints.
    ///
    /// # Safety
    ///
    /// Game thread, character in the world.
    unsafe fn read(module_base: usize, storage: Option<&crate::storage::Storage>) -> Self {
        let Some(storage) = storage else {
            return Self {
                entries: Vec::new(),
            };
        };
        // Safety: game thread, read only.
        let entries = unsafe { storage.carried_entries() }
            .into_iter()
            .filter(|entry| {
                entry.item_id & ITEM_CATEGORY_MASK == 0 && entry.item_id != UNARMED_ITEM_ID
            })
            .map(|entry| {
                // Safety: the handle is the engine's own, read out of a live entry.
                let arts = unsafe {
                    crate::gaitem::GaitemLookupResult::from_handle(module_base, entry.handle)
                }
                // Safety: game thread; the lookup owns the record it reads.
                .and_then(|mut lookup| unsafe { lookup.sword_arts_id(module_base) });
                Adopted {
                    index: entry.index,
                    handle: entry.handle,
                    item_id: entry.item_id,
                    arts,
                    claimed: false,
                }
            })
            .collect();
        Self { entries }
    }

    /// Take a carried copy that satisfies this grant, if there is one left.
    ///
    /// `wanted_arts` of `None` means the build named no ash, so any copy at the right id will do.
    /// A copy is claimed at most once.
    fn claim(
        &mut self,
        _module_base: usize,
        full_id: u32,
        wanted_arts: Option<u32>,
    ) -> Option<Adopted> {
        let found = self.entries.iter_mut().find(|entry| {
            !entry.claimed
                && entry.item_id == full_id
                && wanted_arts.is_none_or(|wanted| entry.arts == Some(wanted))
        })?;
        found.claimed = true;
        Some(*found)
    }
}

/// The Unarmed fist, which a cleared hand holds and which is never a build's armament.
///
/// The core crate's value, shared with the vacate pass and the sweep.
const UNARMED_ITEM_ID: u32 = er_build_import_core::sweep::UNARMED_ITEM_ID;

/// Grant one armament, with its ash mounted and its upgrade level set, and read both back.
///
/// `None` when the game declined to mint a handle; the caller falls back to the by-item-id call.
///
/// # Safety
///
/// Game thread, `egd` a live `EquipGameData*`, `module_base` the loaded image base.
unsafe fn grant_armament(
    module_base: usize,
    egd: usize,
    grant: &Grant,
    levels: &crate::catalog::ReinforceLevels,
) -> Option<ArmamentOutcome> {
    // Safety: a fault-checked read of one pointer-sized slot in the loaded image.
    let gaitem = unsafe {
        er_game_base::mem::safe_read_usize(er_game_base::mem::game_data_addr(
            module_base,
            GLOBAL_CSGAITEM_RVA,
            "GLOBAL_CSGAITEM_RVA",
        ))
    }?;
    if gaitem == 0 {
        return None;
    }

    // Resolved together: minting without the release would leak a `CSGaitemImp` entry per
    // armament. `None` means this armament is not minted, which the caller handles.
    let [mint, add_by_handle, release] = crate::native::resolve_all(
        module_base,
        [
            (
                GET_GAITEM_HANDLE_WEAPON_WITH_GEM_RVA,
                "GetGaitemHandleWeaponWithGem",
            ),
            (ADD_INVENTORY_EQUIP_RVA, "AddInventoryEquip"),
            (GAITEM_HANDLE_DTOR_RVA, "GaItemHandle destructor"),
        ],
    )
    .ok()?;
    // Safety: all three addresses were resolved for the running build immediately above.
    let mint: MintWeaponFn = unsafe { core::mem::transmute(mint) };
    // Safety: as above.
    let add_by_handle: AddInventoryByHandleFn = unsafe { core::mem::transmute(add_by_handle) };
    // Safety: as above.
    let release: HandleDtorFn = unsafe { core::mem::transmute(release) };

    let wanted_gem = gem_row(grant);
    // `-1` is the engine's own "no gem": the mint tests `-1 < gemId` before touching the slot.
    let gem_argument = wanted_gem.map_or(-1i32, |row| row as i32);

    // The mint writes a `GaItemHandle` here; sixteen bytes, as the engine's own callers reserve.
    let mut handle = [0u32; 4];

    // The level is part of the item id, so it is decided before the mint, translated onto the
    // `reinforceTypeId + level` rows that exist (somber armaments stop at +10).
    let wanted_level = levels.game_level_for(
        grant.item_id & ITEM_ROW_MASK,
        grant.reinforce_lv,
        grant.upgrade_is_character_default,
    );
    let minted_id = armament_item_id(grant.item_id, wanted_level);

    // Safety: our own buffer, the live singleton, and ids that are plain integers.
    unsafe { mint(gaitem, handle.as_mut_ptr(), minted_id as i32, gem_argument) };
    if handle[0] == 0 {
        return None;
    }

    // Safety: the inventory takes its own reference to the handle; ours is released below.
    let inventory_index =
        unsafe { add_by_handle(egd, handle.as_mut_ptr(), grant.quantity, true, true) };

    // Set the instance field too: `AddInventoryEquip` -> `InsertItem` has just written 0 into it.
    // Safety: game thread; the helper only reads and writes this one instance.
    let level = unsafe { apply_reinforcement(module_base, &handle, wanted_level) };
    // Safety: same context; a pure read through the instance's own gem slot.
    let arts_id = unsafe { read_arts_id(module_base, &handle) };

    // Kept only when the inventory took its own reference. A negative index means `InsertItem`
    // refused (`lastItemAddResult = 4`), so the release below frees the entry.
    let owned_handle = if inventory_index < 0 { 0 } else { handle[0] };

    // Safety: releases exactly the reference the mint took, exactly as every native caller does.
    unsafe { release(handle.as_mut_ptr()) };

    Some(ArmamentOutcome {
        handle: owned_handle,
        label: grant.label.clone(),
        item_id: minted_id,
        wanted_gem,
        arts_id,
        wanted_level,
        level,
        inventory_index,
    })
}

/// Set an armament instance's upgrade level and read it back. Returns the level the game reports.
///
/// # Safety
///
/// Game thread; `handle` must name a live weapon gaitem.
unsafe fn apply_reinforcement(module_base: usize, handle: &[u32; 4], level: u16) -> i32 {
    // Safety: delegated; the shared record is the length the engine writes.
    let Some(mut lookup) = (unsafe { GaitemLookupResult::from_handle(module_base, handle[0]) })
    else {
        return -1;
    };
    // Both are one-line forwarders to the instance's virtual. `-1` means "could not be read".
    let Ok([set, get]) = crate::native::resolve_all(
        module_base,
        [
            (SET_REINFORCEMENT_RVA, "SetReinforcement"),
            (GET_REINFORCEMENT_RVA, "GetReinforcement"),
        ],
    ) else {
        return -1;
    };
    // Safety: both addresses were resolved for the running build immediately above.
    let set: SetReinforcementFn = unsafe { core::mem::transmute(set) };
    // Safety: as above.
    let get: GetReinforcementFn = unsafe { core::mem::transmute(get) };
    // Safety: the lookup resolved a live instance, which is what both forwarders dereference.
    unsafe { set(&raw mut lookup, i32::from(level)) };
    // Safety: as above.
    unsafe { get(&raw mut lookup) }
}

/// The `SwordArtsParam` row an armament instance actually holds, through its own equipped gem.
///
/// # Safety
///
/// Game thread; `handle` must name a live weapon gaitem.
unsafe fn read_arts_id(module_base: usize, handle: &[u32; 4]) -> Option<u32> {
    // Safety: delegated to the shared record, which owns both hops.
    let mut lookup = unsafe { GaitemLookupResult::from_handle(module_base, handle[0]) }?;
    // Safety: as above.
    unsafe { lookup.sword_arts_id(module_base) }
}
