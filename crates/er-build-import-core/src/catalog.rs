//! The item catalog: name -> item id, scoped by category.
//!
//! Elden Ring reuses item names across categories, so lookup is keyed by [`Kind`]. Seven names
//! are ambiguous in the planner's own database (2063 entries):
//!
//! | name | spell | ash of war | other |
//! |---|---|---|---|
//! | `Golden Vow` | 6600 | 60300 | consumable 2003170 |
//! | `Beast Claw` | 6820 | -- | weapon 68500000 |
//! | `Glintstone Pebble` | 4000 | 20300 | -- |
//! | `Glintblade Phalanx` | 4300 | 20000 | -- |
//! | `Carian Greatsword` | 4430 | 21900 | -- |
//! | `Carian Retaliation` | 4640 | 30500 | -- |
//! | `Thops's Barrier` | 4630 | 31000 | -- |

use std::collections::HashMap;

use serde::Deserialize;

use crate::name::fold;

/// Which of the planner's seven item databases a name should be looked up in.
///
/// Deserializes from its snake-case name (`"weapon"`, `"ash_of_war"`, `"great_rune"`), as a
/// host-built catalog file names it ([`crate::gear::CatalogRow`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Armaments, including staves, seals and shields.
    Weapon,
    /// Head / body / arms / legs armour.
    Protector,
    /// Talismans.
    Talisman,
    /// Sorceries and incantations.
    Spell,
    /// Consumables, crafting items and pots.
    Tool,
    /// Ashes of war, referenced by a weapon slot's `weaponArt`.
    AshOfWar,
    /// Arrows and bolts.
    Ammo,
    /// Great runes.
    ///
    ///
    /// Not a subset of [`Kind::Tool`]: the goods table has several rows named e.g. "Godrick's
    /// Great Rune", and `GetGreatruneEnumByGoodsId` accepts only rows 191..=196 (a name lookup
    /// once picked row 8148, which never equips).
    GreatRune,
}

impl Kind {
    /// Human-readable label, used in unresolved-item reports.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Weapon => "weapon",
            Kind::Protector => "armour",
            Kind::Talisman => "talisman",
            Kind::Spell => "spell",
            Kind::Tool => "tool",
            Kind::AshOfWar => "ash of war",
            Kind::Ammo => "ammo",
            Kind::GreatRune => "great rune",
        }
    }

    /// The category-tagged item id of row `row` in this kind's param table.
    ///
    /// The game's nibble, as `er-build-import-runtime` tags rows: armaments and ammunition 0
    /// (`EquipParamWeapon`), armour 1, talismans 2, goods 4 (spells, tools, great runes), ash of
    /// war 8 (`EquipParamGem`; see [`crate::plan::GEM_ITEM_CATEGORY`]).
    /// [`crate::sweep::Category::of`] reads them back.
    ///
    /// ```
    /// use er_build_import_core::catalog::Kind;
    /// assert_eq!(Kind::Weapon.item_id(21_070_000), 21_070_000);
    /// assert_eq!(Kind::Protector.item_id(140_100), 0x1000_0000 | 140_100);
    /// assert_eq!(Kind::AshOfWar.item_id(65_200), 0x8000_0000 | 65_200);
    /// ```
    #[must_use]
    pub fn item_id(self, row: u32) -> u32 {
        let tag = match self {
            Kind::Weapon | Kind::Ammo => 0x0000_0000,
            Kind::Protector => 0x1000_0000,
            Kind::Talisman => 0x2000_0000,
            Kind::Spell | Kind::Tool | Kind::GreatRune => 0x4000_0000,
            Kind::AshOfWar => crate::plan::GEM_ITEM_CATEGORY,
        };
        tag | (row & crate::sweep::ITEM_ID_ROW_MASK)
    }
}

