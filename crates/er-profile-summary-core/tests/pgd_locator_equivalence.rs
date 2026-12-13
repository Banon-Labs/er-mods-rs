//! `SerializedSaveSlot::player_game_data` used to carry its own copy of the `PlayerGameData`
//! locator; it now calls `er_save_loader::bnd4::slot_player_game_data_offset`. This test keeps the
//! removed copy, unchanged apart from being written as free functions over `(body, offset)`, and
//! asserts the two give the same offset on synthetic bodies and on every slot of the local save
//! corpus.
//!
//! It is a host test of the delegate rather than of `SerializedSaveSlot` itself because
//! `serialized_slot` is `cfg(windows)`; after the change `player_game_data` is exactly
//! `slot_player_game_data_offset(body).map(..)`, so the offset is the whole of its behaviour.
//!
//! No game bytes are versioned here (AGENTS.md): the corpus is read from `ER_SAVE_CORPUS_ROOT`
//! (default: the repo's `save-files/`, the same root `er-save-loader`'s corpus tests use), and the
//! corpus test skips when it holds no containers.

use er_save_loader::bnd4::{SAVE_SLOT_COUNT, slot_body, slot_player_game_data_offset};

// The removed copy's constants, as `serialized_slot.rs` declared them.
const SAVE_FACE_MAGIC: &[u8; 4] = b"FACE";
const SAVE_PGD_SCAN_LEADING_FACE_COUNT: usize = 4;
const SAVE_PGD_FACE_DELTA_WINDOW_LOW: usize = 0xa000;
const SAVE_PGD_FACE_DELTA_WINDOW_HIGH: usize = 0xa600;
const SAVE_PLAYER_GAME_DATA_MIN_SIZE: usize = 0x1b0;
const SAVE_PGD_HEALTH_OFFSET: usize = 0x08;
const SAVE_PGD_MAX_HEALTH_OFFSET: usize = 0x0c;
const SAVE_PGD_BASE_MAX_HEALTH_OFFSET: usize = 0x10;
const SAVE_PGD_STAT_BASE_OFFSET: usize = 0x34;
const SAVE_PGD_STAT_COUNT: usize = 8;
const SAVE_PGD_LEVEL_OFFSET: usize = 0x60;
const SAVE_PGD_CHARACTER_NAME_OFFSET: usize = 0x94;
const SAVE_PGD_CHARACTER_NAME_UNITS: usize = 0x10;
const SAVE_PGD_CHARACTER_NAME_BYTES: usize = SAVE_PGD_CHARACTER_NAME_UNITS * 2;
const SAVE_PGD_GENDER_OFFSET: usize = 0xb6;
const SAVE_PGD_MAX_CRIMSON_FLASK_OFFSET: usize = 0xf9;
const SAVE_PGD_MAX_CERULEAN_FLASK_OFFSET: usize = 0xfa;

/// The removed locator: `SerializedSaveSlot::player_game_data` and the private
/// `SerializedPlayerGameData` helpers it called, as they stood before the delegation.
mod old {
    use super::*;

    fn field(body: &[u8], pgd: usize, offset: usize, len: usize) -> Option<&[u8]> {
        body.get(pgd + offset..pgd + offset + len)
    }

