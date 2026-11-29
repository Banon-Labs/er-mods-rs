//! The subset of a planner build document this crate reads.
//!
//! Everything not needed to grant and equip items is ignored, so an upstream field addition cannot
//! fail the parse.

use serde::Deserialize;
use std::collections::BTreeMap;

/// A build as served by `GET /inventories/{id}`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct BuildDoc {
    /// The share id, i.e. the `?b=` value.
    #[serde(default)]
    pub id: String,
    /// The build's display name.
    #[serde(default)]
    pub name: String,
    /// Starting class, when the author picked one.
    #[serde(default, rename = "characterClass")]
    pub character_class: Option<String>,
    /// Default armament upgrade level for slots that do not override it.
    #[serde(default, rename = "weaponUpgrade")]
    pub weapon_upgrade: u16,
    /// Requested level and attributes (`rl`, `vig`, `str`, ...).
    #[serde(default)]
    pub stats: BTreeMap<String, i64>,
    /// The named loadout sets, per equip category. Absent before the planner had sets.
    #[serde(default)]
    pub sets: Sets,
    /// Armaments. Named `inventory` upstream.
    #[serde(default)]
    pub inventory: SlotList,
    /// Sorceries and incantations, in memorisation order.
    #[serde(default)]
    pub spells: SlotList,
    /// Talismans.
    #[serde(default)]
    pub talismans: SlotList,
    /// Armour, keyed by body part (`head`, `body`, `arms`, `legs`).
    #[serde(default)]
    pub protectors: BTreeMap<String, SlotList>,
    /// Consumables, flask and physick configuration.
    #[serde(default)]
    pub items: Items,
    /// Whether the build two-hands its main armament.
    #[serde(default, rename = "is2h")]
    pub two_handing: bool,
    /// Equipped great rune, when the author chose one.
    #[serde(default, rename = "greatRune")]
    pub great_rune: Option<String>,
    /// The character's appearance, as the planner's Cosmetics tab carries it.
    ///
    /// Absent when the author never opened that tab and on builds before planner v2.19; the
    /// character's own face is then kept ([`crate::sliders::SlidersRejection::Absent`]).
    #[serde(default)]
    pub sliders: Option<crate::sliders::SlidersDoc>,
}

impl BuildDoc {
    /// The appearance this build asks for, or why there is none to apply.
    ///
    /// A `sliders` object with no values is [`SlidersRejection::Absent`]: the planner writes that
    /// shape when the tab is opened and nothing touched, and applying it would zero every slider.
    ///
    /// ```
    /// use er_build_import_core::model;
    /// let none = model::parse("{}").expect("parses");
    /// assert!(none.appearance().is_err());
    ///
    /// let empty = model::parse(r#"{"sliders":{"sliders":{}}}"#).expect("parses");
    /// assert!(empty.appearance().is_err());
    ///
    /// let some = model::parse(r#"{"sliders":{"sliders":{"age":3}}}"#).expect("parses");
    /// assert_eq!(some.appearance().expect("present").sliders["age"], 3);
    /// ```
    ///
    /// # Errors
    ///
    /// [`SlidersRejection::Absent`] when the build names no appearance.
    pub fn appearance(&self) -> Result<&crate::sliders::SlidersDoc, crate::SlidersRejection> {
        self.sliders
            .as_ref()
            .filter(|found| !found.sliders.is_empty())
            .ok_or(crate::SlidersRejection::Absent)
    }
}

/// A category's slot list.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SlotList {
    /// The slots themselves.
    #[serde(default)]
    pub slots: Vec<Slot>,
}

/// One item in a build.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Slot {
    /// The item's display name -- the only identifier the payload carries.
    #[serde(default)]
    pub name: String,
    /// Position within its list.
    #[serde(default)]
    pub order: i64,
    /// Per-slot upgrade level overriding [`BuildDoc::weapon_upgrade`].
    #[serde(default)]
    pub upgrade: Option<u16>,
    /// Affinity, e.g. `Occult`. Absent means `Standard`.
    #[serde(default)]
    pub infusion: Option<String>,
    /// Ash of war on this armament, if any.
    #[serde(default, rename = "weaponArt")]
    pub weapon_art: Option<String>,
    /// The equip position this slot holds **in the active set**.
    ///
    /// A cache of `equipSet[active]`; the importer reads [`Slot::equip_index_in_set`].
    #[serde(default, rename = "equipIndex")]
    pub equip_index: Option<u32>,
    /// The equip position this slot holds in *each* set, indexed by set.
    ///
    ///
    /// Holes are sets the item is not equipped in; absent on pre-sets builds.
    #[serde(default, rename = "equipSet")]
    pub equip_set: Option<Vec<Option<u32>>>,
}

