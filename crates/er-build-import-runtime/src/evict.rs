//! Sending the gear the build does not name back to the storage box.
//!
//! # The invariant
//!
//! Every gear entry the character holds when this pass finishes is a copy the build's grant list
//! names, in no more items than that list asks for, and every copy that is not appears by name in
//! the report with the reason it could not be moved. The first two parts are decided by the
//! host-tested [`er_build_import_core::sweep`]; the last is this module's read-back.
//!
//! Only armaments, armour and talismans are swept: crafting materials and consumables are left
//! alone, while unnamed gear is the previous build still in the pockets.
//!
//! # Never touched
//!
//! [`Category::is_gear`] excludes consumables, materials, key items, spells and remembrances by
//! the item id's top nibble; [`er_build_import_core::sweep::is_engine_placeholder`] excludes the
//! engine's empty-slot rows (Unarmed fist, empty armour pieces). Ammunition is excluded through
//! [`crate::catalog::Quivers`] in [`allowance_for`]: arrows are `EquipParamWeapon` rows, but the
//! build document keeps quivers in `items.ammo` and names at most four.
//!
//! # Where a surplus copy goes
//!
//! 1. The storage box.
//! 2. The ground, when the box is full: `CS::MapItemManImpl::DropItem` with the engine's filler
//!    built from the gaitem instance, so an armament keeps its level and Ash of War.
//! 3. Destroyed, only when neither will take it **and** the character would still own
//!    [`REDUNDANT_COPIES`] or more of the item without it (measured 2026-09-10 and 2026-09-11 on a
//!    box at `1920 of 1920`). The count comes from [`retained_after`], not a running total. The Ash
//!    of War comes off first ([`er_game_base::rva::REMOVE_GEM_FROM_WEAPON_RVA`]).
//!
//! Drops and destroys are reported separately and never summed. A refusal about the item's kind,
//! or an entry still worn, leaves it where it was.
//!
//! # The trap
//!
//! An armament's level is in its item id's last two digits, so the plan's (+0) and the carried
//! (+25) ids differ. The allowance is built from the planned ids and the `GaItemHandle`s the grant
//! minted ([`GrantOutcome::armaments`], [`er_build_import_core::sweep::Kept::Pinned`]).
//!
//! [`GrantOutcome::armaments`]: crate::grant::GrantOutcome::armaments

use std::collections::BTreeMap;

use er_build_import_core::catalog::Kind;
use er_build_import_core::plan::Grant;
use er_build_import_core::sweep::{
    Allowance, Category, Disposition, Held, ITEM_ID_ROW_MASK, apply, held_by_identity, identity,
    plan_sweep, survivors,
};

use crate::grant::ArmamentOutcome;

use crate::equip_native::SlotClearer;
use crate::storage::{InventoryEntry, Storage};

/// How many of an item the character must still own before a copy the box will not take is
/// destroyed instead of carried.
///
/// Two, by user directive 2026-09-10: the player keeps a pair. One would destroy the only copy.
/// The drop rung was authorised more widely; destroying the last copy of a `+25` weapon was not,
/// so raising this is the player's decision.
const REDUNDANT_COPIES: i64 = 2;

/// Whether a copy the box will not take can be destroyed, given how many the character keeps.
///
/// `owned_elsewhere` is what remains once this copy is gone: the box's holding, what this pass has
/// already deposited, and every copy the plan keeps.
fn is_redundant(owned_elsewhere: i64) -> bool {
    owned_elsewhere >= REDUNDANT_COPIES
}

/// Whether an item id is an armament, which is the only category with an ash of war on it.
fn is_armament(item_id: u32) -> bool {
    Category::of(item_id) == Category::Armament
}

/// Build the allowance from the plan's grants, the instances the grant pass produced, and the
/// weapon rows the regulation classifies as quivers.
///
/// An ash lives on the gaitem instance, so only the handles tell this import's copy from the one
/// it replaces. `ammunition` is [`crate::catalog::Quivers::rows`] (see
/// `er_build_import_core::sweep`); an empty set means quivers are swept, so the caller logs how
/// many rows it passed.
pub fn allowance_for(
    grants: &[Grant],
    armaments: &[ArmamentOutcome],
    ammunition: impl IntoIterator<Item = u32>,
) -> Allowance {
    Allowance::new(grants, armaments.iter().map(|arm| arm.handle)).with_ammunition(ammunition)
}

