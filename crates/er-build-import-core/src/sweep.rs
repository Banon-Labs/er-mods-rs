//! What the character is still entitled to be holding once an import has finished.
//!
//! # The invariant
//!
//! Every gear entry the character holds after an import is a copy the build's grant list names,
//! in no more items of it than that list asks for, and every copy that is not has to appear by
//! name in the import's own report with the reason it could not be moved.
//!
//! [`plan_sweep`] gives every entry exactly one [`Disposition`], so none can fall out of the
//! accounting, and [`survivors`] is the same function run over the state a pass produced, making
//! the invariant a fixpoint:
//!
//! ```text
//! survivors(apply(plan_sweep(before, allowance)), allowance) is empty
//! ```
//!
//! Decisions are per entry, keyed on the `GaItemHandle` (the only name for one copy), and items
//! differ only through named properties: [`Category`], [`is_engine_placeholder`], [`identity`].
//! No branch names an item.
//!
//! The allowance is counted in items, not entries: a stack running past what is left of its
//! budget is kept in part and surplus for the rest.
//!
//! # Ammunition is untouchable
//!
//! The planner keeps quivers in `items.ammo` keyed by the four equip positions, so a build can name
//! at most the nocked arrows and bolts; counted against that, every other quiver would be shed.
//! So ammunition is [`Untouchable::Ammunition`], with the rows supplied by the caller
//! ([`Allowance::with_ammunition`]) from the installed regulation. Measured on build
//! `b36964c2314bc5`, 2026-09-22: 68 of 68 surplus entries were quivers, 5785 arrows and bolts.

use std::collections::{BTreeMap, BTreeSet};

use crate::plan::{Grant, split_armament_id};

/// The nibble at the top of a category-tagged item id.
pub const ITEM_CATEGORY_MASK: u32 = 0xF000_0000;

/// The row id under the category nibble.
pub const ITEM_ID_ROW_MASK: u32 = 0x0FFF_FFFF;

/// What kind of thing an item id names, read off its category nibble.
///
///
/// The nibble is the whole answer, so gear and belongings are told apart from the id itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    /// `EquipParamWeapon`, ammunition included -- an arrow is a weapon row.
    Armament,
    /// `EquipParamProtector`.
    Protector,
    /// `EquipParamAccessory`, which is what the game calls a talisman.
    Accessory,
    /// `EquipParamGoods`: consumables, crafting materials, key items, spells, remembrances.
    Goods,
    /// `EquipParamGem`, an Ash of War carried as an item.
    Gem,
    /// A nibble none of the above claims, carried whole so a log line can name it.
    Other(u32),
}

impl Category {
    /// Which category an item id belongs to.
    ///
    /// ```
    /// use er_build_import_core::sweep::Category;
    /// assert_eq!(Category::of(0x0000_2710), Category::Armament);
    /// assert_eq!(Category::of(0x1000_2710), Category::Protector);
    /// assert_eq!(Category::of(0x2000_0BB8), Category::Accessory);
    /// assert_eq!(Category::of(0x4000_0084), Category::Goods);
    /// assert_eq!(Category::of(0x8000_2AF8), Category::Gem);
    /// ```
    #[must_use]
    pub fn of(item_id: u32) -> Self {
        match item_id & ITEM_CATEGORY_MASK {
            0x0000_0000 => Self::Armament,
            0x1000_0000 => Self::Protector,
            0x2000_0000 => Self::Accessory,
            0x4000_0000 => Self::Goods,
            0x8000_0000 => Self::Gem,
            other => Self::Other(other >> 28),
        }
    }

    /// Whether this is gear: something a build dresses the character in, rather than something
    /// the player keeps.
    ///
    ///
    /// Armaments, armour and talismans a build does not name are the previous build; everything
    /// else is the player's. Ammunition answers `true` here; [`Allowance::is_ammunition`] is the
    /// second test.
    #[must_use]
    pub fn is_gear(self) -> bool {
        matches!(self, Self::Armament | Self::Protector | Self::Accessory)
    }

    /// Lower-case name for a log line.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Armament => "armament",
            Self::Protector => "armour",
            Self::Accessory => "talisman",
            Self::Goods => "goods",
            Self::Gem => "ash of war",
            Self::Other(_) => "unknown category",
        }
    }
}

/// The category-tagged id of the Unarmed fist, which is what a cleared hand holds.
///
/// `GetDefaultUnarmedParamId` returns `0x1ADB0`; the weapon nibble is zero, so the tagged id is the
/// row.
pub const UNARMED_ITEM_ID: u32 = 0x0001_ADB0;

/// The category-tagged ids of the four empty armour pieces, head first.
///
/// `GetDefaultItemIdForEmptyProtectorSlot` is a four-way constant switch returning exactly these.
pub const EMPTY_PROTECTOR_ITEM_IDS: [u32; 4] = [0x1000_2710, 0x1000_2774, 0x1000_27D8, 0x1000_283C];

