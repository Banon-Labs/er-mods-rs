//! What the character should be *wearing*, as opposed to merely carrying.
//!
//! Turns a [`BuildDoc`] into the target equipped state, refusing states the game cannot hold.
//!
//! # Where the equip data lives in the payload
//!
//! | target | source | encoding |
//! |---|---|---|
//! | armaments | `inventory.slots[].equipSet` | 0..6, right hand then left |
//! | armour | `protectors.<part>.slots[].equipSet` | non-null = this is the worn one |
//! | talismans | `talismans.slots[].equipSet` | 0..4 |
//! | spells | `spells.slots[].order` | memorisation order; there is no equip position |
//! | ammo | `items.ammo` | `{arrow1, bolt1, arrow2, bolt2}` -> name; the key is the position |
//! | quickbar | `items.tools.slots[].equipIndex` | `< 10` -> quickbar position |
//! | pouch | `items.tools.slots[].equipIndex` | `10..16` -> up, right, left, down, 1, 2 |
//! | physick | `items.crystalTears` | two entries, `null` when empty |
//! | great rune | `greatRune` | name |
//! | two-handing | `is2h` | bool |
//!
//! The quickbar/pouch split follows the planner's badge renderer: `equipIndex < QUICKBAR(10)` ->
//! quickbar `equipIndex + 1`, otherwise `equipIndex - 10` selects up/right/left/down/1/2 of
//! `POUCH(16)`. Tools carry no `equipSet`.
//!
//! # Loadout sets
//!
//! A build carries several loadouts per category (`sets.weapons`, `sets.talismans`,
//! `sets.protectors`), one flagged `active`. Every equippable row carries `equipSet`, an array
//! **indexed by set** whose value is the position held in that set:
//!
//! ```text
//! {"name": "Nagakiba", "equipSet": [null, null, null, 0]}   // set 3, position 0
//! ```
//!
//! `equipIndex` is a cache of `equipSet[active]`: the planner's `setSlotEquipIndex` writes both,
//! rewrites the cache on a set switch, and `splice`s `equipSet` when a set is deleted (so the array
//! is positional by set). A row with no `equipSet` predates sets; the planner's migration makes it
//! `[equipIndex]`, set 0. Reading `equipSet` at the active index keeps a build whose active set is
//! not 0 from importing the wrong loadout.
//!
//! # Contested positions
//!
//! Several rows can claim one position within the active set, because the planner never clears the
//! position off the previous row (build `82086df03c4b8e`: three rows on armament position 0, two on
//! 4). Ties break as the planner's equip-slot components do, and every loser is reported:
//!
//! * armaments, talismans, quickbar and pouch **fold last-wins** --
//!   `slots.filter(equipIndex != null).reduce((acc, s) => (acc[s.equipIndex] = s, acc))`;
//! * armour takes the **first** -- `slots.find(s => s.equipIndex != null)`.
//!
//! Losers land in [`EquipPlan::rejected`] as well as [`EquipPlan::contested`].

use crate::catalog::{Catalog, Entry, Kind};
use crate::model::BuildDoc;
use std::collections::BTreeMap;

/// Armament slots: three right hand, three left.
pub const ARMAMENT_SLOTS: usize = 6;
/// Talisman slots at full Talisman Pouch count.
pub const TALISMAN_SLOTS: usize = 4;
/// Quickbar positions.
pub const QUICKBAR_SLOTS: usize = 10;
/// Pouch positions: up, right, left, down, then two more.
pub const POUCH_SLOTS: usize = 6;
/// Physick tear slots.
pub const PHYSICK_SLOTS: usize = 2;

// The planner blocks its six armament indices three per hand (`equipIndex >= 3 ? row 1 : row 0`);
// `ChrAsmSlot` interleaves them (`0 = WeaponLeft1, 1 = WeaponRight1, 2 = WeaponLeft2`, ...). One
// table serves both directions so they cannot drift into a hand swap.
//
// INFERRED: the planner's first block is the right hand, because the Status screen lists
// `R Armament 1..3` before `L Armament 1..3` and the planner mirrors it. If imports come out
// hand-swapped, flip this table.
// once, which is the whole reason it is here.

/// `ChrAsmSlot` of each planner armament index, in planner order.
pub const ARMAMENT_CHR_ASM_SLOTS: [i32; 6] = [1, 3, 5, 0, 2, 4];

/// Map a planner armament index (0..6) to its `ChrAsmSlot`.
///
/// ```
/// assert_eq!(er_build_import_core::equip::armament_slot(0), Some(1)); // right hand, first
/// assert_eq!(er_build_import_core::equip::armament_slot(3), Some(0)); // left hand, first
/// assert_eq!(er_build_import_core::equip::armament_slot(6), None);
/// ```
pub fn armament_slot(planner_index: u32) -> Option<i32> {
    ARMAMENT_CHR_ASM_SLOTS
        .get(usize::try_from(planner_index).ok()?)
        .copied()
}

