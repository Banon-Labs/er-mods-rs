//! The import's inventory invariant, over generated prior inventories rather than chosen ones.
//!
//! Each case generates a prior inventory and a target build, runs [`plan_sweep`], applies it and
//! checks the invariant, so shapes nobody chose are covered.
//!
//! # The invariant, in three parts
//!
//! * **Totality.** Every entry has exactly one disposition.
//! * **Exactness.** After the plan is applied, no identity is held in more items than the build
//!   asks for, and nothing outside the gear categories has been touched.
//! * **Maximality.** An entry is surplus only when no arrangement of the allowance covers it;
//!   otherwise evicting everything would pass. Checked against an independent max-flow oracle
//!   that shares no code with the sweep.

use std::collections::{BTreeMap, BTreeSet};

use er_build_import_core::plan::{Grant, NO_SKILL};
use er_build_import_core::sweep::{
    Allowance, Category, Disposition, EMPTY_PROTECTOR_ITEM_IDS, Held, Kept, Overflow, Route,
    UNARMED_ITEM_ID, Untouchable, apply, apply_routes, identity, is_engine_placeholder, plan_sweep,
    route_surplus, survivors,
};

/// How many generated pairs each family runs.
///
/// A one-in-a-thousand shape is found on nearly every run, in a fraction of a second. The seed is
/// fixed, so a failure reproduces by case number.
const CASES: u64 = 4000;

/// A deterministic `SplitMix64` generator, whose consecutive draws do not correlate.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..bound`.
    fn below(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            return 0;
        }
        (self.next() % u64::from(bound)) as u32
    }

    /// True one time in `odds`.
    fn one_in(&mut self, odds: u32) -> bool {
        self.below(odds) == 0
    }
}

/// The pool of items a generated case draws from.
///
/// Small and overlapping on purpose: repeated identities are the point.
struct Universe {
    /// Base `EquipParamWeapon` rows, category nibble zero.
    armaments: Vec<u32>,
    /// Category-tagged protector rows.
    protectors: Vec<u32>,
    /// Category-tagged accessory rows.
    accessories: Vec<u32>,
    /// Things the sweep must never touch: goods, gems, and a category nothing claims.
    outsiders: Vec<u32>,
}

impl Universe {
    fn new() -> Self {
        Self {
            armaments: (0..6).map(|n| 1_010_000 + n * 10_000).collect(),
            protectors: (0..5).map(|n| 0x1000_0000 + 10_000 + n * 100).collect(),
            accessories: (0..5).map(|n| 0x2000_0000 + 3_000 + n).collect(),
            outsiders: vec![
                0x4000_0084,
                0x4000_00C8,
                0x8000_2AF8,
                0x8000_2B5C,
                0x3000_0001,
            ],
        }
    }

    /// One gear id, at a random affinity and level when it is an armament.
    fn gear(&self, rng: &mut Rng) -> u32 {
        match rng.below(3) {
            0 => {
                let row = self.armaments[rng.below(self.armaments.len() as u32) as usize];
                // Affinity and level must be invisible to the allowance, so a `+25 Occult` copy
                // spends the plan's `+0` budget.
                let affinity = u32::from(rng.below(13) as u16) * 100;
                let level = rng.below(26);
                row + affinity + level
            }
            1 => self.protectors[rng.below(self.protectors.len() as u32) as usize],
            _ => self.accessories[rng.below(self.accessories.len() as u32) as usize],
        }
    }

    fn outsider(&self, rng: &mut Rng) -> u32 {
        self.outsiders[rng.below(self.outsiders.len() as u32) as usize]
    }
}

fn grant_of(item_id: u32, quantity: u32, also: Vec<u32>) -> Grant {
    Grant {
        item_id,
        also_known_as: also,
        quantity,
        reinforce_lv: 0,
        upgrade_is_character_default: true,
        weapon_skill: NO_SKILL,
        label: format!("grant 0x{item_id:08X}"),
        pot_group: None,
        armament: Category::of(item_id) == Category::Armament,
    }
}

/// A generated target build.
fn grants(rng: &mut Rng, universe: &Universe, singletons_only: bool) -> Vec<Grant> {
    let count = rng.below(9);
    (0..count)
        .map(|_| {
            let item = universe.gear(rng);
            // Alternates: a name resolving to several rows draws on one allowance.
            let also = if rng.one_in(3) {
                vec![universe.gear(rng)]
            } else {
                Vec::new()
            };
            let quantity = if singletons_only {
                1
            } else {
                1 + rng.below(60)
            };
            grant_of(item, quantity, also)
        })
        .collect()
}

