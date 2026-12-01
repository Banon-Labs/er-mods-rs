//! Reading the live character back out of the game -- the inverse of the importer.
//!
//! Every read produces an id, and naming an id is one call to the game's own getter
//! ([`crate::catalog::name_for`]), so no catalog inversion is needed.
//!
//! The scope is the loadout (worn, held, memorised, levelled), not every crafting material: the
//! share link carries its payload in the URL.
//!
//! Equipment slots are read through `CS::EquipGameData::GetParamIdInSlot`, the oracle the importer
//! verifies its writes with. An id that resolves to no name is dropped, never guessed at.

use er_build_import_core::catalog::Kind;
use er_build_import_core::equip::{
    AMMO_SLOTS, ARMAMENT_CHR_ASM_SLOTS, CHR_ASM_SLOT_ACCESSORY_1, CHR_ASM_SLOT_AMMO_1,
    CHR_ASM_SLOT_PROTECTOR_HEAD, POUCH_SLOTS, PROTECTOR_PARTS, QUICKBAR_SLOTS,
};
use er_build_import_core::plan::{ARMAMENT_LEVEL_STEP, split_armament_id};

use crate::catalog::{ReinforceLevels, name_for};
use crate::character::player_game_data;

// Every game address here is declared once in `er-game-base::rva`, shared with the importer's
// read-backs and `er-armament-icons`' gem chain. See that module for the out-parameter signatures.
use er_game_base::rva::{
    GET_EQUIP_MAGIC_ID_RVA as GET_EQUIP_MAGIC_ID,
    GET_EQUIPPED_GREATRUNE_RVA as GET_EQUIPPED_GREATRUNE,
    GET_MAGIC_SLOTS_COUNT_RVA as GET_MAGIC_SLOTS_COUNT,
    GET_PARAM_ID_IN_SLOT_RVA as GET_PARAM_ID_IN_SLOT,
    GET_PHYSIC_TEAR_BY_SLOT_RVA as GET_PHYSIC_TEAR_BY_SLOT, WORLD_CHR_MAN_GLOBAL_RVA,
    WORLD_CHR_MAN_PLAYER_INS_OFFSET,
};

use crate::gaitem::{GaitemLookupResult, worn_weapon_handle};

/// `CS::EquipMagicData` pointer inside `EquipGameData`.
const EQUIP_GAME_DATA_MAGIC_OFFSET: usize = 0x280;

/// `PlayerGameData` field offsets, bound to the upstream typed layout so a struct change fails the
/// build.
pub(crate) mod pgd {
    use eldenring::cs::PlayerGameData;

    pub const LEVEL: usize = core::mem::offset_of!(PlayerGameData, level);
    pub const VIGOR: usize = core::mem::offset_of!(PlayerGameData, vigor);
    pub const MIND: usize = core::mem::offset_of!(PlayerGameData, mind);
    pub const ENDURANCE: usize = core::mem::offset_of!(PlayerGameData, endurance);
    pub const STRENGTH: usize = core::mem::offset_of!(PlayerGameData, strength);
    pub const DEXTERITY: usize = core::mem::offset_of!(PlayerGameData, dexterity);
    pub const INTELLIGENCE: usize = core::mem::offset_of!(PlayerGameData, intelligence);
    pub const FAITH: usize = core::mem::offset_of!(PlayerGameData, faith);
    pub const ARCANE: usize = core::mem::offset_of!(PlayerGameData, arcane);
    pub const ARCHETYPE: usize = core::mem::offset_of!(PlayerGameData, archetype);
    /// The character's highest weapon upgrade level, maintained by the game for matchmaking. Raw
    /// `+0..=+25`, not a bucket -- `CS::ChrIns::CheckWeaponLevelMismatch` guards it with `< 0x1a`.
    pub const MATCHING_WEAPON_LEVEL: usize =
        core::mem::offset_of!(PlayerGameData, matching_weapon_level);
    pub const MAX_HP_FLASK: usize = core::mem::offset_of!(PlayerGameData, max_hp_flask);
    pub const MAX_FP_FLASK: usize = core::mem::offset_of!(PlayerGameData, max_fp_flask);

    // The name is a fixed UTF-16 array with no length field, bounded by its neighbours. Derived
    // here because `er_game_base::pgd` needs the `game-types` feature, which this crate does not
    // enable.
    pub const NAME: usize = core::mem::offset_of!(PlayerGameData, chr_type)
        + core::mem::size_of::<eldenring::cs::ChrType>();
    pub const NAME_LEN_U16: usize =
        (core::mem::offset_of!(PlayerGameData, gender) - NAME) / core::mem::size_of::<u16>();

    // The same two assertions `er_game_base::pgd` makes, so the two derivations cannot drift.
    const _: () = assert!(NAME == 0x9c);
    const _: () = assert!(NAME_LEN_U16 == 17);

    /// `PlayerGameData::gender`. Zero and one; the exporter maps it onto the planner's two bodies.
    pub const GENDER: usize = core::mem::offset_of!(PlayerGameData, gender);

    /// `PlayerGameData::face_data.face_data_buffer` -- the character's appearance, magic first.
    pub const FACE_DATA_BUFFER: usize = core::mem::offset_of!(PlayerGameData, face_data)
        + core::mem::offset_of!(eldenring::cs::FaceData, face_data_buffer);

    /// Its length: `FACE` + version + declared size + the payload itself.
    pub const FACE_DATA_BUFFER_LEN: usize = core::mem::size_of::<eldenring::cs::FaceDataBuffer>();

    // 288 bytes starting with `FACE`, asserted because a shorter blob in a share link would look
    // valid.
    const _: () = assert!(FACE_DATA_BUFFER_LEN == 0x120);
}

/// The four bytes every `FaceDataBuffer` begins with.
const FACE_DATA_MAGIC: [u8; 4] = *b"FACE";

/// Highest upgrade level `matching_weapon_level` can hold; above it the field is reported unknown.
const MATCHING_WEAPON_LEVEL_MAX: u8 = 25;

/// One equipped item, as the planner names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadSlot {
    /// Display name, straight from the game's own message repository.
    pub name: String,
    /// Affinity, for armaments only. `None` means Standard or not an armament.
    pub infusion: Option<String>,
    /// Ash of war on this armament, if the equipped gem resolved to one.
    pub weapon_art: Option<String>,
    /// Upgrade level for armaments on the game's scale (0..=25, or 0..=10 somber), which the
    /// planner's per-slot `upgrade` also uses. `None` for anything else.
    pub upgrade: Option<u16>,
    /// The engine's acquisition-order key (`EquipInventoryDataListEntry::sort_id`), or 0 for an
    /// equipment-slot read. The list is ordered by it so the planner's "Acquisition" sort agrees.
    pub sort_id: u32,
    /// The `EquipParamWeapon` row (affinity included, level stripped), armaments only.
    pub row_with_affinity: Option<u32>,
    /// The highest level this armament can reach (25 regular, 10 somber, 0 ammunition), measured
    /// off the live `ReinforceParamWeapon` table.
    pub max_upgrade: Option<u16>,
    /// The instance's whole `GaitemHandle`, as the engine stores it. Armaments only: it matches a
    /// carried copy to its equipment slot (copies share an id) and asks the instance for its gem.
    ///
    /// Never reassembled from parts: `(category << 28) | (1 << 31) | selector` drops bits 27:24 and
    /// resolves a different instance.
    pub gaitem_handle: Option<u32>,
    /// Position within its category, which is also the planner's `equipIndex` -- `None` for an
    /// item the character is merely carrying.
    pub equip_index: Option<u32>,
}

