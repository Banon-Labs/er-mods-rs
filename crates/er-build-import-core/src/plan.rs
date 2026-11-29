//! Turning a parsed build into concrete item grants.
//!
//! # The grant record
//!
//! The layout is the community `ItemGib` routine's record, recovered from the planner's own Cheat
//! Engine exporter (`yF`), which emits per item
//! `dd <id+upgrade> <quantity> <reinforceLv:16><0:16> <weaponSkill>` and terminates the array with
//! `00000000 00000000 00000000 FFFFFFFF`. Pinned by tests:
//!
//! 1. The affinity is an **offset added into the item id** (`Occult` = +1200).
//! 2. The upgrade level goes in **both** places: folded into the id (`<id+upgrade>`, the half that
//!    is read back; see [`armament_item_id`]) and as the 16-bit `reinforceLv`. Setting only
//!    `CSWepGaitemIns::reinforcement` yields a `+0` weapon whose `GetReinforcement` answers 25.
//! 3. `weaponSkill` is the ash of war's **`EquipParamGem` row**, re-tagged with
//!    the game's gem category (see [`GEM_ITEM_CATEGORY`]). The planner's own
//!    database tags ashes with nibble 2, which is the planner's convention and
//!    not the game's, so the nibble is REPLACED rather than kept.

use crate::catalog::{Catalog, Entry, Kind};
use crate::model::{BuildDoc, Slot};

/// Sentinel meaning "leave this armament's default skill alone".
pub const NO_SKILL: u32 = 0xFFFF_FFFF;

/// The game's item-category nibble for `EquipParamGem`, i.e. for an ash of war.
///
/// The same category tag every item kind carries (weapons 0, protectors 1, accessories 2, goods 4).
/// `CS::CSGaitemImp::GetGaitemHandleByItemId` switches on `itemId >> 28` and sends 8 to
/// `GetGaItemHandleGem`; `CS::GaitemLookupResult::GetSwordArtsParamId` refuses any item id whose
/// `& 0xF000_0000` is not `0x8000_0000`, then looks the low 28 bits up in `EquipParamGem`.
///
/// So the low bits must be a gem row, never a `SwordArtsParam` row. Most ashes sit at
/// `gem = arts * 100`, and a swapped value passes every shape check while naming no row.
pub const GEM_ITEM_CATEGORY: u32 = 0x8000_0000;

/// Affinity name -> the offset it adds to an armament's item id.
const INFUSIONS: &[(&str, u32)] = &[
    ("Standard", 0),
    ("Heavy", 100),
    ("Keen", 200),
    ("Quality", 300),
    ("Fire", 400),
    ("Flame Art", 500),
    ("Lightning", 600),
    ("Sacred", 700),
    ("Magic", 800),
    ("Cold", 900),
    ("Poison", 1000),
    ("Blood", 1100),
    ("Occult", 1200),
];

/// Flasks never granted: the character already owns them and duplicates corrupt the flask UI.
const NEVER_GRANT: &[&str] = &["Flask of Crimson Tears", "Flask of Cerulean Tears"];

/// The most of any one consumable a build import will hand out.
///
/// [`Entry::max_stored`] is `EquipParamGoods.maxNum`, and 21 ordinary consumables in the installed
/// 1.17 `regulation.bin` declare 999 (Furlcalling Finger Remedy, Ruin Fragment, Roundrock). 99 is
/// the engine's own ceiling: the only literal in `CS::EquipInventoryData::GetMaxAmountForItem`
/// (2.7.2.0 `0x14024e570`), returned for a goods row with no `maxNum` and for a pot-group item when
/// pot limits are off. Boluses declare 99, a Fire Pot 10.
const MAX_GRANTED_PER_CONSUMABLE: u32 = 99;