/// A generated prior inventory: what the character was carrying before the import.
fn inventory(rng: &mut Rng, universe: &Universe, singletons_only: bool) -> Vec<Held> {
    let count = rng.below(34);
    let mut handle = 1000u32;
    (0..count)
        .map(|_| {
            handle += 1;
            let quantity = if singletons_only {
                1
            } else {
                match rng.below(12) {
                    // A freed entry.
                    0 => 0,
                    1 => 1 + rng.below(99) as i32,
                    _ => 1,
                }
            };
            let item_id = match rng.below(10) {
                // The player's own belongings.
                0 | 1 => universe.outsider(rng),
                // What the vacate pass leaves in a cleared hand or armour slot.
                2 if rng.one_in(2) => UNARMED_ITEM_ID,
                2 => EMPTY_PROTECTOR_ITEM_IDS[rng.below(4) as usize],
                _ => universe.gear(rng),
            };
            Held {
                handle,
                item_id,
                quantity,
            }
        })
        .collect()
}

/// The handles this import would have minted or adopted: copies of what the build names, added to
/// the inventory as the grant pass adds them.
fn mint(rng: &mut Rng, grants: &[Grant], entries: &mut Vec<Held>) -> Vec<u32> {
    let mut pinned = Vec::new();
    let mut handle = 90_000u32;
    for grant in grants {
        if !grant.armament || rng.one_in(3) {
            continue;
        }
        handle += 1;
        // At a level the plan does not name: the plan writes `+0`, the mint does not.
        entries.push(Held::one(handle, grant.item_id + rng.below(26)));
        pinned.push(handle);
    }
    pinned
}

/// Every part of the invariant that does not need an independent oracle.
fn check_invariant(case: u64, entries: &[Held], allowance: &Allowance) {
    let plan = plan_sweep(entries, allowance);

    // Totality. Every entry is answered, and the answers add up to the entries.
    assert_eq!(
        plan.dispositions().len(),
        entries.len(),
        "case {case}: an entry left the classification without a disposition"
    );
    assert_eq!(
        plan.counts().total(),
        entries.len(),
        "case {case}: the counts do not add up to the entries they were taken over"
    );

    for (index, entry) in entries.iter().enumerate() {
        let disposition = plan.disposition(index).expect("every entry is classified");
        let untouchable = !Category::of(entry.item_id).is_gear()
            || is_engine_placeholder(entry.item_id)
            || entry.quantity <= 0;
        if untouchable {
            assert!(
                matches!(disposition, Disposition::Untouchable(_)),
                "case {case}: entry {index} (0x{:08X} x{}) is not the sweep's business and was \
                 classified {disposition:?}",
                entry.item_id,
                entry.quantity
            );
        } else {
            assert!(
                !matches!(disposition, Disposition::Untouchable(_)),
                "case {case}: entry {index} (0x{:08X}) is gear and was excused as {disposition:?}",
                entry.item_id
            );
        }
        if allowance.is_pinned(entry.handle) && !untouchable {
            assert_eq!(
                disposition,
                Disposition::Kept(Kept::Pinned),
                "case {case}: entry {index} is an instance this import made and did not survive"
            );
        }
    }

    // Exactness, checked as a fixpoint. If the sweep did its job, running it again finds nothing.
    let after = apply(entries, &plan);
    let left_behind = survivors(&after, allowance);
    assert!(
        left_behind.is_empty(),
        "case {case}: {} entr(ies) survive a sweep that claimed to have finished: {:?}",
        left_behind.len(),
        left_behind
            .iter()
            .map(|index| format!(
                "0x{:08X} x{}",
                after[*index].item_id, after[*index].quantity
            ))
            .collect::<Vec<_>>()
    );

    // Applying it a second time changes nothing, which is the same statement from the other side.
    let twice = apply(&after, &plan_sweep(&after, allowance));
    assert_eq!(
        twice, after,
        "case {case}: a second sweep moved something the first left alone"
    );

    // Nothing outside the gear categories, and no engine placeholder, was touched.
    let untouched_before: Vec<Held> = entries
        .iter()
        .copied()
        .filter(|entry| {
            !Category::of(entry.item_id).is_gear() || is_engine_placeholder(entry.item_id)
        })
        .collect();
    let untouched_after: Vec<Held> = after
        .iter()
        .copied()
        .filter(|entry| {
            !Category::of(entry.item_id).is_gear() || is_engine_placeholder(entry.item_id)
        })
        .collect();
    assert_eq!(
        untouched_before, untouched_after,
        "case {case}: the sweep moved something that is not gear"
    );

    // Every instance the import produced is still there.
    for entry in entries {
        if allowance.is_pinned(entry.handle) && entry.quantity > 0 {
            assert!(
                after
                    .iter()
                    .any(|held| held.handle == entry.handle && held.quantity >= entry.quantity),
                "case {case}: the sweep evicted an instance this import had just made"
            );
        }
    }
}