/// One inventory entry, as the classifier wants it.
fn as_held(entry: &InventoryEntry) -> Held {
    Held {
        handle: entry.handle,
        item_id: entry.item_id,
        quantity: entry.quantity,
    }
}

/// How many items of each identity the character will still hold once this pass has done what the
/// plan says.
///
/// Computed once, from the plan, before anything moves, so it cannot miss an update the way a
/// total accumulated inside the moving loop did.
fn retained_after(
    entries: &[Held],
    plan: &er_build_import_core::sweep::SweepPlan,
) -> BTreeMap<u32, i64> {
    held_by_identity(&apply(entries, plan))
}

/// Total quantity per identity, from one walk of an inventory.
fn shelf_counts(entries: Vec<InventoryEntry>) -> BTreeMap<u32, i64> {
    let held: Vec<Held> = entries.iter().map(as_held).collect();
    held_by_identity(&held)
}

/// Why one deposit was refused.
///
/// An enum because the destroy decision turns on which one it is.
#[derive(Clone, Copy)]
enum Refusal {
    /// Still on the character, so removing its entry would leave a `ChrAsm` slot dangling.
    Worn,
    /// The box's ordinary item list has no free entry left.
    BoxHasNoRoom,
    /// The box holds this item already and the stack will take no more.
    StackAtMaximum,
    /// The box does not accept this kind of item at all.
    WrongKind,
}

impl Refusal {
    /// Whether the refusal is about the box being out of space rather than about the item.
    ///
    /// The only cases where destroying a redundant copy applies: not `Worn` (it could not be taken
    /// off) and not `WrongKind` (the box would never hold it).
    fn is_the_box_being_full(self) -> bool {
        matches!(self, Self::BoxHasNoRoom | Self::StackAtMaximum)
    }

    /// Add this refusal to its own counter.
    fn record(self, outcome: &mut EvictOutcome) {
        match self {
            Self::Worn => outcome.refused_worn += 1,
            Self::BoxHasNoRoom => outcome.refused_box_no_room += 1,
            Self::StackAtMaximum => outcome.refused_box_full += 1,
            Self::WrongKind => outcome.refused_kind += 1,
        }
    }

    /// The sentence for the log.
    fn explain(self) -> &'static str {
        match self {
            Self::Worn => "still worn, and `UnequipItem` is refused on the running build",
            Self::BoxHasNoRoom => {
                "the storage box is full -- its ordinary item list has no free entry left"
            }
            Self::StackAtMaximum => {
                "the storage box already holds this item at its maxRepositoryNum"
            }
            Self::WrongKind => "the storage box will not take this kind of item at all",
        }
    }
}

/// What the game calls this item, with the raw id kept beside it.
///
/// The id stays beside the name for follow-up queries. An armament is named by its base row: a
/// levelled id has no `EquipParamWeapon` row, and the affinity is shown separately.
///
/// # Safety
///
/// Game thread, `msg` a live `MsgRepositoryImp*` when present.
unsafe fn label_for(msg: Option<usize>, module_base: usize, item_id: u32) -> String {
    let hex = format!("0x{item_id:08X}");
    let Some(msg) = msg else {
        return hex;
    };
    let (kind, row) = match Category::of(item_id) {
        Category::Armament => (Kind::Weapon, identity(item_id)),
        Category::Protector => (Kind::Protector, item_id & ITEM_ID_ROW_MASK),
        _ => (Kind::Talisman, item_id & ITEM_ID_ROW_MASK),
    };
    // Safety: delegated; `name_for` resolves its getter and answers `None` for a missing row.
    match unsafe { crate::catalog::name_for(kind, msg, module_base, row) } {
        Some(name) => format!("{name} ({hex})"),
        None => hex,
    }
}

/// Which of the three swept categories an id belongs to, as an index into the log caps.
fn category_of(item_id: u32) -> usize {
    match Category::of(item_id) {
        Category::Armament => 0,
        Category::Protector => 1,
        _ => 2,
    }
}