/// How many of one consumable the build is asking for.
///
/// A planner slot (`{name, order, upgrade, infusion, weaponArt, equipIndex, equipSet}`) has no
/// count, so the item's own limit is used: [`Entry::max_stored`], clamped by
/// [`MAX_GRANTED_PER_CONSUMABLE`]. Not one (the planner's Cheat Engine exporter's `quantity = 1`):
/// the tools list is the pouch, and one of each is not the loadout. The grant reconciles to this
/// target rather than adding it, so a re-import is a no-op.
fn consumable_quantity(entry: Option<Entry>) -> u32 {
    entry
        .and_then(|found| found.max_stored)
        .unwrap_or(1)
        .clamp(1, MAX_GRANTED_PER_CONSUMABLE)
}

/// How many arrows or bolts the build is asking for.
///
/// Arrows and bolts are `EquipParamWeapon` rows, so `maxNum` does not apply.
/// `CS::EquipInventoryData::GetMaxAmountForItem` (2.7.2.0 `0x14024e570`) tail-jumps non-goods to
/// `::GetMaxItemQuantity` (2.7.2.0 `0x140675980`), whose weapon branch is:
///
/// ```text
/// movzbl 0xe6(%rcx),%edx   ; EquipParamWeapon.weaponCategory
/// cmp    $0xd,%dl          ; 13 -- arrows
/// je     take_it
/// cmp    $0xe,%dl          ; 14 -- bolts
/// jne    return_1
/// take_it:
/// movzbl 0x235(%rcx),%eax  ; EquipParamWeapon.maxArrowQuantity
/// ```
///
/// Any other weapon row falls through to `mov $0x1,%eax`, which is why every armament here is
/// granted a literal 1.
///
/// No ceiling of our own: over the 73 ammunition rows of the installed 1.17 `regulation.bin`
/// (`scripts/regulation-ammo-census.py`) `maxArrowQuantity` is `{1: 2, 20: 5, 30: 8, 99: 58}`
/// (Ballista Bolts, Great Arrows, ordinary arrows and bolts). The two 1s, `47000000` and
/// `47010000`, are unnamed and never resolve. A row that declares nothing gets one.
fn ammo_quantity(entry: Option<Entry>) -> u32 {
    entry.and_then(|found| found.max_stored).unwrap_or(1).max(1)
}

/// One item to hand to the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// Category-tagged item id with any affinity offset already applied.
    pub item_id: u32,
    /// Other ids the same name resolved to, if the game has more than one row under it.
    ///
    /// All of these count as "this item" when asking whether the player already holds one;
    /// checking only `item_id` granted a second Flask of Wondrous Physick.
    pub also_known_as: Vec<u32>,
    /// How many to give.
    pub quantity: u32,
    /// Upgrade level, as its own field.
    ///
    /// See [`Self::upgrade_is_character_default`] for which scale it is on.
    pub reinforce_lv: u16,
    /// Whether [`Self::reinforce_lv`] came from the character-wide `weaponUpgrade` rather than
    /// from this slot's own `upgrade`.
    ///
    /// The scales differ for somber armaments. The character-wide number is always regular levels
    /// 0..=25, mapped down per armament when rendered (`U_(weaponUpgrade, weapon)` -> `lr[level]`).
    /// A per-slot `upgrade` is not mapped: the planner caps that input at the mapped maximum (10
    /// for somber) and adds it straight to the item id. The mapping is applied where reinforce rows
    /// can be read: live by the runtime, or by a host tool through [`game_level`].
    pub upgrade_is_character_default: bool,
    /// Ash of war as a gem item id ([`GEM_ITEM_CATEGORY`] `| EquipParamGem row`), or
    /// [`NO_SKILL`].
    pub weapon_skill: u32,
    /// What this grant is, for logs and for the user.
    pub label: String,
    /// `EquipParamGoods.potGroupId` when the game pot-caps this item, else `None`
    /// ([`crate::catalog::Entry::pot_group`]). The engine clamps such an add to
    /// `potItemsCapacity[g] - potItemsCount[g]` silently, so the grant path must free space in the
    /// group first.
    pub pot_group: Option<u8>,
    /// Whether this is an armament -- the only kind that mints a per-instance gaitem.
    ///
    /// Not derivable from the category nibble: arrows and bolts are `EquipParamWeapon` rows with
    /// the same nibble, and the armament path (one `GaItemHandle` through
    /// `GetGaitemHandleWeaponWithGem`, a level, a gem) is wrong for a stack of 99. Decided where
    /// the catalog kind is known.
    pub armament: bool,
}