/// Map a `ChrAsmSlot` back to the planner armament index that owns it.
///
/// ```
/// assert_eq!(er_build_import_core::equip::armament_planner_index(1), Some(0));
/// assert_eq!(er_build_import_core::equip::armament_planner_index(0), Some(3));
/// assert_eq!(er_build_import_core::equip::armament_planner_index(9), None);
/// ```
pub fn armament_planner_index(slot: i32) -> Option<u32> {
    ARMAMENT_CHR_ASM_SLOTS
        .iter()
        .position(|candidate| *candidate == slot)
        .and_then(|index| u32::try_from(index).ok())
}

/// `ChrAsmSlot` of the first ammunition position; the other three follow consecutively.
///
/// `ChrAsmSlot` runs `Arrow1 = 6, Bolt1 = 7, Arrow2 = 8, Bolt2 = 9`, interleaving the kinds (hence
/// [`crate::model::Ammo::positions`]'s order). `Arrow3 = 10` and `Bolt3 = 11` exist and
/// `GetEquipmentGaitemHandleBySlot` accepts them (`(uint)(slot + 6) < 0x12`), but the planner
/// offers four positions.
pub const CHR_ASM_SLOT_AMMO_1: i32 = 6;
/// Ammunition positions a build can fill: arrows 1-2 and bolts 1-2.
pub const AMMO_SLOTS: usize = 4;

// The slot count and the key table describe the same four positions; a mismatch fails here.
const _: () = assert!(crate::model::AMMO_POSITION_KEYS.len() == AMMO_SLOTS);

/// `ChrAsmSlot::ProtectorHead`; chest, hands and legs follow consecutively.
pub const CHR_ASM_SLOT_PROTECTOR_HEAD: i32 = 12;
/// `ChrAsmSlot::Accessory1`; the other three talisman slots follow consecutively.
pub const CHR_ASM_SLOT_ACCESSORY_1: i32 = 17;
/// `ChrAsmSlot` of quickbar position 0; the pouch continues at `+10`.
///
/// `ConvertChrAsmSlotToQuickItemOrPouchSlot` (`0x1402470b0`) maps `0x16..0x1F` to quickbar
/// `0..9` and `0x20..0x25` to pouch `10..15`.
pub const CHR_ASM_SLOT_QUICK_BASE: i32 = 0x16;
/// `ChrAsmSlot::GreatRune`, one position past the pouch -- the same dispatcher's `index == 16`.
pub const CHR_ASM_SLOT_GREAT_RUNE: i32 = 0x26;
/// The planner's four armour keys, in `ChrAsmSlot` order from [`CHR_ASM_SLOT_PROTECTOR_HEAD`].
/// `ProtectorIndexToChrAsmSlot` is literally `index + ProtectorHead`, in this order.
pub const PROTECTOR_PARTS: [&str; 4] = ["head", "body", "arms", "legs"];

/// An item selected for a specific equip position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquipRef {
    /// Category-tagged item id, affinity offset included for armaments.
    pub item_id: u32,
    /// Bare param row id, which is what most native equip calls take.
    pub param_id: u32,
    /// Other category-tagged ids the game files this same item under.
    ///
    /// The equip asks the inventory about every row the item can be, as
    /// [`Grant::also_known_as`](crate::plan::Grant::also_known_as) does: an upgraded flask or
    /// talisman is a different goods row (live imports reported the Crimson and Cerulean flasks
    /// `NOT-IN-INVENTORY` while they sat in the pouch). Usually empty; never contains
    /// [`Self::item_id`].
    pub also_known_as: Vec<u32>,
    /// Display name, for logs.
    pub name: String,
}

impl EquipRef {
    /// Resolve one equip position's item, carrying every id the game files it under.
    ///
    /// `offset` is an armament's affinity, added to the alternates too so the list stays in one id
    /// space.
    fn resolve(catalog: &dyn Catalog, kind: Kind, name: &str, found: Entry, offset: u32) -> Self {
        let item_id = found.full_item_id + offset;
        Self {
            item_id,
            param_id: found.param_id() + offset,
            also_known_as: catalog
                .upgrade_variants(kind, name)
                .into_iter()
                .map(|id| id + offset)
                .filter(|id| *id != item_id)
                .collect(),
            name: name.to_owned(),
        }
    }
}

/// Why a requested equip could not be honoured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    /// The item that was dropped.
    pub name: String,
    /// Plain-language reason.
    pub reason: String,
}

/// A position claimed by more than one row of the active set.
///
/// The payload says two things at once; the winner follows the planner's own equip-slot rule, so
/// the import matches what the author sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contested {
    /// Which position, e.g. `armament slot 0`.
    pub position: String,
    /// The item that was placed there.
    pub winner: String,
    /// The other claimants, in payload order.
    pub losers: Vec<String>,
}