/// What one eviction pass did.
#[derive(Debug, Default)]
pub struct EvictOutcome {
    /// Gear entries the build does not entitle the character to, in whole or in part.
    pub found: usize,
    /// Entries the box accepted, and how many items that came to.
    pub deposited_entries: usize,
    pub deposited_items: u32,
    /// Entries taken off the character so they could be deposited at all.
    ///
    /// [`crate::equip_native::vacate_all`] clears only positions the build wants bare, so the
    /// previous build's gear in positions the new build names is taken off here, as
    /// [`crate::reorder`] does; the equip that follows dresses the character.
    pub unequipped: usize,
    /// Entries left alone because the build names them -- the character keeps these.
    pub kept: usize,
    /// Entries the pass has no business with: not gear, an engine placeholder, or empty. Kept out
    /// of [`Self::kept`] (the vacate pass creates five empty-slot rows right before this runs).
    pub untouchable: usize,
    /// Names of the kept entries, capped like the rest.
    pub kept_names: Vec<String>,
    /// `(item, why)` for gear the box would not take, sampled per category for the log.
    pub refused: Vec<(String, String)>,
    /// How many were refused in total, which is not the same as `refused.len()`.
    pub refused_total: usize,
    /// Refusals split by reason, which the capped list cannot carry.
    pub refused_worn: usize,
    pub refused_box_full: usize,
    pub refused_kind: usize,
    /// Refused because the box itself had no free entry left, which is not about the item at all.
    pub refused_box_no_room: usize,
    /// Judged redundant, and the destroy did nothing anyway.
    ///
    /// Zero in a healthy run: non-zero means the discard targeted an id the inventory lacks.
    pub destroy_failed: usize,
    /// Entries put on the ground because the storage box would not take them.
    ///
    /// Reversible: a world object carrying its level and Ash of War. Never added to the destroyed
    /// count.
    pub dropped_entries: usize,
    /// How many items that came to.
    pub dropped_items: u32,
    /// `(item, how many)` for every entry put on the ground. Uncapped, like the destroyed list.
    pub dropped: Vec<(String, u32)>,
    /// Entries destroyed because the box would not take them and the character still owns a pair.
    pub discarded_entries: usize,
    /// How many items that came to.
    pub discarded_items: u32,
    /// Ashes of War taken off a doomed armament and given back.
    pub ashes_recovered: usize,
    /// `(item, how many, whether an ash came back)` for the log, one per entry and never capped.
    ///
    /// Uncapped, unlike the sampled refusal list: destruction is the one thing the player cannot
    /// walk back.
    pub discarded: Vec<(String, u32, bool)>,
    /// Gear still held that the build does not entitle the character to, read back after the pass.
    /// The number this pass exists to drive to zero.
    pub left_behind: usize,
    /// How many items those entries come to.
    pub left_behind_items: i64,
    /// Of those, the ones this pass has no recorded reason for.
    ///
    /// Each one means a deposit or discard reported a number the inventory disagrees with, e.g. by
    /// acting on whichever copy has the item id.
    pub left_behind_unexplained: usize,
    /// `(item, why)` for every survivor, uncapped.
    pub left_behind_names: Vec<(String, String)>,
    /// Instances this import produced that are no longer in the inventory when the pass ends.
    ///
    /// The sweep deposited or destroyed the build's own copy: the natives resolve by item id and
    /// `carried_index` names the lowest-indexed copy. The counts cannot see it.
    pub pinned_lost: usize,
    /// Names of those instances. Uncapped, for the same reason the survivors are.
    pub pinned_lost_names: Vec<String>,
    /// `(entries used, entries the box holds)` after the pass, when both could be read.
    pub box_slots: Option<(i32, i32)>,
    /// Why nothing was attempted, when that is the answer.
    pub unavailable: Option<&'static str>,
}

impl EvictOutcome {
    /// Whether the character ended up holding no more than the build asks for.
    ///
    /// The verdict a caller should score: deposits and discards are work done, this is the result.
    pub fn reconciles(&self) -> bool {
        self.unavailable.is_none()
            && self.left_behind == 0
            && self.destroy_failed == 0
            && self.pinned_lost == 0
    }

