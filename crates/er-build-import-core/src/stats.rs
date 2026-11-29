//! The build's stat block: the eight attributes, the class floor under them, and the level they
//! imply.
//!
//! # The eight attributes are the build
//!
//! For every starting class the eight sum to `level + 79`, so the level is derived here and the
//! payload's `rl` is overwritten, never trusted. A mismatch is reported, not refused (a one-point
//! mismatch once rejected a whole well-formed build). Overwriting matters: `character::apply_stats`
//! stamps `stats[STAT_LEVEL]` from `rl`, and `er_save_loader::stats` finds a save slot's
//! `PlayerGameData` by `level == sum(attrs) - 79`, so a contradictory level made a character the
//! mod's own save reader could not find (user-reported 2026-09-01). This is the one `- 79`.
//!
//! # The class floor (user-reported 2026-09-06)
//!
//! `USER-STATED`: *"Vagabond has base 14 str, a build with 12 str saved, even at level 150 will set
//! the Str to 12 and the level to 148, making the base class invalid."* Verified:
//! [`class::STARTING_STATS`] (`CharaInitParam` `3000 + archetype`, from the installed
//! `regulation.bin`) has Vagabond strength 14. Raising each attribute to its class base restores
//! the total to 229, and `229 - 79` is the payload's `rl: 150`; every unspent attribute in the
//! three archived payloads in `tests/fixtures/` sits exactly on its class base.
//!
//! On the 1.16.2 Ghidra image (addresses are 2.7.2.0):
//!
//! * `ArchetypeToInitParamId` @ `0x140d37a60` is `return archetype + 3000`.
//! * `0x1407c7890` reads `PlayerGameData::archetype` and `GetCharaInitParam` into a ten-slot array
//!   (`soulLv`, `baseVit`, `baseEnd`, `baseWil`, `baseStr`, `baseDex`, `baseDurability`, `baseMag`,
//!   `baseFai`, `baseLuc`), the layout `GetMainPlayerStats`/`ApplyMainPlayerStats` use.
//! * `CS::PlayerLevelUpDialog::PlayerLevelUpDialog` @ `0x14096f0f0` builds a **second**
//!   `CS::LevelPlayerStatusSimulator` from it, beside the live one `0x1407c7770` fills.
//!
//! Not confirmed: the level-up UI's compare-and-reject instruction (presumably in an unvisited
//! virtual Update/input method), so the floor is evidenced structurally and by the planner's
//! arithmetic. Confirmed: `ApplyMainPlayerStats` @ `0x14078a020`, the native the importer calls,
//! writes all ten ints with no comparison (it clamps only derived HP/FP/stamina deltas), so the
//! floor is applied here or not at all.
//!
//! # When the build names no class
//!
//! No floor is invented ([`Floor::Unnamed`]); a default class would silently add levels. The same
//! for an unrecognised name ([`Floor::Unrecognised`]), which has meant the game grew a class.

use crate::class;
use crate::model::BuildDoc;

/// Every starting class satisfies `stat_sum - level == 79`, so the level follows from the
/// attributes alone. Checked against all twelve `CharaInitParam` rows by
/// `class::tests::every_starting_level_is_the_attribute_total_less_seventy_nine`.
pub const CLASS_INVARIANT: i64 = 79;

/// All eight attributes at 99.
pub const MAX_LEVEL: i64 = 8 * 99 - CLASS_INVARIANT;

/// Which floor was available, and why, when a build's attributes were normalised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Floor {
    /// The build names a class this build of the table knows. Its `CharaInitParam` base
    /// attributes were applied as minimums.
    Class {
        /// The class name, as [`class::STARTING_CLASSES`] spells it.
        name: &'static str,
        /// Its `PlayerGameData::archetype` byte.
        archetype: u8,
    },
    /// The build names no class, so the attributes stand as given (see the module docs).
    Unnamed,
    /// The build names a class this table does not list (historically a new game class). No floor.
    Unrecognised(String),
}

impl Floor {
    /// The base attributes to hold the build to, if any.
    #[must_use]
    pub fn attributes(&self) -> Option<[u8; 8]> {
        match self {
            Self::Class { archetype, .. } => class::starting_attributes(*archetype),
            Self::Unnamed | Self::Unrecognised(_) => None,
        }
    }
}

/// One attribute that sat below its class base and was raised to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Raised {
    /// The planner's key, one of [`class::ATTRIBUTE_KEYS`].
    pub key: &'static str,
    /// What the payload carried.
    pub was: i64,
    /// The class base it was raised to.
    pub now: i64,
}

