//! Building the item catalog from the running game.
//!
//! The planner payload names items without ids, so importing needs a name -> id map. The game
//! holds the table in the player's language, patch level and DLC, so it is asked rather than
//! shipping a copy.
//!
//! *Rows* come from [`SoloParamRepository::rows`](eldenring::cs::SoloParamRepository::rows).
//! *Names* come from the game's per-category getters, each a wrapper around
//! `MsgRepositoryImp::LookupEntry` over its own bundle chain. The wrappers are called rather than
//! reimplemented because the chains are irregular: `GetGoodsName` consults four bundles (`0x6f`,
//! `0xa`, `0x13f`, `0x1a3`) while its neighbours use a base/dlc01 pair.
//!
//! The game answers id -> name, so the table is built by enumerating every row once and inverting.

use std::collections::BTreeSet;

use er_build_import_core::catalog::{Entry, Kind, MapCatalog};

/// `MsgRepositoryImp::LookupEntry` returns a placeholder like `?GoodsName?` for an unnamed row.
const PLACEHOLDER_PREFIX: char = '?';

/// FromSoftware names its dummy rows `[ERROR]`, `[ERROR]Type 1`, `[ERROR]type 10`, ... --
/// hundreds of them, none an item. `python3 scripts/er-item-name.py ProtectorName 1000` answers
/// `'[ERROR]Type 1'`.
const ERROR_PLACEHOLDER_PREFIX: &str = "[error]";

/// 2.7.2.0 RVAs of the game's per-category name getters (named in the 1.16.2 dump).
///
/// Each takes `(MsgRepositoryImp*, u32 row_id)` and returns a NUL-terminated `wchar_t*`.
mod rva {
    /// `MsgRepositoryImp::GetWeaponName` -- base bundle `0x136`.
    pub const GET_WEAPON_NAME_RVA: usize = 0xd141a0;
    /// `MsgRepositoryImp::GetProtectorName` -- base bundle `0x139`.
    pub const GET_PROTECTOR_NAME_RVA: usize = 0xd13bc0;
    /// `MsgRepositoryImp::GetAccessoryName` -- base bundle `0x13c`, DLC `0x1a0`.
    pub const GET_ACCESSORY_NAME_RVA: usize = 0xd12bd0;
    /// `MsgRepositoryImp::GetGoodsName` -- bundles `0x6f`, `0xa`, `0x13f`, `0x1a3`.
    pub const GET_GOODS_NAME_RVA: usize = 0xd13430;
    /// `MsgRepositoryImp::GetGemName` -- base bundle `0x142`, DLC `0x1a6`.
    ///
    /// Names the gem item ("Ash of War: Lion's Claw"), not the build's `weaponArt`, so the catalog
    /// does not key on it; it tests whether a gem row is a real ash rather than a placeholder.
    pub const GET_GEM_NAME_RVA: usize = 0xd13200;
    /// `MsgRepositoryImp::GetArtsName` -- base bundle `0x14b`.
    ///
    /// Names the skill ("Lion's Claw") by `SwordArtsParam` row: what a build's `weaponArt` carries.
    pub const GET_ARTS_NAME_RVA: usize = 0xd12da0;
}

/// The category tag the game ORs into the high nibble of an item id.
///
/// `EquipGreatRune` rejects any `id & 0xF0000000` other than `0x40000000` and takes the row as
/// `id & 0x0FFFFFFF`. `repr(u32)` because the gem tag sets bit 31.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Tag {
    Weapon = 0x0000_0000,
    Protector = 0x1000_0000,
    Accessory = 0x2000_0000,
    Goods = 0x4000_0000,
    /// `EquipParamGem`, i.e. an ash of war as an item.
    ///
    /// `GetGaitemHandleByItemId` sends `itemId >> 28 == 8` to `GetGaItemHandleGem`, and
    /// `GaitemLookupResult::GetSwordArtsParamId` reads `0x8000_0000 | EquipParamGem row`.
    Gem = 0x8000_0000,
}

/// `(MsgRepositoryImp*, row_id) -> wchar_t*`
type NameGetter = unsafe extern "system" fn(usize, u32) -> *const u16;

/// One category's recipe: where its rows live, what to call them, and how to tag them.
struct Source {
    kind: Kind,
    tag: Tag,
    getter_rva: usize,
}

/// Every category the importer resolves.
///
/// Ashes of war are built by [`insert_ashes_of_war`]: a build's `weaponArt` names the skill (a
/// `SwordArtsParam` row, arts bundle), but what goes on a weapon is the gem (`EquipParamGem`;
/// `GetSwordArtsParamId` reads `0x8000_0000 | gem row`, `GetGaItemHandleGem` mints from one). So
/// the catalog keys on the arts name and stores the gem id (`gem = arts * 100` for most ashes).
///
/// Spells and tools are both `EquipParamGoods` rows under one bundle, split by whether the row id
/// also exists in `MAGIC_PARAM_ST`. Armaments and ammunition are both `EquipParamWeapon` rows,
/// split by `weaponCategory` ([`Quivers`]); the planner also keeps ammo apart (`items.ammo`).
const SOURCES: &[Source] = &[
    Source {
        kind: Kind::Weapon,
        tag: Tag::Weapon,
        getter_rva: rva::GET_WEAPON_NAME_RVA,
    },
    Source {
        kind: Kind::Protector,
        tag: Tag::Protector,
        getter_rva: rva::GET_PROTECTOR_NAME_RVA,
    },
    Source {
        kind: Kind::Talisman,
        tag: Tag::Accessory,
        getter_rva: rva::GET_ACCESSORY_NAME_RVA,
    },
    Source {
        kind: Kind::Spell,
        tag: Tag::Goods,
        getter_rva: rva::GET_GOODS_NAME_RVA,
    },
    Source {
        kind: Kind::Tool,
        tag: Tag::Goods,
        getter_rva: rva::GET_GOODS_NAME_RVA,
    },
    Source {
        kind: Kind::GreatRune,
        tag: Tag::Goods,
        getter_rva: rva::GET_GOODS_NAME_RVA,
    },
    Source {
        kind: Kind::Ammo,
        tag: Tag::Weapon,
        getter_rva: rva::GET_WEAPON_NAME_RVA,
    },
];