    /// One line for the import log, leading with what is still on the character.
    ///
    /// What the pass failed to do goes first.
    pub fn summary(&self) -> String {
        match self.unavailable {
            Some(why) => format!("EVICT: nothing was moved -- {why}"),
            None => format!(
                "EVICT: {} gear entr(ies) ({} item(s)) the build does not ask for are STILL ON \
                 THE CHARACTER after this pass{}. Of {} gear entr(ies) examined, {} are within \
                 what the build asks for and stay and {} were surplus; {} went to the storage \
                 box ({} items, {} taken off the character first), {} entr(ies) ({} item(s)) \
                 went on the GROUND because the box would not take them -- whole, keeping their \
                 upgrade level and their Ash of War, and collectable where the character is \
                 standing; {} entr(ies) ({} item(s)) were destroyed because neither the box nor \
                 the ground would take them and the character still owns {REDUNDANT_COPIES} or \
                 more ({} Ash(es) of War recovered first), {} refused -- \
                 {} still worn, {} the box had no room for, {} the box already holds at its \
                 maximum stack, {} the box will not take{}{}{}. {} entr(ies) were outside this \
                 pass entirely: consumables, materials, key items, ammunition, and the engine's \
                 own empty-slot rows",
                self.left_behind,
                self.left_behind_items,
                if self.left_behind_unexplained == 0 {
                    String::new()
                } else {
                    format!(
                        ", {} of them with no refusal this pass recorded, which should never \
                         happen and is named one by one below",
                        self.left_behind_unexplained
                    )
                },
                self.found + self.kept,
                self.kept,
                self.found,
                self.deposited_entries,
                self.deposited_items,
                self.unequipped,
                self.dropped_entries,
                self.dropped_items,
                self.discarded_entries,
                self.discarded_items,
                self.ashes_recovered,
                self.refused_total,
                self.refused_worn,
                self.refused_box_no_room,
                self.refused_box_full,
                self.refused_kind,
                match self.box_slots {
                    Some((used, capacity)) =>
                        format!(". The storage box holds {used} of {capacity} entries"),
                    None => String::new(),
                },
                if self.destroy_failed == 0 {
                    String::new()
                } else {
                    format!(
                        ". {} more were judged redundant and the destroy did nothing at all, \
                         which should never happen",
                        self.destroy_failed
                    )
                },
                if self.pinned_lost == 0 {
                    String::new()
                } else {
                    format!(
                        ". {} copy(ies) this import had just made are GONE from the inventory, \
                         which means a deposit or a discard moved the build's own item instead of \
                         the surplus one it was asked about",
                        self.pinned_lost
                    )
                },
                self.untouchable,
            ),
        }
    }
}