/// One catalog row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// The category-tagged item id: `(category_nibble << 28) | param_id`.
    ///
    /// In the planner's database (all 2063 entries) the low 28 bits are the param row and the
    /// nibble is 0 for weapons/ammo, 1 for protectors, 2 for talismans and ashes, 4 for goods.
    pub full_item_id: u32,
    /// How many the game itself lets the player hold.
    ///
    /// `None` means not asked or not answered; the grant path reads it as one.
    ///
    /// The engine's ceiling: `CS::EquipInventoryData::GetMaxAmountForItem` (2.7.2.0 `0x14024e570`)
    /// reduces, for a goods item that is not pot-capped, to `paramRow->maxNum > 0 ? maxNum : 99`.
    /// Every other category goes to `::GetMaxItemQuantity` (2.7.2.0 `0x140675980`), which answers 1
    /// for armaments, protectors and talismans and `EquipParamWeapon.maxArrowQuantity` for
    /// `weaponCategory` 13 or 14. So for [`Kind::Ammo`] this holds `maxArrowQuantity`.
    ///
    /// Against the installed 1.17 `regulation.bin`, the fixture's tool, great rune and tear rows
    /// match `maxNum` (Clarifying Boluses 99, Flask of Cerulean Tears 20, Opaline Pickled Liver 5,
    /// Blessing of Marika 1, Mohg's Great Rune 1); the planner's spell rows record
    /// `maxRepositoryNum` (600, `maxNum` 99), unused since a spell is granted once.
    ///
    /// Not a delivery promise: a pot-group item is capped far lower ([`Entry::pot_group`]).
    pub max_stored: Option<u32>,
    /// Whether the armament upgrades with Somber Smithing Stones.
    pub somber: bool,
    /// `EquipParamGoods.potGroupId` when this item is one the game pot-caps, else `None`.
    ///
    /// A pot-group consumable is held only up to the group's Cracked Pots (or Ritual Pots, or
    /// Perfume Bottles): `EquipInventoryData::UpdatePotsStates` (0x14024e930) sums the group's
    /// materials into `potItemsCapacity[16]` and consumables into `potItemsCount[16]`,
    /// `GetMaxAmountForItem` (0x14024e570) hands out the difference, and `InsertItem` (0x14024cfd0)
    /// and `UpdateQuantity` (0x14024d760) clamp silently with `if (max < amount) amount = max;`.
    ///
    /// Mirrors `EquipParamGoodsLookupResult::IsPotConsumable` (2.7.2.0 `0x140d3d040`):
    /// `goodsType == 0` (NORMAL_ITEM) **and** `potGroupId >= 0`. The Cracked Pot (`goodsType ==
    /// 0x0b`, REGENERATIVE_MATERIAL) supplies the capacity and is excluded.
    /// `scripts/regulation-potgroup-census.py`: 67 rows across 4 groups, each with one material
    /// (9500 / 9510 / 9501 / 2009500).
    pub pot_group: Option<u8>,
}

/// Resolves an item name, within a category, to its id.
///
///
/// A trait so the id source is swappable: an offline table for tests, the game's own params at
/// runtime.
pub trait Catalog {
    /// Look up `name` (unfolded; the implementation folds it) within `kind`.
    fn lookup(&self, kind: Kind, name: &str) -> Option<Entry>;

    /// Ids other than [`Self::lookup`]'s answer that the same name also resolves to.
    ///
    ///
    /// Each upgrade level of a flask is its own goods row under the same name, so "Flask of Crimson
    /// Tears" is many ids. Empty by default for offline tables.
    fn alternates(&self, _kind: Kind, _name: &str) -> Vec<u32> {
        Vec::new()
    }

    /// Every id that is this item at some upgrade level, the primary included.
    ///
    ///
    /// [`Self::alternates`] covers identical names only, and an upgraded flask is named otherwise:
    /// `flask of crimson tears` is goods 1000/1001 and `flask of crimson tears +9` 1018/1019. A
    /// character who drank one Sacred Tear holds none of the alternates (imports on 2026-08-25 and
    /// 2026-08-31 missed 0x400003E9/0x4000041B and 0x400003E8/0x4000041A). The upgraded row's
    /// `GoodsName` is the base name plus ` +N`, for talismans too (`Erdtree's Favor +2`); armaments
    /// carry their level in the id instead. Defaults to `alternates` plus the primary.
    fn upgrade_variants(&self, kind: Kind, name: &str) -> Vec<u32> {
        let mut ids: Vec<u32> = self
            .lookup(kind, name)
            .map(|entry| entry.full_item_id)
            .into_iter()
            .collect();
        ids.extend(self.alternates(kind, name));
        ids
    }
}

