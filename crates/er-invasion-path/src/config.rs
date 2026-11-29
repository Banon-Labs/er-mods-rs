//! `er-invasion-path.toml`, re-read while the game runs.
//!
//! Hand-parsed, like every other standalone shell's config: a handful of scalars does not justify
//! a TOML dependency in the DLL. Edits take effect within about a second, without a restart.

// Kept portable so the parser is covered by `cargo test` on the host, where its windows-gated
// consumers are compiled out.
#![cfg_attr(not(windows), allow(dead_code))]

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, RwLock},
};

use er_invasion_warp_core::keybind::{VirtualKey, key_name, parse_key};

use crate::{geometry, log::path_log};

const CONFIG_FILE_NAME: &str = "er-invasion-path.toml";

/// Default toggle key.
///
/// Free of every binding this workspace's shells poll (`F1`, `F7`-`F9`, `Insert`, `Delete`, `]`,
/// numpad-multiply, the arrows, `ctrl+alt+c`) and on every layout. `F7` was the default until a
/// live run on 2026-08-25: `er-invasion-warp` polls `VK_F7` every frame in the same process. A
/// third-party mod can still claim this one.
pub(crate) const DEFAULT_TOGGLE_KEY_NAME: &str = "semicolon";

/// Below this separation, in metres, a target gets no path at all.
///
/// The game's own number: `MenuCommonParam` row 0's `compassEnemyHostInnerDistance` at `+0xa4`,
/// inside which an invader's compass marker for the host disappears; the engine squares it at
/// runtime in 1.16.2 `FUN_140775f30`. The compass compares in 2D (map-plane `dx`/`dy`) and has no
/// line-of-sight test; this compares in 3D, so a player far straight below still gets a route.
pub(crate) const DEFAULT_NEAR_SUPPRESS_METERS: f32 = 30.0;

/// How many remote players get a path: a full Seamless session's worth of phantoms.
pub(crate) const DEFAULT_MAX_TARGETS: usize = 6;

/// Length of the "no walkable route" arrow, in metres of world space.
pub(crate) const DEFAULT_ARROW_METERS: f32 = 3.0;

/// Metres between markers along a route.
pub(crate) const DEFAULT_MARKER_SPACING_METERS: f32 = 2.7;
const MIN_MARKER_SPACING_METERS: f32 = 0.5;

/// Most markers a single route's trail may hold.
pub(crate) const DEFAULT_MAX_MARKERS: usize = 144;

/// The value `params+0x20` takes for "no range limit" -- the engine's own initialiser writes
/// `0xbf800000`, which is `-1.0f`.
pub(crate) const UNLIMITED_SEARCH_RANGE: f32 = -1.0;

/// `params+0x24`: iterations the engine may spend. The engine's own default.
pub(crate) const DEFAULT_SEARCH_BUDGET: i32 = 100_000;

/// Metres of already-walked trail kept behind you before the stones are torn down. Not zero: a
/// trail that ends exactly at your feet reads as broken.
pub(crate) const DEFAULT_MARKER_KEEP_BEHIND_METERS: f32 = 12.0;

/// Markers spawned per roster pass (~a sixth of a second): a 48-marker trail appears from your
/// feet outwards over about two and a half seconds.
pub(crate) const DEFAULT_MARKERS_PER_PASS: usize = 3;

/// Item whose use toggles the overlay. Zero means hotkey only: binding a real consumable by
/// default would change that item for everyone who installs the DLL.
pub(crate) const DEFAULT_TRIGGER_ITEM_ID: i32 = 0;

const DEFAULT_CONFIG_TOML: &str = r#"# er-invasion-path standalone DLL configuration.
#
# Draws a walkable route from you to every other player in the session, on the ground, following
# the terrain. The route is the engine's own Havok-AI navmesh path -- the same graph the game's
# characters walk -- so it goes round cliffs and through doorways rather than through them.
#
# One path per player, each its own colour. The closer a player is, the bolder their path.
# A player the navmesh cannot reach from where you stand gets a glowing arrow out of your body
# pointing at them instead of a path.

# Key that toggles the overlay on and off. A NAME, not a number: ";", "]", "KP_Plus", "Insert".
# A raw virtual-key code such as 0xba is accepted too.
#
# Pick one no OTHER mod in your profile already reads. The default was F7 until a live run found
# er-invasion-warp polling F7 every frame -- the key warped the player instead of drawing a path,
# and nothing warned about it. The game's own bindings are not the only thing to avoid.
toggle_key = "semicolon"

