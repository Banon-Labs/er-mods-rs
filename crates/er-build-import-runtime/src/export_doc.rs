//! Turning a [`CharacterRead`] into the planner document the share link carries.
//!
//! The only place that knows both [`crate::read_character`] (`ChrAsmSlot`s, param ids) and
//! `er-build-export` (planner JSON).
//!
//! Every armament, armour piece and talisman carries `equipIndex` and `equipSet` together, as the
//! planner writes them. Spells carry `order` only: list position is the memorisation order.
//!
//! | category | where it goes | how the position is spelled |
//! |---|---|---|
//! | armaments, armour, talismans | `inventory` / `protectors.<part>` / `talismans` | `equipIndex` **and** `equipSet` |
//! | spells | `spells.slots` | `order` alone; there is no equip position |
//! | quickbar and pouch | `items.tools.slots` -- One list for both | `equipIndex`, `0..10` quickbar and `10..16` pouch, and **no** `equipSet` |
//! | ammunition | `items.ammo` | not a list at all: the key is the position and the value is a bare name |

use er_build_export::BuildExportDoc;
use er_build_export::model::{CRYSTAL_TEAR_SLOTS, Slot, SlotList, Stats};
use er_build_import_core::equip::{POUCH_SLOTS, PROTECTOR_PARTS, QUICKBAR_SLOTS};
use er_build_import_core::model::AMMO_POSITION_KEYS;
use er_build_import_core::plan::{MAX_SOMBER_LEVEL, regular_level_for_somber};
use er_build_import_core::sliders::{self, BodyType, SlidersDoc};

use crate::read_character::{CharacterRead, ReadSlot};

/// The equip index the planner writes for armour.
///
/// One, not zero: the planner writes `setSlotEquipIndex('protectors', slot, 1)` (the part comes
/// from which list it sits in), and its build-code exporter tests `equipIndex === 1` exactly.
const PROTECTOR_EQUIP_INDEX: u32 = 1;

/// One item, as a planner slot: name, position in its list, and everything the read knew about it.
///
/// The equip index is the read's answer, not the list position; conflating them would put a
/// backup weapon in the main hand.
fn planner_slot(item: &ReadSlot, order: usize) -> Slot {
    let mut slot = Slot::carried(&item.name, order as i64);
    if let Some(index) = item.equip_index {
        slot = slot.equipped_at(index);
    }
    if let Some(infusion) = item.infusion.as_deref() {
        slot = slot.with_infusion(infusion);
    }
    if let Some(art) = item.weapon_art.as_deref() {
        slot = slot.with_weapon_art(art);
    }
    // Every armament states its own level, read off the instance's id; `weaponUpgrade` alone would
    // show a backup weapon at the main weapon's level.
    if let Some(upgrade) = item.upgrade {
        slot = slot.with_upgrade(upgrade);
    }
    slot
}

/// The planner's stat keys, in the order [`CharacterRead::stats`] produces them.
const STAT_LEVEL: &str = "rl";
const STAT_VIGOR: &str = "vig";
const STAT_MIND: &str = "mnd";
/// The planner calls endurance `vit`; reading it as Vitality gives a plausible wrong build.
const STAT_ENDURANCE: &str = "vit";
const STAT_STRENGTH: &str = "str";
const STAT_DEXTERITY: &str = "dex";
const STAT_INTELLIGENCE: &str = "int";
const STAT_FAITH: &str = "fth";
const STAT_ARCANE: &str = "arc";