/// How much the character can actually hold.
///
/// Defaults assume the setup items an import grants: three Talisman Pouches (4 slots) and eight
/// Memory Stones (9 memorisation slots). Callers that read the live character should pass its
/// numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    /// Talisman slots available.
    pub talismans: usize,
    /// Spell memorisation slots available.
    pub memory_slots: usize,
}

impl Default for Capacity {
    fn default() -> Self {
        Self {
            talismans: TALISMAN_SLOTS,
            memory_slots: 9,
        }
    }
}

/// The target equipment state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EquipPlan {
    /// Armaments by slot; `None` means "leave empty".
    pub armaments: Vec<Option<EquipRef>>,
    /// Arrows and bolts, in `ChrAsmSlot` order: arrow 1, bolt 1, arrow 2, bolt 2.
    pub ammo: Vec<Option<EquipRef>>,
    /// Head armour.
    pub head: Option<EquipRef>,
    /// Body armour.
    pub body: Option<EquipRef>,
    /// Arm armour.
    pub arms: Option<EquipRef>,
    /// Leg armour.
    pub legs: Option<EquipRef>,
    /// Talismans by slot.
    pub talismans: Vec<Option<EquipRef>>,
    /// Spells in memorisation order.
    pub spells: Vec<EquipRef>,
    /// Quickbar contents by position.
    pub quickbar: Vec<Option<EquipRef>>,
    /// Pouch contents by position.
    pub pouch: Vec<Option<EquipRef>>,
    /// Physick tears.
    pub physick: Vec<Option<EquipRef>>,
    /// Great rune, if any.
    pub great_rune: Option<EquipRef>,
    /// Whether to two-hand.
    pub two_handing: bool,
    /// Everything that could not be placed, with a reason.
    pub rejected: Vec<Rejected>,
    /// Positions that more than one row of the active set claimed.
    pub contested: Vec<Contested>,
}

impl EquipPlan {
    /// Whether every requested equip was placed.
    pub fn is_complete(&self) -> bool {
        self.rejected.is_empty()
    }

    /// Total number of equip positions this plan will actually write.
    ///
    /// Derived from [`EquipPlan::positions`] so the two cannot disagree. Spells are excluded: they
    /// are memorised by a different native with their own denominator.
    pub fn occupied(&self) -> usize {
        self.positions().len()
    }

    /// Every position this plan intends to fill, in the order they are written.
    ///
    /// This is the denominator: a position never reached still appears here and fails to be
    /// accounted for.
    pub fn positions(&self) -> Vec<PlannedPosition> {
        let mut out = Vec::new();

        for (index, entry) in self.armaments.iter().enumerate() {
            if let Some(item) = entry {
                out.push(PlannedPosition {
                    kind: PositionKind::Armament,
                    slot: u32::try_from(index).ok().and_then(armament_slot),
                    index,
                    item: item.clone(),
                });
            }
        }
        for (index, entry) in self.ammo.iter().enumerate() {
            if let Some(item) = entry {
                out.push(PlannedPosition {
                    kind: PositionKind::Ammo,
                    slot: i32::try_from(index)
                        .ok()
                        .map(|index| CHR_ASM_SLOT_AMMO_1 + index),
                    index,
                    item: item.clone(),
                });
            }
        }
        for (offset, entry) in [&self.head, &self.body, &self.arms, &self.legs]
            .into_iter()
            .enumerate()
        {
            if let Some(item) = entry {
                out.push(PlannedPosition {
                    kind: PositionKind::Protector,
                    slot: i32::try_from(offset)
                        .ok()
                        .map(|offset| CHR_ASM_SLOT_PROTECTOR_HEAD + offset),
                    index: offset,
                    item: item.clone(),
                });
            }
        }
        for (index, entry) in self.talismans.iter().enumerate() {
            if let Some(item) = entry {
                out.push(PlannedPosition {
                    kind: PositionKind::Talisman,
                    slot: i32::try_from(index)
                        .ok()
                        .map(|index| CHR_ASM_SLOT_ACCESSORY_1 + index),
                    index,
                    item: item.clone(),
                });
            }
        }
        for (index, entry) in self.quickbar.iter().enumerate() {
            if let Some(item) = entry {
                out.push(PlannedPosition {
                    kind: PositionKind::Quickbar,
                    slot: i32::try_from(index)
                        .ok()
                        .map(|index| CHR_ASM_SLOT_QUICK_BASE + index),
                    index,
                    item: item.clone(),
                });
            }
        }
        for (index, entry) in self.pouch.iter().enumerate() {
            if let Some(item) = entry {
                out.push(PlannedPosition {
                    kind: PositionKind::Pouch,
                    slot: i32::try_from(index + QUICKBAR_SLOTS)
                        .ok()
                        .map(|index| CHR_ASM_SLOT_QUICK_BASE + index),
                    index,
                    item: item.clone(),
                });
            }
        }
        if let Some(item) = self.great_rune.as_ref() {
            out.push(PlannedPosition {
                kind: PositionKind::GreatRune,
                slot: Some(CHR_ASM_SLOT_GREAT_RUNE),
                index: 0,
                item: item.clone(),
            });
        }
        for (index, entry) in self.physick.iter().enumerate() {
            if let Some(item) = entry {
                out.push(PlannedPosition {
                    kind: PositionKind::Physick,
                    slot: None,
                    index,
                    item: item.clone(),
                });
            }
        }

        out
    }