# Item whose use ALSO toggles the overlay, by EquipParamGoods row id. 0 disables the item trigger
# and leaves the key as the only way in. Example: 2110 is Furlcalling Finger Remedy.
trigger_item_id = 0

# Players closer than this many metres get no path drawn. 30 is the game's own figure -- it is
# MenuCommonParam's compassEnemyHostInnerDistance, the range inside which an invader's compass
# marker for the host disappears.
#
# Measured in 3D, unlike the compass, which compares on the map plane only: someone five metres
# away and forty metres below you reads as five metres to the compass and loses their marker,
# which is the exact case where the walk down is the thing you needed drawing.
near_suppress_meters = 30.0

# A path at or inside this distance is drawn at full width and opacity.
bold_at_meters = 20.0
# A path at this distance is drawn at its faintest. Further than this stays at that faintest
# weight rather than vanishing, so "far away" and "no route" never look the same.
faint_at_meters = 150.0

# Most players to draw at once.
max_targets = 6

# Length in metres of the arrow drawn when no walkable route exists.
arrow_meters = 3.0

# Start with the overlay already on, instead of waiting for the first toggle.
start_enabled = false

# ---------------------------------------------------------------------------
# World markers: the game's OWN effects, spawned along the route on the ground.
#
# The imgui line above is drawn over the finished frame, so it does not go behind a hill and it
# never looks like part of the game. These are real engine effects: correct depth, correct light.
#
# 0 = off, and off is the default. This is the ONLY setting here that changes the game rather
# than just reading it, and it is unknown whether other players in a Seamless session can see
# the effects you spawn -- if they can, a trail pointing at an invader points back at you.
#
# Rainbow Stone effect ids, if you want a trail of the coloured stones:
#   302022  lingering coloured stone   <- the one you want; it stays on the ground
#   302020  held in hand
#   302021  projectile in flight
#   302023  burst on impact            (the last three are momentary: they flash and vanish)
#
# This file is re-read about once a second, so you can change the id with the game running and
# watch the difference immediately.
marker_fxr_id = 0

# One effect per player instead of one for everybody, assigned in the order players are tracked so
# a given player keeps the same stones for as long as they are in your session. Overrides
# marker_fxr_id when present. An FXR carries no tint -- SpawnFfxInstance's spare arguments feed
# time-of-day and weather, not colour -- so telling two players apart means two different effects,
# not two shades of one.
#
# EVERY id must be an effect that LINGERS. 302020 (held), 302021 (projectile) and 302023 (burst)
# are momentary Rainbow Stone stages: they flash once and vanish, so a player assigned one gets a
# trail that is not there -- which looks like the colours changing rather than like a broken
# marker. 302022, the lingering coloured stone, is the only one of the four that marks anything.
#
# THE GAME DOES NOT COLOUR ITS MULTIPLAYER ROLES WITH N EFFECTS. It tints a shared asset through a
# param: RoleParam.roleNameColor has exactly two values across all 49 rows, and the phantom body
# colour is PhantomParam RGB -- gold (200,120,80), red (255,40,40), blue (112,118,255). The Hunter
# is blue and still uses the GOLD sign effect. Looking for "N coloured role effects" finds nothing
# because there are none.
#
# What does exist, in rough order of how likely each is to work as a ground marker:
#
#   PROVEN free-standing and lingering, but only two colours. The whole visible summon sign IS the
#   effect -- CreateSignSfx builds a world matrix and spawns once, no mesh, no bone:
#     30001 / 30000 / 30003   gold-white co-op sign
#     30011 / 30010 / 30013   red invader sign
#   (30020..30061 are vow-rank variants pointing at PhantomParam rows that DO NOT EXIST -- DS3-era
#   dead data. Do not ship one untested.)
#
#   Full-body buff auras -- authored to render on a whole body rather than a weapon, so not bound
#   to weapon geometry:
#     301202 green (Greenburst Crystal Tear)   301252 silver (Silver-Pickled Fowl Foot)
#     301262 gold (Gold-Pickled Fowl Foot)     302152 Baldachin's Blessing
#
#   Weapon-grease enchant auras -- thirteen element colours, all looping by definition
#   (SpEffectVfxParam.midstSfxId) and naming no dummypoly. The catch: they are authored to coat a
#   WEAPON MESH, so whether they render at a bare world transform is unproven:
#     303001 fire     303011 lightning  303061 poison   303071 magic    303091 bleed
#     303101 sleep    303111 frost      303131 holy     303191 rot
#
# The log says which of these the engine even accepts: a spawn logs `bound=false` when the id is
# rejected or not resident, which is a different failure from an effect that spawns and is
# invisible. Sweep candidates and read the log rather than squinting at the ground.
#
# CANDIDATES FROM FILE SHAPE, untested on screen but promising on disk. 302464,
# 302465 and 302466 are 71056 / 71040 / 71056 bytes -- three near-identical files sharing 302022's
# s84005 resource family, and 302464 vs 302466 differ only at the id and then on a regular 64-byte
# stride. That is what a colour-table swap looks like: one effect authored in several colours.
# They are in sfxbnd_commoneffects, so they are already resident and spawnable with no patching.
#
# 302022 is listed FIRST on purpose: it is the one known to linger as a ground stone, so the first
# player always gets a working trail even if the other three turn out to be something else.
#
#   marker_fxr_ids = 302022, 302464, 302465, 302466