/// Deposit every carried armament, piece of armour and talisman the build does not name.
///
/// A worn entry is named by `EquipGameData.equipmentItemIdxList` and `Storage::deposit` refuses
/// it, so worn gear is taken off here: [`crate::equip_native::vacate_all`] clears only positions
/// the build leaves empty, and the equip cannot run first because every deposit shifts the indices
/// it resolves.
///
/// The pass ends by re-walking the inventory with the same classification; every survivor is named
/// with its recorded refusal or the fact that none was recorded.
///
/// # Safety
///
/// Game thread, character in the world, grants and equips already applied.
pub unsafe fn unlisted_gear(module_base: usize, egd: usize, allowance: &Allowance) -> EvictOutcome {
    let mut outcome = EvictOutcome::default();

    let Some(get_inventory) = crate::native::resolve(
        module_base,
        er_game_base::rva::GET_EQUIP_INVENTORY_DATA_RVA,
        "CS::EquipGameData::GetEquipInventoryData",
    ) else {
        outcome.unavailable = Some("`GetEquipInventoryData` is refused on the running build");
        return outcome;
    };
    // Safety: resolved for the running build on the line above.
    let get_inventory: unsafe extern "system" fn(usize) -> usize =
        unsafe { core::mem::transmute(get_inventory) };
    // Safety: game thread, `egd` live; the getter reads one field.
    let carried = unsafe { get_inventory(egd) };
    if carried == 0 {
        outcome.unavailable = Some("the carried inventory is null");
        return outcome;
    }
    // Safety: delegated -- `open` null-checks its singletons and resolves every native first.
    let Some(storage) = (unsafe { Storage::open(module_base, egd, carried) }) else {
        outcome.unavailable = Some("the storage box is unreachable this session");
        return outcome;
    };
    // Optional: without it worn gear is refused rather than moved, and says so.
    let clearer = SlotClearer::open(module_base);

    // Snapshot, decide, move: every deposit reindexes the inventory.
    // Safety: game thread, read only.
    let entries = unsafe { storage.carried_entries() };
    let held: Vec<Held> = entries.iter().map(as_held).collect();
    let plan = plan_sweep(&held, allowance);
    let counts = plan.counts();
    outcome.untouchable = counts.untouchable;
    outcome.kept = counts.kept();
    outcome.found = counts.surplus;

    // The box's holdings by identity, read once (close to two thousand entries on a full box).
    // Safety: game thread, read only.
    let mut shelf = shelf_counts(unsafe { storage.box_entries() });
    // See `retained_after`.
    let retained = retained_after(&held, &plan);

    // Present once params are streamed, which holds here; the hex fallback is a belt.
    let msg = crate::catalog::msg_repository();

    // Capped per category so ammunition and armour cannot crowd weapons out of the log.
    let mut refused_shown = [0usize; 3];

    // Why each surplus entry stayed, keyed by the decided copy's handle, for the verify pass.
    let mut reasons: BTreeMap<u32, String> = BTreeMap::new();

    for (index_in_plan, entry) in entries.iter().enumerate() {
        let disposition = plan.disposition(index_in_plan);
        if outcome.kept_names.len() < KEPT_NAMED
            && let Some(Disposition::Kept(why)) = disposition
        {
            // Safety: game thread, `msg` live.
            let label = unsafe { label_for(msg, module_base, entry.item_id) };
            // The reason too: "the build named this" and "this import made this copy" differ.
            outcome
                .kept_names
                .push(format!("{label}: {}", why.explain()));
        }
        let Some(Disposition::Surplus { shed, .. }) = disposition else {
            continue;
        };
        let InventoryEntry {
            handle, item_id, ..
        } = *entry;

        // Take it off first. `deposit` re-resolves by item id and refuses a worn entry, so this is
        // the index it will act on; a worn lowest-index copy blocks every copy of the id.
        // Safety: game thread, read only.
        let index = unsafe { storage.carried_index(item_id) };
        // Safety: a bounded read of 22 ints inside a live `EquipGameData`.
        if let Some(slot) = unsafe { storage.equipped_slot_of_index(index) }
            && let Some(clearer) = clearer.as_ref()
        {
            // Safety: game thread, player in the world (the caller's contract); the item stays in
            // the inventory.
            unsafe { clearer.clear(slot) };
            outcome.unequipped += 1;
        }
        // The plan's number, never `carried_quantity`: for a non-stackable that counts entries
        // (eleven Longswords answer `11`), and `TransferItemBetweenInventoryDatas` rejects eleven
        // against an entry of one.
        //
        // Safety: `deposit` asks the box what it will take, refuses a worn entry, re-resolves the
        // index immediately before the transfer and measures what actually moved.
        let moved = unsafe { storage.deposit(item_id, shed) }.max(0) as u32;
        if moved > 0 {
            outcome.deposited_entries += 1;
            outcome.deposited_items += moved;
            // The next copy of this item is judged against the updated shelf.
            *shelf.entry(identity(item_id)).or_default() += i64::from(moved);
            if i32::try_from(moved).unwrap_or(i32::MAX) >= shed {
                continue;
            }
        }
        // Safety: a bounded read of 22 ints inside a live `EquipGameData`.
        let index = unsafe { storage.carried_index(item_id) };
        // `ChangeAmountInBox` answers 0 both for a refused item and for no room, so what the box
        // holds tells them apart.
        // Safety: game thread, read only.
        let why = if unsafe { storage.equipped_slot_of_index(index) }.is_some() {
            Refusal::Worn
        } else if unsafe { storage.box_free_slots() }
            .is_some_and(|(used, capacity)| used >= capacity)
        {
            // Checked first: for a non-stackable add, `GetAddOrRemoveAmount` answers only
            // `count < capacity`, so a full box refuses every piece of gear identically.
            Refusal::BoxHasNoRoom
        } else if unsafe { storage.stored_quantity(item_id) } > 0 {
            Refusal::StackAtMaximum
        } else {
            Refusal::WrongKind
        };

        // The ground, when the box is full: the drop carries the level and Ash of War. Not for a
        // worn entry (the unequip failed) or a kind refusal.
        if why.is_the_box_being_full() && storage.can_drop() {
            // Safety: game thread, player in the world (the caller's contract), `index` a live
            // carried entry; fills from the gaitem, removes the entry and drops what left.
            let dropped = unsafe { storage.drop_to_ground(index, shed) }.max(0) as u32;
            if dropped > 0 {
                outcome.dropped_entries += 1;
                outcome.dropped_items += dropped;
                // Safety: game thread, `msg` live.
                let label = unsafe { label_for(msg, module_base, item_id) };
                outcome.dropped.push((label, dropped));
                continue;
            }
        }

        // The drop was unavailable or declined: destroy if redundant by identity (a different ash
        // or infusion is the same item). See the module header.
        let id = identity(item_id);
        let owned_elsewhere =
            shelf.get(&id).copied().unwrap_or(0) + retained.get(&id).copied().unwrap_or(0);
        let mut destroy_failed_here = false;
        if why.is_the_box_being_full() && is_redundant(owned_elsewhere) && storage.can_discard() {
            // The ash first, on the same lowest-copy index `discard` resolves.
            // Safety: game thread, player in the world, `index` a live carried entry.
            let ash_recovered = is_armament(item_id) && unsafe { storage.strip_ash(index) };
            // The id again: stripping the ash resets the affinity, which is part of the id (a Magic
            // Spiralhorn Shield comes back Standard), and `discard` resolves by id.
            // Safety: game thread, read only.
            let doomed = unsafe { storage.carried_item_id_at(index) }.unwrap_or(item_id);
            // Safety: game thread; `discard` re-resolves the index before the destructive call and
            // refuses when the pair has no mapping.
            let destroyed = unsafe { storage.discard(doomed, shed) }.max(0) as u32;
            if destroyed == 0 {
                // Judged redundant and nothing happened: not a box-full refusal.
                outcome.destroy_failed += 1;
                destroy_failed_here = true;
            }
            if destroyed > 0 {
                outcome.discarded_entries += 1;
                outcome.discarded_items += destroyed;
                if ash_recovered {
                    outcome.ashes_recovered += 1;
                }
                // Never sampled. See `EvictOutcome::discarded`.
                // Safety: game thread, `msg` live.
                let label = unsafe { label_for(msg, module_base, item_id) };
                outcome.discarded.push((label, destroyed, ash_recovered));
                continue;
            }
        }

        // Counted here so a destroyed entry is not also counted as refused.
        why.record(&mut outcome);
        outcome.refused_total += 1;
        // How many the character would still own, so a reader can tell "spared by the threshold"
        // from "never eligible".
        let held = owned_elsewhere;
        let sentence = match why {
            _ if destroy_failed_here => format!(
                "it was judged redundant ({held} owned elsewhere) and the destroy did nothing -- \
                 the inventory holds no entry under that item id"
            ),
            Refusal::BoxHasNoRoom | Refusal::StackAtMaximum if held < REDUNDANT_COPIES => format!(
                "{}, and the character would still own only {held} of this item -- fewer than \
                 the {REDUNDANT_COPIES} needed before a copy is destroyed instead",
                why.explain()
            ),
            why => why.explain().to_owned(),
        };
        reasons.insert(handle, sentence.clone());
        let category = category_of(item_id);
        if refused_shown[category] < LINES_PER_CATEGORY {
            refused_shown[category] += 1;
            // Safety: game thread, `msg` live.
            let label = unsafe { label_for(msg, module_base, item_id) };
            outcome.refused.push((label, sentence));
        }
    }

    // The pass is over: the same classification over the inventory as it now stands.
    // Safety: game thread, read only.
    let after = unsafe { storage.carried_entries() };
    let held_after: Vec<Held> = after.iter().map(as_held).collect();
    for index in survivors(&held_after, allowance) {
        let entry = &after[index];
        outcome.left_behind += 1;
        outcome.left_behind_items += i64::from(entry.quantity.max(0));
        // Safety: game thread, `msg` live.
        let label = unsafe { label_for(msg, module_base, entry.item_id) };
        match reasons.get(&entry.handle) {
            Some(sentence) => outcome.left_behind_names.push((label, sentence.clone())),
            None => {
                outcome.left_behind_unexplained += 1;
                outcome.left_behind_names.push((
                    label,
                    "this pass recorded no refusal for this copy, so a deposit or a discard \
                     reported a number the inventory does not agree with"
                        .to_owned(),
                ));
            }
        }
    }

    // The other direction: the build's own copy moved. `Storage::deposit` and `Storage::discard`
    // resolve by item id and `carried_index` names the lowest copy, so a surplus entry can be
    // "deposited" by moving the kept one.
    let handles_now: std::collections::BTreeSet<u32> =
        after.iter().map(|entry| entry.handle).collect();
    for entry in &entries {
        if allowance.is_pinned(entry.handle)
            && entry.quantity > 0
            && !handles_now.contains(&entry.handle)
        {
            outcome.pinned_lost += 1;
            // Safety: game thread, `msg` live.
            let label = unsafe { label_for(msg, module_base, entry.item_id) };
            outcome.pinned_lost_names.push(label);
        }
    }

    // Safety: game thread, read only.
    outcome.box_slots = unsafe { storage.box_free_slots() };
    outcome
}