/// What one equipment slot held.
///
/// An occupied slot the message repository will not name is distinct from an empty one, so the
/// shortfall is counted.
enum SlotRead {
    /// Nothing equipped here.
    Empty,
    /// Something is equipped, and it could not be named.
    Unnamed,
    /// A named item.
    Item(ReadSlot),
}

/// The character, as the planner would describe it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharacterRead {
    /// Character name, from `PlayerGameData`.
    pub name: String,
    /// Starting class, or `None` when the archetype byte is not one of the ten.
    pub character_class: Option<String>,
    /// `rl` plus the eight attributes, in the planner's own key spelling (note `vit` is endurance).
    pub stats: Vec<(&'static str, i64)>,
    /// Highest weapon upgrade level on the character, which is what the planner's `weaponUpgrade`
    /// means. `None` when the field failed its sanity bound.
    pub weapon_upgrade: Option<u16>,
    /// Armaments the character is carrying, worn ones included and marked by their
    /// [`ReadSlot::equip_index`].
    pub armaments: Vec<ReadSlot>,
    /// Armour, keyed by [`PROTECTOR_PARTS`] -- again everything carried, not only what is worn.
    pub protectors: Vec<(&'static str, ReadSlot)>,
    /// Talismans, carried and worn.
    pub talismans: Vec<ReadSlot>,
    /// Memorised spells, in slot order.
    pub spells: Vec<ReadSlot>,
    /// Arrows and bolts worn, in `ChrAsmSlot` order -- `Arrow1, Bolt1, Arrow2, Bolt2`, as
    /// [`er_build_import_core::model::AMMO_POSITION_KEYS`]. `None` for an empty position. The
    /// backpack quiver is only counted ([`CharacterRead::carried_ammunition`]).
    pub ammo: Vec<Option<String>>,
    /// Quickbar contents by position, [`QUICKBAR_SLOTS`] long; `None` for an unassigned position.
    pub quickbar: Vec<Option<String>>,
    /// Pouch contents by position, [`POUCH_SLOTS`] long; `None` for an unassigned position.
    pub pouch: Vec<Option<String>>,
    /// Physick tears, in flask order; `None` for an empty half.
    pub crystal_tears: Vec<Option<String>>,
    /// Equipped great rune.
    pub great_rune: Option<String>,
    /// Whether the character is two-handing.
    pub two_handing: bool,
    /// Crimson and cerulean flask counts.
    pub flask_crimson: u32,
    pub flask_cerulean: u32,
    /// Memory slots the game reports, so a truncated spell list reads as a capacity limit.
    pub magic_capacity: u32,
    /// Slots that held an item whose id resolved to no name.
    pub unnamed_slots: usize,
    /// The character's appearance as the game holds it: the whole `FaceDataBuffer`, magic first.
    /// `None` when the read failed or the magic was wrong.
    pub face_data: Option<Vec<u8>>,
    /// `PlayerGameData::gender`, which is what the exported appearance's `bodyType` is set from.
    ///
    /// Not derivable from the face buffer; the planner's AOB importer hardcodes `bodyType: "A"`.
    pub gender: u8,
    /// Arrows and bolts carried. Counted, not exported (see `read_carried`).
    pub carried_ammunition: usize,
    /// Consumables, crafting materials and key items carried. Counted, not exported: the planner
    /// models only the quickbar ones, and they would bloat the URL.
    pub carried_goods: usize,
    /// Whether the carried-inventory read ran. `false` means the lists are the worn loadout only.
    pub read_whole_inventory: bool,
}

type ParamInSlotFn = unsafe extern "system" fn(usize, i32) -> i32;
type OutParamGetterFn = unsafe extern "system" fn(usize, *mut i32, i32) -> *mut i32;
type MagicIdFn = unsafe extern "system" fn(usize, i32) -> i32;
type SlotsCountFn = unsafe extern "system" fn(usize, usize) -> u32;

/// Read one equipment slot and name it.
///
/// `GetParamIdInSlot` answers with the instance's id, which for an armament carries the level in
/// its last two digits (`16110217` = Cross-Naginata + Keen `200` + `17`). `EquipParamWeapon` has
/// only `16110200`, and the name getter is an exact `MsgRepositoryImp::LookupEntry`, so the level
/// comes off first.
///
/// # Safety
///
/// Game thread, `egd` live, `msg` a live `MsgRepositoryImp*`.
unsafe fn read_slot(
    get: ParamInSlotFn,
    module_base: usize,
    msg: usize,
    egd: usize,
    slot: i32,
    kind: Kind,
    equip_index: Option<u32>,
) -> SlotRead {
    // The getter is resolved once by `read_character`, which refuses the whole export when it has
    // no mapping, rather than exporting a character wearing nothing.
    // Safety: the caller's contract.
    let raw = unsafe { get(egd, slot) };
    // Empty reads as -1, and the engine uses large sentinels for "nothing".
    let Ok(param_id) = u32::try_from(raw) else {
        return SlotRead::Empty;
    };
    if param_id == 0 || param_id == u32::MAX {
        return SlotRead::Empty;
    }
    let (row_id, infusion, upgrade) = if kind == Kind::Weapon {
        let split = split_armament_id(param_id);
        // An empty hand reads as row 110000 ("Unarmed"); see `UNARMED_ARMAMENT_ROW`.
        if split.row == UNARMED_ARMAMENT_ROW {
            return SlotRead::Empty;
        }
        // Verbatim: the planner's per-slot `upgrade` is on the game's scale too. Only its
        // character-wide `weaponUpgrade` is on the regular scale, written from
        // `matching_weapon_level`.
        (split.row, split.infusion, Some(split.level))
    } else {
        (param_id, None, None)
    };
    // Safety: the caller's contract carries through.
    let Some(name) = (unsafe { name_for(kind, msg, module_base, row_id) }) else {
        return SlotRead::Unnamed;
    };
    let (weapon_art, gaitem_handle) = if kind == Kind::Weapon {
        // Safety: same context; the whole chain is null-checked inside.
        let row_with_affinity = param_id / ARMAMENT_LEVEL_STEP * ARMAMENT_LEVEL_STEP;
        let facts = weapon_facts_for(row_with_affinity);
        let ashes = ash_of_war_arts_rows();
        let art = unsafe {
            read_weapon_art(
                module_base,
                msg,
                slot,
                facts.map(|facts| facts.default_arts),
                facts.map(|facts| facts.wep_type),
                &ashes,
            )
        };
        // Safety: as above -- one read of the player singleton and one engine getter.
        let handle = unsafe { worn_armament_handle(module_base, slot) };
        (art, handle)
    } else {
        (None, None)
    };
    SlotRead::Item(ReadSlot {
        name,
        infusion: infusion.map(str::to_owned),
        weapon_art,
        sort_id: 0,
        upgrade,
        row_with_affinity: (kind == Kind::Weapon)
            .then(|| param_id / ARMAMENT_LEVEL_STEP * ARMAMENT_LEVEL_STEP),
        max_upgrade: None,
        equip_index,
        gaitem_handle,
    })
}

/// The gaitem handle of the armament worn in `slot`, as `(selector, category)`.
///
/// The pair inventory entries carry, so the merge can tell the worn copy from its twins.
///
/// # Safety
///
/// Game thread; `module_base` the loaded image base.
unsafe fn worn_armament_handle(module_base: usize, slot: i32) -> Option<u32> {
    // Safety: fault-checked reads of the singleton slot and one offset inside it.
    let world = unsafe {
        er_game_base::mem::safe_read_usize(er_game_base::mem::game_data_addr(
            module_base,
            WORLD_CHR_MAN_GLOBAL_RVA,
            "WORLD_CHR_MAN_GLOBAL_RVA",
        ))
    }?;
    if world == 0 {
        return None;
    }
    // Safety: as above.
    let player =
        unsafe { er_game_base::mem::safe_read_usize(world + WORLD_CHR_MAN_PLAYER_INS_OFFSET) }?;
    if player == 0 {
        return None;
    }
    // Safety: the caller's contract; the slot came from the caller's fixed table.
    unsafe { worn_weapon_handle(module_base, player, slot) }
}

/// The ash of war on the armament in `slot`, named -- see [`worn_armament`] for how it is read.
///
/// # Safety
///
/// Game thread; `module_base` the loaded image base and `msg` a live `MsgRepositoryImp*`.
unsafe fn read_weapon_art(
    module_base: usize,
    msg: usize,
    slot: i32,
    default_arts: Option<u32>,
    wep_type: Option<u16>,
    ashes: &std::collections::BTreeSet<u32>,
) -> Option<String> {
    // Safety: the caller's contract.
    let worn = unsafe { worn_armament(module_base, slot) }?;
    let arts_id = worn.arts_id?;
    // The same tests the carried read applies -- see `is_ash_of_war` and `mounted_ash`.
    if !is_ash_of_war(arts_id, default_arts, ashes) {
        return None;
    }
    if let Some(wep_type) = wep_type
        && let Some(handle) = unsafe { worn_armament_handle(module_base, slot) }
        // Safety: the handle is the engine's own.
        && let Some(mut lookup) = unsafe { GaitemLookupResult::from_handle(module_base, handle) }
        // Safety: as above.
        && let Some(gem_row) = unsafe { lookup.mounted_gem_row(module_base) }
        && !crate::gem_mount::gem_can_mount(gem_row, wep_type)
    {
        return None;
    }
    // Safety: as above.
    unsafe { name_for(Kind::AshOfWar, msg, module_base, arts_id) }
}

/// What the armament worn in `slot` actually is: the instance's own item id, and the
/// `SwordArtsParam` row it carries. Both, so a wrong ash and a wrong armament are told apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WornArmament {
    /// Category-tagged item id of the instance in the slot.
    pub item_id: u32,
    /// The `SwordArtsParam` row it carries, or `None` when it reports none.
    pub arts_id: Option<u32>,
}