/// What normalising a build's stat block established.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Normalised {
    /// The level the attributes imply, and the value now in `stats["rl"]`.
    pub level: i64,
    /// The level the payload claimed, if it carried one at all. Captured before the overwrite.
    pub claimed: Option<i64>,
    /// The eight attributes' total, after the floor.
    pub total: i64,
    /// Which floor applied.
    pub floor: Floor,
    /// Every attribute the floor raised, in [`class::ATTRIBUTE_KEYS`] order. Usually empty.
    pub raised: Vec<Raised>,
}

impl Normalised {
    /// Whether the payload's own `rl` agrees with the level its attributes imply.
    ///
    /// A payload with no `rl` counts as agreeing.
    #[must_use]
    pub fn claim_agrees(&self) -> bool {
        self.claimed.is_none_or(|claimed| claimed == self.level)
    }
}

/// Why a stat block could not be read as a character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatError {
    /// The payload is missing one of the eight attributes.
    ///
    /// Checked rather than skipped: a missing key would sum low and silently cost levels.
    MissingAttribute(&'static str),
    /// The attributes sum to something no character could hold.
    LevelOutOfRange {
        /// The eight attributes' total.
        total: i64,
        /// The level it implies.
        level: i64,
    },
}

impl core::fmt::Display for StatError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::MissingAttribute(key) => write!(
                formatter,
                "the payload has no `{key}` attribute; refusing to import a build whose stats \
                 cannot be read in full"
            ),
            Self::LevelOutOfRange { total, level } => write!(
                formatter,
                "attributes sum to {total}, which is level {level} -- outside 1..={MAX_LEVEL}, so \
                 the stat block is not a real character"
            ),
        }
    }
}

impl core::error::Error for StatError {}