/// Whether an item id is one the engine writes to mean "this position is empty".
///
///
/// A cleared hand holds the Unarmed fist and a cleared armour slot its empty-piece row: ordinary,
/// worn entries in gear categories that a move would be refused on. The two natives above are the
/// whole source of these five values.
///
/// ```
/// use er_build_import_core::sweep::{UNARMED_ITEM_ID, is_engine_placeholder};
/// assert!(is_engine_placeholder(UNARMED_ITEM_ID));
/// assert!(is_engine_placeholder(0x1000_283C));
/// assert!(!is_engine_placeholder(0x0000_2710));
/// ```
#[must_use]
pub fn is_engine_placeholder(item_id: u32) -> bool {
    item_id == UNARMED_ITEM_ID || EMPTY_PROTECTOR_ITEM_IDS.contains(&item_id)
}

/// The identity two copies share when a player reading the menu would call them the same item.
///
///
/// An armament id is base row, affinity and level; a Heavy Longsword +25 and a Longsword +0 are
/// both a Longsword ([`split_armament_id`]). Everything else is its own identity: armour does not
/// upgrade, and a talisman's `+1` is a different item.
///
/// ```
/// use er_build_import_core::sweep::identity;
/// // An Occult Longsword +25 and the bare Longsword are one identity.
/// assert_eq!(identity(1_010_000 + 1_200 + 25), identity(1_010_000));
/// // A talisman keeps its own.
/// assert_ne!(identity(0x2000_0BB8), identity(0x2000_0BB9));
/// ```
#[must_use]
pub fn identity(item_id: u32) -> u32 {
    if Category::of(item_id) == Category::Armament {
        split_armament_id(item_id).row
    } else {
        item_id
    }
}

/// One inventory entry, as much of it as this module needs.
///
/// The handle is the only name that tells two copies apart (an Ash of War lives on the instance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    /// `GaItemHandle`, or zero for an entry that has none.
    pub handle: u32,
    /// Category-tagged item id.
    pub item_id: u32,
    /// How many the entry holds. Non-positive means the entry names nothing.
    pub quantity: i32,
}

impl Held {
    /// A plain entry of one.
    #[must_use]
    pub fn one(handle: u32, item_id: u32) -> Self {
        Self {
            handle,
            item_id,
            quantity: 1,
        }
    }

    /// A stack.
    #[must_use]
    pub fn stack(handle: u32, item_id: u32, quantity: i32) -> Self {
        Self {
            handle,
            item_id,
            quantity,
        }
    }

    /// The identity this entry counts against.
    #[must_use]
    pub fn identity(&self) -> u32 {
        identity(self.item_id)
    }
}

/// Why an entry is none of the sweep's business.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Untouchable {
    /// Not gear: a consumable, material, key item, spell, or an Ash of War carried as an item.
    NotGear,
    /// An arrow or a bolt.
    ///
    /// Gear by its nibble, a belonging otherwise; see the module header.
    Ammunition,
    /// An id the engine uses to spell an empty position. See [`is_engine_placeholder`].
    EnginePlaceholder,
    /// The entry holds nothing, so there is nothing to move and nothing to count.
    ///
    /// A disposition of its own rather than an early exit, so it stays in the denominator.
    EmptyStack,
}

impl Untouchable {
    /// The sentence for a log line.
    #[must_use]
    pub fn explain(self) -> &'static str {
        match self {
            Self::NotGear => "not an armament, a piece of armour or a talisman",
            Self::Ammunition => {
                "ammunition, which a build document has no way to ask for beyond the four quivers \
                 the character has nocked"
            }
            Self::EnginePlaceholder => "the engine's own id for an empty position, not an item",
            Self::EmptyStack => "the entry holds nothing",
        }
    }
}

/// Why an entry stays on the character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// This exact instance was minted or adopted by this import, named by its handle.
    ///
    /// Kept whatever the allowance says: the item id cannot tell it from the copy it replaces, and
    /// it is by definition the one the build asked for.
    Pinned,
    /// The build asks for this identity and the allowance had room for the whole entry.
    WithinAllowance,
}

impl Kept {
    /// The sentence for a log line.
    #[must_use]
    pub fn explain(self) -> &'static str {
        match self {
            Self::Pinned => "this import made or adopted this exact copy",
            Self::WithinAllowance => "the build names this item and had allowance left for it",
        }
    }
}

/// What the sweep decided about one entry.
///
/// [`plan_sweep`] produces exactly one per entry, in order, so
/// `dispositions.len() == entries.len()` is the accounting identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// The pass has no business with this entry.
    Untouchable(Untouchable),
    /// The entry stays in full.
    Kept(Kept),
    /// Some or all of the entry is more than the build asks for.
    Surplus {
        /// How many of the entry the allowance covers: zero for an unnamed entry, positive for a
        /// stack running past its budget.
        keep: i32,
        /// How many have to leave for the character to hold no more than the build asks for.
        shed: i32,
    },
}