/// The only goods rows the game accepts as great runes.
///
/// `GetGreatruneEnumByGoodsId` (0x140d3c960) switches on exactly `0xbf..=0xc4` (Godrick, Radahn,
/// Morgott, Rykard, Mohg, Malenia). Other goods rows share those display names.
const GREAT_RUNE_ROWS: core::ops::RangeInclusive<u32> = 191..=196;

/// What a catalog build found, for the log.
#[derive(Debug, Default)]
pub struct BuildStats {
    /// Rows that produced a usable name.
    pub named: usize,
    /// Rows whose name was absent or a `?placeholder?`.
    pub unnamed: usize,
    /// How many goods rows were classified as spells.
    pub spell_rows: usize,
    /// Ashes whose only `EquipParamGem` row draws no icon, so the tile badge shows the literal
    /// `ICON` placeholder (the name and skill are still right).
    pub iconless_ashes: usize,
    /// Goods rows the game pot-caps ([`PotGroups`]). Zero means the param table was unreadable and
    /// pot handling is inert this session.
    pub pot_capped_rows: usize,
    /// Goods rows that declared a `maxNum` ([`MaxHeld`]). Zero means every consumable falls back
    /// to one copy.
    pub max_held_rows: usize,
    /// `EquipParamWeapon` rows [`Quivers`] classified as ammunition.
    ///
    /// Also a denominator for the armament catalog: ammunition moves from `Kind::Weapon` to
    /// `Kind::Ammo`, so zero means the split did not happen. The installed 1.17 table has 73.
    pub ammo_rows: usize,
    /// Rows the two ammunition classifications disagreed about. See [`Quivers::disagreements`].
    pub ammo_classification_disagreements: usize,
}

/// Read a NUL-terminated UTF-16 string, bounded so a bad pointer cannot run away.
///
/// # Safety
///
/// `ptr` must be null or point to a NUL-terminated UTF-16 string.
unsafe fn read_wide(ptr: *const u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // Item names are short; the bound exists so a corrupt pointer fails instead of scanning.
    const MAX_CHARS: usize = 256;
    let mut units = Vec::new();
    for offset in 0..MAX_CHARS {
        // Safety: bounded by MAX_CHARS and stopped at the first NUL.
        let unit = unsafe { *ptr.add(offset) };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    let text = String::from_utf16(&units).ok()?;
    if text.is_empty() || text.starts_with(PLACEHOLDER_PREFIX) {
        return None;
    }
    // Case-insensitive: the files spell both `[ERROR]Type 1` and `[ERROR]type 10`. Sliced with
    // `get`, because a byte-index slice through a multi-byte character panics.
    if text
        .get(..ERROR_PLACEHOLDER_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(ERROR_PLACEHOLDER_PREFIX))
    {
        return None;
    }
    Some(text)
}

/// Ask the game for one row's display name.
///
/// # Safety
///
/// `getter` must be the address of a live `(MsgRepositoryImp*, u32) -> wchar_t*` function
/// and `msg` a valid `MsgRepositoryImp*`.
unsafe fn name_of(getter: usize, msg: usize, row_id: u32) -> Option<String> {
    // Safety: the caller guarantees the address is one of the verified getters.
    let getter: NameGetter = unsafe { core::mem::transmute::<usize, NameGetter>(getter) };
    // Safety: the getter is a plain lookup; it does not retain the pointer it returns.
    unsafe { read_wide(getter(msg, row_id)) }
}

/// The name getter for one category, or `None` for a category the game does not name this way.
///
/// [`Kind::AshOfWar`] is answered explicitly: its rows come from the gem table, but it is named by
/// `GetArtsName` on a `SwordArtsParam` row, which is what the export direction has.
fn getter_rva_for(kind: Kind) -> Option<usize> {
    if kind == Kind::AshOfWar {
        return Some(rva::GET_ARTS_NAME_RVA);
    }
    SOURCES
        .iter()
        .find(|source| source.kind == kind)
        .map(|source| source.getter_rva)
}

/// Ask the game what one row is called -- the export direction.
///
/// The direction the game answers natively, one call. Inverting the catalog would also be wrong
/// where two rows fold to the same name. `Kind` says which table the id came from.
///
/// # Safety
///
/// `msg` must be a live `MsgRepositoryImp*` and `module_base` the loaded image base.
pub unsafe fn name_for(kind: Kind, msg: usize, module_base: usize, row_id: u32) -> Option<String> {
    // Resolved, not added; a refusal leaves the row unnamed.
    let getter = getter_rva_for(kind)?;
    let getter = crate::native::resolve(module_base, getter, name_getter_of(getter))?;
    // Safety: `getter` was resolved for the running build immediately above and `msg` is the
    // caller's live repository pointer.
    unsafe { name_of(getter, msg, row_id) }
}

/// The engine's own name for one name getter, for the refusal log.
///
/// Keyed on the RVA because several kinds share one getter (talismans and great runes both use
/// the goods bundle).
fn name_getter_of(getter_rva: usize) -> &'static str {
    match getter_rva {
        rva::GET_WEAPON_NAME_RVA => "MsgRepositoryImp::GetWeaponName",
        rva::GET_PROTECTOR_NAME_RVA => "MsgRepositoryImp::GetProtectorName",
        rva::GET_ACCESSORY_NAME_RVA => "MsgRepositoryImp::GetAccessoryName",
        rva::GET_GOODS_NAME_RVA => "MsgRepositoryImp::GetGoodsName",
        rva::GET_GEM_NAME_RVA => "MsgRepositoryImp::GetGemName",
        rva::GET_ARTS_NAME_RVA => "MsgRepositoryImp::GetArtsName",
        // Unreachable through `SOURCES` and `getter_rva_for`; a log label, so no panic.
        _ => "an unrecognised MsgRepositoryImp name getter",
    }
}