# The three spare arguments the spawn passes to the engine's effect-parameter builder. -1 is
# "unset", which is what the game itself passes for a one-shot. NOTHING here is known to change an
# effect's appearance -- they are exposed because they are the only per-instance inputs the spawn
# has, so they are the place to look for a solid colour instead of the Rainbow Stone's own cycling.
# Sweep them one at a time; the file is re-read every second.
marker_variant_a = -1
marker_variant_b = -1
marker_variant_c = -1

# Metres between markers along the route. Markers are spaced evenly along the PATH, not placed at
# navmesh corners, or a doorway would get six of them and open ground none.
marker_spacing_meters = 2.7

# Most markers one route's trail may hold.
max_markers = 144

# Metres of already-walked trail kept behind you before those stones are torn down. The markers
# you have passed are clutter; a few are kept so the trail does not appear to end at your feet.
marker_keep_behind_meters = 12.0

# Markers placed per pass (about six passes a second). The trail is laid from your feet outwards
# a few at a time rather than all at once, and laying STOPS the moment the route changes -- the
# far end of a route to somebody who is moving was never going to be where they are by the time
# you got there. Raise it for a trail that appears faster, lower it for one that creeps.
markers_per_pass = 3

# ---------------------------------------------------------------------------
# How hard the engine looks for a route. Both of these WERE copied from CS::CSAiFunc -- an NPC
# working out how to walk at something it can already see -- and that was the wrong place to copy
# from. A downward corkscrew has an enormous path length inside a tiny footprint, so an NPC-sized
# iteration budget is spent going round and round before it reaches the bottom, and the search
# reports "no route", which looks exactly like there not being one.
#
# These are the engine's OWN defaults now.

# Metres the search may range. 0 or negative = unlimited, which is what the engine itself sets.
search_range_meters = 0.0

# Iterations the search may spend. The engine's own default is 100000; CSAiFunc uses 800.
search_budget = 100000
"#;

impl PathConfig {
    /// The effect for a target holding palette slot `slot`, or `None` when markers are off. Wraps:
    /// with more players than effects, two share a look rather than one getting no trail.
    pub(crate) fn marker_fxr_for(&self, slot: usize) -> Option<u32> {
        if self.marker_fxr_ids.is_empty() {
            return None;
        }
        Some(self.marker_fxr_ids[slot % self.marker_fxr_ids.len()])
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PathConfig {
    pub(crate) config_path: PathBuf,
    pub(crate) toggle_key: VirtualKey,
    pub(crate) toggle_key_text: String,
    pub(crate) trigger_item_id: i32,
    pub(crate) near_suppress_meters: f32,
    pub(crate) bold_at_meters: f32,
    pub(crate) faint_at_meters: f32,
    pub(crate) max_targets: usize,
    pub(crate) arrow_meters: f32,
    pub(crate) start_enabled: bool,
    pub(crate) marker_spacing_meters: f32,
    pub(crate) max_markers: usize,
    pub(crate) markers_per_pass: usize,
    pub(crate) search_range_meters: f32,
    pub(crate) search_budget: i32,
    pub(crate) marker_keep_behind_meters: f32,
    /// Effects by palette slot. Empty means markers are off.
    pub(crate) marker_fxr_ids: Vec<u32>,
    /// The three spare spawn arguments, a lead on effect variants. See `sfx::SpawnVariant`.
    pub(crate) marker_variant: (i16, i16, i32),
}

/// The parsed config, plus the exact text it was parsed from, so a reload compares content: `mtime`
/// has one-second granularity on several filesystems and misses an edit saved within that second.
struct Loaded {
    config: Arc<PathConfig>,
    text: String,
}

static CONFIG: RwLock<Option<Loaded>> = RwLock::new(None);

fn config_path() -> PathBuf {
    PathBuf::from(CONFIG_FILE_NAME)
}

/// Strip an inline `#` comment and surrounding whitespace/quotes from a value.
fn scalar(raw: &str) -> &str {
    match raw.split_once('#') {
        Some((before, _)) => before,
        None => raw,
    }
    .trim()
    .trim_matches('"')
}

fn setting<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| scalar(value))
        })
}