impl Disposition {
    /// Whether any part of this entry has to leave.
    #[must_use]
    pub fn is_surplus(&self) -> bool {
        matches!(self, Self::Surplus { .. })
    }

    /// How many items have to leave, which is zero for everything that stays.
    #[must_use]
    pub fn shed(&self) -> i32 {
        match self {
            Self::Surplus { shed, .. } => *shed,
            _ => 0,
        }
    }

    /// The sentence for a log line.
    #[must_use]
    pub fn explain(&self) -> String {
        match self {
            Self::Untouchable(why) => why.explain().to_owned(),
            Self::Kept(why) => why.explain().to_owned(),
            Self::Surplus { keep: 0, shed } => {
                format!("the build does not name it, so all {shed} have to go")
            }
            Self::Surplus { keep, shed } => {
                format!("the build asks for {keep} of these, so {shed} have to go")
            }
        }
    }
}

/// One grant's claim on the inventory: the identities that satisfy it and how many items of them
/// the build asks for.
#[derive(Debug, Clone)]
struct Budget {
    identities: Vec<u32>,
    items: i32,
    label: String,
}

/// What the build entitles the character to keep.
///
/// A count, because a set of ids cannot express "one": all copies share an id.
///
/// A name can resolve to several rows ([`Grant::also_known_as`]), so the assignment is a maximum
/// matching, not a first fit: an entry is surplus only when no arrangement of the allowance covers
/// it.
#[derive(Debug, Clone, Default)]
pub struct Allowance {
    budgets: Vec<Budget>,
    pinned: BTreeSet<u32>,
    ammunition: BTreeSet<u32>,
}

impl Allowance {
    /// Build the allowance from the plan's grants and the handles this import produced.
    ///
    /// `pinned` is the set of `GaItemHandle`s the grant minted or adopted. A zero handle names no
    /// instance and is dropped.
    pub fn new(grants: &[Grant], pinned: impl IntoIterator<Item = u32>) -> Self {
        let budgets = grants
            .iter()
            .map(|grant| Budget {
                identities: std::iter::once(grant.item_id)
                    .chain(grant.also_known_as.iter().copied())
                    .map(identity)
                    .collect(),
                items: i32::try_from(grant.quantity).unwrap_or(i32::MAX),
                label: grant.label.clone(),
            })
            .collect();
        Self {
            budgets,
            pinned: pinned.into_iter().filter(|handle| *handle != 0).collect(),
            ammunition: BTreeSet::new(),
        }
    }

    /// Record which `EquipParamWeapon` rows are quivers, so the pass can leave them alone.
    ///
    /// Untagged row ids, as `er_build_import_runtime::catalog::Quivers::rows` reads them off
    /// `weaponCategory` 13 and 14. [`identity`] strips nibble, affinity and level, and ammunition
    /// has neither of the last two, so an arrow's identity is its row.
    ///
    /// Absent by default, which sweeps ammunition: the only answer a host test without a weapon
    /// table can give.
    #[must_use]
    pub fn with_ammunition(mut self, rows: impl IntoIterator<Item = u32>) -> Self {
        self.ammunition = rows.into_iter().collect();
        self
    }

    /// Whether this item id names a quiver.
    ///
    /// ```
    /// use er_build_import_core::sweep::Allowance;
    /// // Bone Arrow (Fletched), as the inventory carries it.
    /// let allowance = Allowance::default().with_ammunition([50_030_000]);
    /// assert!(allowance.is_ammunition(0x02FB_65B0));
    /// // A Longsword is not one, whatever the row set says.
    /// assert!(!allowance.is_ammunition(0x0000_2710));
    /// ```
    #[must_use]
    pub fn is_ammunition(&self, item_id: u32) -> bool {
        Category::of(item_id) == Category::Armament && self.ammunition.contains(&identity(item_id))
    }

    /// How many ammunition rows the allowance was told about.
    ///
    /// Zero means the caller could not read the weapon table, not that the game has no arrows.
    #[must_use]
    pub fn ammunition_rows(&self) -> usize {
        self.ammunition.len()
    }

    /// Whether this exact instance is one the import produced.
    #[must_use]
    pub fn is_pinned(&self, handle: u32) -> bool {
        handle != 0 && self.pinned.contains(&handle)
    }

    /// How many instances the import pinned.
    #[must_use]
    pub fn pinned_count(&self) -> usize {
        self.pinned.len()
    }

    /// How many items in total the build asks for, over every grant.
    #[must_use]
    pub fn items(&self) -> i32 {
        self.budgets.iter().map(|budget| budget.items).sum()
    }

    /// How many grants the allowance was built from.
    #[must_use]
    pub fn len(&self) -> usize {
        self.budgets.len()
    }

    /// Whether the build names nothing at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.budgets.is_empty()
    }

    /// The grant labels whose identity set admits `item_id`.
    #[must_use]
    pub fn claimants(&self, item_id: u32) -> Vec<&str> {
        let wanted = identity(item_id);
        self.budgets
            .iter()
            .filter(|budget| budget.identities.contains(&wanted))
            .map(|budget| budget.label.as_str())
            .collect()
    }
}

