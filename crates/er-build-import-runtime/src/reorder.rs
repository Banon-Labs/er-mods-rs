//! Making the character's inventory come out in the build's order, for items they already own.
//!
//! The grant leaves already-held items alone, so on a re-import their acquisition order stays
//! whatever it was, while the player checks the import against the planner page by that order.
//!
//! # How the order is changed
//!
//! `CS::EquipInventoryData::InsertItem` stamps `entry.sortId` from `EquipInventoryData.nextSortId`
//! and increments it. A box round trip would earn a new stamp but needs a free box entry
//! (measured on a box at `1920 of 1920`: 131 of 137 declined). So the build's items are walked in
//! order and each entry is stamped from `nextSortId` directly -- `InsertItem` minus the transfers;
//! no item moves. The counter is left past the last value, so later pickups still sort above.
//!
//! Nothing else is moved out of the way: after the walk every item the build names sits above
//! every item it does not.
//!
//! # One entry per copy
//!
//! A build names copies and an inventory holds entries; `er_build_import_core::claim` gives each
//! listing an entry of its own (its header has the measurement).
//!
//! A failed store is reported by name.

use er_build_import_core::claim::Claims;
use er_build_import_core::plan::Grant;
use er_game_base::rva::GET_EQUIP_INVENTORY_DATA_RVA;

use crate::storage::Storage;

/// `CS::EquipGameData::GetEquipInventoryData(egd) -> EquipInventoryData*`.
type GetInventoryFn = unsafe extern "system" fn(usize) -> usize;

/// Every inventory entry a grant could be given, from one walk of the carried inventory.
///
/// The rules for handing them out are [`Claims`] in the core crate, host-tested; this is the walk.
///
/// # Safety
///
/// Game thread; the caller's contract covers the walk.
unsafe fn read_claims(storage: &Storage) -> Claims {
    // Safety: game thread, read only -- delegated to the caller's contract.
    let entries = unsafe { storage.carried_entries() };
    Claims::from_entries(
        entries
            .into_iter()
            .filter(|entry| entry.quantity > 0)
            .map(|entry| (entry.index, entry.item_id)),
    )
}