impl Slot {
    /// The equip position this slot holds in set `set_index`, if any.
    ///
    /// `equipSet` is authoritative. When absent the build predates sets, which means set 0 only --
    /// what the planner's migration (`equipSet = [equipIndex]`) produces.
    ///
    /// ```
    /// use er_build_import_core::model;
    /// let doc = model::parse(
    ///     r#"{"inventory":{"slots":[{"name":"Shamshir","equipSet":[null,2]}]}}"#,
    /// )
    /// .expect("parses");
    /// let slot = &doc.inventory.slots[0];
    /// assert_eq!(slot.equip_index_in_set(0), None);
    /// assert_eq!(slot.equip_index_in_set(1), Some(2));
    /// ```
    pub fn equip_index_in_set(&self, set_index: usize) -> Option<u32> {
        match self.equip_set.as_ref() {
            Some(sets) => sets.get(set_index).copied().flatten(),
            None if set_index == 0 => self.equip_index,
            None => None,
        }
    }

    /// The equip position this slot holds in the set that is currently active.
    ///
    /// As [`Slot::equip_index_in_set`], except where `equipSet` has a hole at the active set while
    /// `equipIndex` names a position: the source is then stale and the cache is the only record.
    ///
    /// Measured on build `b36964c2314bc5`, 2026-09-22: four talisman rows with `equipIndex` 0..3,
    /// two of them `equipSet: [null]`; reading `equipSet` alone dropped positions 0 and 2. Not
    /// applied to inactive sets, where the cache describes another loadout.
    ///
    /// ```
    /// use er_build_import_core::model;
    /// let doc = model::parse(
    ///     r#"{"talismans":{"slots":[
    ///          {"name":"Ritual Shield Talisman","equipSet":[null],"equipIndex":0},
    ///          {"name":"Great-Jar's Arsenal","equipSet":[3],"equipIndex":3}]}}"#,
    /// )
    /// .expect("parses");
    /// let stale = &doc.talismans.slots[0];
    /// assert_eq!(stale.equip_index_in_set(0), None);
    /// assert_eq!(stale.equip_index_in_active_set(0), Some(0));
    /// // A row whose keys agree reads the same either way, and an inactive set is untouched.
    /// let agreeing = &doc.talismans.slots[1];
    /// assert_eq!(agreeing.equip_index_in_active_set(0), Some(3));
    /// assert_eq!(stale.equip_index_in_active_set(1), None);
    /// ```
    pub fn equip_index_in_active_set(&self, set_index: usize) -> Option<u32> {
        self.equip_index_in_set(set_index).or_else(|| {
            // Only a hole the array declares contradicts; an array that stops short of this set
            // says nothing about it.
            match self.equip_set.as_ref() {
                Some(sets) if sets.get(set_index).is_some() => self.equip_index,
                _ => None,
            }
        })
    }
}

/// The loadout sets a build carries, one independent list per equip category.
///
/// One active set per category; each switches independently.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Sets {
    /// Armament sets.
    #[serde(default)]
    pub weapons: Vec<EquipSet>,
    /// Talisman sets.
    #[serde(default)]
    pub talismans: Vec<EquipSet>,
    /// Armour sets, shared by all four body parts.
    #[serde(default)]
    pub protectors: Vec<EquipSet>,
}

impl Sets {
    /// The active armament set.
    pub fn active_weapons(&self) -> usize {
        active_index(&self.weapons)
    }

    /// The active talisman set.
    pub fn active_talismans(&self) -> usize {
        active_index(&self.talismans)
    }

    /// The active armour set.
    pub fn active_protectors(&self) -> usize {
        active_index(&self.protectors)
    }
}

/// One named loadout set.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct EquipSet {
    /// The author's label for it, e.g. `Bows`.
    #[serde(default)]
    pub name: String,
    /// Whether this is the set the planner is currently showing.
    #[serde(default)]
    pub active: bool,
}

/// Which set of `list` is active, defaulting to the first.
///
/// A build with no `sets` key or no `active` flag still imports set 0, which is what the planner
/// renders and what a pre-sets `equipIndex` belongs to.
fn active_index(list: &[EquipSet]) -> usize {
    list.iter().position(|set| set.active).unwrap_or(0)
}

/// Consumables and flasks.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Items {
    /// Consumable/crafting items.
    #[serde(default)]
    pub tools: SlotList,
    /// Physick tears; entries are `null` when a slot is left empty.
    #[serde(default, rename = "crystalTears")]
    pub crystal_tears: Vec<Option<String>>,
    /// Flask allocation: `level` (Sacred Tears), `total`, and the crimson/cerulean split.
    #[serde(default)]
    pub flasks: Flasks,
    /// Equipped arrows and bolts.
    #[serde(default)]
    pub ammo: Ammo,
}