/// Insert one resolved row.
///
/// `somber` stays false: it only feeds [`er_build_import_core::plan::somber_remap`], and
/// [`ReinforceLevels`] measures which levels exist instead.
fn insert(
    catalog: &mut MapCatalog,
    source: &Source,
    row_id: u32,
    name: &str,
    pots: &PotGroups,
    max_held: &MaxHeld,
    quivers: &Quivers,
) {
    catalog.insert(
        source.kind,
        name,
        Entry {
            full_item_id: (source.tag as u32) | row_id,
            // Goods only: `GetMaxAmountForItem` sends every other category to
            // `GetMaxItemQuantity`. `None` reads as one, right for an armament or armour.
            max_stored: match (source.kind, source.tag) {
                // `GetMaxItemQuantity`'s weapon branch answers `maxArrowQuantity` for categories
                // 13 and 14 and 1 otherwise. See [`Quivers`].
                (Kind::Ammo, _) => quivers.of(row_id),
                (_, Tag::Goods) => max_held.of(row_id),
                _ => None,
            },
            somber: false,
            // Only goods rows can be pot-capped; `group_of` answers `None` for any id it did not
            // enumerate, so a weapon row sharing a pot row's number gets no group.
            pot_group: match source.tag {
                Tag::Goods => pots.group_of(row_id),
                _ => None,
            },
        },
    );
}

/// Row ids for one category, read from the live param tables.
///
/// Empty when the repository is not up yet, which reads as zero named rows.
fn row_ids(kind: Kind, spells: &BTreeSet<u32>, quivers: &Quivers) -> Vec<u32> {
    use eldenring::cs::{
        EquipParamAccessory, EquipParamGoods, EquipParamProtector, EquipParamWeapon,
        SoloParamRepository,
    };
    use fromsoftware_shared::FromStatic;

    // Safety: `instance()` returns a reference only when the singleton is populated, and the
    // rows are read, never written.
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
        return Vec::new();
    };
    match kind {
        // `weaponCategory` splits the weapon table. Membership (`contains`), not
        // `of(..).is_none()`: an ammunition row declaring no `maxArrowQuantity` is still
        // ammunition and must not land in the armament catalog.
        Kind::Weapon => repo
            .rows::<EquipParamWeapon>()
            .map(|(id, _)| id)
            .filter(|id| !quivers.contains(*id))
            .collect(),
        Kind::Ammo => quivers.rows(),
        Kind::Protector => repo
            .rows::<EquipParamProtector>()
            .map(|(id, _)| id)
            .collect(),
        Kind::Talisman => repo
            .rows::<EquipParamAccessory>()
            .map(|(id, _)| id)
            .collect(),
        // Built from the gem table by `insert_ashes_of_war`, which needs both ids per row.
        Kind::AshOfWar => Vec::new(),
        // The goods table carries both; membership in MAGIC_PARAM_ST decides which.
        Kind::Spell => repo
            .rows::<EquipParamGoods>()
            .map(|(id, _)| id)
            .filter(|id| spells.contains(id))
            .collect(),
        Kind::Tool => repo
            .rows::<EquipParamGoods>()
            .map(|(id, _)| id)
            .filter(|id| !spells.contains(id))
            .collect(),
        Kind::GreatRune => GREAT_RUNE_ROWS.collect(),
    }
}

/// Every row id present in `MAGIC_PARAM_ST`, i.e. every goods row that is really a spell.
fn spell_row_ids() -> BTreeSet<u32> {
    use eldenring::cs::{Magic, SoloParamRepository};
    use fromsoftware_shared::FromStatic;

    // Safety: as above -- a read-only enumeration behind a populated-singleton check.
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
        return BTreeSet::new();
    };
    repo.rows::<Magic>().map(|(id, _)| id).collect()
}