/// The decision for every entry, in the order they were given.
#[derive(Debug, Clone, Default)]
pub struct SweepPlan {
    dispositions: Vec<Disposition>,
}

impl SweepPlan {
    /// What was decided about the entry at `index`.
    #[must_use]
    pub fn disposition(&self, index: usize) -> Option<Disposition> {
        self.dispositions.get(index).copied()
    }

    /// Every decision, in entry order.
    #[must_use]
    pub fn dispositions(&self) -> &[Disposition] {
        &self.dispositions
    }

    /// The indices of entries some part of which has to leave.
    pub fn surplus(&self) -> impl Iterator<Item = usize> + '_ {
        self.dispositions
            .iter()
            .enumerate()
            .filter(|(_, disposition)| disposition.is_surplus())
            .map(|(index, _)| index)
    }

    /// Totals over the whole classification.
    #[must_use]
    pub fn counts(&self) -> SweepCounts {
        let mut counts = SweepCounts::default();
        for disposition in &self.dispositions {
            match disposition {
                Disposition::Untouchable(_) => counts.untouchable += 1,
                Disposition::Kept(Kept::Pinned) => counts.pinned += 1,
                Disposition::Kept(Kept::WithinAllowance) => counts.within_allowance += 1,
                Disposition::Surplus { shed, .. } => {
                    counts.surplus += 1;
                    counts.shed_items += *shed;
                }
            }
        }
        counts
    }
}

/// Totals over a [`SweepPlan`].
///
/// [`Self::total`] must equal the entry count: every entry has exactly one disposition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepCounts {
    /// Entries outside the pass entirely.
    pub untouchable: usize,
    /// Entries kept because this import produced them.
    pub pinned: usize,
    /// Entries kept because the build asks for them.
    pub within_allowance: usize,
    /// Entries some part of which has to leave.
    pub surplus: usize,
    /// How many items that comes to.
    pub shed_items: i32,
}

impl SweepCounts {
    /// Every entry the plan was computed over.
    #[must_use]
    pub fn total(&self) -> usize {
        self.untouchable + self.pinned + self.within_allowance + self.surplus
    }

    /// Entries that stay in full.
    #[must_use]
    pub fn kept(&self) -> usize {
        self.pinned + self.within_allowance
    }
}

/// Decide what has to leave the character for the build to be the whole of what it holds.
///
/// Every entry gets exactly one [`Disposition`]. Non-gear, ammunition, engine placeholders and
/// empty stacks are answered first; of the rest, the import's own instances are pinned and the
/// remainder are assigned to the build's budgets by a maximum matching.
#[must_use]
pub fn plan_sweep(entries: &[Held], allowance: &Allowance) -> SweepPlan {
    let mut dispositions = vec![Disposition::Untouchable(Untouchable::NotGear); entries.len()];

    // Offer order: this import's instances first, so an older twin cannot spend their allowance,
    // then inventory order.
    let mut candidates: Vec<usize> = Vec::new();
    let mut pinned: Vec<usize> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !Category::of(entry.item_id).is_gear() {
            dispositions[index] = Disposition::Untouchable(Untouchable::NotGear);
        } else if allowance.is_ammunition(entry.item_id) {
            dispositions[index] = Disposition::Untouchable(Untouchable::Ammunition);
        } else if is_engine_placeholder(entry.item_id) {
            dispositions[index] = Disposition::Untouchable(Untouchable::EnginePlaceholder);
        } else if entry.quantity <= 0 {
            dispositions[index] = Disposition::Untouchable(Untouchable::EmptyStack);
        } else if allowance.is_pinned(entry.handle) {
            dispositions[index] = Disposition::Kept(Kept::Pinned);
            pinned.push(index);
        } else {
            candidates.push(index);
        }
    }

    let mut assignment = Assignment::new(entries, allowance);
    // A pinned entry stays regardless, and still spends the allowance it fits so the copy it
    // replaces cannot also be kept against that grant.
    for index in pinned {
        assignment.offer(index);
    }
    for &index in &candidates {
        let kept = assignment.offer(index);
        let quantity = entries[index].quantity;
        dispositions[index] = if kept >= quantity {
            Disposition::Kept(Kept::WithinAllowance)
        } else {
            Disposition::Surplus {
                keep: kept,
                shed: quantity - kept,
            }
        };
    }

    SweepPlan { dispositions }
}

/// The entries that break the invariant: gear the character holds that the build does not entitle
/// it to.
///
///
/// The same function as [`plan_sweep`] over the state a pass produced: the invariant as a fixpoint.
///
/// ```
/// use er_build_import_core::sweep::{Allowance, Held, survivors};
/// let allowance = Allowance::default();
/// // A consumable is never a survivor: the pass has no business with it.
/// assert!(survivors(&[Held::one(0, 0x4000_0084)], &allowance).is_empty());
/// // A talisman the build does not name is one.
/// assert_eq!(survivors(&[Held::one(0, 0x2000_0BB8)], &allowance), vec![0]);
/// ```
#[must_use]
pub fn survivors(entries: &[Held], allowance: &Allowance) -> Vec<usize> {
    plan_sweep(entries, allowance).surplus().collect()
}