impl Grant {
    /// Encode as the 16-byte `ItemGib` record.
    pub fn to_record(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&self.item_id.to_le_bytes());
        out[4..8].copy_from_slice(&self.quantity.to_le_bytes());
        out[8..10].copy_from_slice(&self.reinforce_lv.to_le_bytes());
        // out[10..12] stays zero: the exporter emits an explicit zero half-word.
        out[12..16].copy_from_slice(&self.weapon_skill.to_le_bytes());
        out
    }
}

/// An item the catalog could not resolve.
///
/// Surfaced rather than dropped: a silently missing weapon looks like a broken importer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    /// Which catalog was searched.
    pub kind: Kind,
    /// The name as the build spelled it.
    pub name: String,
}

/// Everything needed to reproduce a build in game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Items to grant, in build order.
    pub grants: Vec<Grant>,
    /// Spell param ids to memorise, in slot order.
    pub equip_spells: Vec<u32>,
    /// Names that resolved to nothing.
    pub unresolved: Vec<Unresolved>,
}

impl Plan {
    /// Whether every referenced item resolved.
    pub fn is_complete(&self) -> bool {
        self.unresolved.is_empty()
    }
}

/// The offset an affinity adds to an armament id, or `None` if unrecognised.
pub fn infusion_offset(infusion: Option<&str>) -> Option<u32> {
    let wanted = infusion.unwrap_or("Standard");
    INFUSIONS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        .map(|(_, offset)| *offset)
}

/// Split an armament param id back into its base row, affinity name and upgrade level -- the
/// inverse of [`infusion_offset`] plus [`armament_item_id`], and the arithmetic the exporter runs
/// on every equipped weapon.
///
/// `base + affinity_offset + level`: the affinity is a multiple of [`INFUSION_STEP`] inside an
/// [`ARMAMENT_ID_BLOCK`] block and the level is the last two digits.
///
/// **The level must come off before the row is named.** `EquipParamWeapon` has 16110200 (Keen
/// Cross-Naginata) but not 16110217 (+17), and the name getter is an exact
/// `MsgRepositoryImp::LookupEntry`, so a levelled id has no name
/// (`scripts/regulation-params.py --contains 16110217 EquipParamWeapon` -> absent).
///
/// `Standard` comes back as `None`: the planner writes no `infusion` key for it.
///
/// ```
/// use er_build_import_core::plan::{infusion_offset, split_armament_id, ArmamentId};
/// // Misericorde + Occult, the pair the importer builds as 1_070_000 + 1200.
/// assert_eq!(
///     split_armament_id(1_071_200),
///     ArmamentId {
///         row: 1_070_000,
///         row_with_affinity: 1_071_200,
///         infusion: Some("Occult"),
///         level: 0,
///     },
/// );
/// // The same armament as the player is actually carrying it: Occult, +9.
/// assert_eq!(
///     split_armament_id(1_071_209),
///     ArmamentId {
///         row: 1_070_000,
///         row_with_affinity: 1_071_200,
///         infusion: Some("Occult"),
///         level: 9,
///     },
/// );
/// // A somber armament, which has no affinity block at all, at +7.
/// assert_eq!(
///     split_armament_id(1_010_007),
///     ArmamentId {
///         row: 1_010_000,
///         row_with_affinity: 1_010_000,
///         infusion: None,
///         level: 7,
///     },
/// );
/// assert_eq!(infusion_offset(Some("Occult")), Some(1200));
/// ```
pub fn split_armament_id(param_id: u32) -> ArmamentId {
    let level = (param_id % ARMAMENT_LEVEL_STEP) as u16;
    let row_with_affinity = param_id - u32::from(level);
    let index = (row_with_affinity % ARMAMENT_ID_BLOCK / INFUSION_STEP) as usize;
    let (row, infusion) = match INFUSIONS.get(index) {
        // Index 0 is Standard, which the planner writes as an absent field.
        Some(_) if index == 0 => (row_with_affinity, None),
        Some((name, offset)) => (row_with_affinity - offset, Some(*name)),
        // Past the table is not an affinity, so the id is taken whole.
        None => (row_with_affinity, None),
    };
    ArmamentId {
        row,
        row_with_affinity,
        infusion,
        level,
    }
}