/// Build the catalog from the running game.
///
///
/// [`Quivers`] is returned too: the eviction sweep also needs to know which weapon rows are
/// ammunition, and reading the table twice would let the answers drift.
///
/// # Safety
///
/// `msg` must be a live `MsgRepositoryImp*`, `module_base` the loaded image base, and the
/// game must be far enough along that the message repository and param tables are populated.
pub unsafe fn build_from_game(msg: usize, module_base: usize) -> (MapCatalog, BuildStats, Quivers) {
    let spells = spell_row_ids();
    let pots = PotGroups::read();
    let max_held = MaxHeld::read();
    let quivers = Quivers::read();
    let mut catalog = MapCatalog::new();
    let mut stats = BuildStats {
        spell_rows: spells.len(),
        pot_capped_rows: pots.len(),
        max_held_rows: max_held.len(),
        ammo_rows: quivers.len(),
        ammo_classification_disagreements: quivers.disagreements(),
        ..BuildStats::default()
    };

    for source in SOURCES {
        // Resolved once per table. A table without a getter contributes no names; its rows land
        // in `stats.unnamed`, printed beside `stats.named`.
        let Some(getter) = crate::native::resolve(
            module_base,
            source.getter_rva,
            name_getter_of(source.getter_rva),
        ) else {
            stats.unnamed += row_ids(source.kind, &spells, &quivers).len();
            continue;
        };
        for row_id in row_ids(source.kind, &spells, &quivers) {
            // Safety: `getter` was resolved for the running build immediately above and `msg` is
            // the caller's live repository pointer.
            match unsafe { name_of(getter, msg, row_id) } {
                Some(name) => {
                    insert(
                        &mut catalog,
                        source,
                        row_id,
                        &name,
                        &pots,
                        &max_held,
                        &quivers,
                    );
                    stats.named += 1;
                }
                None => stats.unnamed += 1,
            }
        }
    }

    // Safety: the caller's contract carries through unchanged.
    unsafe { insert_ashes_of_war(&mut catalog, &mut stats, msg, module_base) };

    (catalog, stats, quivers)
}

/// Add every ash of war, keyed by skill name and valued by gem id.
///
///
/// The planner writes the skill's name (`GetArtsName`, `SwordArtsParam` row); the game acts on the
/// gem's id (`EquipParamGem`, minted by `GetGaItemHandleGem`). `EquipParamGem.swordArtsParamId`
/// joins them.
///
/// The gem table holds development rows too, and several rows can carry one skill. `arts * 100`
/// alone is wrong for some (arts 309 "Thops's Barrier" -> gem 30900 is "No Skill"; Igon's Drake
/// Hunt is arts 4210 but gem 548000), so the whole table is walked with an order-independent
/// tie-break (below).
///
/// # Safety
///
/// `msg` must be a live `MsgRepositoryImp*` and `module_base` the loaded image base, with the
/// param tables streamed (see [`params_ready`]).
unsafe fn insert_ashes_of_war(
    catalog: &mut MapCatalog,
    stats: &mut BuildStats,
    msg: usize,
    module_base: usize,
) {
    use eldenring::cs::{EquipParamGem, SoloParamRepository};
    use fromsoftware_shared::FromStatic;
    use std::collections::BTreeMap;

    // Safety: read-only enumeration behind the populated-singleton check.
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
        return;
    };
    // Resolved through `crate::native`, so a refusal means no ash names and is logged once under
    // the same name as the loops above.
    let Ok([arts_getter, gem_getter]) = crate::native::resolve_all(
        module_base,
        [
            (
                rva::GET_ARTS_NAME_RVA,
                name_getter_of(rva::GET_ARTS_NAME_RVA),
            ),
            (rva::GET_GEM_NAME_RVA, name_getter_of(rva::GET_GEM_NAME_RVA)),
        ],
    ) else {
        return;
    };

    // skill row -> (is the canonical `arts * 100` row, draws an icon, has an item name, gem row).
    //
    // The icon outranks the name: a development row carries `swordArtsParamId` as faithfully as a
    // real one, so the label is right while the tile draws `ICON`. Measured 2026-08-23: rows 103,
    // 146, 185, 191 won as "lowest row" next to real ashes at 401000 and 22800.
    //
    // `0` and `u16::MAX` both mean "no icon".
    let mut best: BTreeMap<u32, (bool, bool, bool, u32)> = BTreeMap::new();
    let mut iconless = 0usize;
    // arts row -> (how many gem rows carry it, the winner's icon id), for naming iconless ashes.
    let mut gem_shape: BTreeMap<u32, (usize, u16)> = BTreeMap::new();
    for (gem_id, row) in repo.rows::<EquipParamGem>() {
        let Ok(arts_id) = u32::try_from(row.sword_arts_param_id()) else {
            continue;
        };
        // Arts 0 is `No Skill`, a real purchasable Ash of War that strips the innate skill, not
        // "mount nothing" (which keeps it). Measured 2026-09-10: a Serpent Crest Shield asked for
        // `No Skill` came out `arts 10` while it was skipped. Same tie-break as the rest.
        _ = arts_id;
        // Safety: a verified getter RVA and the caller's live repository pointer.
        let named = unsafe { name_of(gem_getter, msg, gem_id) }.is_some();
        let icon = row.icon_id();
        let has_icon = icon != 0 && icon != u16::MAX;
        // The canonical row wins outright: `gem == arts * 100` is the purchasable item for most
        // skills, and only rows already carrying this arts id get here, so the 30900/548000 cases
        // cannot fire. Without it, low rows around 1000-1020 carrying the same skills win
        // (measured 2026-08-23: Flaming Strike gem 1010 instead of 21400, drawing `ICON`).
        let canonical = gem_id == arts_id.saturating_mul(100);
        let candidate = (canonical, has_icon, named, gem_id);
        gem_shape
            .entry(arts_id)
            .and_modify(|seen| seen.0 += 1)
            .or_insert((1, icon));
        best.entry(arts_id)
            .and_modify(|held| {
                // The canonical row beats everything; then an icon beats no icon; then a
                // named gem beats an unnamed one; among equals the lower row id wins.
                if (canonical, has_icon, named, core::cmp::Reverse(gem_id))
                    > (held.0, held.1, held.2, core::cmp::Reverse(held.3))
                {
                    *held = candidate;
                }
            })
            .or_insert(candidate);
    }

    for (arts_id, (_, has_icon, _, gem_id)) in best {
        // Counted: an ash whose only gem draws no icon still renders `ICON` on the tile.
        if !has_icon {
            iconless += 1;
            // Named with its winning row, icon id and row count, to tell a real placeholder from
            // a valid icon id `0` this filter rejects.
            let (rows, icon) = gem_shape.get(&arts_id).copied().unwrap_or((0, 0));
            // Safety: a verified getter RVA and the caller's live repository pointer.
            let label = unsafe { name_of(arts_getter, msg, arts_id) }
                .unwrap_or_else(|| format!("<unnamed arts {arts_id}>"));
            crate::log_line(&format!(
                "[build-import]   ICONLESS ASH {label:?} arts {arts_id} -> gem {gem_id} \
                 (iconId {icon}, {rows} gem row(s) carry this skill)"
            ));
        }
        // Safety: as above.
        let named = unsafe { name_of(arts_getter, msg, arts_id) };
        // `SwordArtsParam` row 0 (`No Skill`) has no name in the arts bundle, so without this the
        // name was claimed by gem 30900 (a placeholder carrying arts 309). The literal is the
        // planner's `weaponArt: "No Skill"`. Row 0 comes first (`best` iterates ascending) and
        // `MapCatalog::insert` is first-wins, so 30900 becomes an alternate.
        let named = match (arts_id, named) {
            (0, None) => Some("No Skill".to_owned()),
            (_, named) => named,
        };
        if arts_id == 0 {
            crate::log_line(&format!(
                "[build-import]   NO SKILL ASH: arts 0 -> gem {gem_id}, catalogued as {:?}",
                named.as_deref().unwrap_or("<nothing>")
            ));
        }
        match named {
            Some(name) => {
                catalog.insert(
                    Kind::AshOfWar,
                    &name,
                    Entry {
                        full_item_id: (Tag::Gem as u32) | gem_id,
                        // An `EquipParamGem` row has no `maxNum` or `potGroupId`; an ash rides onto
                        // its armament as `Grant::weapon_skill`.
                        max_stored: None,
                        somber: false,
                        pot_group: None,
                    },
                );
                stats.named += 1;
            }
            None => stats.unnamed += 1,
        }
    }
    stats.iconless_ashes = iconless;
}