/// Build the document.
pub fn document_from(read: &CharacterRead) -> BuildExportDoc {
    let stat = |key: &str| {
        read.stats
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| *value)
            .unwrap_or_default()
    };

    let mut doc = BuildExportDoc {
        name: read.name.clone(),
        character_class: read.character_class.clone(),
        two_handing: read.two_handing,
        stats: Stats {
            rune_level: stat(STAT_LEVEL),
            vigor: stat(STAT_VIGOR),
            mind: stat(STAT_MIND),
            endurance: stat(STAT_ENDURANCE),
            strength: stat(STAT_STRENGTH),
            dexterity: stat(STAT_DEXTERITY),
            intelligence: stat(STAT_INTELLIGENCE),
            faith: stat(STAT_FAITH),
            arcane: stat(STAT_ARCANE),
        },
        ..BuildExportDoc::default()
    };

    // `weaponUpgrade` is measured off the exported armaments, not taken from
    // `PlayerGameData::matching_weapon_level` (which read 25 on a character with nothing above
    // +17). On the regular-stone scale, somber levels mapped up: the planner renders a slot at
    // `min(slot.upgrade, lr[weaponUpgrade])`, so a lower number would clamp slots. The character's
    // field is the fallback when there are no armaments.
    let measured = read
        .armaments
        .iter()
        .filter_map(|item| {
            let level = item.upgrade?;
            Some(match item.max_upgrade {
                Some(MAX_SOMBER_LEVEL) => regular_level_for_somber(level),
                _ => level,
            })
        })
        .max();
    if let Some(upgrade) = measured.or(read.weapon_upgrade) {
        doc.weapon_upgrade = upgrade;
    }

    doc.inventory.slots = read
        .armaments
        .iter()
        .enumerate()
        .map(|(order, item)| planner_slot(item, order))
        .collect();

    doc.talismans.slots = read
        .talismans
        .iter()
        .enumerate()
        .map(|(order, item)| planner_slot(item, order))
        .collect();

    // Armour, one list per body part (the list says which part), everything held with the worn
    // piece marked.
    for part in PROTECTOR_PARTS {
        let slots: Vec<Slot> = read
            .protectors
            .iter()
            .filter(|(held_part, _)| *held_part == part)
            .enumerate()
            .map(|(order, (_, item))| {
                let mut slot = planner_slot(item, order);
                if item.equip_index.is_some() {
                    slot = slot.equipped_at(PROTECTOR_EQUIP_INDEX);
                }
                slot
            })
            .collect();
        let list = SlotList {
            slots,
            ..SlotList::default()
        };
        match part {
            "head" => doc.protectors.head = list,
            "body" => doc.protectors.body = list,
            "arms" => doc.protectors.arms = list,
            "legs" => doc.protectors.legs = list,
            // Unreachable for the fixed four-element table; dropping avoids a panic.
            _ => {}
        }
    }

    // Spells carry order only; the position is the memorisation slot.
    doc.spells.slots = read
        .spells
        .iter()
        .enumerate()
        .map(|(order, item)| Slot::carried(&item.name, order as i64))
        .collect();

    // Ammunition is keyed by equip position, keys and order from the shared table (the engine runs
    // `Arrow1, Bolt1, Arrow2, Bolt2`; the planner groups kinds). `set` refuses an unknown key, and
    // the refusal is reported since nothing on this side reads it back.
    for (key, name) in AMMO_POSITION_KEYS.iter().zip(read.ammo.iter()) {
        let Some(name) = name else { continue };
        if !doc.items.ammo.set(key, name) {
            crate::log_line(&format!(
                "[build-export] {name:?} was read into ammunition position {key:?}, which is not \
                 one of the planner's four -- DROPPED rather than written under a key it does \
                 not read"
            ));
        }
    }

    // The quickbar and the pouch are one planner list, `items.tools.slots`, folded into a 16-long
    // array by `equipIndex` and sliced at 10, so pouch positions are quickbar positions plus
    // `QUICKBAR_SLOTS`. `order` is a running index over what is written: the planner's `getAt`
    // finds rows by `order`, so values must be distinct.
    let quickbar = read.quickbar.iter().take(QUICKBAR_SLOTS).enumerate();
    let pouch = read
        .pouch
        .iter()
        .take(POUCH_SLOTS)
        .enumerate()
        .map(|(index, name)| (index + QUICKBAR_SLOTS, name));
    let mut tools = Vec::new();
    for (position, name) in quickbar.chain(pouch) {
        let Some(name) = name else { continue };
        let order = tools.len() as i64;
        // `equipped_without_set`, not `equipped_at`: a tool row carries no `equipSet`.
        tools.push(Slot::carried(name, order).equipped_without_set(position as u32));
    }
    doc.items.tools = SlotList::new(tools);

    // Physick: always two entries, `null` for an empty half, the shape `makeDefault` has.
    doc.items.crystal_tears = (0..CRYSTAL_TEAR_SLOTS)
        .map(|index| read.crystal_tears.get(index).cloned().flatten())
        .collect();
    doc.items.flasks.crimson = read.flask_crimson;
    doc.items.flasks.cerulean = read.flask_cerulean;
    doc.items.flasks.total = read.flask_crimson + read.flask_cerulean;

    doc.great_rune = read.great_rune.clone();
    // The appearance, decoded into the planner's slider object. A malformed buffer writes no key,
    // as `read_face_data` returns `None`: no appearance beats a wrong one.
    doc.sliders = read
        .face_data
        .as_deref()
        .and_then(|buffer| sliders::decode_face_buffer(buffer).ok())
        .map(|set| SlidersDoc::new(body_type_for(read.gender), set));
    doc
}

/// `PlayerGameData::gender` as the planner's two bodies.
///
/// `INFERRED`: the direction is not measured. The field holds 0 or 1 (this repo's save readers and
/// `scripts/save-slot-oracle.py` gate on `gender <= 1`) and the planner has two bodies.
/// [`GENDER_BODY_B`] is 1 on two outside conventions that agree: the character creator's "Type A"
/// is the masculine body, and `EquipParamProtector::equipModelGender` uses 0 male, 1 female. Being
/// wrong only renders the website preview on the other body; the planner's AOB importer does not
/// read it. One live export of a known body settles it.
fn body_type_for(gender: u8) -> BodyType {
    if gender == GENDER_BODY_B {
        BodyType::B
    } else {
        BodyType::A
    }
}

/// The `PlayerGameData::gender` value taken to be the planner's body B (`INFERRED`; see
/// [`body_type_for`]).
const GENDER_BODY_B: u8 = 1;