/// How many lines each of the three categories may contribute to the log.
///
/// Per category, so refused arrows cannot crowd out a refused shield.
const LINES_PER_CATEGORY: usize = 8;
/// How many kept entries are named. A build names two dozen things at most.
const KEPT_NAMED: usize = 32;

#[cfg(test)]
mod tests {
    use super::*;
    use er_build_import_core::plan::NO_SKILL;
    use er_build_import_core::sweep::{EMPTY_PROTECTOR_ITEM_IDS, Kept, UNARMED_ITEM_ID};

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

    fn entry(index: i32, handle: u32, item_id: u32, quantity: i32) -> InventoryEntry {
        InventoryEntry {
            index,
            handle,
            item_id,
            quantity,
        }
    }

    /// A survivor is the headline, and the summary says so before it says anything else.
    #[test]
    fn the_summary_leads_with_what_is_still_on_the_character() {
        let outcome = EvictOutcome {
            left_behind: 5,
            left_behind_items: 5,
            left_behind_unexplained: 1,
            found: 94,
            kept: 204,
            ..EvictOutcome::default()
        };
        let summary = outcome.summary();
        let headline = summary.find("STILL ON").expect("the survivors are named");
        let examined = summary.find("examined").expect("the denominator is there");
        assert!(
            headline < examined,
            "the survivors have to come before the work: {summary}"
        );
        assert!(summary.contains("no refusal this pass recorded"));
    }