/// Apply a plan to the entries it was computed over, as the game would if every move landed.
///
///
/// The reference the runtime is measured against. A surplus entry keeps the covered part; an entry
/// that keeps nothing disappears.
#[must_use]
pub fn apply(entries: &[Held], plan: &SweepPlan) -> Vec<Held> {
    let mut out = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        match plan.disposition(index) {
            Some(Disposition::Surplus { keep, .. }) => {
                if keep > 0 {
                    out.push(Held {
                        quantity: keep,
                        ..*entry
                    });
                }
            }
            _ => out.push(*entry),
        }
    }
    out
}

/// What the caller is able to do with a surplus entry the storage box will not take.
///
///
/// The arithmetic lives here; the capability question stays with the code that resolves game
/// functions. Ordered best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    /// Put it on the ground, where the player can pick it back up.
    ///
    /// Preferred: the ground has no limit, and the engine's drop keeps the level and Ash of War.
    Ground,
    /// Destroy it. Nothing survives, the upgrade material included.
    ///
    /// The fallback where the drop is refused. Irreversible, so a named line per item is owed.
    Destroy,
    /// Neither is available, so it stays on the character and is reported.
    ///
    /// The absence of a route (five armaments left on 2026-09-11 with a box at `1920 of 1920`),
    /// kept as a value so a caller that cannot act is still held to reporting it.
    Keep,
}

/// Where one surplus entry actually goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Into the storage box, which the player can walk to at any grace.
    StorageBox,
    /// Onto the ground, whole.
    Ground,
    /// Destroyed.
    Destroyed,
    /// Nowhere: it stays on the character. The pass owes a named line saying so.
    Stuck,
}

impl Route {
    /// Whether the entry actually leaves the character by this route.
    #[must_use]
    pub fn leaves(self) -> bool {
        !matches!(self, Self::Stuck)
    }

    /// Whether the player can get the item back afterwards.
    #[must_use]
    pub fn is_reversible(self) -> bool {
        matches!(self, Self::StorageBox | Self::Ground)
    }

    /// The sentence for a log line.
    #[must_use]
    pub fn explain(self) -> &'static str {
        match self {
            Self::StorageBox => "into the storage box, collectable at any grace",
            Self::Ground => "onto the ground, keeping its upgrade level and its Ash of War",
            Self::Destroyed => "destroyed -- nothing about it survives",
            Self::Stuck => "nowhere: it is still on the character",
        }
    }
}

/// Decide where each surplus entry goes, given what the box will hold and what the caller can do.
///
///
/// One answer per entry, parallel to `entries`; `None` for anything not surplus. The storage box
/// comes first; `box_free_entries` is read before the pass and decremented here, since the box
/// refuses a non-stackable on a plain `count < capacity`. The rest goes to `overflow`.
#[must_use]
pub fn route_surplus(
    entries: &[Held],
    plan: &SweepPlan,
    box_free_entries: i32,
    overflow: Overflow,
) -> Vec<Option<Route>> {
    let mut free = box_free_entries.max(0);
    let mut out = vec![None; entries.len()];
    for (index, _) in entries.iter().enumerate() {
        if !plan
            .disposition(index)
            .is_some_and(|disposition| disposition.is_surplus())
        {
            continue;
        }
        out[index] = Some(if free > 0 {
            free -= 1;
            Route::StorageBox
        } else {
            match overflow {
                Overflow::Ground => Route::Ground,
                Overflow::Destroy => Route::Destroyed,
                Overflow::Keep => Route::Stuck,
            }
        });
    }
    out
}

/// The entries a set of routes leaves on the character, as the game would have them afterwards.
///
///
/// [`apply`] told what actually happened: a `Stuck` entry stays.
#[must_use]
pub fn apply_routes(entries: &[Held], plan: &SweepPlan, routes: &[Option<Route>]) -> Vec<Held> {
    let mut out = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let left = routes
            .get(index)
            .copied()
            .flatten()
            .is_some_and(Route::leaves);
        match plan.disposition(index) {
            Some(Disposition::Surplus { keep, .. }) if left => {
                if keep > 0 {
                    out.push(Held {
                        quantity: keep,
                        ..*entry
                    });
                }
            }
            _ => out.push(*entry),
        }
    }
    out
}

/// How many items of each identity a set of entries holds, gear only.
///
///
/// For a report that says "the build asks for one of these and the character holds three".
#[must_use]
pub fn held_by_identity(entries: &[Held]) -> BTreeMap<u32, i64> {
    let mut counts: BTreeMap<u32, i64> = BTreeMap::new();
    for entry in entries {
        if entry.quantity <= 0
            || !Category::of(entry.item_id).is_gear()
            || is_engine_placeholder(entry.item_id)
        {
            continue;
        }
        *counts.entry(entry.identity()).or_default() += i64::from(entry.quantity);
    }
    counts
}