    /// Every position this plan deliberately leaves empty, in the order they are cleared.
    ///
    /// [`EquipPlan::positions`] yields only occupied entries, so without this importing build B
    /// over build A left the union of both. `equipSet` carries a hole for every position the author
    /// left empty, so an empty position is an instruction.
    ///
    /// The physick is excluded: a build naming no tear usually predates the planner's flask
    /// support, so clearing it would break more builds than it fixes. Clearing destroys nothing;
    /// the item stays in the inventory.
    pub fn vacancies(&self) -> Vec<PlannedVacancy> {
        let mut out = Vec::new();
        let mut vacate = |kind: PositionKind, slot: Option<i32>, index: usize| {
            if let Some(slot) = slot {
                out.push(PlannedVacancy { kind, slot, index });
            }
        };

        for (index, entry) in self.armaments.iter().enumerate() {
            if entry.is_none() {
                vacate(
                    PositionKind::Armament,
                    u32::try_from(index).ok().and_then(armament_slot),
                    index,
                );
            }
        }
        for (index, entry) in self.ammo.iter().enumerate() {
            if entry.is_none() {
                vacate(
                    PositionKind::Ammo,
                    i32::try_from(index)
                        .ok()
                        .map(|index| CHR_ASM_SLOT_AMMO_1 + index),
                    index,
                );
            }
        }
        for (offset, entry) in [&self.head, &self.body, &self.arms, &self.legs]
            .into_iter()
            .enumerate()
        {
            if entry.is_none() {
                vacate(
                    PositionKind::Protector,
                    i32::try_from(offset)
                        .ok()
                        .map(|offset| CHR_ASM_SLOT_PROTECTOR_HEAD + offset),
                    offset,
                );
            }
        }
        for (index, entry) in self.talismans.iter().enumerate() {
            if entry.is_none() {
                vacate(
                    PositionKind::Talisman,
                    i32::try_from(index)
                        .ok()
                        .map(|index| CHR_ASM_SLOT_ACCESSORY_1 + index),
                    index,
                );
            }
        }
        for (index, entry) in self.quickbar.iter().enumerate() {
            if entry.is_none() {
                vacate(
                    PositionKind::Quickbar,
                    i32::try_from(index)
                        .ok()
                        .map(|index| CHR_ASM_SLOT_QUICK_BASE + index),
                    index,
                );
            }
        }
        for (index, entry) in self.pouch.iter().enumerate() {
            if entry.is_none() {
                vacate(
                    PositionKind::Pouch,
                    i32::try_from(index + QUICKBAR_SLOTS)
                        .ok()
                        .map(|index| CHR_ASM_SLOT_QUICK_BASE + index),
                    index,
                );
            }
        }
        if self.great_rune.is_none() {
            vacate(PositionKind::GreatRune, Some(CHR_ASM_SLOT_GREAT_RUNE), 0);
        }

        out
    }
}

/// One position the plan deliberately leaves empty, and the slot that has to be cleared to make
/// it so.
///
/// Not a [`PlannedPosition`] with no item: the two are written by different calls against
/// different denominators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlannedVacancy {
    /// Which family of position this is. Decides which native clears it.
    pub kind: PositionKind,
    /// Native `ChrAsmSlot`. Every vacancy has one -- the physick, which does not, is excluded.
    pub slot: i32,
    /// Position within its own kind, for the log line.
    pub index: usize,
}

impl PlannedVacancy {
    /// A short identification for a log line.
    pub fn describe(&self) -> String {
        format!("{} {} (slot {})", self.kind.label(), self.index, self.slot)
    }
}

/// What kind of equip position a plan entry targets.
///
/// The kind selects which native writes the position and which read-back proves it: `ChrAsm`
/// entries (armaments, armour, talismans), the quick/pouch/rune dispatcher, or a plain field
/// (physick).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionKind {
    /// A hand slot.
    Armament,
    /// An arrow or bolt position.
    ///
    /// Not an [`PositionKind::Armament`]: written by the same `ChrAsm` path, but nothing is minted
    /// for it, it has no level digits to normalise, and the armament grant path would mount a gem.
    Ammo,
    /// One of the four armour pieces.
    Protector,
    /// A talisman slot.
    Talisman,
    /// A quickbar position, `0..10`.
    Quickbar,
    /// A pouch position, `0..6`.
    Pouch,
    /// The equipped great rune.
    GreatRune,
    /// A Flask of Wondrous Physick tear slot.
    Physick,
}

