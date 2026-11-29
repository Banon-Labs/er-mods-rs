//! Starting classes, in the order the game stores them.
//!
//! `PlayerGameData::archetype` is one byte and `ArchetypeToInitParamId` is `archetype + 3000`, so
//! the order is the `CharaInitParam` table's. The planner's display order puts Samurai sixth;
//! in `CharaInitParam` it is Confessor.
//!
//! ELDEN RING 1.17 added `CharaInitParam` 3010 and 3011, so the length comes from the list
//! ([`STARTING_CLASS_COUNT`]) and `scripts/check-starting-classes.py` re-derives the table from
//! the installed `regulation.bin`.
//!
//! # From the game's data
//!
//! Each row carries the starting level at row offset 192 and the eight attributes at 194..=201
//! (vigour, mind, endurance, strength, dexterity, intelligence, faith, arcane):
//!
//! ```text
//! 3000 Vagabond    lvl  9  vig 15      3006 Confessor    lvl 10  vig 10
//! 3001 Warrior     lvl  8  vig 11      3007 Samurai      lvl  9  vig 12
//! 3002 Hero        lvl  7  vig 14      3008 Prisoner     lvl  9  vig 11
//! 3003 Bandit      lvl  5  vig 10      3009 Wretch       lvl  1  vig 10
//! 3004 Astrologer  lvl  6  vig  9      3010 Idus Knight  lvl  7  vig 10   (1.17)
//! 3005 Prophet     lvl  7  vig 10      3011 Heavy Knight lvl 10  vig 14   (1.17)
//! ```
//!
//! On 1.17 `(level, vigour)` no longer identifies a class (Prophet and Idus Knight are both 7/10);
//! the full eight-attribute run does, and the tests pin it.
//!
//! # How each name is bound to its row
//!
//! `BaseChrSelectMenuParam` (the class-select list; 32-byte stride, s32 fields) carries the
//! `CharaInitParam` row id in field 2 and the `GR_MenuText` message id in field 4:
//!
//! ```text
//! row 2000: [1, 3100, 3000,  6, 288100, 0, 0, 0]     -> CharaInit 3000, text 288100 "Vagabond"
//! row 2008: [1, 3112, 3006, 12, 288106, 0, 0, 0]     -> CharaInit 3006, text 288106 "Confessor"
//! row 2010: [1, 3120, 3010, 16, 288110, 0, 0, 0]     -> CharaInit 3010, text 288110 "Idus Knight"
//! row 2011: [1, 3122, 3011, 17, 288111, 0, 0, 0]     -> CharaInit 3011, text 288111 "Heavy Knight"
//! ```
//!
//! The message id is always `288100 + (charaInitRow - 3000)`, i.e.
//! [`FIRST_CLASS_NAME_MESSAGE_ID`]` + archetype`; rows 2006..2008 list Samurai and Prisoner before
//! Confessor (display order). Names are those ids in `msg/engus/menu.msgbnd.dcx` ->
//! `GR_MenuText.fmg`. `python3 scripts/check-starting-classes.py` reproduces all of it from the
//! installed regulation (and the FMG when an extracted corpus is reachable).

/// The starting classes, indexed by `PlayerGameData::archetype`.
///
/// A slice, not a fixed-size array: the length is a fact about the installed game. Use
/// [`STARTING_CLASS_COUNT`] for a count. `CharaInitParam` row order (Confessor 6, Samurai 7).
pub const STARTING_CLASSES: &[&str] = &[
    "Vagabond",
    "Warrior",
    "Hero",
    "Bandit",
    "Astrologer",
    "Prophet",
    "Confessor",
    "Samurai",
    "Prisoner",
    "Wretch",
    // 1.17: `GR_MenuText.fmg` 288110 and 288111, bound to `CharaInitParam` 3010/3011 by
    // `BaseChrSelectMenuParam` rows 2010/2011.
    "Idus Knight",
    "Heavy Knight",
];

/// How many starting classes the game has, derived from [`STARTING_CLASSES`].
pub const STARTING_CLASS_COUNT: usize = STARTING_CLASSES.len();

/// `CharaInitParam` row id of the first starting class.
pub const FIRST_CHARA_INIT_PARAM_ROW: u32 = 3000;