/// Family one: the whole shape, pinned instances included.
#[test]
fn the_invariant_holds_for_any_prior_inventory_and_any_build() {
    let universe = Universe::new();
    for case in 0..CASES {
        let mut rng = Rng::new(case);
        let grants = grants(&mut rng, &universe, false);
        let mut entries = inventory(&mut rng, &universe, false);
        let pinned = mint(&mut rng, &grants, &mut entries);
        let allowance = Allowance::new(&grants, pinned);
        check_invariant(case, &entries, &allowance);
    }
}

/// Family two: singletons only, where the assignment can be judged exactly.
///
///
/// One item per entry and budgets counted in items, so the sweep must keep exactly the max flow.
#[test]
fn the_sweep_keeps_as_much_as_any_arrangement_of_the_allowance_could() {
    let universe = Universe::new();
    for case in 0..CASES {
        let mut rng = Rng::new(case ^ 0x5EED);
        let grants = grants(&mut rng, &universe, true);
        let entries = inventory(&mut rng, &universe, true);
        let allowance = Allowance::new(&grants, []);
        check_invariant(case, &entries, &allowance);

        let plan = plan_sweep(&entries, &allowance);
        let kept: i32 = entries
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                matches!(
                    plan.disposition(*index),
                    Some(Disposition::Kept(Kept::WithinAllowance))
                )
            })
            .map(|(_, entry)| entry.quantity)
            .sum();
        let most = max_keepable(&entries, &grants);
        assert_eq!(
            kept, most,
            "case {case}: the sweep kept {kept} of the {most} items the allowance could have \
             covered, so it evicted something a different assignment would have spared"
        );
    }
}

/// Family three: the pathological shapes on purpose.
///
///
/// Every grant accepts the same two rows, so a first fit has the most room to pick wrong.
#[test]
fn the_invariant_holds_when_every_grant_accepts_every_entry() {
    let left = 0x2000_0BB8;
    let right = 0x2000_0BB9;
    for case in 0..CASES {
        let mut rng = Rng::new(case ^ 0xC0FFEE);
        let grants: Vec<Grant> = (0..rng.below(6))
            .map(|n| {
                let (item, also) = if n % 2 == 0 {
                    (left, vec![right])
                } else {
                    (right, vec![left])
                };
                grant_of(item, 1 + rng.below(3), also)
            })
            .collect();
        let entries: Vec<Held> = (0..rng.below(12))
            .map(|n| Held::one(2000 + n, if rng.one_in(2) { left } else { right }))
            .collect();
        let allowance = Allowance::new(&grants, []);
        check_invariant(case, &entries, &allowance);

        let plan = plan_sweep(&entries, &allowance);
        let kept = plan.counts().within_allowance as i32;
        let most = max_keepable(&entries, &grants);
        assert_eq!(
            kept, most,
            "case {case}: {kept} kept where {most} were coverable, with every grant accepting \
             every entry"
        );
    }
}

/// Family four: a re-import of the build that is already on the character.
///
///
/// Nothing should move: the character already holds exactly what the build names.
#[test]
fn re_importing_a_build_the_character_already_holds_moves_nothing() {
    let universe = Universe::new();
    for case in 0..CASES {
        let mut rng = Rng::new(case ^ 0xBEEF);
        let grants = grants(&mut rng, &universe, true);
        let mut handle = 500u32;
        let entries: Vec<Held> = grants
            .iter()
            .map(|grant| {
                handle += 1;
                // At the level the character holds it, which the plan writes as `+0`.
                let level = if grant.armament { rng.below(26) } else { 0 };
                Held::one(handle, grant.item_id + level)
            })
            .collect();
        let allowance = Allowance::new(&grants, []);
        check_invariant(case, &entries, &allowance);

        let plan = plan_sweep(&entries, &allowance);
        assert_eq!(
            plan.counts().surplus,
            0,
            "case {case}: a re-import evicted {} of the {} things the build names",
            plan.counts().surplus,
            grants.len()
        );
    }
}