impl WornArmament {
    /// The upgrade level the player sees on this armament, read off the id's last two digits.
    ///
    /// Not `GaitemLookupResult::GetReinforcement`, which can read 25 on a weapon the player sees as
    /// +0. The menu renders from the id: `12531125` is base `12530000` + Blood `1100` + `25`.
    #[must_use]
    pub fn level(self) -> u16 {
        (self.item_id % 100) as u16
    }

    /// The armament's identity without its upgrade level: base row plus affinity.
    ///
    /// The game's normalisation (`EquipParamWeapon::GetEntry` looks up `(paramId / 100) * 100`).
    #[must_use]
    pub fn armament_identity(self) -> u32 {
        self.item_id / 100 * 100
    }
}

/// Read the armament worn in `slot`, or `None` when the slot is empty.
///
/// Three native hops: slot -> gaitem handle -> instance -> gem. Deriving the arts id from the
/// weapon id (`arts_id * 100`) misses gems not numbered that way.
///
/// `slot` uses the [`ARMAMENT_CHR_ASM_SLOTS`] / `GetParamIdInSlot` numbering; the handle getter
/// reads `chrAsm->equipmentGaItemHandles[slot]`.
///
/// # Safety
///
/// Game thread; `module_base` the loaded image base.
pub unsafe fn worn_armament(module_base: usize, slot: i32) -> Option<WornArmament> {
    let player = {
        // Safety: a fault-checked read of the singleton slot and one offset inside it.
        let world = unsafe {
            er_game_base::mem::safe_read_usize(er_game_base::mem::game_data_addr(
                module_base,
                WORLD_CHR_MAN_GLOBAL_RVA,
                "WORLD_CHR_MAN_GLOBAL_RVA",
            ))
        }?;
        if world == 0 {
            return None;
        }
        // Safety: as above.
        let player =
            unsafe { er_game_base::mem::safe_read_usize(world + WORLD_CHR_MAN_PLAYER_INS_OFFSET) }?;
        if player == 0 {
            return None;
        }
        player
    };
    // Safety: the caller's contract; the slot came from the caller's fixed table.
    let handle = unsafe { worn_weapon_handle(module_base, player, slot) }?;
    // Safety: as above. The record is the engine's own length (see `crate::gaitem`).
    let mut lookup = unsafe { GaitemLookupResult::from_handle(module_base, handle) }?;
    // Safety: as above.
    let arts_id = unsafe { lookup.sword_arts_id(module_base) };
    Some(WornArmament {
        item_id: lookup.item_id,
        arts_id,
    })
}

/// The `SwordArtsParam` row the armament in `slot` is actually holding, by way of its equipped gem.
///
/// # Safety
///
/// Game thread; `module_base` the loaded image base.
pub unsafe fn equipped_weapon_arts_id(module_base: usize, slot: i32) -> Option<u32> {
    // Safety: the caller's contract.
    unsafe { worn_armament(module_base, slot) }?.arts_id
}