/// `GR_MenuText` message id of the first starting class's name.
///
/// `BaseChrSelectMenuParam` pairs each class's `CharaInitParam` id with this plus the archetype.
pub const FIRST_CLASS_NAME_MESSAGE_ID: u32 = 288_100;

/// The class an archetype byte names.
///
/// `None` means the byte is garbage or this table is older than the game;
/// [`chara_init_param_row`] and `scripts/check-starting-classes.py` catch the second.
///
/// ```
/// use er_build_import_core::class::class_for_archetype;
/// assert_eq!(class_for_archetype(6), Some("Confessor"));
/// assert_eq!(class_for_archetype(7), Some("Samurai"));
/// // 1.17 added these two; before that both answered None.
/// assert_eq!(class_for_archetype(10), Some("Idus Knight"));
/// assert_eq!(class_for_archetype(11), Some("Heavy Knight"));
/// assert_eq!(class_for_archetype(12), None);
/// ```
#[must_use]
pub fn class_for_archetype(archetype: u8) -> Option<&'static str> {
    STARTING_CLASSES.get(usize::from(archetype)).copied()
}

/// The archetype byte for a class name, however the build spelled it.
///
/// ```
/// use er_build_import_core::class::archetype_for_class;
/// assert_eq!(archetype_for_class("confessor"), Some(6));
/// assert_eq!(archetype_for_class("Samurai"), Some(7));
/// assert_eq!(archetype_for_class("idus knight"), Some(10));
/// assert_eq!(archetype_for_class("Heavy Knight"), Some(11));
/// assert_eq!(archetype_for_class("Tarnished"), None);
/// ```
#[must_use]
pub fn archetype_for_class(name: &str) -> Option<u8> {
    STARTING_CLASSES
        .iter()
        .position(|class| class.eq_ignore_ascii_case(name))
        .and_then(|index| u8::try_from(index).ok())
}

/// The `CharaInitParam` row an archetype byte indexes, whether or not this table knows its name.
///
/// `ArchetypeToInitParamId`, `archetype + 3000`, valid for rows this table does not know: a
/// `regulation.bin` row past [`STARTING_CLASS_COUNT`] is a missing class.
///
/// ```
/// use er_build_import_core::class::chara_init_param_row;
/// assert_eq!(chara_init_param_row(0), 3000);
/// assert_eq!(chara_init_param_row(11), 3011);
/// ```
#[must_use]
pub fn chara_init_param_row(archetype: u8) -> u32 {
    FIRST_CHARA_INIT_PARAM_ROW + u32::from(archetype)
}

/// The `GR_MenuText` id holding an archetype's class name.
///
/// ```
/// use er_build_import_core::class::class_name_message_id;
/// assert_eq!(class_name_message_id(6), 288_106);
/// assert_eq!(class_name_message_id(10), 288_110); // "Idus Knight"
/// ```
#[must_use]
pub fn class_name_message_id(archetype: u8) -> u32 {
    FIRST_CLASS_NAME_MESSAGE_ID + u32::from(archetype)
}

/// Starting level and the eight base attributes, keyed by the archetype byte: bytes 192 and
/// 194..=201 of `CharaInitParam` rows 3000.., read out of the installed `regulation.bin`.
///
/// Also the per-attribute floor of each class: character creation deals these numbers and the
/// level-up dialog reads the same row (`0x1407c7890` -> `CS::PlayerLevelUpDialog` @ `0x14096f0f0`).
/// `ApplyMainPlayerStats` @ `0x14078a020` does no clamping, and the level is derived from the
/// attributes ([`crate::stats::normalise`]), so a sub-base attribute would silently cost levels.
///
/// Order is [`ATTRIBUTE_KEYS`] index for index. Byte 193 is zero on every row and is not read.
/// `scripts/check-starting-classes.py` re-reads every number from the installed regulation.
pub const STARTING_STATS: &[(u8, [u8; 8])] = &[
    (9, [15, 10, 11, 14, 13, 9, 9, 7]),    // 0  Vagabond
    (8, [11, 12, 11, 10, 16, 10, 8, 9]),   // 1  Warrior
    (7, [14, 9, 12, 16, 9, 7, 8, 11]),     // 2  Hero
    (5, [10, 11, 10, 9, 13, 9, 8, 14]),    // 3  Bandit
    (6, [9, 15, 9, 8, 12, 16, 7, 9]),      // 4  Astrologer
    (7, [10, 14, 8, 11, 10, 7, 16, 10]),   // 5  Prophet
    (10, [10, 13, 10, 12, 12, 9, 14, 9]),  // 6  Confessor
    (9, [12, 11, 13, 12, 15, 9, 8, 8]),    // 7  Samurai
    (9, [11, 12, 11, 11, 14, 14, 6, 9]),   // 8  Prisoner
    (1, [10, 10, 10, 10, 10, 10, 10, 10]), // 9  Wretch
    (7, [10, 12, 11, 13, 15, 8, 11, 6]),   // 10 Idus Knight   (1.17)
    (10, [14, 8, 17, 15, 11, 7, 8, 9]),    // 11 Heavy Knight  (1.17)
];