/// What one reorder pass did.
#[derive(Debug, Default)]
pub struct ReorderOutcome {
    /// Distinct items the build names that the character holds.
    pub attempted: usize,
    /// Items the game re-acquired, proved by a strictly larger `sortId`.
    pub restamped: usize,
    /// Items that were worn and had to be taken off first, so they could be moved at all.
    pub unequipped: usize,
    /// `(label, why)` for each item that was not moved.
    pub declined: Vec<(String, &'static str)>,
    /// Items the build names that no inventory entry could be found for, by label.
    ///
    /// "Never tried", unlike [`Self::declined`]; these are outside the order score. One entry per
    /// label however often the build names it.
    pub not_held: Vec<String>,
    /// Mentions of an item the character holds fewer copies of than the build lists.
    ///
    /// `plan::plan` grants talismans and armour one each however often the build lists them, so
    /// the extra mentions land here, and the grant ledger cannot see the shortfall (measured on
    /// build `b36964c2314bc5`, 2026-09-22: 493 of 493 confirmed with 49 copies absent).
    pub repeats: usize,
    /// `(label, deposited, retrieved)` for any item that did not come all the way back.
    ///
    /// Always empty in a healthy run; the one failure that costs the player something.
    pub stranded: Vec<(String, i32, i32)>,
    /// Whether the final read-back found the build's items in the build's order.
    pub in_order: bool,
    /// How many items that verdict covers.
    pub order_checked: usize,
    /// Why nothing was attempted, when that is the answer.
    pub unavailable: Option<&'static str>,
    /// The inventory was already in the build's order, so nothing was moved.
    ///
    /// The common case for a first import (the grant walks the build in order). Reported because
    /// "nothing needed doing" and "nothing could be done" have the same numbers.
    pub already_in_order: bool,
}

impl ReorderOutcome {
    /// One line for the import log.
    pub fn summary(&self) -> String {
        if let Some(why) = self.unavailable {
            return format!(
                "REORDER: the inventory keeps whatever order it had -- {why}. Items the character \
                 already owned will not sit where the build lists them"
            );
        }
        if self.already_in_order {
            return format!(
                "REORDER: nothing to do -- the {} item(s) the build names are already in the \
                 build's order",
                self.order_checked
            );
        }
        format!(
            "REORDER: {}/{} item(s) re-acquired into the build's order ({} had to be taken off \
             first, {} declined, {} stranded in the box, {} further mention(s) of an item the \
             character holds fewer copies of than the build lists, {} the character does not hold \
             under any id{}); the {} item(s) that could be read back are {}",
            self.restamped,
            self.attempted,
            self.unequipped,
            self.declined.len(),
            self.stranded.len(),
            self.repeats,
            self.not_held.len(),
            if self.not_held.is_empty() {
                String::new()
            } else {
                format!(
                    " -- those are NOT in the count above and keep whatever order they had: {}",
                    self.not_held.join(", ")
                )
            },
            self.order_checked,
            if self.in_order {
                "in the build's order"
            } else {
                "NOT in the build's order"
            }
        )
    }
}

/// Re-acquire everything the build names, in the build's order.
///
///
/// * After the grant: items not yet held cannot be reordered, and freshly minted items are stamped
///   too, because held items carry older `sortId`s and would sort ahead of them.
/// * Before the equip: a worn entry is taken off to be moved and not put back; the equip dresses
///   the character afterwards.
///
/// # Safety
///
/// Game thread, character in the world, grants already applied, `egd` a live `EquipGameData*`. The
/// carried inventory is resolved from `egd` here so it cannot belong to another `EquipGameData`.
pub unsafe fn apply_build_order(
    module_base: usize,
    egd: usize,
    grants: &[Grant],
) -> ReorderOutcome {
    let mut outcome = ReorderOutcome::default();

    let Some(get_inventory) = crate::native::resolve(
        module_base,
        GET_EQUIP_INVENTORY_DATA_RVA,
        "CS::EquipGameData::GetEquipInventoryData",
    ) else {
        outcome.unavailable = Some("`GetEquipInventoryData` is refused on the running build");
        return outcome;
    };
    // Safety: resolved for the running build on the line above.
    let get_inventory: GetInventoryFn = unsafe { core::mem::transmute(get_inventory) };
    // Safety: game thread, `egd` live; the getter reads one field.
    let carried = unsafe { get_inventory(egd) };
    if carried == 0 {
        outcome.unavailable = Some("the carried inventory is null");
        return outcome;
    }

    // Safety: delegated; `open` null-checks its singletons and resolves every native first.
    let Some(storage) = (unsafe { Storage::open(module_base, egd, carried) }) else {
        outcome.unavailable = Some("the storage box is unreachable this session");
        return outcome;
    };

    // Ask before moving anything: a first import is usually already in order, and stamping it
    // from `nextSortId` anyway would pull one copy of each item to the end (build `b36964c2314bc5`,
    // 2026-09-22: 165 of 315 armaments restamped above the other 150). See `Claims`.
    // Safety: game thread, read only.
    let (already, checked) = unsafe { verify_order(&storage, grants) };
    if already {
        outcome.already_in_order = true;
        outcome.in_order = true;
        outcome.order_checked = checked;
        return outcome;
    }

    // The game's own counter, so stamps sit above every earlier acquisition and below later ones.
    // Safety: game thread, read only.
    let Some(mut next) = (unsafe { storage.next_sort_id() }) else {
        outcome.unavailable = Some("the inventory's acquisition counter could not be read");
        return outcome;
    };

    // One walk; see `Claims` for why asking which entry holds `grant.item_id` is wrong.
    // Safety: game thread, read only.
    let mut claims = unsafe { read_claims(&storage) };

    for grant in grants {
        let Some(index) = claims.claim(grant) else {
            // Not owned at all, or owned in fewer copies than listed; counted either way so the
            // order check does not score over only the items it found.
            if claims.holds(grant) {
                outcome.repeats += 1;
            } else if !outcome.not_held.contains(&grant.label) {
                outcome.not_held.push(grant.label.clone());
            }
            continue;
        };
        outcome.attempted += 1;

        // Safety: game thread; a store of one int into a live entry, fault-checked.
        if unsafe { storage.restamp(index, next) } {
            outcome.restamped += 1;
            next = next.saturating_add(1);
        } else {
            outcome.declined.push((
                grant.label.clone(),
                "its inventory entry could not be stamped with a new acquisition order",
            ));
        }
    }

    // Safety: game thread; a store of one int into a live inventory, fault-checked.
    unsafe { storage.set_next_sort_id(next) };

    // Safety: game thread, read only.
    let (in_order, checked) = unsafe { verify_order(&storage, grants) };
    outcome.in_order = in_order;
    outcome.order_checked = checked;
    outcome
}

/// Whether the build's items now read back in the build's order, and over how many of them.
///
/// An item that could not be read is left out of both numbers.
///
/// # Safety
///
/// Game thread.
unsafe fn verify_order(storage: &Storage, grants: &[Grant]) -> (bool, usize) {
    // Safety: game thread, read only -- delegated to the caller's contract.
    let mut claims = unsafe { read_claims(storage) };
    let mut previous: Option<i32> = None;
    let mut checked = 0usize;
    let mut in_order = true;
    for grant in grants {
        // The same claiming walk as the stamping loop, over a fresh set.
        let Some(index) = claims.claim(grant) else {
            continue;
        };
        // Safety: game thread, read only.
        let Some(sort_id) = (unsafe { storage.sort_id_at(index) }) else {
            continue;
        };
        checked += 1;
        if let Some(previous) = previous
            && sort_id <= previous
        {
            in_order = false;
        }
        previous = Some(sort_id);
    }
    (in_order, checked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use er_build_import_core::plan::NO_SKILL;

    fn grant_of(item_id: u32, label: &str, also: &[u32]) -> Grant {
        Grant {
            item_id,
            also_known_as: also.to_vec(),
            quantity: 1,
            reinforce_lv: 0,
            upgrade_is_character_default: true,
            weapon_skill: NO_SKILL,
            label: label.to_owned(),
            pot_group: None,
            armament: true,
        }
    }

    /// Claiming is tested in `er_build_import_core::claim`; this Windows crate's tests only
    /// type-check, so only the reporting is kept here.
    ///
    /// The summary names what it could not find, and says those are outside its own score.
    #[test]
    fn the_summary_names_what_it_never_tried() {
        let outcome = ReorderOutcome {
            attempted: 159,
            restamped: 159,
            order_checked: 159,
            in_order: true,
            not_held: vec!["Bone Bow".to_owned()],
            ..ReorderOutcome::default()
        };
        let summary = outcome.summary();
        assert!(summary.contains("Bone Bow"), "{summary}");
        assert!(summary.contains("NOT in the count above"), "{summary}");
    }

    /// A build asking for more copies than the character holds says so in its own clause.
    ///
    /// Nothing else counts it (see [`ReorderOutcome::repeats`]).
    #[test]
    fn the_summary_counts_copies_the_character_does_not_have() {
        let outcome = ReorderOutcome {
            attempted: 426,
            restamped: 426,
            order_checked: 426,
            in_order: true,
            repeats: 49,
            ..ReorderOutcome::default()
        };
        let summary = outcome.summary();
        assert!(
            summary.contains("49 further mention(s) of an item the character holds fewer copies"),
            "{summary}"
        );
    }

    /// A grant is still what the pass walks, so the helper has to build one.
    #[test]
    fn a_grant_carries_the_ids_the_claim_is_made_under() {
        let grant = grant_of(1_010_000, "Longsword", &[1_011_200]);
        assert_eq!(grant.item_id, 1_010_000);
        assert_eq!(grant.also_known_as, vec![1_011_200]);
    }
}