/// Read the whole character.
///
/// `None` only when the character is not in the world; finer failures leave a field empty and are
/// counted in [`CharacterRead::unnamed_slots`].
///
/// # Safety
///
/// Game task thread, params streamed, character in the world -- the same three preconditions the
/// importer's `tick` checks before it runs.
pub unsafe fn read_character(module_base: usize, msg: usize, egd: usize) -> Option<CharacterRead> {
    // Safety: the caller's contract.
    let pgd = unsafe { player_game_data() }?;
    // Resolved once: without it the character cannot be read at all, and a document of a
    // character wearing nothing could be uploaded and shared.
    let param_in_slot = crate::native::resolve(
        module_base,
        GET_PARAM_ID_IN_SLOT,
        "CS::EquipGameData::GetParamIdInSlot",
    )?;
    // Safety: resolved for the running build immediately above.
    let param_in_slot: ParamInSlotFn = unsafe { core::mem::transmute(param_in_slot) };
    let mut out = CharacterRead::default();

    // Safety: plain reads of live save data at offsets bound to the upstream typed layout.
    unsafe {
        let read_i32 = |offset: usize| *((pgd + offset) as *const i32) as i64;
        out.stats = vec![
            ("rl", read_i32(pgd::LEVEL)),
            ("vig", read_i32(pgd::VIGOR)),
            ("mnd", read_i32(pgd::MIND)),
            // The planner calls Endurance "vit".
            ("vit", read_i32(pgd::ENDURANCE)),
            ("str", read_i32(pgd::STRENGTH)),
            ("dex", read_i32(pgd::DEXTERITY)),
            ("int", read_i32(pgd::INTELLIGENCE)),
            ("fth", read_i32(pgd::FAITH)),
            ("arc", read_i32(pgd::ARCANE)),
        ];
        let archetype = *((pgd + pgd::ARCHETYPE) as *const u8);
        out.character_class =
            er_build_import_core::class::class_for_archetype(archetype).map(str::to_owned);
        let upgrade = *((pgd + pgd::MATCHING_WEAPON_LEVEL) as *const u8);
        out.weapon_upgrade = (upgrade <= MATCHING_WEAPON_LEVEL_MAX).then_some(u16::from(upgrade));
        out.flask_crimson = u32::from(*((pgd + pgd::MAX_HP_FLASK) as *const u8));
        out.flask_cerulean = u32::from(*((pgd + pgd::MAX_FP_FLASK) as *const u8));
    }
    // Safety: fault-checked, so an unmapped page yields a short name rather than a fault.
    out.name = unsafe { read_character_name(pgd) };
    // Safety: as above -- a fault-checked read of a fixed-length field at a derived offset.
    out.face_data = unsafe { read_face_data(pgd) };
    // Safety: a fault-checked one-byte read at the upstream-bound `gender` offset.
    out.gender = unsafe { er_game_base::mem::safe_read_u8(pgd + pgd::GENDER).unwrap_or_default() };

    let mut unnamed = 0usize;

    // Armaments, in the planner's index order rather than the engine's interleaved one.
    for (equip_index, slot) in ARMAMENT_CHR_ASM_SLOTS.into_iter().enumerate() {
        let equip_index = equip_index as u32;
        // Safety: the caller's contract.
        let read = unsafe {
            read_slot(
                param_in_slot,
                module_base,
                msg,
                egd,
                slot,
                Kind::Weapon,
                Some(equip_index),
            )
        };
        match read {
            SlotRead::Item(item) => out.armaments.push(item),
            SlotRead::Unnamed => unnamed += 1,
            SlotRead::Empty => {}
        }
    }
    // Armour: head, chest, hands, legs, consecutive from ProtectorHead.
    for (offset, part) in PROTECTOR_PARTS.into_iter().enumerate() {
        let slot = CHR_ASM_SLOT_PROTECTOR_HEAD + offset as i32;
        // Safety: as above.
        let read = unsafe {
            read_slot(
                param_in_slot,
                module_base,
                msg,
                egd,
                slot,
                Kind::Protector,
                Some(0),
            )
        };
        match read {
            SlotRead::Item(item) => out.protectors.push((part, item)),
            SlotRead::Unnamed => unnamed += 1,
            SlotRead::Empty => {}
        }
    }
    // Talismans.
    for index in 0..4i32 {
        let slot = CHR_ASM_SLOT_ACCESSORY_1 + index;
        // Safety: as above.
        let read = unsafe {
            read_slot(
                param_in_slot,
                module_base,
                msg,
                egd,
                slot,
                Kind::Talisman,
                Some(index as u32),
            )
        };
        match read {
            SlotRead::Item(item) => out.talismans.push(item),
            SlotRead::Unnamed => unnamed += 1,
            SlotRead::Empty => {}
        }
    }

    // Ammunition, in the engine's order `Arrow1 = 6, Bolt1 = 7, Arrow2 = 8, Bolt2 = 9` (the
    // planner groups them, so the shared table's order is used). `Kind::Ammo`: arrows carry no
    // level digits and no ash.
    for index in 0..AMMO_SLOTS {
        let slot = CHR_ASM_SLOT_AMMO_1 + index as i32;
        // Safety: as above.
        let read = unsafe {
            read_slot(
                param_in_slot,
                module_base,
                msg,
                egd,
                slot,
                Kind::Ammo,
                // Ammo has no `equipIndex`; the position is the key.
                None,
            )
        };
        out.ammo.push(match read {
            SlotRead::Item(item) => Some(item.name),
            SlotRead::Unnamed => {
                unnamed += 1;
                None
            }
            SlotRead::Empty => None,
        });
    }

    // Quickbar and pouch, read straight out of `EquipGameData::equipmentEntries`.
    // Safety: fault-checked reads at compiler-derived offsets pinned to the engine's getter
    // (see `entries`).
    unsafe { read_quick_and_pouch(module_base, msg, egd, &mut out, &mut unnamed) };

    // Spells. The capacity is asked for: it counts Memory Stones and talismans, clamped to 14.
    // Safety: one pointer read at the verified EquipGameData offset.
    let emd = unsafe { *((egd + EQUIP_GAME_DATA_MAGIC_OFFSET) as *const usize) };
    // Resolved only once magic data exists. A refusal looks like a character with no spells, so
    // `crate::native` logs it.
    if emd != 0
        && let Ok([slots_count, magic_id]) = crate::native::resolve_all(
            module_base,
            [
                (
                    GET_MAGIC_SLOTS_COUNT,
                    "CS::EquipMagicData::GetMagicSlotsCount",
                ),
                (GET_EQUIP_MAGIC_ID, "GetEquipMagicId"),
            ],
        )
    {
        // Safety: both addresses were resolved for the running build immediately above.
        let slots_count: SlotsCountFn = unsafe { core::mem::transmute(slots_count) };
        // Safety: as above.
        let magic_id: MagicIdFn = unsafe { core::mem::transmute(magic_id) };
        // Safety: a null SpecialEffect means "derive it from the player".
        out.magic_capacity = unsafe { slots_count(emd, 0) };
        for slot in 0..out.magic_capacity.min(i32::MAX as u32) as i32 {
            // Safety: slot is within the capacity the engine just reported.
            let raw = unsafe { magic_id(emd, slot) };
            let Ok(row_id) = u32::try_from(raw) else {
                continue;
            };
            if row_id == 0 || row_id == u32::MAX {
                continue;
            }
            // Safety: the caller's contract.
            match unsafe { name_for(Kind::Spell, msg, module_base, row_id) } {
                Some(name) => out.spells.push(ReadSlot {
                    name,
                    infusion: None,
                    weapon_art: None,
                    // Memorisation order is `equip_index`; a spell has no acquisition key.
                    sort_id: 0,
                    upgrade: None,
                    row_with_affinity: None,
                    max_upgrade: None,
                    equip_index: Some(slot as u32),
                    gaitem_handle: None,
                }),
                None => unnamed += 1,
            }
        }
    }

    // Physick. The field holds category-tagged ids (e.g. `0x40001FC1`), so the nibble is masked
    // off before naming. Out-parameter getter. A refusal pushes `None`, the same as an empty flask:
    // `Vec<Option<String>>` has no third state, and `crate::native` has logged it.
    let get_tear = crate::native::resolve(
        module_base,
        GET_PHYSIC_TEAR_BY_SLOT,
        "CS::EquipGameData::GetPhysicTearBySlot",
    );
    for index in 0..2i32 {
        let tear = get_tear.and_then(|get_tear| {
            // Safety: resolved for the running build immediately above.
            let get_tear: OutParamGetterFn = unsafe { core::mem::transmute(get_tear) };
            let mut raw = -1i32;
            // Safety: our own slot, and the getter writes exactly one int through it.
            unsafe { get_tear(egd, &raw mut raw, index) };
            u32::try_from(raw)
                .ok()
                .filter(|id| *id != 0 && *id != u32::MAX)
                // Safety: the caller's contract.
                .and_then(|id| unsafe {
                    name_for(Kind::Tool, msg, module_base, id & ITEM_ID_ROW_MASK)
                })
        });
        out.crystal_tears.push(tear);
    }

    // Great rune. Three arguments: the wrapper never writes R8, so the slot passes through to
    // `GetEquippedGreatrune(EquipItemData*, int *out, int slot)`
    // (`*out = -1; if (slot == 0 && ...)`).
    out.great_rune = crate::native::resolve(
        module_base,
        GET_EQUIPPED_GREATRUNE,
        "CS::EquipItemData::GetEquippedGreatrune",
    )
    .and_then(|get_rune| {
        // Safety: resolved for the running build immediately above.
        let get_rune: OutParamGetterFn = unsafe { core::mem::transmute(get_rune) };
        let mut rune = -1i32;
        // Safety: as above.
        unsafe { get_rune(egd, &raw mut rune, 0) };
        u32::try_from(rune)
            .ok()
            .filter(|id| *id != 0 && *id != u32::MAX)
            // Safety: the caller's contract.
            .and_then(|id| unsafe {
                name_for(Kind::GreatRune, msg, module_base, id & ITEM_ID_ROW_MASK)
            })
    });

    // Two-handing, from `ChrAsm::equipment.arm_style`.
    // Safety: a read of one enum-sized field at an offset bound to the upstream layout.
    out.two_handing = unsafe { read_arm_style(egd) }.is_some_and(|style| {
        style == ARM_STYLE_LEFT_BOTH_HANDS || style == ARM_STYLE_RIGHT_BOTH_HANDS
    });

    out.unnamed_slots = unnamed;
    // Safety: the caller's contract -- game task thread, params streamed, live `egd`/`msg`.
    unsafe { read_carried(module_base, msg, egd, &mut out) };
    Some(out)
}