/// The planner's key for each attribute, in the order [`STARTING_STATS`] holds them.
///
/// Beside the table it indexes, because [`crate::stats::normalise`] pairs a payload key with the
/// class base at the same index (`the_planner_keys_line_up_with_the_param_row`). Note `vit`: the
/// planner's spelling of **Endurance**, the game's third attribute, not Vigor.
pub const ATTRIBUTE_KEYS: [&str; 8] = ["vig", "mnd", "vit", "str", "dex", "int", "fth", "arc"];

/// The game's own short name for each attribute, index for index with [`ATTRIBUTE_KEYS`] (`vit`
/// logs as `END`).
pub const ATTRIBUTE_NAMES: [&str; 8] = ["VIG", "MND", "END", "STR", "DEX", "INT", "FTH", "ARC"];

/// The [`ATTRIBUTE_NAMES`] entry for a planner key, or the key itself when it is not one of the
/// eight.
#[must_use]
pub fn attribute_name(key: &str) -> &str {
    ATTRIBUTE_KEYS
        .iter()
        .position(|candidate| *candidate == key)
        .map_or(key, |index| ATTRIBUTE_NAMES[index])
}

/// The base attributes an archetype starts with -- the game's per-attribute floor for that class.
///
/// Indexed by [`ATTRIBUTE_KEYS`]. `None` means the same thing it means in
/// [`class_for_archetype`]: either the byte is garbage, or this table is older than the game.
///
/// ```
/// use er_build_import_core::class::{starting_attributes, ATTRIBUTE_KEYS};
/// let vagabond = starting_attributes(0).expect("archetype 0 is Vagabond");
/// let strength = ATTRIBUTE_KEYS.iter().position(|k| *k == "str").expect("str is an attribute");
/// assert_eq!(vagabond[strength], 14);
/// assert_eq!(starting_attributes(12), None);
/// ```
#[must_use]
pub fn starting_attributes(archetype: u8) -> Option<[u8; 8]> {
    STARTING_STATS
        .get(usize::from(archetype))
        .map(|(_, attributes)| *attributes)
}

/// The base attributes for a class name, however the build spelled it.
///
///
/// `None` for an unknown class or a non-class name; takes `&str` so an absent name stays distinct
/// (see [`crate::stats::Floor`]).
///
/// ```
/// use er_build_import_core::class::starting_attributes_for_class;
/// assert_eq!(starting_attributes_for_class("vagabond"), starting_attributes_for_class("Vagabond"));
/// assert_eq!(starting_attributes_for_class("Tarnished"), None);
/// ```
#[must_use]
pub fn starting_attributes_for_class(name: &str) -> Option<[u8; 8]> {
    archetype_for_class(name).and_then(starting_attributes)
}