/// Assigns entries to budgets, maximally.
///
///
/// Kuhn's augmenting-path matching with a capacity per budget; recursion is bounded by the number
/// of budgets.
struct Assignment<'a> {
    entries: &'a [Held],
    budgets: &'a [Budget],
    /// Items each budget has handed out.
    used: Vec<i32>,
    /// Which entries each budget is carrying, so one can be displaced to make room.
    occupants: Vec<Vec<usize>>,
    /// Which budget each entry sits in, and for how many items.
    seat: Vec<Option<(usize, i32)>>,
}

impl<'a> Assignment<'a> {
    fn new(entries: &'a [Held], allowance: &'a Allowance) -> Self {
        Self {
            entries,
            budgets: &allowance.budgets,
            used: vec![0; allowance.budgets.len()],
            occupants: vec![Vec::new(); allowance.budgets.len()],
            seat: vec![None; entries.len()],
        }
    }

    /// Offer one entry the allowance, displacing an earlier occupant where that frees a seat for
    /// both. Returns how many of the entry's items are covered.
    fn offer(&mut self, index: usize) -> i32 {
        let mut visited = vec![false; self.budgets.len()];
        self.augment(index, &mut visited)
    }

    fn augment(&mut self, index: usize, visited: &mut [bool]) -> i32 {
        let wanted = self.entries[index].identity();
        let quantity = self.entries[index].quantity.max(1);
        // The largest partial seat found so far, taken only when no budget covers the entry whole.
        let mut best = 0;
        let mut best_budget = None;
        for budget_index in 0..self.budgets.len() {
            if visited[budget_index] || !self.budgets[budget_index].identities.contains(&wanted) {
                continue;
            }
            visited[budget_index] = true;
            let free = self.budgets[budget_index].items - self.used[budget_index];
            if free >= quantity {
                self.sit(index, budget_index, quantity);
                return quantity;
            }
            if free > best {
                best = free;
                best_budget = Some(budget_index);
            }
            // The budget is short. Move one of its occupants elsewhere and ask again.
            for position in 0..self.occupants[budget_index].len() {
                let other = self.occupants[budget_index][position];
                let Some((_, items)) = self.seat[other] else {
                    continue;
                };
                self.occupants[budget_index].remove(position);
                self.used[budget_index] -= items;
                self.seat[other] = None;
                if self.augment(other, visited) >= items {
                    let free = self.budgets[budget_index].items - self.used[budget_index];
                    if free >= quantity {
                        self.sit(index, budget_index, quantity);
                        return quantity;
                    }
                    if free > best {
                        best = free;
                        best_budget = Some(budget_index);
                    }
                    break;
                }
                // The move failed: the occupant goes back into the space the failed augment left.
                self.used[budget_index] += items;
                self.occupants[budget_index].insert(position, other);
                self.seat[other] = Some((budget_index, items));
            }
        }
        match best_budget {
            Some(budget_index) if best > 0 => {
                self.sit(index, budget_index, best);
                best
            }
            _ => 0,
        }
    }