/// `EquipGameData::equipmentEntries`, and the two runs of it the quickbar and the pouch occupy.
///
/// A wrong field offset returns the neighbouring field silently, so these agree three ways:
///
/// 1. `offset_of!` over the upstream `ChrAsmEquipEntries` / `EquipGameData`.
/// 2. `CS::EquipGameData::GetItemIdByQuickSlotIndex` (`0x140247ee0`) is `add rcx, 0x348` and a tail
///    call to `0x14024ba10` (`cmp r8d, 9 / ja / lea eax, [r8+0x16] / mov eax, [rcx+r8*4]`); the
///    pouch reader two instructions later uses `cmp r8d, 5 / lea eax, [r8+0x20]`. Byte-identical in
///    `eldenring-deobf.bin` (1.16.2) and `eldenring-deobf-1.17.bin`.
/// 3. The 38 `int`s end at `0x348 + 0x98 = 0x3e0`, and `EquipGameData::physicTears` at `0x3e4` is
///    proven at runtime by `equip_native::EQUIP_GAME_DATA_PHYSIC_TEARS`.
///
/// The `assert!`s check (1) against (2).
mod entries {
    use eldenring::cs::{ChrAsmEquipEntries, EquipGameData};
    use er_build_import_core::equip::{CHR_ASM_SLOT_QUICK_BASE, QUICKBAR_SLOTS};

    /// `EquipGameData::equipmentEntries`.
    pub const BASE: usize = core::mem::offset_of!(EquipGameData, equipment_entries);
    /// `ChrAsmEquipEntries::quickItem1`, i.e. `ChrAsmSlot` `0x16`.
    pub const QUICKBAR: usize = BASE + core::mem::offset_of!(ChrAsmEquipEntries, quick_tems);
    /// `ChrAsmEquipEntries::pouch1`, i.e. `ChrAsmSlot` `0x20`.
    pub const POUCH: usize = BASE + core::mem::offset_of!(ChrAsmEquipEntries, pouch);
    /// One entry: a category-tagged item id.
    pub const STRIDE: usize = core::mem::size_of::<u32>();

    /// `ChrAsmSlot` of quickbar position 0, as an array index.
    const QUICKBAR_ENTRY: usize = CHR_ASM_SLOT_QUICK_BASE as usize;

    // Engine literals from the doc comment above, against the compiler's values.
    const _: () = assert!(BASE == 0x348);
    const _: () = assert!(QUICKBAR_ENTRY == 0x16);
    const _: () = assert!(QUICKBAR == BASE + QUICKBAR_ENTRY * STRIDE);
    // The pouch follows the quickbar with no gap, so the planner's `equipIndex` axis (`0..10`
    // quickbar, `10..16` pouch) is contiguous.
    const _: () = assert!(POUCH == QUICKBAR + QUICKBAR_SLOTS * STRIDE);
    const _: () = assert!(POUCH == BASE + 0x20 * STRIDE);
}

/// The item-category nibble of a category-tagged item id, and the value that means goods.
///
/// `ItemCategory::Goods = 4`, top four bits. Quickbar and pouch entries are goods rows; anything
/// else would be misnamed by the goods getter.
const ITEM_ID_CATEGORY_MASK: u32 = 0xF000_0000;
const ITEM_ID_CATEGORY_GOODS: u32 = 0x4000_0000;

/// What one `ChrAsmEquipEntries` position held, as [`SlotRead`] without the payload.
enum EntryRead {
    /// Nothing assigned here.
    Empty,
    /// Something is assigned, and it could not be named.
    Unnamed,
    /// A named item.
    Named(String),
}

/// Read one `ChrAsmEquipEntries` position and name it.
///
/// # Safety
///
/// Game thread, `egd` live, `msg` a live `MsgRepositoryImp*`.
unsafe fn read_entry(module_base: usize, msg: usize, address: usize) -> EntryRead {
    // Safety: fault-checked; an unmapped page answers `None`.
    let Some(raw) = (unsafe { er_game_base::mem::safe_read_i32(address) }) else {
        return EntryRead::Empty;
    };
    // Reinterpreted, not converted: the field is an `OptionalItemId` (`u32`, category in the top
    // nibble) and the fault-checked reader returns `i32`; `try_from` would reject the Gem tag
    // `0x8`. The empty sentinel is `OptionalItemId::NONE`, tested by value below.
    let item_id = raw as u32;
    if item_id == 0 || item_id == u32::MAX {
        return EntryRead::Empty;
    }
    if item_id & ITEM_ID_CATEGORY_MASK != ITEM_ID_CATEGORY_GOODS {
        // Not empty and not nameable by this getter: counted.
        return EntryRead::Unnamed;
    }
    // Safety: the caller's contract.
    match unsafe { name_for(Kind::Tool, msg, module_base, item_id & ITEM_ID_ROW_MASK) } {
        Some(name) => EntryRead::Named(name),
        None => EntryRead::Unnamed,
    }
}