impl PositionKind {
    /// Lower-case name for a log line.
    pub fn label(self) -> &'static str {
        match self {
            PositionKind::Armament => "armament",
            PositionKind::Ammo => "ammo",
            PositionKind::Protector => "armour",
            PositionKind::Talisman => "talisman",
            PositionKind::Quickbar => "quickbar",
            PositionKind::Pouch => "pouch",
            PositionKind::GreatRune => "great rune",
            PositionKind::Physick => "physick",
        }
    }

    /// Whether this kind is written by the quick/pouch/rune dispatcher rather than by the
    /// `ChrAsm` equipment path.
    pub fn is_quick_dispatch(self) -> bool {
        matches!(
            self,
            PositionKind::Quickbar | PositionKind::Pouch | PositionKind::GreatRune
        )
    }
}

/// One position the plan intends to fill, and what should end up in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPosition {
    /// Which family of position this is.
    pub kind: PositionKind,
    /// Native `ChrAsmSlot`, where the position has one. The physick is a field, not a slot.
    pub slot: Option<i32>,
    /// Position within its own kind.
    pub index: usize,
    /// What belongs there.
    pub item: EquipRef,
}

impl PlannedPosition {
    /// A short identification for a log line, naming the item so a failure is actionable.
    pub fn describe(&self) -> String {
        match self.slot {
            Some(slot) => format!(
                "{} {} (slot {slot}) {:?}",
                self.kind.label(),
                self.index,
                self.item.name
            ),
            None => format!("{} {} {:?}", self.kind.label(), self.index, self.item.name),
        }
    }
}

/// What happened to one planned position, decided by reading the game back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PositionResult {
    /// The position holds the requested item, read back after writing.
    Verified,
    /// It already held it, so nothing was written (re-equipping toggles it off).
    Already,
    /// The grant did not land, so there was nothing to equip.
    NotInInventory,
    /// Something was written and the position holds something else afterwards.
    Mismatch {
        /// The id that was asked for.
        expected: i32,
        /// The id actually found.
        actual: i32,
    },
    /// Nothing was attempted, and why. Always a failure.
    NotAttempted(&'static str),
}

impl PositionResult {
    /// Whether the position ended up holding what the build asked for.
    pub fn is_success(&self) -> bool {
        matches!(self, PositionResult::Verified | PositionResult::Already)
    }

    /// Plain-language reason, for the failure list.
    pub fn reason(&self) -> String {
        match self {
            PositionResult::Verified => "verified".to_owned(),
            PositionResult::Already => "already correct".to_owned(),
            PositionResult::NotInInventory => "not in the inventory".to_owned(),
            PositionResult::Mismatch { expected, actual } => {
                format!("wanted {expected}, holds {actual}")
            }
            PositionResult::NotAttempted(why) => (*why).to_owned(),
        }
    }
}

/// Totals over a [`EquipLedger`], with the plan as the denominator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LedgerCounts {
    /// Positions the plan asked for.
    pub planned: usize,
    /// Positions read back holding the requested item.
    pub verified: usize,
    /// Positions that already held it.
    pub already: usize,
    /// Positions that were attempted and did not end up right.
    ///
    /// The sum of [`Self::mismatched`], [`Self::not_in_inventory`] and [`Self::not_attempted`].
    pub failed: usize,
    /// Positions that were written and read back holding something else.
    pub mismatched: usize,
    /// Positions whose item was not in the inventory, so nothing was written.
    pub not_in_inventory: usize,
    /// Positions the pass reached and deliberately did not write, with a reason.
    pub not_attempted: usize,
    /// Positions for which no result was ever recorded -- the pass simply never visited them.
    pub unaccounted: usize,
}

impl LedgerCounts {
    /// Whether every planned position is accounted for and correct.
    pub fn reconciles(&self) -> bool {
        self.failed == 0 && self.unaccounted == 0
    }

    /// Positions the pass actually wrote or found already in place.
    pub fn reached(&self) -> usize {
        self.verified + self.already + self.mismatched
    }

    /// Positions nothing was written for, for any reason.
    pub fn never_written(&self) -> usize {
        self.not_in_inventory + self.not_attempted + self.unaccounted
    }
}

/// Every planned position, and what became of it.
///
/// Built from [`EquipPlan::positions`] before anything is written, so a position never visited
/// stays as `unaccounted` and shows in the headline instead of leaving the denominator.
#[derive(Debug, Clone, Default)]
pub struct EquipLedger {
    planned: Vec<PlannedPosition>,
    results: Vec<Option<PositionResult>>,
}