/// Every goods row the game pot-caps, and which group it is capped against.
///
/// `EquipParamGoods.potGroupId` (壺グループID, `s8`, `-1..15`) ties a crafted consumable to its
/// vessel. `EquipInventoryData::UpdatePotsStates` (2.7.2.0 `0x14024e930`) builds two `int[16]`
/// tables on the inventory: `potItemsCapacity` at `+0xc8` from the group's regenerative materials
/// (Cracked Pots) and `potItemsCount` at `+0x88` from its consumables. `GetMaxAmountForItem`
/// (`0x14024e570`) answers `capacity[g] - count[g]`.
///
/// Both acquisition paths clamp silently: `EquipInventoryData::InsertItem` (`0x14024cfd0`) and
/// `UpdateQuantity` (`0x14024d760`) do `if (max < amount) amount = max;`, leaving
/// `EquipGameData.lastItemAddResult` at zero. Crafting goes through them too, so the grant frees
/// space in the group instead.
///
/// The predicate is the engine's `EquipParamGoodsLookupResult::IsPotConsumable` (2.7.2.0
/// `0x140d3d040`, instructions identical to 1.16.2):
///
/// ```text
/// CMP byte ptr [RDX + 0x3e], 0x0   ; goodsType == NORMAL_ITEM
/// MOVZX ECX, byte ptr [RDX + 0x2e] ; potGroupId
/// TEST CL, CL / JS                 ; ... >= 0
/// ```
///
/// The Cracked Pot (`goodsType == 0x0b`, REGENERATIVE_MATERIAL, `IsRegenerativeMaterial` at
/// 2.7.2.0 `0x140d3d070`) is excluded: it supplies the capacity.
/// `scripts/regulation-potgroup-census.py` finds 67 consumable rows across 4 groups, each with one
/// material (9500, 9510, 9501, 2009500).
/// Enumerated live, so it follows the player's patch and DLC.
pub struct PotGroups {
    /// Goods row id -> group, for pot consumables only.
    by_row: std::collections::BTreeMap<u32, u8>,
    /// Group -> every pot-consumable item id (goods-tagged) in it.
    members: [Vec<u32>; POT_GROUP_COUNT],
}

/// `EquipInventoryData::potItemsCount` / `potItemsCapacity` are `int[16]`, and `UpdatePotsStates`
/// discards any group id at or above that -- `if (uVar5 < 0x10)` guards both accumulations.
const POT_GROUP_COUNT: usize = 16;

/// `EquipParamGoods.goodsType` value for an ordinary consumable, the one half of
/// `IsPotConsumable`'s test that is not the group id.
const GOODS_TYPE_NORMAL_ITEM: u8 = 0x00;