/// Fill [`CharacterRead::quickbar`] and [`CharacterRead::pouch`], counting what could not be named.
///
/// Full length with holes: the index is the `equipIndex` the planner will be given.
///
/// # Safety
///
/// Game thread, `egd` a live `EquipGameData*`, `msg` a live `MsgRepositoryImp*`.
unsafe fn read_quick_and_pouch(
    module_base: usize,
    msg: usize,
    egd: usize,
    out: &mut CharacterRead,
    unnamed: &mut usize,
) {
    for (base, count, into) in [
        (entries::QUICKBAR, QUICKBAR_SLOTS, &mut out.quickbar),
        (entries::POUCH, POUCH_SLOTS, &mut out.pouch),
    ] {
        for index in 0..count {
            // Safety: the caller's contract; one entry of a fixed-size array at a compiler-derived,
            // asserted offset.
            let read =
                unsafe { read_entry(module_base, msg, egd + base + index * entries::STRIDE) };
            into.push(match read {
                EntryRead::Named(name) => Some(name),
                EntryRead::Unnamed => {
                    *unnamed += 1;
                    None
                }
                EntryRead::Empty => None,
            });
        }
    }
}

/// Read the character's name out of `PlayerGameData`.
///
/// Stops at the first NUL and at the field's own bound.
///
/// # Safety
///
/// `pgd` must be a live `PlayerGameData*`.
pub(crate) unsafe fn read_character_name(pgd: usize) -> String {
    let mut units = Vec::with_capacity(pgd::NAME_LEN_U16);
    for index in 0..pgd::NAME_LEN_U16 {
        // Safety: fault-checked; an unreadable address ends the name instead of faulting.
        let Some(unit) = (unsafe { er_game_base::mem::safe_read_u16(pgd + pgd::NAME + index * 2) })
        else {
            break;
        };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16(&units).unwrap_or_default()
}

/// Everything in the character's inventory, named -- the backpack, not just what is worn.
///
/// A second pass: the inventory is the list and the equipment slots annotate it (a worn item is in
/// the inventory too). If the inventory cannot be read the loadout still exports;
/// [`CharacterRead::read_whole_inventory`] says which happened.
///
/// Goods are counted into [`CharacterRead::carried_goods`], not exported. Gems are skipped: the
/// ash that matters is exported with its armament.
///
/// # Safety
///
/// Game task thread, params streamed, `egd` a live `EquipGameData*` and `msg` a live
/// `MsgRepositoryImp*`.
unsafe fn read_carried(module_base: usize, msg: usize, egd: usize, out: &mut CharacterRead) {
    use eldenring::cs::{EquipGameData, EquipInventoryData, ItemCategory};

    /// `EquipGameData::equip_inventory_data`, from the upstream typed layout.
    const INVENTORY_OFFSET: usize = core::mem::offset_of!(EquipGameData, equip_inventory_data);

    // Safety: the caller's contract; the inventory is a by-value member of `egd`.
    let inventory = unsafe { &*((egd + INVENTORY_OFFSET) as *const EquipInventoryData) }
        .items_data
        .items();

    let parts = protector_parts();
    let facts = weapon_facts();
    let ashes = ash_of_war_arts_rows();
    let levels = ReinforceLevels::read();
    let mut maxima: std::collections::BTreeMap<u32, u16> = std::collections::BTreeMap::new();
    let mut armaments = Vec::new();
    let mut protectors: Vec<(&'static str, ReadSlot)> = Vec::new();
    let mut talismans = Vec::new();

    for entry in inventory {
        let item_id = entry.item_id;
        let row = item_id.param_id();
        match item_id.category() {
            ItemCategory::Weapon => {
                let split = split_armament_id(row);
                // Ammunition is not an armament: arrows are `EquipParamWeapon` rows (68 of 123
                // entries in the first whole-inventory export), and the planner keeps ammo in
                // `items.ammo`, dropping it from `inventory`.
                let known = facts.get(&split.row_with_affinity).copied();
                if known.is_some_and(|facts| is_ammunition(facts.wep_type)) {
                    out.carried_ammunition += 1;
                    continue;
                }
                // Safety: the caller's contract carries through.
                let Some(name) = (unsafe { name_for(Kind::Weapon, msg, module_base, split.row) })
                else {
                    continue;
                };
                if split.row == UNARMED_ARMAMENT_ROW {
                    continue;
                }
                // The raw 32 bits off the entry: `EquipInventoryDataListEntry` is `#[repr(C)]` with
                // the handle first.
                // Safety: `entry` is a live engine record and the read is of its first word.
                let handle = unsafe {
                    *(std::ptr::from_ref::<eldenring::cs::EquipInventoryDataListEntry>(entry)
                        .cast::<u32>())
                };
                // Safety: an engine-owned handle; the lookup chain is null-checked inside.
                let weapon_art = unsafe {
                    mounted_ash(
                        module_base,
                        msg,
                        handle,
                        known.map(|facts| facts.default_arts),
                        known.map(|facts| facts.wep_type),
                        &ashes,
                    )
                };
                let (copies, clamped) = copies_of(entry.quantity);
                if clamped {
                    crate::log_line(&format!(
                        "[build-export] {name:?} says it is held {} times; exporting {MAX_COPIES_PER_ENTRY}",
                        entry.quantity
                    ));
                }
                let slot = ReadSlot {
                    name,
                    infusion: split.infusion.map(str::to_owned),
                    weapon_art,
                    upgrade: Some(split.level),
                    sort_id: entry.sort_id,
                    row_with_affinity: Some(split.row_with_affinity),
                    max_upgrade: Some(max_upgrade(&levels, &mut maxima, split.row_with_affinity)),
                    equip_index: None,
                    gaitem_handle: Some(handle),
                };
                armaments.extend(std::iter::repeat_n(slot, copies as usize));
            }
            ItemCategory::Protector => {
                // Safety: as above.
                let Some(name) = (unsafe { name_for(Kind::Protector, msg, module_base, row) })
                else {
                    continue;
                };
                let Some(part) = parts.get(&row).copied() else {
                    continue;
                };
                let (copies, _) = copies_of(entry.quantity);
                let slot = (
                    part,
                    ReadSlot {
                        name,
                        infusion: None,
                        weapon_art: None,
                        upgrade: None,
                        sort_id: entry.sort_id,
                        row_with_affinity: None,
                        max_upgrade: None,
                        equip_index: None,
                        gaitem_handle: None,
                    },
                );
                protectors.extend(std::iter::repeat_n(slot, copies as usize));
            }
            ItemCategory::Accessory => {
                // Safety: as above.
                let Some(name) = (unsafe { name_for(Kind::Talisman, msg, module_base, row) })
                else {
                    continue;
                };
                let (copies, _) = copies_of(entry.quantity);
                let slot = ReadSlot {
                    name,
                    infusion: None,
                    weapon_art: None,
                    upgrade: None,
                    sort_id: entry.sort_id,
                    row_with_affinity: None,
                    max_upgrade: None,
                    equip_index: None,
                    gaitem_handle: None,
                };
                talismans.extend(std::iter::repeat_n(slot, copies as usize));
            }
            ItemCategory::Goods => out.carried_goods += 1,
            ItemCategory::Gem => {}
        }
    }

    // Acquisition order is `sort_id`, the counter the engine's "Order of Acquisition" uses; the
    // array is in slot order. The planner renders the order this export writes.
    armaments.sort_by_key(|item| item.sort_id);
    talismans.sort_by_key(|item| item.sort_id);
    protectors.sort_by_key(|(_, item)| item.sort_id);

    // Every copy is exported: two identical armaments is how one weapon is dual-wielded.
    crate::log_line(&format!(
        "[build-export] inventory: {} armament rows, {} talisman rows, {} armour rows (a stacked \
         entry is expanded into one row per copy, the way the equipment menu draws it)",
        armaments.len(),
        talismans.len(),
        protectors.len(),
    ));

    out.read_whole_inventory = true;
    out.armaments = merge_worn(
        core::mem::take(&mut out.armaments),
        armaments,
        |worn, held| worn.gaitem_handle.is_some() && worn.gaitem_handle == held.gaitem_handle,
    );
    out.talismans = merge_worn(
        core::mem::take(&mut out.talismans),
        talismans,
        |worn, held| worn.name == held.name,
    );

    let worn_protectors = core::mem::take(&mut out.protectors);
    for part in PROTECTOR_PARTS {
        let worn: Vec<ReadSlot> = worn_protectors
            .iter()
            .filter(|(worn_part, _)| *worn_part == part)
            .map(|(_, slot)| slot.clone())
            .collect();
        let held: Vec<ReadSlot> = protectors
            .iter()
            .filter(|(held_part, _)| *held_part == part)
            .map(|(_, slot)| slot.clone())
            .collect();
        for slot in merge_worn(worn, held, |worn, held| worn.name == held.name) {
            out.protectors.push((part, slot));
        }
    }
}

/// Every `SwordArtsParam` row that some `EquipParamGem` row grants -- i.e. every skill that is an
/// ash of war, as opposed to a skill an armament simply has.
///
/// `GetSwordArtsParamIdForWeapon` answers for every armament: with a gem, the gem's
/// `swordArtsParamId`; without, the armament's own (`Ringed Finger` -> `Claw Flick`, `Rivers of
/// Blood` -> `Corpse Piler`, unique armaments, or an empty ash slot). Exporting that as `weaponArt`
/// names something the planner cannot resolve and its page throws, so the export checks the gem
/// table, as the planner's own ash list does.
fn ash_of_war_arts_rows() -> std::collections::BTreeSet<u32> {
    use eldenring::cs::{EquipParamGem, SoloParamRepository};
    use fromsoftware_shared::FromStatic;

    let mut rows = std::collections::BTreeSet::new();
    // Safety: read-only enumeration behind the populated-singleton check.
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
        return rows;
    };
    for (_, row) in repo.rows::<EquipParamGem>() {
        // Row 0 stays in: `No Skill` is a mountable ash.
        if let Ok(arts_id) = u32::try_from(row.sword_arts_param_id()) {
            rows.insert(arts_id);
        }
    }
    rows
}

/// [`WeaponFacts`] for one armament row, for the worn read.
fn weapon_facts_for(row_with_affinity: u32) -> Option<WeaponFacts> {
    use eldenring::cs::{EquipParamWeapon, SoloParamRepository};
    use fromsoftware_shared::FromStatic;

    // Safety: read-only row access behind the populated-singleton check.
    let repo = (unsafe { SoloParamRepository::instance() }).ok()?;
    repo.rows::<EquipParamWeapon>()
        .find(|(id, _)| *id == row_with_affinity)
        .map(|(_, row)| WeaponFacts {
            wep_type: row.wep_type(),
            default_arts: u32::try_from(row.sword_arts_param_id()).unwrap_or_default(),
        })
}

/// How many copies of an item one inventory entry stands for.
///
/// The menu draws `quantity` rows, so one entry saying five is expanded to five. The bound is a
/// sanity rail: a five-figure gear quantity is a bad read. The caller logs a clamp.
const MAX_COPIES_PER_ENTRY: u32 = 999;

/// The number of rows one entry becomes, and whether that number had to be clamped.
fn copies_of(quantity: u32) -> (u32, bool) {
    let wanted = quantity.max(1);
    (
        wanted.min(MAX_COPIES_PER_ENTRY),
        wanted > MAX_COPIES_PER_ENTRY,
    )
}

/// `EquipParamWeapon::wepType` values that are ammunition rather than armaments.
///
/// The field sits at row offset 422; all 3554 weapon rows were tabulated against their names
/// (`scripts/regulation-params.py` + `scripts/er-item-name.py`): 81 `Arrow`, 83 `Great Arrow`,
/// 85 `Bolt`, 86 `Ballista Bolt`, and no other type has any of those. 33 is `Unarmed`.
const AMMUNITION_WEAPON_TYPES: [u16; 4] = [81, 83, 85, 86];

/// Whether a `wepType` is one of the four ammunition types.
///
/// [`crate::catalog::Quivers`] classifies the same rows by `weaponCategory` and compares, standing
/// in for the offset pin `EQUIP_PARAM_WEAPON_ST`'s private fields prevent.
pub(crate) fn is_ammunition(wep_type: u16) -> bool {
    AMMUNITION_WEAPON_TYPES.contains(&wep_type)
}

/// What the param table says about each armament row: its `wepType`, and the skill it carries
/// with no ash of war mounted.
#[derive(Clone, Copy)]
struct WeaponFacts {
    wep_type: u16,
    /// `swordArtsParamId` -- the armament's own skill, reported when no ash is mounted.
    default_arts: u32,
}

/// [`WeaponFacts`] for every `EquipParamWeapon` row, read once off the live table.
fn weapon_facts() -> std::collections::BTreeMap<u32, WeaponFacts> {
    use eldenring::cs::{EquipParamWeapon, SoloParamRepository};
    use fromsoftware_shared::FromStatic;

    let mut facts = std::collections::BTreeMap::new();
    // Safety: read-only row access behind the populated-singleton check.
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
        return facts;
    };
    for (row_id, row) in repo.rows::<EquipParamWeapon>() {
        facts.insert(
            row_id,
            WeaponFacts {
                wep_type: row.wep_type(),
                default_arts: u32::try_from(row.sword_arts_param_id()).unwrap_or_default(),
            },
        );
    }
    facts
}