impl EquipLedger {
    /// Open a ledger over everything `plan` intends to fill.
    pub fn new(plan: &EquipPlan) -> Self {
        let planned = plan.positions();
        let results = vec![None; planned.len()];
        Self { planned, results }
    }

    /// The positions, in write order.
    pub fn planned(&self) -> &[PlannedPosition] {
        &self.planned
    }

    /// Record what happened to the position at `index` in [`EquipLedger::planned`].
    pub fn record(&mut self, index: usize, result: PositionResult) {
        if let Some(slot) = self.results.get_mut(index) {
            *slot = Some(result);
        }
    }

    /// Record against the first position of `kind` at position `index` within that kind.
    ///
    ///
    /// `false` is an accounting fault: something was written that the plan never asked for.
    pub fn record_kind(
        &mut self,
        kind: PositionKind,
        index: usize,
        result: PositionResult,
    ) -> bool {
        let found = self
            .planned
            .iter()
            .position(|p| p.kind == kind && p.index == index);
        match found {
            Some(at) => {
                self.results[at] = Some(result);
                true
            }
            None => false,
        }
    }

    /// Totals against the plan.
    pub fn counts(&self) -> LedgerCounts {
        let mut counts = LedgerCounts {
            planned: self.planned.len(),
            ..LedgerCounts::default()
        };
        for result in &self.results {
            match result {
                None => counts.unaccounted += 1,
                Some(PositionResult::Verified) => counts.verified += 1,
                Some(PositionResult::Already) => counts.already += 1,
                Some(PositionResult::Mismatch { .. }) => counts.mismatched += 1,
                Some(PositionResult::NotInInventory) => counts.not_in_inventory += 1,
                Some(PositionResult::NotAttempted(_)) => counts.not_attempted += 1,
            }
        }
        counts.failed = counts.mismatched + counts.not_in_inventory + counts.not_attempted;
        counts
    }

    /// The balance: planned, reached, and still holding the build's item at the end, with each
    /// difference named on the same line.
    ///
    /// `stripped` is the number of positions that passed their own read-back and were wrong by the
    /// end; only the pass can observe it.
    pub fn balance(&self, stripped: usize) -> String {
        let counts = self.counts();
        format!(
            "{} planned = {} reached + {} never written; of the {} reached, {} hold the build's \
             item on the final read-back and {} do not ({} of those were verified first and \
             stripped afterwards)",
            counts.planned,
            counts.reached(),
            counts.never_written(),
            counts.reached(),
            counts.verified + counts.already,
            counts.mismatched,
            stripped,
        )
    }

    /// Every position that did not end up holding what the build asked for, named.
    pub fn failures(&self) -> Vec<String> {
        self.planned
            .iter()
            .zip(&self.results)
            .filter(|(_, result)| !result.as_ref().is_some_and(PositionResult::is_success))
            .map(|(position, result)| {
                let why = result
                    .as_ref()
                    .map_or_else(|| "never attempted".to_owned(), PositionResult::reason);
                format!("{} [{why}]", position.describe())
            })
            .collect()
    }

    /// The one line, reconciled against the plan, naming missing positions when it does not.
    pub fn headline(&self) -> String {
        let counts = self.counts();
        let head = format!(
            "{} planned = {} verified + {} already correct + {} failed + {} unaccounted",
            counts.planned, counts.verified, counts.already, counts.failed, counts.unaccounted
        );
        if counts.reconciles() {
            return format!("{head} -- every planned position holds the build's item");
        }
        let failures = self.failures();
        let shown = failures
            .iter()
            .take(FAILURES_ON_THE_HEADLINE)
            .cloned()
            .collect::<Vec<_>>()
            .join("; ");
        let more = failures.len().saturating_sub(FAILURES_ON_THE_HEADLINE);
        let tail = if more == 0 {
            String::new()
        } else {
            format!(" (+{more} more)")
        };
        format!(
            "{head} -- {} POSITION(S) NOT EQUIPPED: {shown}{tail}",
            failures.len()
        )
    }
}

/// How many failing positions the single headline line names before it truncates.
const FAILURES_ON_THE_HEADLINE: usize = 6;