impl PotGroups {
    /// Read the goods table. Empty when the repository is not up: pot handling is then inert.
    pub fn read() -> Self {
        use eldenring::cs::{EquipParamGoods, SoloParamRepository};
        use fromsoftware_shared::FromStatic;

        let mut by_row = std::collections::BTreeMap::new();
        let mut members: [Vec<u32>; POT_GROUP_COUNT] = Default::default();
        // Safety: read-only enumeration behind the populated-singleton check.
        let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
            return Self { by_row, members };
        };
        for (row_id, row) in repo.rows::<EquipParamGoods>() {
            if row.goods_type() != GOODS_TYPE_NORMAL_ITEM {
                continue;
            }
            let group = row.pot_group_id();
            if group < 0 || usize::from(group.unsigned_abs()) >= POT_GROUP_COUNT {
                continue;
            }
            let group = group.unsigned_abs();
            by_row.insert(row_id, group);
            members[usize::from(group)].push((Tag::Goods as u32) | row_id);
        }
        Self { by_row, members }
    }

    /// The group a goods row id is capped against, or `None` when the game does not cap it.
    pub fn group_of(&self, row_id: u32) -> Option<u8> {
        self.by_row.get(&row_id).copied()
    }

    /// Every pot-consumable item id in `group`, goods category nibble included.
    ///
    /// The only items whose deposit raises the ceiling for another member of the group.
    pub fn members(&self, group: u8) -> &[u32] {
        self.members
            .get(usize::from(group))
            .map_or(&[], Vec::as_slice)
    }

    /// How many rows the game pot-caps at all. Zero means this table could not be read.
    pub fn len(&self) -> usize {
        self.by_row.len()
    }

    /// Whether nothing was read.
    pub fn is_empty(&self) -> bool {
        self.by_row.is_empty()
    }
}

/// Which `EquipParamWeapon` rows are ammunition, and how many of each the game lets a player hold.
///
/// Arrows and bolts are `EquipParamWeapon` rows, so `EquipParamGoods.maxNum` ([`MaxHeld`]) does
/// not apply. `CS::EquipInventoryData::GetMaxAmountForItem` (2.7.2.0 `0x14024e570`) tail-jumps
/// non-goods to `::GetMaxItemQuantity` (2.7.2.0 `0x140675980`), whose weapon branch is:
///
/// ```text
/// EquipParamWeapon::GetEntry(&lookup, itemId & 0x0FFFFFFF);
/// if (lookup.row && (row->weaponCategory == 13 || row->weaponCategory == 14))
///     return row->maxArrowQuantity;
/// return 1;                                   // every other weapon: one armament
/// ```
///
/// # The two offsets
///
/// * 1.16.2 `_EQUIP_PARAM_WEAPON_ST` (size 664): `weaponCategory` at `0xE6` (`u8`),
///   `maxArrowQuantity` at `0x235` (`u8`).
/// * The consuming instructions are byte-identical across builds --
///   `0f b6 91 e6 00 00 00 / 80 fa 0d / 74 09 / 80 fa 0e / 0f 85 .. / 0f b6 81 35 02 00 00` --
///   at `0x140674887` in `eldenring-deobf.bin`, `0x1406756d7` in `eldenring-deobf-1.17.bin` and
///   `0x140675b87` in `eldenring-deobf-1.17.2.bin`.
/// * The installed 1.17 `regulation.bin` (`scripts/regulation-ammo-census.py`) has a 664-byte
///   stride, 73 rows in categories 13 and 14, and `maxArrowQuantity` `{1: 2, 20: 5, 30: 8, 99: 58}`
///   (Ballista Bolts, Great Arrows, ordinary arrows and bolts).
///
/// [`crate::read_character`] classifies by `wepType` (81 Arrow, 83 Great Arrow, 85 Bolt, 86
/// Ballista Bolt) instead; both select the same 73 rows, and the census script fails if they stop
/// agreeing.
pub struct Quivers {
    /// Ammunition row id -> `maxArrowQuantity`, whatever it declares.
    by_row: std::collections::BTreeMap<u32, u32>,
    /// Rows the `weaponCategory` and `wepType` classifications disagreed about. See
    /// [`Quivers::disagreements`].
    disagreements: usize,
}

impl Quivers {
    /// `EquipParamWeapon.weaponCategory` for arrows.
    const CATEGORY_ARROW: u8 = 13;
    /// `EquipParamWeapon.weaponCategory` for bolts.
    const CATEGORY_BOLT: u8 = 14;