/// What an armament param id is made of, once [`split_armament_id`] has taken it apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArmamentId {
    /// The `EquipParamWeapon` row without its affinity -- the id the message repository names.
    pub row: u32,
    /// [`Self::row`] plus the affinity offset, without the level. `ReinforceParamWeapon` questions
    /// use it, since `reinforceTypeId` belongs to the affinity variant.
    pub row_with_affinity: u32,
    /// Affinity name, or `None` for Standard (and for an armament that takes none).
    pub infusion: Option<&'static str>,
    /// Upgrade level as the game counts it (0..=25 regular, 0..=10 somber), the scale of the
    /// planner's per-slot `upgrade`.
    pub level: u16,
}

/// The step the upgrade level occupies at the bottom of an armament id.
pub const ARMAMENT_LEVEL_STEP: u32 = 100;

/// The planner's regular-level -> somber-level table, transcribed from the live bundle (`lr`).
///
/// The planner's `getWeaponUpgradeLevel` maps the character's `weaponUpgrade` through this table
/// (`U_(level, weapon)` -> `lr[level]`) when `upgrade_material` is `Somber Smithing Stone`, and to
/// 0 when it is `None`. It applies to the character-wide number only: `weaponUpgrade: 25` is a
/// somber armament's +10, and a per-slot `upgrade: 10` is also +10.
const SOMBER_LEVEL_FOR_REGULAR: [u16; 26] = [
    0, 0, 1, 1, 1, 2, 2, 3, 3, 3, 4, 4, 5, 5, 5, 6, 6, 7, 7, 7, 8, 8, 9, 9, 9, 10,
];

/// Highest regular level the planner recognises.
pub const MAX_REGULAR_LEVEL: u16 = 25;
/// Highest level a somber armament reaches.
pub const MAX_SOMBER_LEVEL: u16 = 10;

/// The game level a somber armament ends up at when a planner build asks for `regular`.
///
/// ```
/// use er_build_import_core::plan::somber_level_for_regular;
/// assert_eq!(somber_level_for_regular(25), 10);
/// assert_eq!(somber_level_for_regular(17), 7);
/// assert_eq!(somber_level_for_regular(0), 0);
/// // Out of range asks for the most the armament can take rather than nothing.
/// assert_eq!(somber_level_for_regular(99), 10);
/// ```
#[must_use]
pub fn somber_level_for_regular(regular: u16) -> u16 {
    SOMBER_LEVEL_FOR_REGULAR
        .get(usize::from(regular))
        .copied()
        .unwrap_or(MAX_SOMBER_LEVEL)
}

/// The planner level that describes an armament the game holds at somber `level`.
///
/// One-to-many inverse of [`somber_level_for_regular`], so the highest regular level that maps
/// back. Used for the document-wide `weaponUpgrade`, which caps every slot
/// (`min(slot.upgrade, lr[weaponUpgrade])`), so a maxed somber armament is not capped below itself.
///
/// ```
/// use er_build_import_core::plan::{regular_level_for_somber, somber_level_for_regular};
/// assert_eq!(regular_level_for_somber(10), 25);
/// assert_eq!(regular_level_for_somber(7), 19);
/// for somber in 0..=10 {
///     assert_eq!(somber_level_for_regular(regular_level_for_somber(somber)), somber);
/// }
/// ```
#[must_use]
pub fn regular_level_for_somber(somber: u16) -> u16 {
    let mut found = 0;
    let mut regular = 0;
    while regular < SOMBER_LEVEL_FOR_REGULAR.len() {
        if SOMBER_LEVEL_FOR_REGULAR[regular] == somber {
            found = regular as u16;
        }
        regular += 1;
    }
    found
}