    fn read_u32(body: &[u8], pgd: usize, offset: usize) -> Option<u32> {
        field(body, pgd, offset, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u8(body: &[u8], pgd: usize, offset: usize) -> Option<u8> {
        field(body, pgd, offset, 1).map(|b| b[0])
    }

    fn name_units(body: &[u8], pgd: usize) -> Option<Vec<u16>> {
        let bytes = field(
            body,
            pgd,
            SAVE_PGD_CHARACTER_NAME_OFFSET,
            SAVE_PGD_CHARACTER_NAME_BYTES,
        )?;
        Some(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|u| u16::from_le_bytes([u[0], u[1]]))
                .take_while(|u| *u != 0)
                .collect(),
        )
    }

    fn has_real_name(body: &[u8], pgd: usize) -> bool {
        name_units(body, pgd).is_some_and(|units| {
            !units.is_empty()
                && units.iter().any(|u| *u != b'_' as u16)
                && String::from_utf16(&units)
                    .ok()
                    .is_some_and(|s| s.chars().all(|c| !c.is_control()))
        })
    }

    fn stats(body: &[u8], pgd: usize) -> Option<[u32; SAVE_PGD_STAT_COUNT]> {
        let mut stats = [0u32; SAVE_PGD_STAT_COUNT];
        for (index, stat) in stats.iter_mut().enumerate() {
            *stat = read_u32(body, pgd, SAVE_PGD_STAT_BASE_OFFSET + index * 4)?;
        }
        Some(stats)
    }

    fn is_plausible_core(body: &[u8], pgd: usize) -> bool {
        if pgd + SAVE_PLAYER_GAME_DATA_MIN_SIZE > body.len() || !has_real_name(body, pgd) {
            return false;
        }
        let Some(level) = read_u32(body, pgd, SAVE_PGD_LEVEL_OFFSET) else {
            return false;
        };
        let Some(health) = read_u32(body, pgd, SAVE_PGD_HEALTH_OFFSET) else {
            return false;
        };
        let Some(max_health) = read_u32(body, pgd, SAVE_PGD_MAX_HEALTH_OFFSET) else {
            return false;
        };
        let Some(base_max_health) = read_u32(body, pgd, SAVE_PGD_BASE_MAX_HEALTH_OFFSET) else {
            return false;
        };
        let Some(gender) = read_u8(body, pgd, SAVE_PGD_GENDER_OFFSET) else {
            return false;
        };
        let Some(max_crimson) = read_u8(body, pgd, SAVE_PGD_MAX_CRIMSON_FLASK_OFFSET) else {
            return false;
        };
        let Some(max_cerulean) = read_u8(body, pgd, SAVE_PGD_MAX_CERULEAN_FLASK_OFFSET) else {
            return false;
        };
        let Some(stats) = stats(body, pgd) else {
            return false;
        };
        (1..=713).contains(&level)
            && (1..=100_000).contains(&health)
            && (1..=100_000).contains(&max_health)
            && (1..=100_000).contains(&base_max_health)
            && health <= max_health
            && base_max_health <= max_health
            && gender <= 1
            && max_crimson <= 14
            && max_cerulean <= 14
            && stats.iter().all(|stat| (1..=99).contains(stat))
    }

    fn score(body: &[u8], pgd: usize) -> usize {
        name_units(body, pgd).map_or(0, |units| units.len())
            + stats(body, pgd).map_or(0, |stats| stats.iter().filter(|stat| **stat > 0).count())
            + usize::from(read_u32(body, pgd, SAVE_PGD_LEVEL_OFFSET).unwrap_or(0) > 0)
    }

    fn face_magic_offsets(body: &[u8]) -> impl Iterator<Item = usize> + '_ {
        body.windows(SAVE_FACE_MAGIC.len())
            .enumerate()
            .filter_map(|(offset, window)| (window == SAVE_FACE_MAGIC).then_some(offset))
            .take(SAVE_PGD_SCAN_LEADING_FACE_COUNT)
    }

    pub fn player_game_data(body: &[u8]) -> Option<usize> {
        let mut best: Option<usize> = None;
        let mut best_score = 0usize;
        let consider = |offset: usize, best: &mut Option<usize>, best_score: &mut usize| {
            if !is_plausible_core(body, offset) {
                return;
            }
            let score = score(body, offset);
            if score > *best_score {
                *best_score = score;
                *best = Some(offset);
            }
        };
        for face_offset in face_magic_offsets(body) {
            let start = face_offset.saturating_sub(SAVE_PGD_FACE_DELTA_WINDOW_HIGH);
            let stop = face_offset.saturating_sub(SAVE_PGD_FACE_DELTA_WINDOW_LOW);
            for offset in start..=stop {
                consider(offset, &mut best, &mut best_score);
            }
        }
        if let Some(offset) = er_save_loader::stats::located_stat_block_offset(body)
            .and_then(|stat_base| stat_base.checked_sub(SAVE_PGD_STAT_BASE_OFFSET))
        {
            consider(offset, &mut best, &mut best_score);
        }
        best
    }
}