/// Raise every attribute to its class base, derive the level from the result, and write both back.
///
/// The single derivation of a level from attributes: on success `doc.stats` holds eight attributes
/// at or above the class base and `rl` equal to their sum less [`CLASS_INVARIANT`], the identity
/// `er_save_loader::stats` uses to find a save slot.
///
/// # Errors
///
/// [`StatError::MissingAttribute`] when the payload does not carry all eight, and
/// [`StatError::LevelOutOfRange`] when they sum to a level outside `1..=`[`MAX_LEVEL`]. On either,
/// `doc` is left unchanged.
///
/// ```
/// use er_build_import_core::{model, stats};
///
/// // The reported case: a Vagabond whose strength sits two below the class base of 14.
/// let mut doc = model::parse(
///     r#"{"characterClass":"Vagabond","stats":{
///          "rl":150,"vig":60,"mnd":10,"vit":45,"str":12,"dex":75,"int":9,"fth":9,"arc":7}}"#,
/// )
/// .expect("parses");
///
/// let normalised = stats::normalise(&mut doc).expect("a real stat block");
///
/// assert_eq!(normalised.level, 150); // not the 148 the raw attributes implied
/// assert!(normalised.claim_agrees()); // and it is the RL the payload claimed
/// assert_eq!(doc.stats["str"], 14); // raised to Vagabond's base
/// assert_eq!(doc.stats["rl"], 150);
/// ```
pub fn normalise(doc: &mut BuildDoc) -> Result<Normalised, StatError> {
    let floor = match doc.character_class.as_deref() {
        None => Floor::Unnamed,
        Some(named) => match class::archetype_for_class(named) {
            // The game's spelling of the name (`archetype_for_class` is case-insensitive).
            Some(archetype) => match class::class_for_archetype(archetype) {
                Some(name) => Floor::Class { name, archetype },
                None => Floor::Unrecognised(named.to_owned()),
            },
            None => Floor::Unrecognised(named.to_owned()),
        },
    };
    let base = floor.attributes();

    // Summed from the clamped values. All eight are read before any is written, so a missing one
    // leaves `doc` untouched.
    let mut total: i64 = 0;
    let mut raised: Vec<Raised> = Vec::new();
    for (index, key) in class::ATTRIBUTE_KEYS.into_iter().enumerate() {
        let Some(was) = doc.stats.get(key).copied() else {
            return Err(StatError::MissingAttribute(key));
        };
        let now = match base {
            Some(base) => was.max(i64::from(base[index])),
            None => was,
        };
        if now != was {
            raised.push(Raised { key, was, now });
        }
        total += now;
    }

    // The one `- 79`; every other level is read from `stats["rl"]`, set below.
    let level = total - CLASS_INVARIANT;
    if !(1..=MAX_LEVEL).contains(&level) {
        return Err(StatError::LevelOutOfRange { total, level });
    }

    for entry in &raised {
        doc.stats.insert(entry.key.to_owned(), entry.now);
    }
    let claimed = doc.stats.insert("rl".to_owned(), level);

    Ok(Normalised {
        level,
        claimed,
        total,
        floor,
        raised,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;

    /// A stat block as a payload would carry it, in ATTRIBUTE_KEYS order.
    fn doc_with(class: Option<&str>, claimed: Option<i64>, attributes: [i64; 8]) -> BuildDoc {
        let mut doc = BuildDoc {
            character_class: class.map(str::to_owned),
            ..BuildDoc::default()
        };
        if let Some(claimed) = claimed {
            doc.stats.insert("rl".to_owned(), claimed);
        }
        for (key, value) in class::ATTRIBUTE_KEYS.into_iter().zip(attributes) {
            doc.stats.insert(key.to_owned(), value);
        }
        doc
    }

    /// The reported build, in ATTRIBUTE_KEYS order: vig, mnd, vit, str, dex, int, fth, arc.
    ///
    /// A Vagabond claiming RL 150 with strength 12, two below its base of 14: the eight sum to 227
    /// (level 148). Every other attribute is at or above its base.
    const VAGABOND_STR_12: [i64; 8] = [60, 10, 45, 12, 75, 9, 9, 7];

    #[test]
    fn the_reported_vagabond_keeps_the_level_it_claimed() {
        // Un-clamped these sum to 227 (level 148); the floor restores two points of strength, and
        // 229 less 79 is the claimed 150.
        let raw: i64 = VAGABOND_STR_12.iter().sum();
        assert_eq!(raw - CLASS_INVARIANT, 148, "the bug, before the floor");

        let mut doc = doc_with(Some("Vagabond"), Some(150), VAGABOND_STR_12);
        let normalised = normalise(&mut doc).expect("a real stat block");

        assert_eq!(normalised.level, 150);
        assert_eq!(normalised.total, 229);
        assert_eq!(normalised.claimed, Some(150));
        assert!(
            normalised.claim_agrees(),
            "the payload's own RL is the evidence the floor is what the planner meant"
        );
        assert_eq!(
            normalised.raised,
            vec![Raised {
                key: "str",
                was: 12,
                now: 14
            }]
        );
        assert_eq!(
            normalised.floor,
            Floor::Class {
                name: "Vagabond",
                archetype: 0
            }
        );

        // And the document the applier reads agrees with itself.
        assert_eq!(doc.stats["str"], 14);
        assert_eq!(doc.stats["rl"], 150);
        let applied: i64 = class::ATTRIBUTE_KEYS
            .into_iter()
            .map(|key| doc.stats[key])
            .sum();
        assert_eq!(doc.stats["rl"], applied - CLASS_INVARIANT);
    }

    #[test]
    fn a_build_that_names_no_class_gets_no_floor_and_no_invented_one() {
        // No class, no base: the attributes stand and the level follows them (148, not 150).
        let mut doc = doc_with(None, Some(150), VAGABOND_STR_12);
        let normalised = normalise(&mut doc).expect("a real stat block");

        assert_eq!(normalised.floor, Floor::Unnamed);
        assert_eq!(normalised.raised, vec![]);
        assert_eq!(normalised.level, 148);
        assert_eq!(normalised.total, 227);
        assert_eq!(doc.stats["str"], 12, "nothing was raised");
        // The disagreement is reported rather than obeyed.
        assert_eq!(normalised.claimed, Some(150));
        assert!(!normalised.claim_agrees());
        assert_eq!(doc.stats["rl"], 148);
    }

    #[test]
    fn an_unrecognised_class_gets_no_floor_either() {
        // No row to read a base from, so nothing is raised and the name is reported.
        let mut doc = doc_with(Some("Ronin"), Some(150), VAGABOND_STR_12);
        let normalised = normalise(&mut doc).expect("a real stat block");

        assert_eq!(normalised.floor, Floor::Unrecognised("Ronin".to_owned()));
        assert_eq!(normalised.raised, vec![]);
        assert_eq!(normalised.level, 148);
    }

    #[test]
    fn the_class_name_is_reported_the_way_the_game_spells_it() {
        let mut doc = doc_with(Some("vAgAbOnD"), None, VAGABOND_STR_12);
        let normalised = normalise(&mut doc).expect("a real stat block");
        assert_eq!(
            normalised.floor,
            Floor::Class {
                name: "Vagabond",
                archetype: 0
            }
        );
    }

    #[test]
    fn a_build_already_above_its_class_base_is_left_alone() {
        // The archived Vagabond fixture: str 17, every unspent attribute exactly on its base.
        let fixture = [60, 10, 45, 17, 72, 9, 9, 7];
        let mut doc = doc_with(Some("Vagabond"), Some(150), fixture);
        let normalised = normalise(&mut doc).expect("a real stat block");

        assert_eq!(normalised.raised, vec![]);
        assert_eq!(normalised.level, 150);
        assert!(normalised.claim_agrees());
    }

    #[test]
    fn a_floor_can_raise_more_than_one_attribute() {
        // Every Wretch base is 10, so several attributes trip at once.
        let mut doc = doc_with(Some("Wretch"), None, [8, 10, 9, 10, 10, 10, 10, 7]);
        let normalised = normalise(&mut doc).expect("a real stat block");

        assert_eq!(
            normalised.raised,
            vec![
                Raised {
                    key: "vig",
                    was: 8,
                    now: 10
                },
                Raised {
                    key: "vit",
                    was: 9,
                    now: 10
                },
                Raised {
                    key: "arc",
                    was: 7,
                    now: 10
                },
            ]
        );
        assert_eq!(normalised.total, 80);
        assert_eq!(normalised.level, 1, "a Wretch at its floor is level 1");
    }

    #[test]
    fn every_class_at_its_own_base_derives_its_own_starting_level() {
        // For all twelve classes the floor agrees with the starting level.
        for (archetype, (level, base)) in class::STARTING_STATS.iter().copied().enumerate() {
            let archetype = u8::try_from(archetype).expect("the classes fit in a byte");
            let name = class::class_for_archetype(archetype).expect("a listed class");
            // One below the base everywhere: the floor must restore all eight.
            let starved = base.map(|value| i64::from(value) - 1);
            let mut doc = doc_with(Some(name), None, starved);
            let normalised = normalise(&mut doc).expect("a real stat block");

            assert_eq!(normalised.raised.len(), 8, "{name}");
            assert_eq!(i64::from(level), normalised.level, "{name}");
            for (key, want) in class::ATTRIBUTE_KEYS.into_iter().zip(base) {
                assert_eq!(doc.stats[key], i64::from(want), "{name} {key}");
            }
        }
    }

    #[test]
    fn a_missing_attribute_is_refused_and_changes_nothing() {
        let mut doc = doc_with(Some("Vagabond"), Some(150), VAGABOND_STR_12);
        doc.stats.remove("fth");
        let before = doc.stats.clone();

        assert_eq!(normalise(&mut doc), Err(StatError::MissingAttribute("fth")));
        assert_eq!(
            doc.stats, before,
            "a refused stat block must not leave a half-normalised document behind"
        );
    }

    #[test]
    fn an_impossible_stat_block_is_refused_before_anything_is_written() {
        // Below the floor of the whole game: eight attributes at 1 is level -71.
        let mut doc = doc_with(None, Some(150), [1; 8]);
        let before = doc.stats.clone();
        assert_eq!(
            normalise(&mut doc),
            Err(StatError::LevelOutOfRange {
                total: 8,
                level: 8 - CLASS_INVARIANT
            })
        );
        assert_eq!(doc.stats, before);

        let mut doc = doc_with(None, None, [1000; 8]);
        assert!(matches!(
            normalise(&mut doc),
            Err(StatError::LevelOutOfRange { .. })
        ));
    }

    #[test]
    fn the_refusal_messages_say_what_went_wrong() {
        assert!(
            StatError::MissingAttribute("fth")
                .to_string()
                .contains("has no `fth` attribute")
        );
        assert!(
            StatError::LevelOutOfRange {
                total: 8,
                level: -71
            }
            .to_string()
            .contains("outside 1..=713")
        );
    }

    #[test]
    fn a_payload_with_no_rl_at_all_gets_the_derived_one() {
        let mut doc = doc_with(Some("Vagabond"), None, VAGABOND_STR_12);
        let normalised = normalise(&mut doc).expect("a real stat block");
        assert_eq!(normalised.claimed, None);
        assert!(
            normalised.claim_agrees(),
            "it claimed nothing to disagree with"
        );
        assert_eq!(doc.stats["rl"], 150);
    }

    #[test]
    fn the_archived_payloads_still_normalise_to_the_level_they_claim() {
        // The three real payloads in tests/fixtures/ sit at or above their bases: the floor must
        // not move a cleanly exported build.
        for raw in [
            include_str!("../tests/fixtures/build-82086df03c4b8e.json"),
            include_str!("../tests/fixtures/build-94252a868b4f2a.json"),
            include_str!("../tests/fixtures/build-af97a9da874151.json"),
        ] {
            let mut doc = model::parse(raw).expect("an archived payload parses");
            let class = doc
                .character_class
                .clone()
                .expect("the fixtures name a class");
            let normalised = normalise(&mut doc).expect("a real stat block");

            assert_eq!(normalised.raised, vec![], "{class} was moved by the floor");
            assert_eq!(normalised.level, 150, "{class}");
            assert!(normalised.claim_agrees(), "{class}");
        }
    }
}