    /// A pass that moved a great deal and still left something behind has not reconciled, and
    /// neither has one that moved the build's own copy by mistake.
    #[test]
    fn work_done_is_not_work_finished() {
        assert!(EvictOutcome::default().reconciles());
        assert!(
            !EvictOutcome {
                deposited_entries: 88,
                left_behind: 5,
                ..EvictOutcome::default()
            }
            .reconciles()
        );
        assert!(
            !EvictOutcome {
                destroy_failed: 1,
                ..EvictOutcome::default()
            }
            .reconciles()
        );
        assert!(
            !EvictOutcome {
                deposited_entries: 94,
                pinned_lost: 1,
                ..EvictOutcome::default()
            }
            .reconciles(),
            "a pass that evicted the build's own item has not finished, however much it moved"
        );
    }

    /// A drop and a destroy are never one number. One costs the player a walk, the other costs
    /// them the item.
    #[test]
    fn the_ground_and_the_destroy_are_reported_apart() {
        let outcome = EvictOutcome {
            found: 6,
            dropped_entries: 5,
            dropped_items: 5,
            discarded_entries: 1,
            discarded_items: 1,
            ..EvictOutcome::default()
        };
        let summary = outcome.summary();
        let ground = summary.find("GROUND").expect("the ground is named");
        let destroyed = summary.find("destroyed").expect("the destroy is named");
        assert!(
            ground < destroyed,
            "the reversible outcome is reported first: {summary}"
        );
        // The two counts are distinct fields and neither is the other's total.
        assert!(
            summary.contains("5 entr(ies) (5 item(s)) went on the GROUND"),
            "{summary}"
        );
        assert!(
            summary.contains("1 entr(ies) (1 item(s)) were destroyed"),
            "{summary}"
        );
    }