fn put_u32(body: &mut [u8], at: usize, value: u32) {
    body[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// One synthetic serialized `PlayerGameData` at `pgd`. Every field is written here; no game bytes.
#[derive(Clone)]
struct Character {
    name: &'static str,
    level: u32,
    attributes: [u32; SAVE_PGD_STAT_COUNT],
    health: u32,
    max_health: u32,
    base_max_health: u32,
    gender: u8,
    crimson: u8,
    cerulean: u8,
}

impl Character {
    /// A character whose attributes satisfy the Rune Level invariant (`sum == level + 79`).
    fn rune_consistent() -> Self {
        Self {
            name: "Tarnished",
            level: 21,
            attributes: [30, 10, 10, 10, 10, 10, 10, 10],
            health: 800,
            max_health: 800,
            base_max_health: 800,
            gender: 1,
            crimson: 7,
            cerulean: 7,
        }
    }

    fn write(&self, body: &mut [u8], pgd: usize) {
        put_u32(body, pgd + SAVE_PGD_HEALTH_OFFSET, self.health);
        put_u32(body, pgd + SAVE_PGD_MAX_HEALTH_OFFSET, self.max_health);
        put_u32(
            body,
            pgd + SAVE_PGD_BASE_MAX_HEALTH_OFFSET,
            self.base_max_health,
        );
        for (index, attribute) in self.attributes.iter().enumerate() {
            put_u32(
                body,
                pgd + SAVE_PGD_STAT_BASE_OFFSET + index * 4,
                *attribute,
            );
        }
        put_u32(body, pgd + SAVE_PGD_LEVEL_OFFSET, self.level);
        for (index, unit) in self.name.encode_utf16().enumerate() {
            let at = pgd + SAVE_PGD_CHARACTER_NAME_OFFSET + index * 2;
            body[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }
        body[pgd + SAVE_PGD_GENDER_OFFSET] = self.gender;
        body[pgd + SAVE_PGD_MAX_CRIMSON_FLASK_OFFSET] = self.crimson;
        body[pgd + SAVE_PGD_MAX_CERULEAN_FLASK_OFFSET] = self.cerulean;
    }
}

fn put_face(body: &mut [u8], at: usize) {
    body[at..at + SAVE_FACE_MAGIC.len()].copy_from_slice(SAVE_FACE_MAGIC);
}

fn assert_same(body: &[u8], what: &str) -> Option<usize> {
    let old = old::player_game_data(body);
    let new = slot_player_game_data_offset(body);
    assert_eq!(old, new, "old and new locators disagree on {what}");
    new
}

/// A character found through the face window, one found only through the Rune Level invariant,
/// one found by both, and bodies holding none.
#[test]
fn the_locators_agree_on_hand_built_bodies() {
    const PGD: usize = 0xe000;
    const LEN: usize = 0x20000;

    for face_delta in [0xa000, 0xa05c, 0xa600, 0x959c, 0x9d14, 0x9fcc, 0xa601] {
        let mut body = vec![0u8; LEN];
        Character::rune_consistent().write(&mut body, PGD);
        put_face(&mut body, PGD + face_delta);
        let found = assert_same(&body, &format!("face delta {face_delta:#x}"));
        assert_eq!(found, Some(PGD), "face delta {face_delta:#x}");
    }

    // Attributes that break the Rune Level invariant: only the face window can find it.
    let mut inconsistent = Character::rune_consistent();
    inconsistent.level = 150;
    for face_delta in [0xa000, 0xa300, 0x9fff] {
        let mut body = vec![0u8; LEN];
        inconsistent.write(&mut body, PGD);
        put_face(&mut body, PGD + face_delta);
        assert_same(
            &body,
            &format!("rune-inconsistent, face delta {face_delta:#x}"),
        );
    }

    assert_eq!(assert_same(&vec![0u8; 0x40000], "an empty body"), None);
    assert_eq!(assert_same(&[], "a zero-length body"), None);
    assert_eq!(
        assert_same(b"FACE", "a body that is only a FACE magic"),
        None
    );

    // A face magic too close to the start for a whole window (saturating_sub at zero).
    let mut body = vec![0u8; LEN];
    put_face(&mut body, 0x100);
    Character::rune_consistent().write(&mut body, 0);
    assert_same(&body, "a FACE magic inside the first window");
}

/// Two plausible candidates in the window: the higher score wins, and on a tie the first.
#[test]
fn the_locators_agree_on_which_candidate_wins() {
    const LEN: usize = 0x30000;
    let face = 0x18000;
    let early = face - 0xa500;
    let late = face - 0xa100;

    for (early_name, late_name) in [("Ab", "Abcdef"), ("Abcdef", "Ab"), ("Abcd", "Wxyz")] {
        let mut body = vec![0u8; LEN];
        let mut first = Character::rune_consistent();
        first.name = early_name;
        first.level = 150; // off the invariant: only the window sees it
        first.write(&mut body, early);
        let mut second = Character::rune_consistent();
        second.name = late_name;
        second.level = 150;
        second.write(&mut body, late);
        put_face(&mut body, face);
        assert!(
            assert_same(&body, &format!("{early_name:?} vs {late_name:?}")).is_some(),
            "{early_name:?} vs {late_name:?}"
        );
    }
}

/// More than four `FACE` magics, overlapping windows, and a character only the fifth magic's
/// window would reach: the scan stops at four in both.
#[test]
fn the_locators_agree_past_the_fourth_face_magic() {
    const LEN: usize = 0x40000;
    let mut body = vec![0u8; LEN];
    for face in [0xb000, 0xb004, 0xb100, 0xb200] {
        put_face(&mut body, face);
    }
    let fifth = 0x30000;
    put_face(&mut body, fifth);
    let mut character = Character::rune_consistent();
    character.level = 150;
    character.write(&mut body, fifth - 0xa200);
    assert_eq!(assert_same(&body, "a fifth FACE magic"), None);
}

/// Each acceptance bound, just inside and just outside, through both candidate sources.
#[test]
fn the_locators_agree_on_every_plausibility_bound() {
    type Edit = fn(&mut Character);
    let edits: [(&str, Edit); 22] = [
        ("level 0", |c| c.level = 0),
        ("level 713", |c| c.level = 713),
        ("level 714", |c| c.level = 714),
        ("health 0", |c| c.health = 0),
        ("health > max", |c| c.health = c.max_health + 1),
        ("max 100000", |c| {
            c.max_health = 100_000;
            c.base_max_health = 100_000;
            c.health = 100_000;
        }),
        ("max 100001", |c| {
            c.max_health = 100_001;
            c.base_max_health = 100_001;
            c.health = 100_001;
        }),
        ("base > max", |c| c.base_max_health = c.max_health + 1),
        ("base 0", |c| c.base_max_health = 0),
        ("gender 2", |c| c.gender = 2),
        ("gender 0", |c| c.gender = 0),
        ("crimson 14", |c| c.crimson = 14),
        ("crimson 15", |c| c.crimson = 15),
        ("cerulean 15", |c| c.cerulean = 15),
        ("stat 0", |c| c.attributes[3] = 0),
        ("stat 99", |c| c.attributes[0] = 99),
        ("stat 100", |c| c.attributes[7] = 100),
        ("empty name", |c| c.name = ""),
        ("underscore name", |c| c.name = "____"),
        ("control-char name", |c| c.name = "a\u{1}b"),
        ("full-length name", |c| c.name = "ABCDEFGHIJKLMNOP"),
        ("one-unit name", |c| c.name = "Z"),
    ];
    const PGD: usize = 0xe000;
    const LEN: usize = 0x20000;
    for (label, edit) in edits {
        for face_delta in [0xa200, 0x9d14] {
            let mut character = Character::rune_consistent();
            edit(&mut character);
            let mut body = vec![0u8; LEN];
            character.write(&mut body, PGD);
            put_face(&mut body, PGD + face_delta);
            assert_same(&body, &format!("{label}, face delta {face_delta:#x}"));
        }
    }
}

/// A record at the very end of the body, reached only through the Rune Level invariant (no
/// `FACE` magic): one byte short of the fixed record size, and exactly that size.
#[test]
fn the_locators_agree_on_a_record_at_the_end_of_the_body() {
    let pgd = 0x100;
    for len in [
        pgd + SAVE_PLAYER_GAME_DATA_MIN_SIZE - 1,
        pgd + SAVE_PLAYER_GAME_DATA_MIN_SIZE,
    ] {
        let mut body = vec![0u8; len];
        Character::rune_consistent().write(&mut body, pgd);
        assert_same(&body, &format!("body length {len:#x}"));
    }
}

/// Every `.sl2`/`.co2` under the corpus root, recursively. Empty when the root is absent.
fn corpus_containers() -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("sl2") || e.eq_ignore_ascii_case("co2"))
            {
                out.push(path);
            }
        }
    }
    let root = std::env::var_os("ER_SAVE_CORPUS_ROOT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../save-files")
        });
    let mut out = Vec::new();
    walk(&root, &mut out);
    out.sort();
    out
}

#[test]
fn the_locators_agree_on_every_corpus_slot() {
    let containers = corpus_containers();
    if containers.is_empty() {
        eprintln!("SKIP: no save corpus (set ER_SAVE_CORPUS_ROOT)");
        return;
    }
    let (mut slots, mut located) = (0usize, 0usize);
    for path in &containers {
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        for slot in 0..SAVE_SLOT_COUNT {
            let Ok(body) = slot_body(&data, slot) else {
                continue;
            };
            slots += 1;
            if assert_same(body, &format!("{} slot {slot}", path.display())).is_some() {
                located += 1;
            }
        }
    }
    eprintln!(
        "corpus: {} containers, {slots} slots, {located} with a character, old == new on all",
        containers.len()
    );
}