/// The game level an armament ends up at, given whether it is somber.
///
/// A per-slot `upgrade` is only capped; the character-wide `weaponUpgrade` goes through
/// [`somber_level_for_regular`] first for a somber armament (see
/// [`Grant::upgrade_is_character_default`]). The cap is [`MAX_SOMBER_LEVEL`] or
/// [`MAX_REGULAR_LEVEL`]. The runtime measures reinforce rows live instead
/// (`ReinforceLevels::game_level_for`); a host tool passes [`crate::catalog::Entry::somber`].
///
/// ```
/// use er_build_import_core::plan::game_level;
/// // `weaponUpgrade: 25` on a somber armament is +10, on a regular one +25.
/// assert_eq!(game_level(25, true, true), 10);
/// assert_eq!(game_level(25, true, false), 25);
/// // A per-slot `upgrade` is the game's own number, so it is only capped.
/// assert_eq!(game_level(7, false, true), 7);
/// assert_eq!(game_level(25, false, true), 10);
/// ```
#[must_use]
pub fn game_level(requested: u16, is_character_default: bool, somber: bool) -> u16 {
    if !somber {
        return requested.min(MAX_REGULAR_LEVEL);
    }
    let level = if is_character_default {
        somber_level_for_regular(requested)
    } else {
        requested
    };
    level.min(MAX_SOMBER_LEVEL)
}

/// The block an armament id's affinity offset occupies; the base row is always a multiple of it.
pub const ARMAMENT_ID_BLOCK: u32 = 10_000;
/// Step between consecutive affinities inside that block.
pub const INFUSION_STEP: u32 = 100;

/// Every affinity name the planner uses, in offset order, so the exporter can check it accepts the
/// same set.
pub fn infusion_names() -> impl Iterator<Item = &'static str> {
    INFUSIONS.iter().map(|(name, _)| *name)
}

/// The item id an armament instance must carry to read as `+level` in the player's hands.
///
/// The level is the id's last two digits: the character's weapons come back from
/// `GaitemInsLookupResult::GetItemId` as `12531125` (base `12530000` + Blood `1100` + `25`), and
/// `CSGaitemImp::GetGaItemHandleWeapon` stores the id verbatim through
/// `CSGaitemIns::SetItemIdWithWeaponCategory`. A bare `base + affinity` id is a `+0` weapon
/// whatever its `reinforcement` field says. `EquipParamWeapon::GetEntry` normalises to
/// `(paramId / 100) * 100` to find the stat row; the level is read off the same id elsewhere.
///
/// `level` must already be clamped to one this armament has (the runtime's
/// `ReinforceLevels::clamp`).
///
/// ```
/// use er_build_import_core::plan::armament_item_id;
/// // Great Stars + Blood, +25.
/// assert_eq!(armament_item_id(12181200, 25), 12181225);
/// // A somber armament, clamped to +10 by the caller.
/// assert_eq!(armament_item_id(11500000, 10), 11500010);
/// // +0 leaves the id exactly as the affinity left it.
/// assert_eq!(armament_item_id(2020100, 0), 2020100);
/// ```
#[must_use]
pub fn armament_item_id(base_with_affinity: u32, level: u16) -> u32 {
    base_with_affinity + u32::from(level)
}

impl Entry {
    /// The bare param row id, with the category nibble stripped.
    pub fn param_id(self) -> u32 {
        self.full_item_id & 0x0FFF_FFFF
    }
}