/// Compute the target equipment state for `doc`.
///
///
/// Only the active set of each category is equipped; a position two rows of it claim is resolved
/// into [`EquipPlan::contested`] and [`EquipPlan::rejected`].
pub fn equip_plan(doc: &BuildDoc, catalog: &dyn Catalog, capacity: Capacity) -> EquipPlan {
    let mut out = EquipPlan {
        armaments: vec![None; ARMAMENT_SLOTS],
        talismans: vec![None; capacity.talismans.min(TALISMAN_SLOTS)],
        quickbar: vec![None; QUICKBAR_SLOTS],
        pouch: vec![None; POUCH_SLOTS],
        physick: vec![None; PHYSICK_SLOTS],
        two_handing: doc.two_handing,
        ..EquipPlan::default()
    };

    let active_weapons = doc.sets.active_weapons();
    let mut armaments = Vec::new();
    for slot in &doc.inventory.slots {
        let Some(index) = slot.equip_index_in_active_set(active_weapons) else {
            continue;
        };
        let Some(found) = catalog.lookup(Kind::Weapon, &slot.name) else {
            out.rejected.push(Rejected {
                name: slot.name.clone(),
                reason: "armament not in catalog".into(),
            });
            continue;
        };
        let offset = crate::plan::infusion_offset(slot.infusion.as_deref()).unwrap_or(0);
        armaments.push(Claim {
            order: slot.order,
            index: index as usize,
            item: EquipRef::resolve(catalog, Kind::Weapon, &slot.name, found, offset),
        });
    }
    settle(
        &mut out.armaments,
        armaments,
        |index| format!("armament slot {index}"),
        Contest::LastWins,
        &mut out.rejected,
        &mut out.contested,
    );

    // Armour carries set membership, not a position: the planner writes a constant `1` for every
    // worn piece and the list names the part.
    //
    // Two rows of one part can both carry that membership, and then the `equipIndex` cache is
    // the discriminator. Measured on build `1fb907af574a44`, 2026-09-10: each part listed the worn
    // piece with `equipSet: [1]`, `equipIndex: 1`, and a second row at `order 0` with
    // `equipSet: [1]`, `equipIndex: null`; ordering by `order` under `FirstWins` picked that one.
    let active_protectors = doc.sets.active_protectors();
    for (part, list) in &doc.protectors {
        let worn: Vec<&crate::model::Slot> = list
            .slots
            .iter()
            .filter(|slot| slot.equip_index_in_active_set(active_protectors).is_some())
            .collect();
        // Only when both kinds coexist; a payload without the cache is left as it was.
        let cached = worn.iter().any(|slot| slot.equip_index.is_some());
        let mut claims = Vec::new();
        for slot in worn {
            if cached && slot.equip_index.is_none() {
                continue;
            }
            let Some(found) = catalog.lookup(Kind::Protector, &slot.name) else {
                out.rejected.push(Rejected {
                    name: slot.name.clone(),
                    reason: format!("{part} armour not in catalog"),
                });
                continue;
            };
            claims.push(Claim {
                order: slot.order,
                index: 0,
                item: EquipRef::resolve(catalog, Kind::Protector, &slot.name, found, 0),
            });
        }
        let target = match part.as_str() {
            "head" => &mut out.head,
            "body" => &mut out.body,
            "arms" => &mut out.arms,
            "legs" => &mut out.legs,
            other => {
                for claim in claims {
                    out.rejected.push(Rejected {
                        name: claim.item.name,
                        reason: format!("unknown armour part {other:?}"),
                    });
                }
                continue;
            }
        };
        settle(
            std::slice::from_mut(target),
            claims,
            |_| format!("{part} armour"),
            Contest::FirstWins,
            &mut out.rejected,
            &mut out.contested,
        );
    }

    let active_talismans = doc.sets.active_talismans();
    let mut talismans = Vec::new();
    for slot in &doc.talismans.slots {
        let Some(index) = slot.equip_index_in_active_set(active_talismans) else {
            continue;
        };
        let Some(found) = catalog.lookup(Kind::Talisman, &slot.name) else {
            out.rejected.push(Rejected {
                name: slot.name.clone(),
                reason: "talisman not in catalog".into(),
            });
            continue;
        };
        talismans.push(Claim {
            order: slot.order,
            index: index as usize,
            item: EquipRef::resolve(catalog, Kind::Talisman, &slot.name, found, 0),
        });
    }
    settle(
        &mut out.talismans,
        talismans,
        |index| format!("talisman slot {index}"),
        Contest::LastWins,
        &mut out.rejected,
        &mut out.contested,
    );

    // Spells carry no equip position; memorisation follows `order`, and the memory slot count
    // decides how many fit.
    let mut spells: Vec<_> = doc.spells.slots.iter().collect();
    spells.sort_by_key(|slot| slot.order);
    for slot in spells {
        let Some(found) = catalog.lookup(Kind::Spell, &slot.name) else {
            out.rejected.push(Rejected {
                name: slot.name.clone(),
                reason: "spell not in catalog".into(),
            });
            continue;
        };
        if out.spells.len() >= capacity.memory_slots {
            out.rejected.push(Rejected {
                name: slot.name.clone(),
                reason: format!("only {} memory slots available", capacity.memory_slots),
            });
            continue;
        }
        out.spells.push(EquipRef::resolve(
            catalog,
            Kind::Spell,
            &slot.name,
            found,
            0,
        ));
    }

    let mut quickbar = Vec::new();
    let mut pouch = Vec::new();
    for slot in &doc.items.tools.slots {
        let Some(index) = slot.equip_index else {
            continue;
        };
        let Some(found) = catalog.lookup(Kind::Tool, &slot.name) else {
            out.rejected.push(Rejected {
                name: slot.name.clone(),
                reason: "tool not in catalog".into(),
            });
            continue;
        };
        let item = EquipRef::resolve(catalog, Kind::Tool, &slot.name, found, 0);
        let index = index as usize;
        let (target, index) = match index.checked_sub(QUICKBAR_SLOTS) {
            None => (&mut quickbar, index),
            Some(in_pouch) => (&mut pouch, in_pouch),
        };
        target.push(Claim {
            order: slot.order,
            index,
            item,
        });
    }
    settle(
        &mut out.quickbar,
        quickbar,
        |index| format!("quickbar position {index}"),
        Contest::LastWins,
        &mut out.rejected,
        &mut out.contested,
    );
    settle(
        &mut out.pouch,
        pouch,
        |index| format!("pouch position {index}"),
        Contest::LastWins,
        &mut out.rejected,
        &mut out.contested,
    );

    let mut physick = Vec::new();
    for (index, tear) in doc.items.crystal_tears.iter().enumerate() {
        let Some(tear) = tear else { continue };
        let Some(found) = catalog.lookup(Kind::Tool, tear) else {
            out.rejected.push(Rejected {
                name: tear.clone(),
                reason: "physick tear not in catalog".into(),
            });
            continue;
        };
        physick.push(Claim {
            order: index as i64,
            index,
            item: EquipRef::resolve(catalog, Kind::Tool, tear, found, 0),
        });
    }
    settle(
        &mut out.physick,
        physick,
        |index| format!("physick slot {index}"),
        Contest::LastWins,
        &mut out.rejected,
        &mut out.contested,
    );

    // Ammunition needs no contest: the position is the object key, so one value per position, and
    // the planner deletes the key when the slot is emptied.
    out.ammo = vec![None; AMMO_SLOTS];
    for (index, (key, name)) in doc.items.ammo.positions().into_iter().enumerate() {
        let Some(name) = name else { continue };
        match catalog.lookup(Kind::Ammo, name) {
            Some(found) => {
                out.ammo[index] = Some(EquipRef::resolve(catalog, Kind::Ammo, name, found, 0));
            }
            None => out.rejected.push(Rejected {
                name: name.to_owned(),
                // Named by the planner key (`arrow1`), not the engine slot number.
                reason: format!("ammo not in catalog (position {key})"),
            }),
        }
    }

    if let Some(rune) = doc.great_rune.as_deref() {
        match catalog.lookup(Kind::GreatRune, rune) {
            Some(found) => {
                out.great_rune = Some(EquipRef::resolve(catalog, Kind::GreatRune, rune, found, 0));
            }
            None => out.rejected.push(Rejected {
                name: rune.to_owned(),
                reason: "great rune not in catalog".into(),
            }),
        }
    }

    out
}

