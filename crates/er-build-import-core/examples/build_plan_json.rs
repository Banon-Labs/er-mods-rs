//! The importer's planning half as a host command, for `scripts/er-build-to-save.py`.
//!
//! The in-game importer resolves a planner build into grants, equip positions, spells and a stat
//! block with this crate, then performs them through the game's natives. The offline save writer
//! performs them on a save file instead, and it must not plan differently: so it hands this command
//! the build document and a catalog it built from the installed game's files, and gets back the
//! same `plan`, `equip_plan`, `stats::normalise` and `sweep::plan_sweep` answers the runtime uses.
//!
//! ```text
//! cargo run -q -p er-build-import-core --example build_plan_json -- plan <build.json> <catalog.json>
//! cargo run -q -p er-build-import-core --example build_plan_json -- sweep <sweep-input.json>
//! ```
//!
//! The catalog is `{"entries": [{"kind", "name", "id", "max", "pot"}, ...]}`, inserted in order, so
//! the first entry for a name wins exactly as it does in the runtime's `MapCatalog`. Output is JSON
//! on stdout.

use std::collections::BTreeMap;
use std::process::ExitCode;

use er_build_import_core::catalog::{Entry, Kind, MapCatalog};
use er_build_import_core::equip::{Capacity, EquipRef, PositionKind, equip_plan};
use er_build_import_core::plan::{Grant, equipped_armament_skills, plan};
use er_build_import_core::sweep::{Allowance, Disposition, Held, plan_sweep};
use er_build_import_core::{class, model, stats};
use serde_json::{Value, json};

fn kind_of(label: &str) -> Option<Kind> {
    Some(match label {
        "Weapon" => Kind::Weapon,
        "Protector" => Kind::Protector,
        "Talisman" => Kind::Talisman,
        "Spell" => Kind::Spell,
        "Tool" => Kind::Tool,
        "AshOfWar" => Kind::AshOfWar,
        "Ammo" => Kind::Ammo,
        "GreatRune" => Kind::GreatRune,
        _ => return None,
    })
}

fn position_kind(kind: PositionKind) -> &'static str {
    match kind {
        PositionKind::Armament => "armament",
        PositionKind::Ammo => "ammo",
        PositionKind::Protector => "protector",
        PositionKind::Talisman => "talisman",
        PositionKind::Quickbar => "quickbar",
        PositionKind::Pouch => "pouch",
        PositionKind::GreatRune => "great_rune",
        PositionKind::Physick => "physick",
    }
}

fn load_catalog(text: &str) -> Result<MapCatalog, String> {
    let doc: Value = serde_json::from_str(text).map_err(|error| format!("catalog: {error}"))?;
    let entries = doc["entries"]
        .as_array()
        .ok_or("catalog: no `entries` array")?;
    let mut catalog = MapCatalog::new();
    for row in entries {
        let kind = row["kind"]
            .as_str()
            .and_then(kind_of)
            .ok_or_else(|| format!("catalog: bad kind in {row}"))?;
        let name = row["name"]
            .as_str()
            .ok_or("catalog: entry without a name")?;
        let id = row["id"].as_u64().ok_or("catalog: entry without an id")?;
        catalog.insert(
            kind,
            name,
            Entry {
                full_item_id: u32::try_from(id).map_err(|_| "catalog: id past u32")?,
                max_stored: row["max"].as_u64().and_then(|max| u32::try_from(max).ok()),
                somber: false,
                pot_group: row["pot"].as_u64().and_then(|pot| u8::try_from(pot).ok()),
            },
        );
    }
    Ok(catalog)
}

fn grant_json(grant: &Grant) -> Value {
    json!({
        "item_id": grant.item_id,
        "also_known_as": grant.also_known_as,
        "quantity": grant.quantity,
        "reinforce_lv": grant.reinforce_lv,
        "upgrade_is_character_default": grant.upgrade_is_character_default,
        "weapon_skill": grant.weapon_skill,
        "label": grant.label,
        "pot_group": grant.pot_group,
        "armament": grant.armament,
    })
}

fn ref_json(item: &EquipRef) -> Value {
    json!({
        "item_id": item.item_id,
        "param_id": item.param_id,
        "also_known_as": item.also_known_as,
        "name": item.name,
    })
}