/// The highest level `row_with_affinity` can reach, cached: an inventory holds many copies of one
/// armament and the answer is a scan of the whole `EquipParamWeapon` table.
fn max_upgrade(
    levels: &ReinforceLevels,
    cache: &mut std::collections::BTreeMap<u32, u16>,
    row_with_affinity: u32,
) -> u16 {
    if let Some(known) = cache.get(&row_with_affinity) {
        return *known;
    }
    let max = levels.clamp(
        row_with_affinity,
        er_build_import_core::plan::MAX_REGULAR_LEVEL,
    );
    cache.insert(row_with_affinity, max);
    max
}

/// `EquipParamWeapon` row 0x1adb0 -- "Unarmed", the item an empty hand holds.
///
/// `GetParamIdInSlot` answers 110000 for an empty hand, a real named row; the planner drops it on
/// import.
const UNARMED_ARMAMENT_ROW: u32 = 110_000;

/// The ash of war mounted on the instance a gaitem handle names, or `None` when it is carrying
/// nothing but its own skill.
///
/// `GetSwordArtsParamIdForWeapon` falls back to the armament's own `swordArtsParamId`; exported as
/// `weaponArt` that breaks the planner (Ringed Finger reports `Claw Flick`;
/// `allow_ash_of_war: !1`). So the default is filtered out: nothing was mounted.
///
/// # Safety
///
/// Game thread; `module_base` the loaded image base and `msg` a live `MsgRepositoryImp*`.
unsafe fn mounted_ash(
    module_base: usize,
    msg: usize,
    handle: u32,
    default_arts: Option<u32>,
    wep_type: Option<u16>,
    ashes: &std::collections::BTreeSet<u32>,
) -> Option<String> {
    // Safety: the caller's contract; the record is the engine's own and the chain is null-checked.
    let mut lookup = unsafe { GaitemLookupResult::from_handle(module_base, handle) }?;
    // Safety: as above.
    let arts_id = unsafe { lookup.sword_arts_id(module_base) }?;
    if !is_ash_of_war(arts_id, default_arts, ashes) {
        return None;
    }
    // The game must allow it on this armament: no grant path checks the gem is mountable there.
    // `CheckIfWepTypeCanEquipGem` is applied to the gem actually mounted.
    if let Some(wep_type) = wep_type {
        // Safety: the caller's contract; the record is the engine's own.
        match unsafe { lookup.mounted_gem_row(module_base) } {
            Some(gem_row) if !crate::gem_mount::gem_can_mount(gem_row, wep_type) => return None,
            // No gem: the skill is the armament's own, already refused by `is_ash_of_war`.
            _ => {}
        }
    }
    // Safety: as above.
    unsafe { name_for(Kind::AshOfWar, msg, module_base, arts_id) }
}