/// The five ids the engine writes to mean "empty" are never gear to move, whatever the build says
/// and whatever else is in the inventory.
#[test]
fn an_empty_position_is_never_evicted_however_the_build_is_shaped() {
    let universe = Universe::new();
    for case in 0..600 {
        let mut rng = Rng::new(case ^ 0xE47);
        let grants = grants(&mut rng, &universe, false);
        let mut entries = inventory(&mut rng, &universe, false);
        entries.push(Held::one(1, UNARMED_ITEM_ID));
        for (n, id) in EMPTY_PROTECTOR_ITEM_IDS.iter().enumerate() {
            entries.push(Held::one(2 + n as u32, *id));
        }
        let allowance = Allowance::new(&grants, []);
        let plan = plan_sweep(&entries, &allowance);
        for (index, entry) in entries.iter().enumerate() {
            if is_engine_placeholder(entry.item_id) {
                assert_eq!(
                    plan.disposition(index),
                    Some(Disposition::Untouchable(Untouchable::EnginePlaceholder)),
                    "case {case}: the engine's own empty-slot row was treated as an item"
                );
            }
        }
    }
}

/// After the sweep, no identity is held in more items than the build asks for.
///
///
/// Checked directly rather than through the fixpoint, so a failure names the item.
#[test]
fn no_identity_outlives_its_allowance() {
    let universe = Universe::new();
    for case in 0..CASES {
        let mut rng = Rng::new(case ^ 0xA11);
        let grants = grants(&mut rng, &universe, true);
        let entries = inventory(&mut rng, &universe, true);
        let allowance = Allowance::new(&grants, []);
        let after = apply(&entries, &plan_sweep(&entries, &allowance));

        // The most any identity can be entitled to: every budget that admits it, spent on it.
        let mut ceiling: BTreeMap<u32, i64> = BTreeMap::new();
        for grant in &grants {
            for id in std::iter::once(grant.item_id).chain(grant.also_known_as.iter().copied()) {
                *ceiling.entry(identity(id)).or_default() += i64::from(grant.quantity);
            }
        }
        for entry in &after {
            if !Category::of(entry.item_id).is_gear() || is_engine_placeholder(entry.item_id) {
                continue;
            }
            let held: i64 = after
                .iter()
                .filter(|other| {
                    Category::of(other.item_id).is_gear()
                        && !is_engine_placeholder(other.item_id)
                        && other.identity() == entry.identity()
                })
                .map(|other| i64::from(other.quantity.max(0)))
                .sum();
            let allowed = ceiling.get(&entry.identity()).copied().unwrap_or(0);
            assert!(
                held <= allowed,
                "case {case}: the character still holds {held} of identity {} and the build asks \
                 for at most {allowed}",
                entry.identity()
            );
        }
    }
}