/// The level an archetype's character starts at, straight out of `CharaInitParam` byte 192.
///
/// ```
/// use er_build_import_core::class::starting_level;
/// assert_eq!(starting_level(0), Some(9)); // Vagabond
/// assert_eq!(starting_level(9), Some(1)); // Wretch
/// ```
#[must_use]
pub fn starting_level(archetype: u8) -> Option<u8> {
    STARTING_STATS
        .get(usize::from(archetype))
        .map(|(level, _)| *level)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::CLASS_INVARIANT;

    /// Starting level and vigour as the planner publishes them, keyed by name.
    ///
    /// Deliberately not from `regulation.bin`: two independent sources agreeing is the check. The
    /// 1.17 pair is absent (the planner has no entry); `scripts/check-starting-classes.py` checks
    /// them via `BaseChrSelectMenuParam` -> `GR_MenuText` (288110 / 288111).
    const PUBLISHED: &[(&str, u8, u8)] = &[
        ("Vagabond", 9, 15),
        ("Warrior", 8, 11),
        ("Hero", 7, 14),
        ("Bandit", 5, 10),
        ("Astrologer", 6, 9),
        ("Prophet", 7, 10),
        ("Samurai", 9, 12),
        ("Prisoner", 9, 11),
        ("Confessor", 10, 10),
        ("Wretch", 1, 10),
    ];

    #[test]
    fn the_stat_table_covers_exactly_the_classes_the_name_table_lists() {
        // The failure this module prevents: one table growing without the other.
        assert_eq!(STARTING_STATS.len(), STARTING_CLASS_COUNT);
    }

    #[test]
    fn each_archetype_names_the_class_whose_starting_stats_that_row_holds() {
        // The param says what the row holds; the planner says what the name holds. Looked up by
        // name, so the shared (7, 10) of Prophet and Idus Knight does not matter.
        for (archetype, (level, attributes)) in STARTING_STATS.iter().copied().enumerate() {
            let archetype = u8::try_from(archetype).expect("the classes fit in a byte");
            let name = class_for_archetype(archetype).expect("every archetype names a class");
            let Some(published) = PUBLISHED.iter().find(|(class, _, _)| *class == name) else {
                // A 1.17 class, checked against the FMG by `scripts/check-starting-classes.py`.
                continue;
            };
            let vigour = attributes[0];
            assert_eq!(
                (published.1, published.2),
                (level, vigour),
                "archetype {archetype} says {name}, whom the planner starts at level {} with {} \
                 vigour, but CharaInitParam row {} holds level {level} vigour {vigour}",
                published.1,
                published.2,
                chara_init_param_row(archetype),
            );
        }
    }

    #[test]
    fn every_class_has_a_distinct_attribute_run() {
        // 1.17 broke `(level, vigour)` uniqueness (Prophet and Idus Knight), so the attribute run
        // is what the tables rely on.
        for (a, (_, left)) in STARTING_STATS.iter().enumerate() {
            for (b, (_, right)) in STARTING_STATS.iter().enumerate().skip(a + 1) {
                assert_ne!(
                    left,
                    right,
                    "archetypes {a} ({:?}) and {b} ({:?}) share an attribute run, so the run no \
                     longer identifies a class",
                    class_for_archetype(u8::try_from(a).unwrap()),
                    class_for_archetype(u8::try_from(b).unwrap()),
                );
            }
        }
    }

    #[test]
    fn every_starting_level_is_the_attribute_total_less_seventy_nine() {
        // A character-creation invariant: starting level is the attribute total minus 79
        // (`stats::CLASS_INVARIANT`), on all ten 1.16.2 classes and both 1.17 additions.
        for (archetype, (level, attributes)) in STARTING_STATS.iter().copied().enumerate() {
            let total: i64 = attributes.iter().map(|&a| i64::from(a)).sum();
            assert_eq!(
                i64::from(level),
                total - CLASS_INVARIANT,
                "archetype {archetype} ({:?}) has attributes totalling {total}, which is level {}, \
                 not {level}",
                class_for_archetype(u8::try_from(archetype).unwrap()),
                total - CLASS_INVARIANT,
            );
        }
    }

    #[test]
    fn the_planner_keys_line_up_with_the_param_row() {
        // ATTRIBUTE_KEYS[i] names the attribute STARTING_STATS holds at [i], checked on Vagabond
        // (CharaInitParam 3000: vig 15, mnd 10, end 11, str 14, dex 13, int 9, fth 9, arc 7), whose
        // attributes are all distinct.
        let vagabond = starting_attributes(0).expect("archetype 0 is Vagabond");
        let at = |key: &str| {
            let index = ATTRIBUTE_KEYS
                .iter()
                .position(|candidate| *candidate == key)
                .unwrap_or_else(|| panic!("{key} is not one of the eight attribute keys"));
            vagabond[index]
        };
        assert_eq!(at("vig"), 15);
        assert_eq!(at("mnd"), 10);
        assert_eq!(at("vit"), 11, "the planner spells Endurance `vit`");
        assert_eq!(attribute_name("vit"), "END", "logged as the game names it");
        assert_eq!(attribute_name("rl"), "rl");
        assert_eq!(at("str"), 14);
        assert_eq!(at("dex"), 13);
        assert_eq!(at("int"), 9);
        assert_eq!(at("fth"), 9);
        assert_eq!(at("arc"), 7);
    }

    #[test]
    fn the_eight_keys_are_eight_distinct_keys() {
        // A duplicate key would make one attribute's floor unreachable.
        for (index, key) in ATTRIBUTE_KEYS.iter().enumerate() {
            assert!(
                !ATTRIBUTE_KEYS[..index].contains(key),
                "{key} appears twice in ATTRIBUTE_KEYS"
            );
        }
        assert_eq!(ATTRIBUTE_KEYS.len(), STARTING_STATS[0].1.len());
    }

    #[test]
    fn a_class_name_resolves_to_the_base_attributes_of_its_row() {
        // The by-name accessor is the one the importer calls.
        assert_eq!(
            starting_attributes_for_class("Vagabond"),
            starting_attributes(0)
        );
        assert_eq!(
            starting_attributes_for_class("wretch"),
            starting_attributes(9)
        );
        assert_eq!(
            starting_attributes_for_class("Heavy Knight"),
            starting_attributes(11)
        );
        assert_eq!(starting_attributes_for_class(""), None);
        assert_eq!(starting_attributes_for_class("Tarnished"), None);
    }

    #[test]
    fn every_class_starts_at_the_level_its_row_states() {
        for (archetype, (level, _)) in STARTING_STATS.iter().copied().enumerate() {
            let archetype = u8::try_from(archetype).expect("the classes fit in a byte");
            assert_eq!(starting_level(archetype), Some(level));
        }
        let past_the_end = u8::try_from(STARTING_CLASS_COUNT).expect("the classes fit in a byte");
        assert_eq!(starting_level(past_the_end), None);
        assert_eq!(starting_attributes(past_the_end), None);
    }

    #[test]
    fn the_two_that_were_swapped_are_the_way_the_game_has_them() {
        // A Confessor once exported as `Samurai`.
        assert_eq!(class_for_archetype(6), Some("Confessor"));
        assert_eq!(class_for_archetype(7), Some("Samurai"));
        assert_eq!(archetype_for_class("Confessor"), Some(6));
        assert_eq!(archetype_for_class("Samurai"), Some(7));
    }

    #[test]
    fn the_two_that_1_17_added_are_where_the_class_select_param_puts_them() {
        // BaseChrSelectMenuParam row 2010 = [1, 3120, 3010, 16, 288110, ..], row 2011 likewise.
        assert_eq!(class_for_archetype(10), Some("Idus Knight"));
        assert_eq!(class_for_archetype(11), Some("Heavy Knight"));
        assert_eq!(archetype_for_class("Idus Knight"), Some(10));
        assert_eq!(archetype_for_class("Heavy Knight"), Some(11));
        assert_eq!(chara_init_param_row(10), 3010);
        assert_eq!(chara_init_param_row(11), 3011);
        assert_eq!(class_name_message_id(10), 288_110);
        assert_eq!(class_name_message_id(11), 288_111);
    }

    #[test]
    fn every_name_round_trips() {
        for (index, name) in STARTING_CLASSES.iter().copied().enumerate() {
            let archetype = archetype_for_class(name).expect("a listed class resolves");
            assert_eq!(usize::from(archetype), index);
            assert_eq!(class_for_archetype(archetype), Some(name));
        }
    }

    #[test]
    fn the_first_archetype_past_the_table_has_no_class() {
        // Phrased against the derived count, which follows the table's length.
        let past_the_end = u8::try_from(STARTING_CLASS_COUNT).expect("the classes fit in a byte");
        assert_eq!(class_for_archetype(past_the_end), None);
        assert_eq!(class_for_archetype(u8::MAX), None);
    }
}