    /// Read the weapon table. Empty when the repository is not up, which leaves every arrow
    /// unresolved rather than reclassified as an armament.
    pub fn read() -> Self {
        use eldenring::cs::{EquipParamWeapon, SoloParamRepository};
        use fromsoftware_shared::FromStatic;

        // The fields are private upstream, so `offset_of!` cannot pin them; the 664-byte size can
        // (1.16.2 struct and the 1.17 regulation stride). The disagreement count covers the rest.
        const _: () =
            assert!(core::mem::size_of::<eldenring::param::EQUIP_PARAM_WEAPON_ST>() == 664);

        let mut by_row = std::collections::BTreeMap::new();
        let mut disagreements = 0usize;
        // Safety: read-only enumeration behind the populated-singleton check.
        let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
            return Self {
                by_row,
                disagreements,
            };
        };
        for (row_id, row) in repo.rows::<EquipParamWeapon>() {
            let category = row.weapon_category();
            let by_category = category == Self::CATEGORY_ARROW || category == Self::CATEGORY_BOLT;
            // The cross-check for the missing field pin: `wepType` (`+0x1A6`, `u16`) selects the
            // same 73 rows, so a layout shift under one read shows up as a disagreement.
            if by_category != crate::read_character::is_ammunition(row.wep_type()) {
                disagreements += 1;
            }
            if !by_category {
                continue;
            }
            // Still ammunition without a declared quantity; the plan reads the absence as one.
            by_row.insert(row_id, u32::from(row.max_arrow_quantity()));
        }
        Self {
            by_row,
            disagreements,
        }
    }

    /// Rows the two ammunition classifications disagreed about.
    ///
    /// Zero on every measured build; non-zero means one of the two offsets is being read from the
    /// wrong place.
    pub fn disagreements(&self) -> usize {
        self.disagreements
    }

    /// Every ammunition row id.
    pub fn rows(&self) -> Vec<u32> {
        self.by_row.keys().copied().collect()
    }

    /// The `maxArrowQuantity` an ammunition row declares, or `None` for a row that is not
    /// ammunition at all.
    ///
    /// A declared zero is `None`, read by the plan as one copy, like [`MaxHeld`].
    pub fn of(&self, row_id: u32) -> Option<u32> {
        self.by_row.get(&row_id).copied().filter(|max| *max > 0)
    }

    /// Whether `row_id` is an ammunition row, whatever quantity it declares.
    pub fn contains(&self, row_id: u32) -> bool {
        self.by_row.contains_key(&row_id)
    }

    /// How many ammunition rows were found. Zero means this table could not be read.
    pub fn len(&self) -> usize {
        self.by_row.len()
    }

    /// Whether nothing was read.
    pub fn is_empty(&self) -> bool {
        self.by_row.is_empty()
    }
}

/// How many of each goods row the game lets a player hold: `EquipParamGoods.maxNum`.
///
/// `CS::EquipInventoryData::GetMaxAmountForItem` (2.7.2.0 `0x14024e570`), for a goods id:
///
/// ```text
/// GetEntry(&lookup, itemId & 0x0FFFFFFF);
/// if (GetPotGroupId(&lookup) >= 0)  return limitedPots ? capacity[g] - count[g] : 99;
/// if (lookup.paramRow && 0 < lookup.paramRow->maxNum) return lookup.paramRow->maxNum;
/// return 99;
/// ```
///
/// `maxNum` is `+0x3A` in the 176-byte `EQUIP_PARAM_GOODS_ST`, between `potGroupId` (`+0x2E`) and
/// `goodsType` (`+0x3E`); 1.16.2 field 21, offset 58. The installed 1.17 `regulation.bin` has the
/// same stride and reads 1 for great runes and crystal tears, 20 for the Flask of Cerulean Tears,
/// 99 for both boluses and 10 for pot-group consumables. Read through
/// `EquipParamGoods::max_num()`.
pub struct MaxHeld {
    /// Goods row id -> `maxNum`, for rows that declare a positive one.
    by_row: std::collections::BTreeMap<u32, u32>,
}

impl MaxHeld {
    /// Read the goods table. Empty when the repository is not up: every consumable falls back to
    /// one copy.
    pub fn read() -> Self {
        use eldenring::cs::{EquipParamGoods, SoloParamRepository};
        use fromsoftware_shared::FromStatic;

        let mut by_row = std::collections::BTreeMap::new();
        // Safety: read-only enumeration behind the populated-singleton check.
        let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
            return Self { by_row };
        };
        for (row_id, row) in repo.rows::<EquipParamGoods>() {
            let max_num = row.max_num();
            // The engine's `0 < maxNum` test. Such a row would get 99 from the engine; it is left
            // absent so the plan grants one. Two rows in the installed 1.17 table.
            if max_num > 0 {
                by_row.insert(row_id, max_num.unsigned_abs().into());
            }
        }
        Self { by_row }
    }

    /// The `maxNum` a goods row declares, or `None` when it declares none.
    pub fn of(&self, row_id: u32) -> Option<u32> {
        self.by_row.get(&row_id).copied()
    }

    /// How many rows declared one. Zero means this table could not be read.
    pub fn len(&self) -> usize {
        self.by_row.len()
    }

    /// Whether nothing was read.
    pub fn is_empty(&self) -> bool {
        self.by_row.is_empty()
    }
}

/// Whether a param table has been streamed in.
///
/// `SoloParamRepository::get_param_file` does `holder.get_res_cap(0).expect(...)`, so `rows()` on
/// an unstreamed table panics. The res cap is an `Option`, so checking it is safe.
fn holder_ready<P: eldenring::cs::SoloParam>(repo: &eldenring::cs::SoloParamRepository) -> bool {
    repo.solo_param_holders
        .get(P::INDEX as usize)
        .and_then(|holder| holder.get_res_cap(0))
        .is_some()
}

/// Whether every table the catalog reads is loaded.
///
/// All of them: a partially streamed repository would panic on a later category.
pub fn params_ready() -> bool {
    use eldenring::cs::{
        EquipParamAccessory, EquipParamGem, EquipParamGoods, EquipParamProtector, EquipParamWeapon,
        Magic, ReinforceParamWeapon, SoloParamRepository, SwordArtsParam,
    };
    use fromsoftware_shared::FromStatic;

    // Safety: read-only field access behind the populated-singleton check.
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
        return false;
    };
    holder_ready::<EquipParamWeapon>(repo)
        && holder_ready::<EquipParamProtector>(repo)
        && holder_ready::<EquipParamAccessory>(repo)
        && holder_ready::<EquipParamGoods>(repo)
        && holder_ready::<SwordArtsParam>(repo)
        // The ash catalog joins the gem and arts tables, and `ReinforceLevels` reads the third.
        && holder_ready::<EquipParamGem>(repo)
        && holder_ready::<ReinforceParamWeapon>(repo)
        && holder_ready::<Magic>(repo)
}