/// Whether a skill an armament reports is an ash of war that was mounted on it.
///
/// A skill no `EquipParamGem` row grants is not an ash. Otherwise, an armament whose own skill also
/// exists as an ash (`Square Off`: Longsword default and a purchasable ash) with nothing mounted is
/// not reported as carrying it.
fn is_ash_of_war(
    arts_id: u32,
    default_arts: Option<u32>,
    ashes: &std::collections::BTreeSet<u32>,
) -> bool {
    ashes.contains(&arts_id) && default_arts != Some(arts_id)
}

/// Merge the worn list into the held one: every held item, with the worn ones carrying their
/// equip index.
///
///
/// A worn item that matched nothing held is kept: it is on the character.
fn merge_worn(
    worn: Vec<ReadSlot>,
    held: Vec<ReadSlot>,
    matches: impl Fn(&ReadSlot, &ReadSlot) -> bool,
) -> Vec<ReadSlot> {
    let mut claimed = vec![false; worn.len()];
    let mut out: Vec<ReadSlot> = held
        .into_iter()
        .map(|mut slot| {
            if let Some((index, worn_slot)) = worn
                .iter()
                .enumerate()
                .find(|(index, worn_slot)| !claimed[*index] && matches(worn_slot, &slot))
            {
                claimed[index] = true;
                slot.equip_index = worn_slot.equip_index;
                // Keep the worn read's ash when the held read had none.
                if slot.weapon_art.is_none() {
                    slot.weapon_art = worn_slot.weapon_art.clone();
                }
            }
            slot
        })
        .collect();
    for (index, slot) in worn.into_iter().enumerate() {
        if !claimed[index] {
            out.push(slot);
        }
    }
    out
}

/// Which body part every `EquipParamProtector` row is worn on.
///
///
/// Read from the live table: id ranges are not contiguous per part. Built once per export.
fn protector_parts() -> std::collections::BTreeMap<u32, &'static str> {
    use eldenring::cs::{EquipParamProtector, SoloParamRepository};
    use fromsoftware_shared::FromStatic;

    let mut parts = std::collections::BTreeMap::new();
    // Safety: read-only row access behind the populated-singleton check.
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
        return parts;
    };
    for (row_id, row) in repo.rows::<EquipParamProtector>() {
        let part = if row.head_equip() {
            "head"
        } else if row.body_equip() {
            "body"
        } else if row.arm_equip() {
            "arms"
        } else if row.leg_equip() {
            "legs"
        } else {
            continue;
        };
        parts.insert(row_id, part);
    }
    parts
}

/// Read the character's appearance out of `PlayerGameData`.
///
///
/// The whole buffer (`FACE`, version, declared size, payload), the unit the game serialises into a
/// save slot. Without the magic it is reported as no face data, never as 288 bytes of heap.
///
/// # Safety
///
/// `pgd` must be a live `PlayerGameData*`.
pub(crate) unsafe fn read_face_data(pgd: usize) -> Option<Vec<u8>> {
    let mut buffer = vec![0u8; pgd::FACE_DATA_BUFFER_LEN];
    // Safety: fault-checked; an unmapped page answers false instead of taking the game down.
    if !unsafe { er_game_base::mem::read_bytes(pgd + pgd::FACE_DATA_BUFFER, &mut buffer) } {
        return None;
    }
    if buffer[..FACE_DATA_MAGIC.len()] != FACE_DATA_MAGIC {
        return None;
    }
    Some(buffer)
}

/// Low 28 bits of a category-tagged item id, i.e. the param row.
const ITEM_ID_ROW_MASK: u32 = 0x0FFF_FFFF;

/// `ChrAsmArmStyle::LeftBothHands` / `RightBothHands` -- the two values that mean two-handing.
const ARM_STYLE_LEFT_BOTH_HANDS: u32 = 2;
const ARM_STYLE_RIGHT_BOTH_HANDS: u32 = 3;

/// `EquipGameData::chr_asm.equipment.arm_style`, bound to the upstream typed layout.
const EQUIP_GAME_DATA_ARM_STYLE_OFFSET: usize = {
    use eldenring::cs::{ChrAsm, EquipGameData};
    core::mem::offset_of!(EquipGameData, chr_asm) + core::mem::offset_of!(ChrAsm, equipment)
};

/// Read `ChrAsm::equipment.arm_style`.
///
/// # Safety
///
/// Game thread, `egd` live.
unsafe fn read_arm_style(egd: usize) -> Option<u32> {
    // Safety: a fault-checked read at a compiler-derived offset. `i32` is the reader's width; the
    // enum has four values.
    unsafe { er_game_base::mem::safe_read_i32(egd + EQUIP_GAME_DATA_ARM_STYLE_OFFSET) }
        .map(|value| value as u32)
}