/// Compute the grants and spell list for `doc` using `catalog`.
pub fn plan(doc: &BuildDoc, catalog: &dyn Catalog) -> Plan {
    let mut out = Plan::default();

    // Armaments in payload order: the order the player sees in their inventory and checks against
    // the planner page. The equip resolves copies by minted `GaItemHandle`
    // (`GetItemIndexByGaitemHandle`, 0x14024c460), so no worn-first reordering is needed.
    for slot in &doc.inventory.slots {
        plan_weapon(doc, catalog, slot, &mut out);
    }
    for slot in &doc.talismans.slots {
        push_simple(catalog, Kind::Talisman, slot, 1, &mut out);
    }
    for slot in &doc.spells.slots {
        match catalog.lookup(Kind::Spell, &slot.name) {
            Some(found) => {
                out.equip_spells.push(found.param_id());
                out.grants.push(Grant {
                    item_id: found.full_item_id,
                    also_known_as: catalog.alternates(Kind::Spell, &slot.name),
                    quantity: 1,
                    reinforce_lv: 0,
                    upgrade_is_character_default: true,
                    weapon_skill: NO_SKILL,
                    label: slot.name.clone(),
                    pot_group: found.pot_group,
                    armament: false,
                });
            }
            None => out.unresolved.push(Unresolved {
                kind: Kind::Spell,
                name: slot.name.clone(),
            }),
        }
    }
    // BTreeMap iteration keeps body parts in a stable order across runs.
    for part in doc.protectors.values() {
        for slot in &part.slots {
            push_simple(catalog, Kind::Protector, slot, 1, &mut out);
        }
    }
    for slot in &doc.items.tools.slots {
        if NEVER_GRANT
            .iter()
            .any(|skip| skip.eq_ignore_ascii_case(&slot.name))
        {
            continue;
        }
        // The one category granted in numbers; everything else is a single thing to wear or
        // memorise.
        let quantity = consumable_quantity(catalog.lookup(Kind::Tool, &slot.name));
        push_simple(catalog, Kind::Tool, slot, quantity, &mut out);
    }
    // The great rune must be in the inventory before it can be equipped.
    if let Some(rune) = doc.great_rune.as_deref() {
        let slot = Slot {
            name: rune.to_owned(),
            ..Slot::default()
        };
        push_simple(catalog, Kind::GreatRune, &slot, 1, &mut out);
    }
    // A tear goes in the physick, which holds two; every crystal tear row declares `maxNum = 1`.
    for tear in doc.items.crystal_tears.iter().flatten() {
        let slot = Slot {
            name: tear.clone(),
            ..Slot::default()
        };
        push_simple(catalog, Kind::Tool, &slot, 1, &mut out);
    }
    // Ammunition: granted in numbers at the engine's quiver limit, from its own catalog
    // (`catalog::Kind::Ammo`), and not an armament (no instance, ash or level).
    for (_, name) in doc.items.ammo.positions() {
        let Some(name) = name else { continue };
        let slot = Slot {
            name: name.to_owned(),
            ..Slot::default()
        };
        let quantity = ammo_quantity(catalog.lookup(Kind::Ammo, name));
        push_simple(catalog, Kind::Ammo, &slot, quantity, &mut out);
    }

    out
}

/// Grant an armament, applying affinity, upgrade level and ash of war.
fn plan_weapon(doc: &BuildDoc, catalog: &dyn Catalog, slot: &Slot, out: &mut Plan) {
    if let Some(grant) = armament_grant(doc, catalog, slot, &mut out.unresolved) {
        out.grants.push(grant);
    }
}