    fn sit(&mut self, index: usize, budget_index: usize, items: i32) {
        self.used[budget_index] += items;
        self.occupants[budget_index].push(index);
        self.seat[index] = Some((budget_index, items));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::NO_SKILL;

    fn grant_of(item_id: u32, quantity: u32, also: &[u32]) -> Grant {
        Grant {
            item_id,
            also_known_as: also.to_vec(),
            quantity,
            reinforce_lv: 0,
            upgrade_is_character_default: true,
            weapon_skill: NO_SKILL,
            label: format!("item 0x{item_id:08X}"),
            pot_group: None,
            armament: false,
        }
    }

    /// Every entry has exactly one disposition, whatever it is.
    #[test]
    fn the_classification_is_total() {
        let entries = [
            Held::one(0, 0x4000_0084),
            Held::one(0, UNARMED_ITEM_ID),
            Held::stack(0, 0x2000_0BB8, 0),
            Held::one(7, 0x2000_0BB8),
            Held::one(0, 0x1000_2AF8),
        ];
        let allowance = Allowance::new(&[grant_of(0x2000_0BB8, 1, &[])], [7]);
        let plan = plan_sweep(&entries, &allowance);
        assert_eq!(plan.dispositions().len(), entries.len());
        assert_eq!(plan.counts().total(), entries.len());
    }

    /// Consumables, materials and spells are outside the pass by category, not by exception.
    #[test]
    fn nothing_outside_the_gear_categories_is_ever_surplus() {
        let entries = [
            Held::stack(0, 0x4000_0084, 99),
            Held::one(0, 0x8000_2AF8),
            Held::stack(0, 0x4000_00C8, 5),
        ];
        assert!(survivors(&entries, &Allowance::default()).is_empty());
    }

    /// A cleared hand holds the fist and a cleared armour slot its empty piece; neither is a
    /// possession.
    #[test]
    fn the_engines_empty_slot_rows_are_not_gear_to_move() {
        let mut entries = vec![Held::one(0, UNARMED_ITEM_ID)];
        entries.extend(EMPTY_PROTECTOR_ITEM_IDS.map(|id| Held::one(0, id)));
        assert!(survivors(&entries, &Allowance::default()).is_empty());
        let plan = plan_sweep(&entries, &Allowance::default());
        assert_eq!(plan.counts().untouchable, 5);
    }

    /// An entry holding nothing is answered, not skipped.
    #[test]
    fn an_empty_stack_has_its_own_answer_rather_than_no_answer() {
        let entries = [Held::stack(0, 0x2000_0BB8, 0)];
        let plan = plan_sweep(&entries, &Allowance::default());
        assert_eq!(
            plan.disposition(0),
            Some(Disposition::Untouchable(Untouchable::EmptyStack))
        );
    }

    /// The allowance is a count, so a build naming one shield keeps one shield.
    #[test]
    fn the_allowance_is_a_count_not_a_set() {
        let entries = [
            Held::one(0, 0x2000_0BB8),
            Held::one(0, 0x2000_0BB8),
            Held::one(0, 0x2000_0BB8),
        ];
        let allowance = Allowance::new(&[grant_of(0x2000_0BB8, 1, &[])], []);
        assert_eq!(survivors(&entries, &allowance).len(), 2);
    }

    /// The upgrade level and the infusion are not part of an armament's identity, so the copy the
    /// grant just minted at +25 spends the allowance the plan wrote at +0.
    #[test]
    fn an_armaments_allowance_ignores_its_level_and_infusion() {
        let bare = 1_010_000;
        let occult_25 = bare + 1_200 + 25;
        let entries = [Held::one(0, bare), Held::one(99, occult_25)];
        let allowance = Allowance::new(&[grant_of(bare, 1, &[])], [99]);
        let plan = plan_sweep(&entries, &allowance);
        // The minted copy is kept and the old bare one goes, in that direction and not the other.
        assert_eq!(plan.disposition(1), Some(Disposition::Kept(Kept::Pinned)));
        assert!(plan.disposition(0).expect("classified").is_surplus());
    }

    /// A pinned instance is kept even when the allowance is already spent, because the item id
    /// cannot tell it from the copy it replaces.
    #[test]
    fn a_pinned_instance_survives_an_exhausted_allowance() {
        let entries = [Held::one(11, 0x2000_0BB8), Held::one(12, 0x2000_0BB8)];
        let allowance = Allowance::new(&[grant_of(0x2000_0BB8, 1, &[])], [11, 12]);
        let plan = plan_sweep(&entries, &allowance);
        assert_eq!(plan.counts().pinned, 2);
        assert_eq!(plan.counts().surplus, 0);
    }

    /// One entry can satisfy several grants; a first fit would evict the build's own item.
    #[test]
    fn a_shared_alternate_does_not_starve_the_grant_that_needs_it() {
        let common = 0x2000_0BB8;
        let only = 0x2000_0BB9;
        // The first grant accepts either row; the second accepts only the second row.
        let grants = [grant_of(common, 1, &[only]), grant_of(only, 1, &[])];
        let allowance = Allowance::new(&grants, []);
        // The entry that could only ever satisfy the second grant comes first.
        let entries = [Held::one(0, only), Held::one(0, common)];
        let plan = plan_sweep(&entries, &allowance);
        assert_eq!(plan.counts().surplus, 0, "both entries have a budget");
    }

    /// A stack that runs past the allowance is kept in part, not dropped whole and not kept whole.
    #[test]
    fn a_stack_is_kept_up_to_the_allowance_and_sheds_the_rest() {
        let arrows = 0x0000_0BB8;
        let entries = [Held::stack(0, arrows, 99)];
        let allowance = Allowance::new(&[grant_of(arrows, 40, &[])], []);
        let plan = plan_sweep(&entries, &allowance);
        assert_eq!(
            plan.disposition(0),
            Some(Disposition::Surplus { keep: 40, shed: 59 })
        );
    }

    /// A quiver the build does not name is left alone, because no build can name it.
    ///
    /// Build `b36964c2314bc5`, 2026-09-22: 68 entries, 5785 arrows and bolts went on the ground.
    #[test]
    fn a_quiver_the_build_does_not_name_is_untouchable() {
        // Bone Arrow (Fletched) and Ballista Bolt, as the inventory carries them.
        let entries = [
            Held::stack(0, 0x02FB_65B0, 99),
            Held::stack(0, 0x0328_B740, 20),
        ];
        let allowance = Allowance::default().with_ammunition([50_030_000, 53_000_000]);
        let plan = plan_sweep(&entries, &allowance);
        assert_eq!(plan.counts().surplus, 0);
        assert_eq!(
            plan.disposition(0),
            Some(Disposition::Untouchable(Untouchable::Ammunition))
        );
        assert!(survivors(&entries, &allowance).is_empty());
    }

    /// An armament is still swept while ammunition is exempt: the carve-out is the row set, not
    /// the category nibble the two share.
    #[test]
    fn the_ammunition_carve_out_does_not_spare_a_weapon() {
        let longsword = 0x0000_2710;
        let entries = [Held::one(0, longsword)];
        let allowance = Allowance::default().with_ammunition([50_030_000]);
        assert_eq!(survivors(&entries, &allowance), vec![0]);
    }

    /// The invariant, as a fixpoint: applying the plan leaves nothing for a second pass to do.
    #[test]
    fn applying_the_plan_satisfies_the_invariant() {
        let entries = [
            Held::one(0, 0x2000_0BB8),
            Held::one(0, 0x2000_0BB8),
            Held::one(5, 1_010_000 + 25),
            Held::one(0, 1_010_000),
            Held::stack(0, 0x4000_0084, 12),
            Held::one(0, UNARMED_ITEM_ID),
        ];
        let allowance = Allowance::new(
            &[grant_of(0x2000_0BB8, 1, &[]), grant_of(1_010_000, 1, &[])],
            [5],
        );
        let plan = plan_sweep(&entries, &allowance);
        let after = apply(&entries, &plan);
        assert!(survivors(&after, &allowance).is_empty());
    }

    /// The box takes what it can and the overflow goes where the caller says.
    #[test]
    fn the_box_is_filled_first_and_the_rest_overflows() {
        let shield = 0x2000_0BB8;
        let entries = [
            Held::one(1, shield),
            Held::one(2, shield),
            Held::one(3, shield),
        ];
        let allowance = Allowance::default();
        let plan = plan_sweep(&entries, &allowance);
        let routes = route_surplus(&entries, &plan, 1, Overflow::Ground);
        assert_eq!(
            routes,
            vec![
                Some(Route::StorageBox),
                Some(Route::Ground),
                Some(Route::Ground)
            ]
        );
    }

    /// A full box is not a reason for anything to stay, once there is a ground to put it on.
    ///
    /// The 2026-09-11 case: a box at capacity and singletons the character owns one of.
    #[test]
    fn a_full_box_leaves_nothing_behind_when_the_overflow_is_the_ground() {
        let entries = [
            Held::one(1, 0x0035_8EFA),
            Held::one(2, 0x0122_D52A),
            Held::one(3, 0x00AA_22BA),
            Held::one(4, 0x0026_E8FA),
            Held::one(5, 0x01DD_C0C9),
        ];
        let allowance = Allowance::default();
        let plan = plan_sweep(&entries, &allowance);
        for overflow in [Overflow::Ground, Overflow::Destroy] {
            let routes = route_surplus(&entries, &plan, 0, overflow);
            assert!(routes.iter().flatten().all(|route| route.leaves()));
            let after = apply_routes(&entries, &plan, &routes);
            assert!(
                survivors(&after, &allowance).is_empty(),
                "{overflow:?} left something on the character"
            );
        }
        // And the state the five items were actually in: no route at all.
        let routes = route_surplus(&entries, &plan, 0, Overflow::Keep);
        let after = apply_routes(&entries, &plan, &routes);
        assert_eq!(
            survivors(&after, &allowance).len(),
            5,
            "with nowhere to put them, all five stay -- which is what the run reported"
        );
    }

    /// The ground keeps the item; destruction does not. The report has to be able to tell a
    /// player which happened.
    #[test]
    fn only_the_destroy_route_is_irreversible() {
        assert!(Route::StorageBox.is_reversible());
        assert!(Route::Ground.is_reversible());
        assert!(!Route::Destroyed.is_reversible());
        assert!(Route::Destroyed.leaves());
        assert!(!Route::Stuck.leaves());
    }

    /// Nothing the build keeps is ever given a route.
    #[test]
    fn a_kept_entry_is_never_routed_anywhere() {
        let shield = 0x2000_0BB8;
        let entries = [Held::one(1, shield), Held::one(2, shield)];
        let allowance = Allowance::new(&[grant_of(shield, 1, &[])], []);
        let plan = plan_sweep(&entries, &allowance);
        let routes = route_surplus(&entries, &plan, 9, Overflow::Ground);
        assert_eq!(routes.iter().filter(|route| route.is_some()).count(), 1);
    }

    /// The report has to be able to say which line of the build an entry was kept against.
    #[test]
    fn the_allowance_names_the_grants_that_would_admit_an_item() {
        let allowance = Allowance::new(&[grant_of(0x2000_0BB8, 1, &[0x2000_0BB9])], []);
        assert_eq!(allowance.claimants(0x2000_0BB9), vec!["item 0x20000BB8"]);
        assert!(allowance.claimants(0x2000_0BBA).is_empty());
    }
}