/// One row of the active set asking for one position.
struct Claim {
    /// The row's position in its category list, the order the planner folds them in.
    order: i64,
    /// The position asked for.
    index: usize,
    /// What to put there.
    item: EquipRef,
}

/// Which claimant a contested position goes to.
///
///
/// Both copied from the planner's own components (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Contest {
    /// The row latest in the list, as a `reduce` that overwrites produces.
    LastWins,
    /// The row earliest in the list, as `find` produces.
    FirstWins,
}

/// Place every claim, resolving collisions and reporting them.
///
///
/// Claims are folded in `order`, so the outcome follows the payload's numbering, not serialisation.
fn settle(
    slots: &mut [Option<EquipRef>],
    mut claims: Vec<Claim>,
    label: impl Fn(usize) -> String,
    contest: Contest,
    rejected: &mut Vec<Rejected>,
    contested: &mut Vec<Contested>,
) {
    claims.sort_by_key(|claim| claim.order);

    let mut by_position: BTreeMap<usize, Vec<EquipRef>> = BTreeMap::new();
    for claim in claims {
        by_position.entry(claim.index).or_default().push(claim.item);
    }

    for (index, mut claimants) in by_position {
        let position = label(index);
        if index >= slots.len() {
            for item in claimants {
                rejected.push(Rejected {
                    name: item.name,
                    reason: format!("{position} is out of range ({} available)", slots.len()),
                });
            }
            continue;
        }
        let winner = match contest {
            Contest::LastWins => claimants.pop(),
            Contest::FirstWins => (!claimants.is_empty()).then(|| claimants.remove(0)),
        };
        let Some(winner) = winner else { continue };
        if !claimants.is_empty() {
            for loser in &claimants {
                rejected.push(Rejected {
                    name: loser.name.clone(),
                    reason: format!("{position} already claimed by {:?}", winner.name),
                });
            }
            contested.push(Contested {
                position,
                winner: winner.name.clone(),
                losers: claimants.into_iter().map(|item| item.name).collect(),
            });
        }
        slots[index] = Some(winner);
    }
}