/// The grant for one armament row of the build: affinity folded into the id, the upgrade level
/// with its provenance, and the ash of war as a gem item id.
///
///
/// `None` when the armament cannot be resolved (name or affinity), with the reason pushed to
/// `unresolved`. An unresolved ash still yields the grant with [`NO_SKILL`] and is pushed too.
///
/// Public so `crate::gear` computes level and ash for a worn armament the same way.
pub fn armament_grant(
    doc: &BuildDoc,
    catalog: &dyn Catalog,
    slot: &Slot,
    unresolved: &mut Vec<Unresolved>,
) -> Option<Grant> {
    let Some(found) = catalog.lookup(Kind::Weapon, &slot.name) else {
        unresolved.push(Unresolved {
            kind: Kind::Weapon,
            name: slot.name.clone(),
        });
        return None;
    };
    let Some(offset) = infusion_offset(slot.infusion.as_deref()) else {
        unresolved.push(Unresolved {
            kind: Kind::Weapon,
            name: format!("{} (unknown affinity {:?})", slot.name, slot.infusion),
        });
        return None;
    };

    // The level travels with its provenance: whether it needs the somber mapping is decided from
    // param rows this crate does not hold (`Grant::upgrade_is_character_default`, `game_level`).
    let (reinforce_lv, upgrade_is_character_default) = match slot.upgrade {
        Some(level) => (level, false),
        None => (doc.weapon_upgrade, true),
    };

    // `No Skill` is a real Ash of War that strips the innate skill; `NO_SKILL` means "mount
    // nothing", which keeps it.
    let mut weapon_skill = NO_SKILL;
    if let Some(art) = slot.weapon_art.as_deref() {
        match catalog.lookup(Kind::AshOfWar, art) {
            Some(ash) => weapon_skill = GEM_ITEM_CATEGORY | ash.param_id(),
            None => {
                unresolved.push(Unresolved {
                    kind: Kind::AshOfWar,
                    name: art.to_owned(),
                });
            }
        }
    }

    Some(Grant {
        item_id: found.full_item_id + offset,
        // A shared armament name means distinct rows; offset the same way as `item_id`.
        also_known_as: catalog
            .alternates(Kind::Weapon, &slot.name)
            .into_iter()
            .map(|id| id + offset)
            .collect(),
        quantity: 1,
        reinforce_lv,
        upgrade_is_character_default,
        weapon_skill,
        label: slot.name.clone(),
        pot_group: found.pot_group,
        armament: true,
    })
}

/// Grant a non-armament item, which carries no affinity, upgrade or skill.
fn push_simple(catalog: &dyn Catalog, kind: Kind, slot: &Slot, quantity: u32, out: &mut Plan) {
    match catalog.lookup(kind, &slot.name) {
        Some(found) => out.grants.push(Grant {
            item_id: found.full_item_id,
            also_known_as: catalog.alternates(kind, &slot.name),
            quantity,
            reinforce_lv: 0,
            upgrade_is_character_default: true,
            weapon_skill: NO_SKILL,
            label: slot.name.clone(),
            pot_group: found.pot_group,
            armament: false,
        }),
        None => out.unresolved.push(Unresolved {
            kind,
            name: slot.name.clone(),
        }),
    }
}

/// The ash of war the build wants on one equipped armament slot.
///
///
/// For the runtime read-back: three native hops separate a successful grant and equip from the
/// skill actually in the player's hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmamentSkill {
    /// `ChrAsmSlot` the armament is worn in.
    pub slot: i32,
    /// The armament's display name.
    pub weapon: String,
    /// The ash's display name, or `None` when the build asked for no skill.
    pub art: Option<String>,
    /// What [`Grant::weapon_skill`] carries for this armament.
    pub weapon_skill: u32,
}

/// What every equipped armament in `doc` should be holding, for the post-import read-back.
///
/// Slots the build leaves empty are absent; an armament whose ash the catalog could not resolve
/// is still listed, with [`NO_SKILL`], so the read-back reports it rather than skipping it.
pub fn equipped_armament_skills(doc: &BuildDoc, catalog: &dyn Catalog) -> Vec<ArmamentSkill> {
    let mut out = Vec::new();
    for slot in &doc.inventory.slots {
        let Some(index) = slot.equip_index else {
            continue;
        };
        let Some(chr_asm_slot) = crate::equip::armament_slot(index) else {
            continue;
        };
        // Looked up like any other ash (see `armament_grant`).
        let art = slot.weapon_art.as_deref();
        let weapon_skill = art
            .and_then(|art| catalog.lookup(Kind::AshOfWar, art))
            .map_or(NO_SKILL, |ash| GEM_ITEM_CATEGORY | ash.param_id());
        out.push(ArmamentSkill {
            slot: chr_asm_slot,
            weapon: slot.name.clone(),
            art: art.map(str::to_owned),
            weapon_skill,
        });
    }
    out
}