/// An in-memory catalog keyed by `(kind, folded name)`.
///
/// Names are not unique, so every id is kept: the first inserted is the primary answer and later
/// ones are [`MapCatalog::alternates`], which the grant path checks for an already-held copy (a
/// last-wins map once granted a second Flask of Wondrous Physick).
#[derive(Debug, Clone, Default)]
pub struct MapCatalog {
    entries: HashMap<(Kind, String), Entry>,
    /// Every entry that lost a name collision, in insertion order under its key.
    alternates: HashMap<(Kind, String), Vec<Entry>>,
}

impl MapCatalog {
    /// An empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one row. Returns `self` so tables can be built in one expression.
    pub fn with(mut self, kind: Kind, name: &str, entry: Entry) -> Self {
        self.insert(kind, name, entry);
        self
    }

    /// Add one row.
    ///
    /// A second row under an existing name joins [`Self::alternates`]; the first stays primary, so
    /// answers do not shuffle with the game's enumeration order.
    pub fn insert(&mut self, kind: Kind, name: &str, entry: Entry) {
        let key = (kind, fold(name));
        match self.entries.get(&key) {
            Some(existing) if *existing == entry => {}
            Some(_) => self.alternates.entry(key).or_default().push(entry),
            None => {
                self.entries.insert(key, entry);
            }
        }
    }

    /// Other rows that share `name` within `kind`, in the order the game enumerated them.
    ///
    ///
    /// Usually empty; non-empty means a bare id cannot identify what the player holds.
    pub fn alternates(&self, kind: Kind, name: &str) -> &[Entry] {
        self.alternates
            .get(&(kind, fold(name)))
            .map_or(&[], Vec::as_slice)
    }

    /// Every id under `name` or under `name +N`, within `kind`, sorted and deduplicated.
    ///
    /// See [`Catalog::upgrade_variants`]. [`fold`] preserves `+`, so `"Erdtree's Favor +2"` is
    /// found by the prefix `"erdtree's favor +"`; the trailing space keeps
    /// `"flask of crimson tears"` from claiming a longer name.
    pub fn upgrade_variants(&self, kind: Kind, name: &str) -> Vec<u32> {
        let base = fold(name);
        let prefix = format!("{base} +");
        let is_family =
            |key: &(Kind, String)| key.0 == kind && (key.1 == base || key.1.starts_with(&prefix));
        let mut ids: Vec<u32> = self
            .entries
            .iter()
            .filter(|(key, _)| is_family(key))
            .map(|(_, entry)| entry.full_item_id)
            .chain(
                self.alternates
                    .iter()
                    .filter(|(key, _)| is_family(key))
                    .flat_map(|(_, extra)| extra.iter().map(|entry| entry.full_item_id)),
            )
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Every `(kind, folded name)` that resolved to more than one id, with all of its ids.
    ///
    /// Reported at import time rather than discovered from a duplicated item later.
    pub fn collisions(&self) -> Vec<(Kind, String, Vec<u32>)> {
        let mut found: Vec<(Kind, String, Vec<u32>)> = self
            .alternates
            .iter()
            .map(|((kind, name), extra)| {
                let mut ids: Vec<u32> = self
                    .entries
                    .get(&(*kind, name.clone()))
                    .map(|primary| primary.full_item_id)
                    .into_iter()
                    .collect();
                ids.extend(extra.iter().map(|entry| entry.full_item_id));
                (*kind, name.clone(), ids)
            })
            .collect();
        found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        found
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the catalog holds no rows.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Catalog for MapCatalog {
    fn lookup(&self, kind: Kind, name: &str) -> Option<Entry> {
        self.entries.get(&(kind, fold(name))).copied()
    }

    fn alternates(&self, kind: Kind, name: &str) -> Vec<u32> {
        MapCatalog::alternates(self, kind, name)
            .iter()
            .map(|entry| entry.full_item_id)
            .collect()
    }

    fn upgrade_variants(&self, kind: Kind, name: &str) -> Vec<u32> {
        MapCatalog::upgrade_variants(self, kind, name)
    }
}

/// Build a simple entry with no known hold limit and standard upgrade material.
///
///
/// `max_stored: None` grants one, right for armaments and armour; consumables want the game's
/// number ([`Entry::max_stored`]).
pub fn entry(full_item_id: u32) -> Entry {
    Entry {
        full_item_id,
        max_stored: None,
        somber: false,
        pot_group: None,
    }
}