    /// Nothing on the ground still leaves the pass reconciled -- a drop is work done, and
    /// `reconciles` is about what is left on the character.
    #[test]
    fn a_drop_is_not_a_failure() {
        assert!(
            EvictOutcome {
                dropped_entries: 88,
                dropped_items: 88,
                ..EvictOutcome::default()
            }
            .reconciles()
        );
    }

    /// The threshold counts everything the character still owns, not just the shelf.
    #[test]
    fn a_copy_is_redundant_only_when_two_survive_it() {
        assert!(is_redundant(2));
        assert!(!is_redundant(1));
        assert!(!is_redundant(0));
    }

    /// The count the threshold reads is taken from the plan, over every entry the plan keeps, so
    /// it cannot miss an update the way an accumulated total can.
    #[test]
    fn the_retained_count_comes_from_the_plan_not_from_the_loop() {
        let shield = 0x2000_0BB8;
        let held = [
            Held::one(1, shield),
            Held::one(2, shield),
            Held::one(3, shield),
        ];
        let allowance = Allowance::new(&[grant_of(shield, 2, &[])], []);
        let plan = plan_sweep(&held, &allowance);
        // Two are kept, so the third is judged against two before anything moves.
        assert_eq!(retained_after(&held, &plan).get(&shield), Some(&2));
    }

    /// The engine's empty-slot rows are not gear the pass keeps, and are not gear it moves.
    #[test]
    fn the_empty_slot_rows_are_outside_the_pass_rather_than_kept() {
        let mut entries = vec![entry(0, 1, UNARMED_ITEM_ID, 1)];
        for (n, id) in EMPTY_PROTECTOR_ITEM_IDS.iter().enumerate() {
            entries.push(entry(n as i32 + 1, n as u32 + 2, *id, 1));
        }
        let held: Vec<Held> = entries.iter().map(as_held).collect();
        let plan = plan_sweep(&held, &Allowance::default());
        assert_eq!(plan.counts().untouchable, 5);
        assert_eq!(plan.counts().kept(), 0);
        assert_eq!(plan.counts().surplus, 0);
    }

    /// Goods, gems and spells never reach this pass.
    #[test]
    fn goods_gems_and_spells_are_outside_this_pass() {
        let entries = [
            entry(0, 1, 0x4000_0084, 99),
            entry(1, 2, 0x8000_2AF8, 1),
            entry(2, 3, 0x4000_00C8, 3),
        ];
        let held: Vec<Held> = entries.iter().map(as_held).collect();
        assert!(survivors(&held, &Allowance::default()).is_empty());
    }

    /// A build naming one shield keeps one shield, whatever the upgrade level or infusion.
    #[test]
    fn an_upgraded_armament_spends_the_allowance_the_plan_wrote_at_plus_zero() {
        let bare = 1_010_000;
        let entries = [entry(0, 9, bare + 1_200 + 25, 1), entry(1, 0, bare, 1)];
        let held: Vec<Held> = entries.iter().map(as_held).collect();
        let allowance = Allowance::new(&[grant_of(bare, 1, &[])], [9]);
        let plan = plan_sweep(&held, &allowance);
        assert_eq!(plan.disposition(0), Some(Disposition::Kept(Kept::Pinned)));
        assert!(plan.disposition(1).expect("classified").is_surplus());
    }

    /// The shelf walk sums quantities per identity and ignores a freed entry.
    #[test]
    fn the_shelf_sums_quantities_per_item() {
        let counts = shelf_counts(vec![
            entry(0, 1, 0x0300_20A0, 10),
            entry(1, 2, 0x0300_20A0, 20),
            entry(2, 3, 0x2000_0BB8, 0),
        ]);
        assert_eq!(counts.get(&identity(0x0300_20A0)), Some(&30));
        assert_eq!(counts.get(&0x2000_0BB8), None);
    }

    /// Only a box that is out of space justifies destroying a copy.
    #[test]
    fn a_refusal_about_the_item_never_destroys_it() {
        assert!(Refusal::BoxHasNoRoom.is_the_box_being_full());
        assert!(Refusal::StackAtMaximum.is_the_box_being_full());
        assert!(!Refusal::Worn.is_the_box_being_full());
        assert!(!Refusal::WrongKind.is_the_box_being_full());
    }
}