/// The live `CS::MsgRepositoryImp*`, or `None` before it exists.
///
/// Read from the game's global: upstream's `MsgRepositoryImp` exists only in a local fork, not at
/// the revision CI pins. The address lives in `er-game-base::rva`. Zero is "not constructed yet";
/// the caller re-asks next frame.
pub fn msg_repository() -> Option<usize> {
    let base = er_game_base::mem::game_module_base().ok()?;
    // Safety: a fault-checked read of one pointer-sized slot in the loaded image.
    let repository = unsafe {
        er_game_base::mem::safe_read_usize(er_game_base::mem::game_data_addr(
            base,
            er_game_base::rva::MSG_REPOSITORY_GLOBAL_RVA,
            "MSG_REPOSITORY_GLOBAL_RVA",
        ))
    }?;
    (repository != 0).then_some(repository)
}

/// The `SwordArtsParam` row an `EquipParamGem` row carries, straight off the live table.
///
/// The import's own check: the build names a gem, the worn weapon reports an arts row, and only
/// `EquipParamGem.swordArtsParamId` says whether they are the same ash.
pub fn arts_row_for_gem(gem_row: u32) -> Option<u32> {
    use eldenring::cs::{EquipParamGem, SoloParamRepository};
    use fromsoftware_shared::FromStatic;

    // Safety: read-only row access behind the populated-singleton check.
    let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
        return None;
    };
    repo.rows::<EquipParamGem>()
        .find(|(id, _)| *id == gem_row)
        .and_then(|(_, row)| u32::try_from(row.sword_arts_param_id()).ok())
}

/// Which upgrade levels the game actually has rows for, so a requested level cannot invent one.
///
/// `EquipParamWeapon::GetEntry(paramId)` takes the row as `(paramId / 100) * 100` and the level as
/// `paramId % 100`, looking up `ReinforceParamWeapon::GetEntry(row.reinforceTypeId + level)`.
/// Somber armaments stop at +10, so +25 finds a null row. The build's `weaponUpgrade` cannot say
/// somber from standard, so this asks which rows exist and takes the highest at or below the
/// request.
pub struct ReinforceLevels {
    /// Every `ReinforceParamWeapon` row id present in the live table.
    rows: std::collections::BTreeSet<u32>,
}

impl ReinforceLevels {
    /// Read the table. Empty when the repository is not up, which clamps everything to +0.
    pub fn read() -> Self {
        use eldenring::cs::{ReinforceParamWeapon, SoloParamRepository};
        use fromsoftware_shared::FromStatic;

        // Safety: read-only enumeration behind the populated-singleton check.
        let rows = match unsafe { SoloParamRepository::instance() } {
            Ok(repo) => repo
                .rows::<ReinforceParamWeapon>()
                .map(|(id, _)| id)
                .collect(),
            Err(_) => std::collections::BTreeSet::new(),
        };
        Self { rows }
    }

    /// The game level to store for an armament the build wants at `requested`.
    ///
    /// `is_character_default` says which scale `requested` is on
    /// (`er_build_import_core::plan::Grant::upgrade_is_character_default`):
    ///
    /// * a per-slot `upgrade` is already the game's level, so it is only clamped;
    /// * the character-wide `weaponUpgrade` is in smithing-stone levels, so for a somber armament
    ///   it is mapped down first (`17` is the game's +7, not a clamped +10).
    ///
    /// Somber is measured: an armament whose highest existing row is
    /// [`er_build_import_core::plan::MAX_SOMBER_LEVEL`].
    pub fn game_level_for(
        &self,
        weapon_param_id: u32,
        requested: u16,
        is_character_default: bool,
    ) -> u16 {
        use er_build_import_core::plan::{
            MAX_REGULAR_LEVEL, MAX_SOMBER_LEVEL, somber_level_for_regular,
        };

        if !is_character_default {
            return self.clamp(weapon_param_id, requested);
        }
        let max = self.clamp(weapon_param_id, MAX_REGULAR_LEVEL);
        let wanted = if max == MAX_SOMBER_LEVEL {
            somber_level_for_regular(requested)
        } else {
            requested
        };
        self.clamp(weapon_param_id, wanted)
    }

    /// The highest level at or below `requested` that `weapon_param_id` actually has a row for.
    ///
    /// 0 when the armament row cannot be read.
    pub fn clamp(&self, weapon_param_id: u32, requested: u16) -> u16 {
        use eldenring::cs::{EquipParamWeapon, SoloParamRepository};
        use fromsoftware_shared::FromStatic;

        if self.rows.is_empty() {
            return 0;
        }
        // Safety: read-only row access behind the populated-singleton check.
        let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else {
            return 0;
        };
        // The armament's own row is the +0 row of its affinity, which is what the plan builds.
        let Some(reinforce_type) = repo
            .rows::<EquipParamWeapon>()
            .find(|(id, _)| *id == weapon_param_id)
            .map(|(_, row)| i64::from(row.reinforce_type_id()))
        else {
            return 0;
        };
        (0..=requested)
            .rev()
            .find(|level| {
                u32::try_from(reinforce_type + i64::from(*level))
                    .is_ok_and(|id| self.rows.contains(&id))
            })
            .unwrap_or(0)
    }
}