/// A non-negative, finite float setting, or the default; a NaN distance would suppress every path.
fn positive_float(text: &str, key: &str, default: f32) -> f32 {
    setting(text, key)
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(default)
}

/// The configured search range, in the form the engine's parameter block wants.
///
/// The engine reads `params+0x20` with negative meaning unlimited; the config spells that `0`.
/// A malformed value also lands on unlimited: a tighter search than asked for reports "no route",
/// which reads as "you cannot walk there" rather than as a typo.
fn search_range(text: &str) -> f32 {
    match setting(text, "search_range_meters").and_then(|value| value.parse::<f32>().ok()) {
        Some(range) if range.is_finite() && range > 0.0 => range,
        _ => UNLIMITED_SEARCH_RANGE,
    }
}

/// The configured iteration budget, never zero or negative.
fn search_budget(text: &str) -> i32 {
    setting(text, "search_budget")
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|budget| *budget > 0)
        .unwrap_or(DEFAULT_SEARCH_BUDGET)
}

/// The per-slot effect list: `marker_fxr_ids` when present, else the single `marker_fxr_id` for
/// every target. Zero, the "no markers" value, is dropped rather than spawned.
fn marker_fxr_ids(text: &str) -> Vec<u32> {
    if let Some(list) = setting(text, "marker_fxr_ids") {
        let ids: Vec<u32> = list
            .split(',')
            .filter_map(|entry| entry.trim().parse::<u32>().ok())
            .filter(|id| *id > 0)
            .collect();
        if !ids.is_empty() {
            return ids;
        }
    }
    match setting(text, "marker_fxr_id").and_then(|value| value.parse::<u32>().ok()) {
        Some(id) if id > 0 => vec![id],
        _ => Vec::new(),
    }
}

fn parse_config(text: &str, path: PathBuf) -> PathConfig {
    let toggle_key_text = setting(text, "toggle_key")
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_TOGGLE_KEY_NAME)
        .to_owned();
    let toggle_key = match parse_key(&toggle_key_text) {
        Ok(key) => key,
        Err(error) => {
            let fallback = parse_key(DEFAULT_TOGGLE_KEY_NAME).expect("the built-in default parses");
            path_log(format_args!(
                "config: toggle_key {error}; falling back to {} ({DEFAULT_TOGGLE_KEY_NAME})",
                key_name(fallback)
            ));
            fallback
        }
    };
    let bold_at_meters = positive_float(text, "bold_at_meters", geometry::DEFAULT_BOLD_AT_METERS);
    let mut faint_at_meters =
        positive_float(text, "faint_at_meters", geometry::DEFAULT_FAINT_AT_METERS);
    if faint_at_meters <= bold_at_meters {
        // `boldness` treats an inverted pair as "always faintest".
        path_log(format_args!(
            "config: faint_at_meters ({faint_at_meters}) must exceed bold_at_meters \
             ({bold_at_meters}); using {}",
            geometry::DEFAULT_FAINT_AT_METERS
        ));
        faint_at_meters = bold_at_meters + geometry::DEFAULT_FAINT_AT_METERS;
    }
    PathConfig {
        config_path: path,
        toggle_key,
        toggle_key_text,
        trigger_item_id: setting(text, "trigger_item_id")
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(DEFAULT_TRIGGER_ITEM_ID),
        near_suppress_meters: positive_float(
            text,
            "near_suppress_meters",
            DEFAULT_NEAR_SUPPRESS_METERS,
        ),
        bold_at_meters,
        faint_at_meters,
        max_targets: setting(text, "max_targets")
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|count| *count > 0)
            .unwrap_or(DEFAULT_MAX_TARGETS),
        arrow_meters: positive_float(text, "arrow_meters", DEFAULT_ARROW_METERS),
        start_enabled: setting(text, "start_enabled").is_some_and(|value| value == "true"),
        // Floored: the resampler refuses a zero spacing, which would mean no markers.
        marker_spacing_meters: positive_float(
            text,
            "marker_spacing_meters",
            DEFAULT_MARKER_SPACING_METERS,
        )
        .max(MIN_MARKER_SPACING_METERS),
        max_markers: setting(text, "max_markers")
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|count| *count > 0)
            .unwrap_or(DEFAULT_MAX_MARKERS),
        markers_per_pass: setting(text, "markers_per_pass")
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|count| *count > 0)
            .unwrap_or(DEFAULT_MARKERS_PER_PASS),
        search_range_meters: search_range(text),
        search_budget: search_budget(text),
        marker_fxr_ids: marker_fxr_ids(text),
        marker_variant: (
            setting(text, "marker_variant_a")
                .and_then(|v| v.parse::<i16>().ok())
                .unwrap_or(-1),
            setting(text, "marker_variant_b")
                .and_then(|v| v.parse::<i16>().ok())
                .unwrap_or(-1),
            setting(text, "marker_variant_c")
                .and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(-1),
        ),
        marker_keep_behind_meters: positive_float(
            text,
            "marker_keep_behind_meters",
            DEFAULT_MARKER_KEEP_BEHIND_METERS,
        ),
    }
}