/// The four ammunition positions, each holding an item name.
///
/// Not a [`SlotList`]: a flat object keyed by position with bare name values --
/// `{"arrow1": "Bone Arrow", "bolt2": "Lightning Bolt"}` -- so no `order`, `equipIndex`, `equipSet`
/// or upgrade. From the planner's code: its picker writes `character.items.ammo[slot] = ammo.name`
/// for `['arrow1','arrow2']` and `['bolt1','bolt2']`, and its view reads
/// `e.arrow1 ? {name: e.arrow1} : null`.
///
/// Absent and `{}` mean the same (the planner's default, and the feature shipped in 3.9,
/// 2025-07-25). An older `{"slots": [...]}` shape is deleted by the planner's own migration
/// (`if (items.ammo && 'slots' in items.ammo) delete items.ammo`), so it is not supported. No
/// quantity either: see `plan::ammo_quantity`. [`AMMO_POSITION_KEYS`] is shared with the exporter.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Ammo {
    /// First arrow position, `ChrAsmSlot::Arrow1`.
    #[serde(default)]
    pub arrow1: Option<String>,
    /// Second arrow position, `ChrAsmSlot::Arrow2`.
    #[serde(default)]
    pub arrow2: Option<String>,
    /// First bolt position, `ChrAsmSlot::Bolt1`.
    #[serde(default)]
    pub bolt1: Option<String>,
    /// Second bolt position, `ChrAsmSlot::Bolt2`.
    #[serde(default)]
    pub bolt2: Option<String>,
}

/// The planner's four ammunition keys, **in `ChrAsmSlot` order** -- `Arrow1 = 6, Bolt1 = 7,
/// Arrow2 = 8, Bolt2 = 9`.
///
/// The order is the engine's and the spellings the planner's: the planner's UI groups
/// (`['arrow1','arrow2']`, then `['bolt1','bolt2']`), and that grouping added to
/// [`crate::equip::CHR_ASM_SLOT_AMMO_1`] would put bolts in arrow slots.
pub const AMMO_POSITION_KEYS: [&str; 4] = ["arrow1", "bolt1", "arrow2", "bolt2"];

impl Ammo {
    /// The four positions **in `ChrAsmSlot` order**, each with the planner key that names it.
    ///
    /// The interleave lives here once (see [`AMMO_POSITION_KEYS`]).
    ///
    /// ```
    /// use er_build_import_core::model;
    /// let doc = model::parse(r#"{"items":{"ammo":{"bolt1":"Bolt","arrow1":"Bone Arrow"}}}"#)
    ///     .expect("parses");
    /// let positions = doc.items.ammo.positions();
    /// assert_eq!(positions[0], ("arrow1", Some("Bone Arrow")));
    /// assert_eq!(positions[1], ("bolt1", Some("Bolt")));
    /// assert_eq!(positions[2], ("arrow2", None));
    /// assert_eq!(positions[3], ("bolt2", None));
    /// ```
    pub fn positions(&self) -> [(&'static str, Option<&str>); AMMO_POSITION_KEYS.len()] {
        let names = [
            self.arrow1.as_deref(),
            self.bolt1.as_deref(),
            self.arrow2.as_deref(),
            self.bolt2.as_deref(),
        ];
        core::array::from_fn(|index| (AMMO_POSITION_KEYS[index], names[index]))
    }

    /// Whether the build equips no ammunition at all.
    ///
    /// ```
    /// use er_build_import_core::model;
    /// assert!(model::parse(r#"{"items":{"ammo":{}}}"#).expect("parses").items.ammo.is_empty());
    /// assert!(model::parse(r#"{"items":{}}"#).expect("parses").items.ammo.is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.positions().iter().all(|(_, name)| name.is_none())
    }
}

/// Flask allocation.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Flasks {
    /// Flask potency, i.e. Sacred Tears drunk.
    #[serde(default)]
    pub level: u32,
    /// Total flasks, i.e. Golden Seeds spent.
    #[serde(default)]
    pub total: u32,
    /// Flasks allocated to Crimson Tears.
    #[serde(default)]
    pub crimson: u32,
    /// Flasks allocated to Cerulean Tears.
    #[serde(default)]
    pub cerulean: u32,
}

/// Parse a planner build document.
///
/// # Errors
///
/// Returns the underlying `serde_json` error when the payload is not a build
/// document.
pub fn parse(json: &str) -> Result<BuildDoc, serde_json::Error> {
    serde_json::from_str(json)
}