fn run_plan(build_path: &str, catalog_path: &str) -> Result<Value, String> {
    let build_text =
        std::fs::read_to_string(build_path).map_err(|error| format!("{build_path}: {error}"))?;
    let catalog_text = std::fs::read_to_string(catalog_path)
        .map_err(|error| format!("{catalog_path}: {error}"))?;
    let mut doc = model::parse(&build_text).map_err(|error| format!("build: {error}"))?;
    let catalog = load_catalog(&catalog_text)?;

    let normalised = stats::normalise(&mut doc).map_err(|error| error.to_string())?;
    let planned = plan(&doc, &catalog);
    let equips = equip_plan(&doc, &catalog, Capacity::default());
    let wants = equipped_armament_skills(&doc, &catalog);

    let attributes: BTreeMap<&str, i64> = class::ATTRIBUTE_KEYS
        .iter()
        .map(|key| (*key, doc.stats.get(*key).copied().unwrap_or_default()))
        .collect();
    let archetype = doc
        .character_class
        .as_deref()
        .and_then(class::archetype_for_class);

    Ok(json!({
        "name": doc.name,
        "id": doc.id,
        "character_class": doc.character_class,
        "archetype": archetype,
        "two_handing": doc.two_handing,
        "level": normalised.level,
        "level_claimed": normalised.claimed,
        "attributes": attributes,
        "raised": normalised.raised.iter().map(|raised| json!({
            "key": raised.key, "was": raised.was, "now": raised.now,
        })).collect::<Vec<_>>(),
        "grants": planned.grants.iter().map(grant_json).collect::<Vec<_>>(),
        "unresolved": planned.unresolved.iter().map(|missing| json!({
            "kind": missing.kind.label(), "name": missing.name,
        })).collect::<Vec<_>>(),
        "equip_spells": planned.equip_spells,
        "positions": equips.positions().iter().map(|position| json!({
            "kind": position_kind(position.kind),
            "slot": position.slot,
            "index": position.index,
            "item": ref_json(&position.item),
        })).collect::<Vec<_>>(),
        "vacancies": equips.vacancies().iter().map(|vacancy| json!({
            "kind": position_kind(vacancy.kind),
            "slot": vacancy.slot,
            "index": vacancy.index,
        })).collect::<Vec<_>>(),
        "spells": equips.spells.iter().map(ref_json).collect::<Vec<_>>(),
        "rejected": equips.rejected.iter().map(|rejected| json!({
            "name": rejected.name, "reason": rejected.reason,
        })).collect::<Vec<_>>(),
        "contested": equips.contested.iter().map(|contest| json!({
            "position": contest.position, "winner": contest.winner, "losers": contest.losers,
        })).collect::<Vec<_>>(),
        "wants": wants.iter().map(|want| json!({
            "slot": want.slot, "weapon": want.weapon, "art": want.art,
            "weapon_skill": want.weapon_skill,
        })).collect::<Vec<_>>(),
    }))
}

/// `{"grants": [...as `plan` printed them...], "pinned": [handle...], "ammunition": [row...],
/// "entries": [{"handle", "item_id", "quantity"}...]}` -> one disposition per entry.
fn run_sweep(input_path: &str) -> Result<Value, String> {
    let text =
        std::fs::read_to_string(input_path).map_err(|error| format!("{input_path}: {error}"))?;
    let doc: Value = serde_json::from_str(&text).map_err(|error| format!("sweep: {error}"))?;
    let u32_of = |value: &Value| value.as_u64().and_then(|value| u32::try_from(value).ok());
    let grants: Vec<Grant> = doc["grants"]
        .as_array()
        .ok_or("sweep: no grants")?
        .iter()
        .map(|grant| Grant {
            item_id: u32_of(&grant["item_id"]).unwrap_or_default(),
            also_known_as: grant["also_known_as"]
                .as_array()
                .map(|ids| ids.iter().filter_map(u32_of).collect())
                .unwrap_or_default(),
            quantity: u32_of(&grant["quantity"]).unwrap_or(1),
            reinforce_lv: 0,
            upgrade_is_character_default: true,
            weapon_skill: u32_of(&grant["weapon_skill"]).unwrap_or(u32::MAX),
            label: grant["label"].as_str().unwrap_or_default().to_owned(),
            pot_group: None,
            armament: grant["armament"].as_bool().unwrap_or(false),
        })
        .collect();
    let pinned: Vec<u32> = doc["pinned"]
        .as_array()
        .map(|handles| handles.iter().filter_map(u32_of).collect())
        .unwrap_or_default();
    let ammunition: Vec<u32> = doc["ammunition"]
        .as_array()
        .map(|rows| rows.iter().filter_map(u32_of).collect())
        .unwrap_or_default();
    let entries: Vec<Held> = doc["entries"]
        .as_array()
        .ok_or("sweep: no entries")?
        .iter()
        .map(|entry| {
            Held::stack(
                u32_of(&entry["handle"]).unwrap_or_default(),
                u32_of(&entry["item_id"]).unwrap_or_default(),
                entry["quantity"]
                    .as_i64()
                    .and_then(|quantity| i32::try_from(quantity).ok())
                    .unwrap_or_default(),
            )
        })
        .collect();
    let allowance = Allowance::new(&grants, pinned).with_ammunition(ammunition);
    let swept = plan_sweep(&entries, &allowance);
    Ok(json!({
        "dispositions": swept.dispositions().iter().map(|disposition| match disposition {
            Disposition::Untouchable(_) => json!({"kind": "untouchable", "why": disposition.explain()}),
            Disposition::Kept(_) => json!({"kind": "kept", "why": disposition.explain()}),
            Disposition::Surplus { keep, shed } => json!({
                "kind": "surplus", "keep": keep, "shed": shed, "why": disposition.explain(),
            }),
        }).collect::<Vec<_>>(),
    }))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [command, build, catalog] if command == "plan" => run_plan(build, catalog),
        [command, input] if command == "sweep" => run_sweep(input),
        _ => Err(
            "usage: build_plan_json plan <build.json> <catalog.json> | sweep <input.json>"
                .to_owned(),
        ),
    };
    match result {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