/// Read the file, writing the commented default when there is not one yet. A file that exists but
/// cannot be read (locked, mid-save) is `None`, so a reload skips it rather than reverting to
/// defaults.
fn read_source(path: &PathBuf) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let _ = fs::write(path, DEFAULT_CONFIG_TOML);
            Some(DEFAULT_CONFIG_TOML.to_owned())
        }
        Err(_) => None,
    }
}

/// Read the config, writing the commented default file when there is not one yet.
pub(crate) fn init_config() -> Arc<PathConfig> {
    config()
}

/// The config as it stands right now: a frame takes one snapshot, and a reload swaps in a new one
/// without disturbing holders of the old.
pub(crate) fn config() -> Arc<PathConfig> {
    if let Some(loaded) = CONFIG
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
    {
        return Arc::clone(&loaded.config);
    }
    let path = config_path();
    let text = read_source(&path).unwrap_or_else(|| DEFAULT_CONFIG_TOML.to_owned());
    let config = Arc::new(parse_config(&text, path));
    let mut slot = CONFIG.write().unwrap_or_else(|error| error.into_inner());
    // Another thread may have won the race; keep its config so two callers cannot disagree.
    let loaded = slot.get_or_insert(Loaded {
        config: Arc::clone(&config),
        text,
    });
    Arc::clone(&loaded.config)
}

/// What a re-read of the file means, given what was already loaded.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReloadOutcome {
    Unchanged,
    /// `previous_key_text` is `Some` only when the binding changed, the one change the key edge
    /// detector has to forget state for.
    Changed {
        previous_key_text: Option<String>,
    },
}

fn classify(
    previous_text: Option<&str>,
    previous_key_text: Option<&str>,
    text: &str,
    new_key_text: &str,
) -> ReloadOutcome {
    if previous_text == Some(text) {
        return ReloadOutcome::Unchanged;
    }
    ReloadOutcome::Changed {
        previous_key_text: previous_key_text
            .filter(|previous| *previous != new_key_text)
            .map(str::to_owned),
    }
}

/// What a reload did, so the caller can log it and react to a changed binding.
pub(crate) struct Reloaded {
    pub(crate) config: Arc<PathConfig>,
    /// The key that was bound, when the binding is what changed.
    pub(crate) previous_key_text: Option<String>,
}