/// Family five: the storage box is full.
///
/// Swept against a box with zero to a handful of free entries, asserting on what the routes
/// achieved. With an overflow route nothing is left; with none, every surplus entry stays visible.
#[test]
fn a_full_storage_box_leaves_nothing_behind_when_the_overflow_has_somewhere_to_go() {
    let universe = Universe::new();
    for case in 0..CASES {
        let mut rng = Rng::new(case ^ 0xB0);
        let grants = grants(&mut rng, &universe, false);
        let mut entries = inventory(&mut rng, &universe, false);
        let pinned = mint(&mut rng, &grants, &mut entries);
        let allowance = Allowance::new(&grants, pinned);
        let plan = plan_sweep(&entries, &allowance);
        // Zero most of the time: a box at capacity is the case under test.
        let free = match rng.below(4) {
            0 => rng.below(6) as i32,
            _ => 0,
        };

        for overflow in [Overflow::Ground, Overflow::Destroy] {
            let routes = route_surplus(&entries, &plan, free, overflow);
            // Every surplus entry has a route, and no route is `Stuck`.
            for (index, route) in routes.iter().enumerate() {
                let surplus = plan.disposition(index).expect("classified").is_surplus();
                assert_eq!(
                    route.is_some(),
                    surplus,
                    "case {case}: entry {index} has a route it should not, or lacks one it should"
                );
                if let Some(route) = route {
                    assert!(
                        route.leaves(),
                        "case {case}: {overflow:?} left entry {index} with nowhere to go"
                    );
                }
            }
            // Nothing the build keeps was routed anywhere.
            for (index, route) in routes.iter().enumerate() {
                if matches!(plan.disposition(index), Some(Disposition::Kept(_))) {
                    assert!(route.is_none(), "case {case}: a kept entry was routed away");
                }
            }
            // The box is never asked to take more than it said it would.
            let to_box = routes
                .iter()
                .flatten()
                .filter(|route| **route == Route::StorageBox)
                .count();
            assert!(
                i32::try_from(to_box).unwrap_or(i32::MAX) <= free,
                "case {case}: {to_box} entr(ies) sent to a box with {free} free"
            );
            // And the invariant, on the outcome rather than the intention.
            let after = apply_routes(&entries, &plan, &routes);
            let left = survivors(&after, &allowance);
            assert!(
                left.is_empty(),
                "case {case}: {overflow:?} with {free} free box entr(ies) left {} behind",
                left.len()
            );
        }

        // With nowhere to put it, everything surplus stays and stays visible (2026-09-11's state).
        let stuck = route_surplus(&entries, &plan, free, Overflow::Keep);
        let after = apply_routes(&entries, &plan, &stuck);
        let expected = stuck
            .iter()
            .flatten()
            .filter(|route| **route == Route::Stuck)
            .count();
        assert_eq!(
            survivors(&after, &allowance).len(),
            expected,
            "case {case}: every entry with no route has to show up as a survivor"
        );
    }
}

/// The most items any assignment of these entries to these grants could keep.
///
///
/// An independent oracle: max flow from a source through one node per entry into the budgets that
/// admit it, to a sink with each budget's item count as capacity. Ford-Fulkerson, kept simple.
fn max_keepable(entries: &[Held], grants: &[Grant]) -> i32 {
    // Only entries the pass would consider at all.
    let candidates: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            Category::of(entry.item_id).is_gear()
                && !is_engine_placeholder(entry.item_id)
                && entry.quantity > 0
        })
        .map(|(index, _)| index)
        .collect();

    // Node numbering: 0 = source, 1..=candidates = entries, then budgets, then the sink.
    let entry_base = 1;
    let budget_base = entry_base + candidates.len();
    let sink = budget_base + grants.len();
    let nodes = sink + 1;
    let mut capacity = vec![vec![0i32; nodes]; nodes];

    for (position, index) in candidates.iter().enumerate() {
        capacity[0][entry_base + position] = entries[*index].quantity;
        for (budget, grant) in grants.iter().enumerate() {
            let admits = std::iter::once(grant.item_id)
                .chain(grant.also_known_as.iter().copied())
                .any(|id| identity(id) == entries[*index].identity());
            if admits {
                capacity[entry_base + position][budget_base + budget] = entries[*index].quantity;
            }
        }
    }
    for (budget, grant) in grants.iter().enumerate() {
        capacity[budget_base + budget][sink] = i32::try_from(grant.quantity).unwrap_or(i32::MAX);
    }

    let mut flow = 0;
    loop {
        // One breadth-first search per augmenting path (Edmonds-Karp).
        let mut seen = BTreeSet::new();
        let mut from = vec![usize::MAX; nodes];
        let mut queue = std::collections::VecDeque::from([0usize]);
        seen.insert(0usize);
        while let Some(node) = queue.pop_front() {
            for next in 0..nodes {
                if capacity[node][next] > 0 && seen.insert(next) {
                    from[next] = node;
                    queue.push_back(next);
                }
            }
        }
        if !seen.contains(&sink) {
            return flow;
        }
        let mut bottleneck = i32::MAX;
        let mut node = sink;
        while node != 0 {
            bottleneck = bottleneck.min(capacity[from[node]][node]);
            node = from[node];
        }
        let mut node = sink;
        while node != 0 {
            capacity[from[node]][node] -= bottleneck;
            capacity[node][from[node]] += bottleneck;
            node = from[node];
        }
        flow += bottleneck;
    }
}