/// Re-read the config file and swap it in if its contents changed; `None` when nothing changed or
/// the file is unreadable this instant. A malformed `toggle_key` is a change, to the built-in
/// default (see [`parse_config`]).
pub(crate) fn reload_if_changed() -> Option<Reloaded> {
    let path = config_path();
    let text = read_source(&path)?;
    // Compare under the read lock and parse nothing when the file is untouched.
    {
        let slot = CONFIG.read().unwrap_or_else(|error| error.into_inner());
        if slot.as_ref().is_some_and(|loaded| loaded.text == text) {
            return None;
        }
    }
    let config = Arc::new(parse_config(&text, path));
    let mut slot = CONFIG.write().unwrap_or_else(|error| error.into_inner());
    let outcome = classify(
        slot.as_ref().map(|loaded| loaded.text.as_str()),
        slot.as_ref()
            .map(|loaded| loaded.config.toggle_key_text.as_str()),
        &text,
        &config.toggle_key_text,
    );
    let ReloadOutcome::Changed { previous_key_text } = outcome else {
        // Another thread reloaded the identical text between the two locks.
        return None;
    };
    *slot = Some(Loaded {
        config: Arc::clone(&config),
        text,
    });
    Some(Reloaded {
        config,
        previous_key_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zero, "no world markers", is the shipped default: spawning is opt-in.
    const DEFAULT_MARKER_FXR_ID: u32 = 0;

    /// `302022` is the Rainbow Stone's lingering coloured stone, the one that stays on the ground.
    const DEFAULT_MARKER_FXR_IDS: [u32; 1] = [302_022];

    /// Rainbow Stone stages that flash and vanish: held, projectile, burst.
    const MOMENTARY_STAGES: [u32; 3] = [302_020, 302_021, 302_023];

    fn parse(text: &str) -> PathConfig {
        parse_config(text, PathBuf::from("test.toml"))
    }

    #[test]
    fn an_untouched_file_is_not_a_reload() {
        assert_eq!(
            classify(
                Some(DEFAULT_CONFIG_TOML),
                Some("semicolon"),
                DEFAULT_CONFIG_TOML,
                "semicolon"
            ),
            ReloadOutcome::Unchanged
        );
    }

    #[test]
    fn a_changed_binding_reports_what_it_was_bound_to_before() {
        let edited = DEFAULT_CONFIG_TOML.replace("semicolon", "F9");
        assert_eq!(
            classify(Some(DEFAULT_CONFIG_TOML), Some("semicolon"), &edited, "F9"),
            ReloadOutcome::Changed {
                previous_key_text: Some("semicolon".to_owned())
            }
        );
    }

    #[test]
    fn changing_a_setting_other_than_the_key_is_not_a_binding_change() {
        let edited = DEFAULT_CONFIG_TOML.replace("max_targets = 6", "max_targets = 3");
        assert_ne!(
            edited, DEFAULT_CONFIG_TOML,
            "the fixture must actually differ"
        );
        assert_eq!(
            classify(
                Some(DEFAULT_CONFIG_TOML),
                Some("semicolon"),
                &edited,
                "semicolon"
            ),
            ReloadOutcome::Changed {
                previous_key_text: None
            }
        );
    }

    #[test]
    fn the_very_first_read_counts_as_a_change() {
        assert_eq!(
            classify(None, None, DEFAULT_CONFIG_TOML, "semicolon"),
            ReloadOutcome::Changed {
                previous_key_text: None
            }
        );
    }

    #[test]
    fn a_malformed_key_reloads_to_the_default_rather_than_to_nothing() {
        let edited = DEFAULT_CONFIG_TOML.replace(
            "toggle_key = \"semicolon\"",
            "toggle_key = \"not-a-key-at-all\"",
        );
        assert_ne!(
            edited, DEFAULT_CONFIG_TOML,
            "the fixture must actually differ"
        );
        let parsed = parse(&edited);
        assert_eq!(
            parsed.toggle_key,
            parse_key(DEFAULT_TOGGLE_KEY_NAME).expect("the built-in default parses")
        );
    }

    /// The id the generated file tells the player to try.
    const RAINBOW_STONE_LINGERING_FXR_ID: u32 = 302_022;

    /// `CS::CSAiFunc`'s NPC-sized limits fail on spiral descents; see `navpath::SearchLimits`.
    #[test]
    fn the_shipped_limits_are_the_engines_own_not_the_npc_ones() {
        let parsed = parse(DEFAULT_CONFIG_TOML);
        assert_eq!(parsed.search_budget, DEFAULT_SEARCH_BUDGET);
        assert_eq!(parsed.search_budget, 100_000, "CSAiFunc's 800 is the bug");
        assert_eq!(parsed.search_range_meters, UNLIMITED_SEARCH_RANGE);
    }

    #[test]
    fn zero_range_becomes_the_engines_unlimited_sentinel() {
        let edited =
            DEFAULT_CONFIG_TOML.replace("search_range_meters = 0.0", "search_range_meters = 0");
        assert_eq!(parse(&edited).search_range_meters, UNLIMITED_SEARCH_RANGE);
    }

    #[test]
    fn a_real_range_is_passed_through() {
        let edited =
            DEFAULT_CONFIG_TOML.replace("search_range_meters = 0.0", "search_range_meters = 250.0");
        assert_eq!(parse(&edited).search_range_meters, 250.0);
    }

    #[test]
    fn a_broken_limit_falls_back_to_unlimited_never_to_a_smaller_search() {
        for bad in ["nonsense", "-5", "0.0"] {
            let edited = DEFAULT_CONFIG_TOML.replace(
                "search_range_meters = 0.0",
                &format!("search_range_meters = {bad}"),
            );
            assert_eq!(
                parse(&edited).search_range_meters,
                UNLIMITED_SEARCH_RANGE,
                "{bad}"
            );
        }
        for bad in ["nonsense", "0", "-1"] {
            let edited = DEFAULT_CONFIG_TOML
                .replace("search_budget = 100000", &format!("search_budget = {bad}"));
            assert_eq!(parse(&edited).search_budget, DEFAULT_SEARCH_BUDGET, "{bad}");
        }
    }

    #[test]
    fn no_default_effect_is_one_of_the_momentary_stages() {
        for id in DEFAULT_MARKER_FXR_IDS {
            assert!(
                !MOMENTARY_STAGES.contains(&id),
                "{id} flashes and vanishes; it cannot mark a trail"
            );
        }
    }

    #[test]
    fn the_shipped_file_quotes_the_effect_list_the_code_names() {
        let suggested = DEFAULT_MARKER_FXR_IDS
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        assert!(
            DEFAULT_CONFIG_TOML.contains(&suggested),
            "the generated config must name {suggested}"
        );
    }

    #[test]
    fn a_single_id_still_applies_to_every_target() {
        let edited = DEFAULT_CONFIG_TOML.replace("marker_fxr_id = 0", "marker_fxr_id = 302022");
        let parsed = parse(&edited);
        assert_eq!(parsed.marker_fxr_for(0), Some(302_022));
        assert_eq!(parsed.marker_fxr_for(3), Some(302_022));
    }

    #[test]
    fn each_palette_slot_gets_its_own_effect() {
        let edited = DEFAULT_CONFIG_TOML.replace(
            "marker_fxr_id = 0",
            // Momentary ids are fine here: this asserts slot assignment only.
            "marker_fxr_ids = 302022, 302020, 302021",
        );
        let parsed = parse(&edited);
        assert_eq!(parsed.marker_fxr_for(0), Some(302_022));
        assert_eq!(parsed.marker_fxr_for(1), Some(302_020));
        assert_eq!(parsed.marker_fxr_for(2), Some(302_021));
    }

    #[test]
    fn the_list_wraps_rather_than_running_out() {
        let edited =
            DEFAULT_CONFIG_TOML.replace("marker_fxr_id = 0", "marker_fxr_ids = 302022, 302020");
        let parsed = parse(&edited);
        assert_eq!(parsed.marker_fxr_for(2), parsed.marker_fxr_for(0));
        assert_eq!(parsed.marker_fxr_for(5), parsed.marker_fxr_for(1));
    }

    #[test]
    fn zeroes_are_dropped_from_the_list_rather_than_spawned() {
        let edited =
            DEFAULT_CONFIG_TOML.replace("marker_fxr_id = 0", "marker_fxr_ids = 0, 302022, 0");
        assert_eq!(parse(&edited).marker_fxr_ids, vec![302_022]);
    }

    #[test]
    fn markers_stay_off_when_neither_setting_names_an_effect() {
        assert!(parse(DEFAULT_CONFIG_TOML).marker_fxr_ids.is_empty());
        assert_eq!(parse(DEFAULT_CONFIG_TOML).marker_fxr_for(0), None);
    }

    #[test]
    fn the_shipped_file_quotes_the_lingering_stone_id_the_code_names() {
        assert!(
            DEFAULT_CONFIG_TOML.contains(&RAINBOW_STONE_LINGERING_FXR_ID.to_string()),
            "the generated config must name {RAINBOW_STONE_LINGERING_FXR_ID}"
        );
    }

    #[test]
    fn world_markers_are_off_until_the_player_asks_for_them() {
        assert_eq!(DEFAULT_MARKER_FXR_ID, 0);
        assert!(parse(DEFAULT_CONFIG_TOML).marker_fxr_ids.is_empty());
    }

    #[test]
    fn a_zero_spacing_is_floored_rather_than_obeyed() {
        let edited = DEFAULT_CONFIG_TOML.replace(
            &format!("marker_spacing_meters = {DEFAULT_MARKER_SPACING_METERS}"),
            "marker_spacing_meters = 0.0",
        );
        assert_ne!(
            edited, DEFAULT_CONFIG_TOML,
            "the fixture must actually differ"
        );
        assert!(parse(&edited).marker_spacing_meters >= 0.5);
    }

    #[test]
    fn the_shipped_default_file_parses_to_the_documented_defaults() {
        let parsed = parse(DEFAULT_CONFIG_TOML);
        assert_eq!(parsed.toggle_key_text, DEFAULT_TOGGLE_KEY_NAME);
        assert_eq!(parsed.trigger_item_id, DEFAULT_TRIGGER_ITEM_ID);
        assert_eq!(parsed.near_suppress_meters, DEFAULT_NEAR_SUPPRESS_METERS);
        assert_eq!(parsed.bold_at_meters, geometry::DEFAULT_BOLD_AT_METERS);
        assert_eq!(parsed.faint_at_meters, geometry::DEFAULT_FAINT_AT_METERS);
        assert_eq!(parsed.max_targets, DEFAULT_MAX_TARGETS);
        assert_eq!(parsed.arrow_meters, DEFAULT_ARROW_METERS);
        assert!(!parsed.start_enabled);
    }

    #[test]
    fn the_shipped_defaults_match_the_prose_in_the_shipped_file() {
        assert!(DEFAULT_CONFIG_TOML.contains(&format!(
            "near_suppress_meters = {DEFAULT_NEAR_SUPPRESS_METERS}"
        )));
        assert!(
            DEFAULT_CONFIG_TOML.contains(&format!("toggle_key = \"{DEFAULT_TOGGLE_KEY_NAME}\""))
        );
    }

    #[test]
    fn the_default_key_is_none_of_the_ones_this_workspace_already_polls() {
        const CLAIMED_BY_SIBLING_SHELLS: &[(&str, VirtualKey)] = &[
            ("er-invasion-warp F1", 0x70),
            ("er-invasion-warp F7", 0x76),
            ("er-invasion-warp F8", 0x77),
            ("er-invasion-warp F9", 0x78),
            ("er-invasion-warp Insert", 0x2d),
            ("er-invasion-warp Delete", 0x2e),
            ("er-invasion-warp ]", 0xdd),
            ("er-net-effects numpad *", 0x6a),
        ];
        let default = parse_key(DEFAULT_TOGGLE_KEY_NAME).expect("the default parses");
        for (owner, key) in CLAIMED_BY_SIBLING_SHELLS {
            assert_ne!(
                default, *key,
                "the default toggle key is already read by {owner}"
            );
        }
    }

    #[test]
    fn an_empty_file_still_yields_working_defaults() {
        let parsed = parse("");
        assert_eq!(parsed.toggle_key_text, DEFAULT_TOGGLE_KEY_NAME);
        assert_eq!(parsed.max_targets, DEFAULT_MAX_TARGETS);
        assert!(parsed.faint_at_meters > parsed.bold_at_meters);
    }

    #[test]
    fn settings_override_the_defaults() {
        let parsed = parse(
            "toggle_key = \"]\"\ntrigger_item_id = 2110\nnear_suppress_meters = 4.5\n\
             bold_at_meters = 8\nfaint_at_meters = 60\nmax_targets = 2\narrow_meters = 1.5\n\
             start_enabled = true\n",
        );
        assert_eq!(parsed.toggle_key, parse_key("]").expect("] is a key"));
        assert_eq!(parsed.trigger_item_id, 2110);
        assert_eq!(parsed.near_suppress_meters, 4.5);
        assert_eq!(parsed.bold_at_meters, 8.0);
        assert_eq!(parsed.faint_at_meters, 60.0);
        assert_eq!(parsed.max_targets, 2);
        assert_eq!(parsed.arrow_meters, 1.5);
        assert!(parsed.start_enabled);
    }

    #[test]
    fn an_unparseable_key_falls_back_instead_of_disabling_the_feature() {
        let parsed = parse("toggle_key = \"nonsense\"\n");
        assert_eq!(
            parsed.toggle_key,
            parse_key(DEFAULT_TOGGLE_KEY_NAME).expect("F7 is a key")
        );
    }

    #[test]
    fn a_commented_out_setting_is_not_a_setting() {
        let parsed = parse("# max_targets = 1\nmax_targets = 3 # trailing comment\n");
        assert_eq!(parsed.max_targets, 3);
    }

    #[test]
    fn nonsense_distances_do_not_reach_the_draw() {
        let parsed = parse("near_suppress_meters = -5\nbold_at_meters = nan\nmax_targets = 0\n");
        assert_eq!(parsed.near_suppress_meters, DEFAULT_NEAR_SUPPRESS_METERS);
        assert!(parsed.bold_at_meters.is_finite());
        assert_eq!(parsed.max_targets, DEFAULT_MAX_TARGETS);
    }

    #[test]
    fn an_inverted_distance_pair_is_repaired_rather_than_drawn() {
        let parsed = parse("bold_at_meters = 100\nfaint_at_meters = 10\n");
        assert!(
            parsed.faint_at_meters > parsed.bold_at_meters,
            "inverted thresholds would make every path draw at minimum weight"
        );
        let near = geometry::boldness(0.0, parsed.bold_at_meters, parsed.faint_at_meters);
        let far = geometry::boldness(1_000.0, parsed.bold_at_meters, parsed.faint_at_meters);
        assert!(near > far);
    }
}
