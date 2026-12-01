//! Import an Elden Ring build from an `er-build-planner` share link, into the character that is
//! already in the world.
//!
//! # Shape
//!
//! * A **fetch worker** does the blocking HTTPS get and parses the payload; it touches no game
//!   state, so it may block.
//! * A **game-thread step**, [`tick`], does everything else (catalog, grant, stats, spells,
//!   equipment all touch game state).
//!
//! Neither sleeps: the worker blocks in WinHTTP and [`tick`] re-checks its preconditions once a
//! frame (`scripts/check-no-timeouts.py`).
//!
//! # Callers
//!
//! * `er-build-import` -- a standalone ME3 shell that imports the build named in
//!   `er-quickload.toml` once a character is in the world.
//! * `er-quickload` -- the product DLL, whose System>Quit **Load Build from URL** row imports on
//!   demand.
//!
//! [`Phase`] is a state machine whose terminal states ([`Phase::Done`], [`Phase::Failed`]) are
//! ones [`request`] accepts, so a second import is an ordinary transition. Nothing resets it on a
//! timer.

#![cfg(windows)]

pub mod catalog;
pub mod character;
pub mod chr_name;
pub mod equip_native;
pub mod evict;
pub mod export;
pub mod export_doc;
pub mod face;
pub mod gaitem;
pub mod gem_mount;
pub mod grant;
pub mod native;
pub mod read_character;
pub mod reorder;
pub mod storage;
pub mod upload;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use er_build_import_core::equip::{
    CHR_ASM_SLOT_QUICK_BASE, Capacity, EquipLedger, PositionKind, PositionResult, equip_plan,
};
use er_build_import_core::{API_HOST, BuildDoc, build_path, class, model, plan::plan, stats};

use windows::Win32::System::LibraryLoader::GetModuleHandleW;

/// Config key naming the planner build to import, re-exported so callers cannot drift from the
/// parser.
pub use er_build_import_core::BUILD_URL_KEY;

/// The config file, beside the game executable.
pub const CONFIG_FILE_NAME: &str = "er-quickload.toml";

/// Identifies this client to the API owner, who runs the service for free.
pub(crate) const USER_AGENT: &str = "er-mods-rs build-import (+github.com/Banon-Labs)";

/// Log file name, used as the game-directory default when no launcher redirect is set.
const LOG_NAME: &str = "er-build-import.log";

// ------------------------------------------------------------------ state

/// Where the importer is, as one lock-free atomic shared by a menu row, the fetch worker and the
/// game task.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum Phase {
    /// Nothing in flight. The only phase [`request`] accepts.
    Idle = 0,
    /// A worker is blocked in WinHTTP.
    Fetching = 1,
    /// A build is parsed and waiting for the game thread to be able to apply it.
    Ready = 2,
    /// [`tick`] is inside the import.
    Importing = 3,
    /// The last import finished; the report went to whoever called [`tick`].
    Done = 4,
    /// The last request failed before anything was applied; [`take_error`] says why, once.
    Failed = 5,
}

impl Phase {
    fn from_code(code: usize) -> Phase {
        match code {
            1 => Phase::Fetching,
            2 => Phase::Ready,
            3 => Phase::Importing,
            4 => Phase::Done,
            5 => Phase::Failed,
            _ => Phase::Idle,
        }
    }
}

static PHASE: AtomicUsize = AtomicUsize::new(Phase::Idle as usize);
/// Non-zero while the pending request came from `er-quickload.toml` rather than a row press. Only
/// that kind is subject to the new-character refusal.
static REQUEST_IS_CONFIGURED: AtomicUsize = AtomicUsize::new(0);
/// `GameDataMan::play_time` sampled the first frame a player was in the world, or `UNSAMPLED`.
static FIRST_PRESENT_PLAY_TIME: AtomicUsize = AtomicUsize::new(UNSAMPLED_PLAY_TIME);

/// No reading yet. A real `play_time` (seconds) never reaches this.
const UNSAMPLED_PLAY_TIME: usize = usize::MAX;

/// Below this many seconds on the first frame in the world, the character was made just now.
///
/// Read at first presence, not at import time, so a player standing in the Chapel of Anticipation
/// while the fetch runs is still new. A loaded save is past this within its first minute.
const NEW_CHARACTER_PLAY_TIME_SECONDS: usize = 60;

/// `GameDataMan::play_time` right now, or `None` when the singleton is not up.
fn live_play_time_seconds() -> Option<u32> {
    use eldenring::cs::GameDataMan;
    use fromsoftware_shared::FromStatic;

    // Safety: the upstream singleton accessor answers `Err` before the singleton exists.
    let game_data_man = unsafe { GameDataMan::instance() }.ok()?;
    Some(game_data_man.play_time)
}

/// Whether the character in the world right now is one the player just created.
///
/// [`tick`] does not otherwise tell characters apart, so the configured build would land on a
/// character created seconds earlier (seen 2026-09-13). A player pressing `Load Build from URL` is
/// never refused; this applies only to the configured import.
fn character_was_just_created() -> bool {
    let sampled = FIRST_PRESENT_PLAY_TIME.load(Ordering::SeqCst);
    let seconds = if sampled == UNSAMPLED_PLAY_TIME {
        let Some(seconds) = live_play_time_seconds() else {
            // No reading is no evidence of safety; refusing is the recoverable choice.
            return true;
        };
        let seconds = seconds as usize;
        FIRST_PRESENT_PLAY_TIME.store(seconds, Ordering::SeqCst);
        seconds
    } else {
        sampled
    };
    seconds < NEW_CHARACTER_PLAY_TIME_SECONDS
}

/// The parsed build, handed from the fetch worker to the game task.
static DOC: Mutex<Option<BuildDoc>> = Mutex::new(None);

/// Why the last request failed, kept apart from the report so a failure is not read as zero counts.
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// What one completed import did, every field a read-back count.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// The build's own name, as the planner stored it.
    pub build_name: String,
    /// Items confirmed present in the inventory afterwards, out of those attempted.
    pub granted: (usize, usize),
    /// Equipment slots holding the requested param id afterwards, out of those requested.
    pub equipped: (usize, usize),
    /// Spells confirmed in a memory slot afterwards, out of those wanted.
    pub spells: (usize, usize),
    /// Physick tears confirmed in the flask afterwards, out of those wanted.
    pub physick: (usize, usize),
    /// Attributes still disagreeing with the build after the read-back.
    pub attributes_wrong: usize,
    /// Character level after the import, read back from the player's game data.
    pub level: i32,
    /// The name the character now has, when the import gave it one (read back from
    /// `PlayerGameData`). `None` otherwise.
    pub name: Option<String>,
    /// Names the catalog could not resolve to an item id.
    pub unresolved: usize,
    /// Items re-acquired into the build's order, out of those the character already held.
    ///
    /// Not part of [`Report::summary`], which answers whether the player got their build.
    pub reordered: (usize, usize),
    /// Equipment positions the build leaves empty that are empty afterwards, out of those it
    /// leaves empty.
    pub vacated: (usize, usize),
    /// Consumables destroyed to free a pot group the storage box would not take.
    ///
    /// Kept apart from [`Report::destroyed_gear`]: a shrunken pot stack versus a weapon that no
    /// longer exists.
    pub discarded: u32,
    /// Armaments, armour and talismans destroyed because the storage box would not take them.
    ///
    ///
    /// Each one is named individually and uncapped in the log.
    pub destroyed_gear: u32,
    /// Armaments, armour and talismans the build does not name that went to the storage box.
    pub evicted: u32,
    /// Gear the build does not name that is still on the character when the import is over.
    ///
    /// Read back out of the inventory, not inferred from what the sweep attempted.
    pub left_behind: usize,
    /// Equipment positions holding something the build did not put there, on a final independent
    /// read of every position the plan has an opinion about.
    ///
    /// Unlike [`Report::equipped`] (the equip pass scoring its own writes), measured last over the
    /// positions the build fills and leaves empty.
    pub misplaced: usize,
    /// Whether the character now wears the build's appearance, read back from `PlayerGameData`.
    /// False otherwise, including a build with no appearance.
    pub face: bool,
}

impl Report {
    /// Whether the import attempted nothing at all -- not whether it succeeded.
    ///
    /// All-zero denominators mean it set out to do nothing, which is what a build whose natives
    /// are all refused looks like (measured 2026-08-30 on 1.17: a 13,581-byte payload with 75
    /// armaments reported `import complete`).
    pub fn attempted_nothing(&self) -> bool {
        self.granted.1 == 0 && self.equipped.1 == 0 && self.spells.1 == 0 && self.physick.1 == 0
    }

    /// One line for a menu help field or a log: what a player wants to know is whether it worked.
    pub fn summary(&self) -> String {
        format!(
            "{}/{} items, {}/{} gear, {}/{} spells, RL{}{}{}{}{}",
            self.granted.0,
            self.granted.1,
            self.equipped.0,
            self.equipped.1,
            self.spells.0,
            self.spells.1,
            self.level,
            if self.attributes_wrong == 0 {
                String::new()
            } else {
                format!(", {} attributes WRONG", self.attributes_wrong)
            },
            // First: the only irreversible thing here. Silent at zero.
            if self.destroyed_gear == 0 {
                String::new()
            } else {
                format!(", {} piece(s) of gear DESTROYED", self.destroyed_gear)
            },
            // Gear not taken off, and gear put in the wrong place; silent at zero.
            match (self.left_behind, self.misplaced) {
                (0, 0) => String::new(),
                (left, 0) => format!(", {left} item(s) LEFT BEHIND"),
                (0, wrong) => format!(", {wrong} position(s) MISPLACED"),
                (left, wrong) =>
                    format!(", {left} item(s) LEFT BEHIND and {wrong} position(s) MISPLACED"),
            },
            // Only when the import changed it.
            match self.name.as_deref() {
                Some(name) => format!(", named {name:?}"),
                None => String::new(),
            }
        ) + if self.face { ", face" } else { "" }
    }
}

/// Current phase.
pub fn phase() -> Phase {
    Phase::from_code(PHASE.load(Ordering::SeqCst))
}

/// Take the reason the last request failed, clearing it.
///
///
/// Taken rather than peeked: the fetch fails asynchronously, so callers poll, and each failure
/// should be reported once.
pub fn take_error() -> Option<String> {
    LAST_ERROR.lock().ok().and_then(|mut guard| guard.take())
}

fn set_error(reason: String) {
    log_line(&format!("[build-import] FAILED: {reason}"));
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = Some(reason);
    }
    PHASE.store(Phase::Failed as usize, Ordering::SeqCst);
}

// ------------------------------------------------------------------ config

/// Read `build_url` out of the game-directory `er-quickload.toml`.
///
///
/// Parsing lives in `er-build-import-core`, which `cargo test` can reach.
pub fn configured_build_url() -> Option<String> {
    let path = er_game_base::log::game_directory_path()?.join(CONFIG_FILE_NAME);
    let contents = std::fs::read_to_string(path).ok()?;
    er_build_import_core::build_url_from_config(&contents).map(str::to_owned)
}

/// Whether the game-directory `er-quickload.toml` asks the standalone shell to export one build link
/// at character load. Never consulted by the product DLL -- see
/// [`er_build_import_core::EXPORT_ON_LOAD_KEY`].
pub fn configured_export_on_load() -> bool {
    let Some(path) = er_game_base::log::game_directory_path() else {
        return false;
    };
    let Ok(contents) = std::fs::read_to_string(path.join(CONFIG_FILE_NAME)) else {
        return false;
    };
    er_build_import_core::config_flag(&contents, er_build_import_core::EXPORT_ON_LOAD_KEY)
}

// ------------------------------------------------------------------ request

/// Why [`request`] refused. A refusal never changes [`phase`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RequestError {
    /// A fetch or import is already in flight.
    Busy,
    /// The URL carries no `?b=<id>`. The self-contained `?i=` form needs no network at all and is
    /// not supported here.
    NoShareId,
}

impl core::fmt::Display for RequestError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            RequestError::Busy => write!(f, "a build import is already in flight"),
            RequestError::NoShareId => {
                write!(
                    f,
                    "that link carries no ?b=<id> (the ?i= form is not supported)"
                )
            }
        }
    }
}

/// Start importing the build named by `url`. Returns as soon as the worker is spawned; the game
/// thread must keep calling [`tick`] for the import to actually happen.
///
/// Safe to call from any thread, including a menu action handler: nothing here touches game state.
pub fn request(url: &str) -> Result<(), RequestError> {
    let Some(share_id) = er_build_import_core::share_id_from_url(url) else {
        return Err(RequestError::NoShareId);
    };
    // Claim Idle/Done/Failed -> Fetching atomically; losing means another caller owns the machine.
    let claimed = [Phase::Idle, Phase::Done, Phase::Failed]
        .into_iter()
        .any(|from| {
            PHASE
                .compare_exchange(
                    from as usize,
                    Phase::Fetching as usize,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
        });
    if !claimed {
        return Err(RequestError::Busy);
    }
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = None;
    }
    let share_id = share_id.to_owned();
    std::thread::spawn(move || {
        if std::panic::catch_unwind(|| fetch_inner(&share_id)).is_err() {
            set_error("fetch worker PANICKED".to_owned());
        }
    });
    Ok(())
}

/// Start importing the build configured in `er-quickload.toml`, if there is one. Returns `Ok(false)`
/// when the key is absent, which is the normal state for a player who has not set one.
pub fn request_configured() -> Result<bool, RequestError> {
    let Some(url) = configured_build_url() else {
        log_line(&format!(
            "[build-import] no `{BUILD_URL_KEY}` in {CONFIG_FILE_NAME} -- nothing to import"
        ));
        return Ok(false);
    };
    let outcome = request(&url).map(|()| true);
    if outcome.is_ok() {
        // Marks the request as the configured kind. Set after the claim so a losing race cannot
        // relabel a player's request.
        REQUEST_IS_CONFIGURED.store(1, Ordering::SeqCst);
    }
    outcome
}

/// The fetch proper. Runs on the worker thread; touches no game state.
fn fetch_inner(share_id: &str) {
    log_line(&format!("[build-import] fetch start, build {share_id}"));
    log_line(&format!(
        "[build-import] GET https://{API_HOST}{}",
        build_path(share_id)
    ));

    let body = match er_game_base::http::get(API_HOST, &build_path(share_id), USER_AGENT) {
        Ok(body) => body,
        Err(err) => return set_error(format!("fetch: {err}")),
    };
    log_line(&format!("[build-import] fetch ok, {} bytes", body.len()));

    let mut doc = match model::parse(&body) {
        Ok(doc) => doc,
        Err(err) => return set_error(format!("parse: {err}")),
    };

    let armour: usize = doc.protectors.values().map(|part| part.slots.len()).sum();
    log_line(&format!(
        "[build-import] parsed name={:?} class={:?} rl={:?} weaponUpgrade={}",
        doc.name,
        doc.character_class,
        doc.stats.get("rl"),
        doc.weapon_upgrade
    ));
    log_line(&format!(
        "[build-import] slots armaments={} spells={} talismans={} armour={} tools={}",
        doc.inventory.slots.len(),
        doc.spells.slots.len(),
        doc.talismans.slots.len(),
        armour,
        doc.items.tools.slots.len()
    ));

    // The level is derived from the eight attributes, not trusted; the derivation lives in the
    // host-testable `er_build_import_core::stats`. Only the reporting is here.
    let normalised = match stats::normalise(&mut doc) {
        Ok(normalised) => normalised,
        Err(err) => return set_error(err.to_string()),
    };

    // The class floor: a starting class's base attributes are its minimum (a Vagabond below 14
    // strength summed two short and derived 148 instead of 150). `ApplyMainPlayerStats` does not
    // clamp (`er_build_import_core::stats`), so what was raised is named.
    match &normalised.floor {
        stats::Floor::Class { name, archetype } if normalised.raised.is_empty() => {
            log_line(&format!(
                "[build-import] floor: {name} (archetype {archetype}, CharaInitParam {}) -- every \
                 attribute is at or above its class base",
                class::chara_init_param_row(*archetype)
            ));
        }
        stats::Floor::Class { name, archetype } => {
            log_line(&format!(
                "[build-import] floor: {name} (archetype {archetype}, CharaInitParam {}) -- {} \
                 attribute(s) BELOW the class base, raised to it. The build is not legal as \
                 written and the level it claims already counts these points.",
                class::chara_init_param_row(*archetype),
                normalised.raised.len()
            ));
            for raised in &normalised.raised {
                log_line(&format!(
                    "[build-import]   RAISED {}: {} -> {} (class base)",
                    class::attribute_name(raised.key),
                    raised.was,
                    raised.now
                ));
            }
        }
        stats::Floor::Unnamed => log_line(
            "[build-import] floor: the build names no class, so there is no base to raise to. \
             The attributes stand as the payload gave them -- no default class is invented.",
        ),
        stats::Floor::Unrecognised(name) => log_line(&format!(
            "[build-import] floor: the build names {name:?}, which is not a class this build \
             knows -- most likely the game grew one. No base to raise to, so the attributes \
             stand as the payload gave them."
        )),
    }

    match normalised.claimed {
        Some(claimed) if claimed != normalised.level => log_line(&format!(
            "[build-import] level: attributes sum to {}, so RL {}. The payload CLAIMS RL \
             {claimed}, which disagrees with its own stat block by {}. Importing the \
             attributes, which are what actually get applied.",
            normalised.total,
            normalised.level,
            (claimed - normalised.level).abs()
        )),
        _ => log_line(&format!(
            "[build-import] level: {} - {} = {}, matches the payload",
            normalised.total,
            stats::CLASS_INVARIANT,
            normalised.level
        )),
    }

    match DOC.lock() {
        Ok(mut slot) => {
            *slot = Some(doc);
            PHASE.store(Phase::Ready as usize, Ordering::SeqCst);
            log_line("[build-import] build handed to the game task");
        }
        Err(_) => set_error("the build slot is poisoned".to_owned()),
    }
}

// ------------------------------------------------------------------ game thread

/// One frame of the importer. Does nothing until a build is [`Phase::Ready`] and the game can take
/// it, then runs the whole import once and returns the report.
///
/// # Safety
///
/// Game task thread only. Every step is precondition-checked, but the thread cannot be verified.
pub unsafe fn tick() -> Option<Report> {
    if phase() != Phase::Ready {
        return None;
    }
    if !catalog::params_ready() {
        return None;
    }
    // Safety: game thread; the helper is fault-checked and returns false at the title screen.
    if !unsafe { grant::player_present() } {
        return None;
    }
    if REQUEST_IS_CONFIGURED.load(Ordering::SeqCst) != 0 && character_was_just_created() {
        REQUEST_IS_CONFIGURED.store(0, Ordering::SeqCst);
        let _ = DOC.lock().map(|mut slot| slot.take());
        set_error(format!(
            "REFUSED: the character in the world has under {NEW_CHARACTER_PLAY_TIME_SECONDS}s of \
             play time, so it was created just now rather than loaded. A `{BUILD_URL_KEY}` in \
             {CONFIG_FILE_NAME} rebuilds whichever character reaches the world first, and \
             rewriting a character the player is still making is never what that was for. Load an \
             existing character to import into it, or press `Load Build from URL` on this one."
        ));
        return None;
    }
    let doc = DOC.lock().ok().and_then(|mut slot| slot.take())?;
    REQUEST_IS_CONFIGURED.store(0, Ordering::SeqCst);
    // Claim the run before doing it: a panic must not leave the task retrying every frame.
    PHASE.store(Phase::Importing as usize, Ordering::SeqCst);

    // Safety: the caller's contract (game task thread) carries through.
    let report = unsafe { import_now(&doc) };
    match report {
        // Nothing was attempted: a failure, with the names. See `Report::attempted_nothing`.
        Some(report) if report.attempted_nothing() => {
            let inert = native::inert();
            let named = if inert.is_empty() {
                "no native was recorded inert, so the cause is upstream of the address resolver \
                 -- an empty catalog or an unreadable payload"
                    .to_owned()
            } else {
                format!(
                    "{} game function(s) are refused on this build (only 2.7.2.0 is measured) and \
                     every call to them was skipped: {}",
                    inert.len(),
                    inert.join(", ")
                )
            };
            set_error(format!(
                "the import applied NOTHING -- {}. The build was decoded and planned; it could \
                 not be written. {}",
                report.summary(),
                named
            ));
            Some(report)
        }
        Some(report) => {
            PHASE.store(Phase::Done as usize, Ordering::SeqCst);
            log_line(&format!(
                "[build-import] import complete: {}",
                report.summary()
            ));
            Some(report)
        }
        None => {
            set_error(
                "the message repository was unavailable, so no catalog could be built".to_owned(),
            );
            None
        }
    }
}

/// The import proper: catalog, plan, grant, equip, physick, great rune, class, stats, spells.
///
/// # Safety
///
/// Game task thread, params streamed, character in the world -- all three checked by [`tick`].
unsafe fn import_now(doc: &BuildDoc) -> Option<Report> {
    let module_base = module_base();
    let msg = catalog::msg_repository()?;

    // Safety: params_ready() proved the tables are streamed and `msg` came from the singleton.
    let (catalog, stats, quivers) = unsafe { catalog::build_from_game(msg, module_base) };
    log_line(&format!(
        "[build-import] catalog: {} named, {} unnamed, {} goods rows are spells, \
         {} ashes have no gem that draws an icon (their badge renders the `ICON` placeholder)",
        stats.named, stats.unnamed, stats.spell_rows, stats.iconless_ashes
    ));
    // Inertness detectors: a zero on either means the goods param table did not read, which is
    // otherwise invisible (no pot group freed, every consumable one copy).
    log_line(&format!(
        "[build-import] catalog: {} goods rows are pot-capped, {} declare a hold limit (maxNum) \
         -- a consumable is granted that many, capped at 99, and reconciled rather than added",
        stats.pot_capped_rows, stats.max_held_rows
    ));
    // Ammunition is subtracted from the armament catalog, so zero means the split did not happen
    // and every arrow is still filed under `Kind::Weapon`. The installed 1.17 table has 73.
    log_line(&format!(
        "[build-import] catalog: {} EquipParamWeapon rows are ammunition (weaponCategory 13/14) \
         -- granted at their own EquipParamWeapon.maxArrowQuantity, not at maxNum",
        stats.ammo_rows
    ));
    // The offset alarm: two independent fields classify the same rows, so non-zero means one is
    // read from the wrong place.
    if stats.ammo_classification_disagreements > 0 {
        log_line(&format!(
            "[build-import] catalog: WRONG-OFFSET ALARM -- {} weapon row(s) are ammunition by \
             weaponCategory (+0xE6) but not by wepType (+0x1A6), or the reverse. Those two \
             offsets describe the same 73 rows on every build measured, so a disagreement means \
             one of them is no longer the field it is named after; treat every ammunition \
             quantity below as unverified",
            stats.ammo_classification_disagreements
        ));
    }

    // Names resolving to more than one row, reported at build time.
    let collisions = catalog.collisions();
    if collisions.is_empty() {
        log_line("[build-import] catalog: every name resolves to exactly one id");
    } else {
        log_line(&format!(
            "[build-import] catalog: {} name(s) resolve to MORE THAN ONE id -- the grant check \
             counts all of them, so holding any one counts as holding the item",
            collisions.len()
        ));
        // Uncapped: a truncated list sorted by (kind, name) once showed only `[error]` rows.
        for (kind, name, ids) in &collisions {
            let rendered: Vec<String> = ids.iter().map(|id| format!("0x{id:08X}")).collect();
            log_line(&format!(
                "[build-import]   COLLIDING NAME [{}] {:?} -> {}",
                kind.label(),
                name,
                rendered.join(", ")
            ));
        }
    }

    let planned = plan(doc, &catalog);
    let equips = equip_plan(doc, &catalog, Capacity::default());
    log_line(&format!(
        "[build-import] planned: {} grants, {} unresolved, {} equip positions, {} spells to \
         memorise, {} rejected",
        planned.grants.len(),
        planned.unresolved.len(),
        equips.occupied(),
        equips.spells.len(),
        equips.rejected.len()
    ));
    for position in equips.positions() {
        log_line(&format!("[build-import]   PLAN {}", position.describe()));
    }
    // "Why is this inventory item not worn": usually the planner never marked it equipped.
    let carried = doc
        .inventory
        .slots
        .iter()
        .filter(|slot| slot.equip_index.is_none())
        .count();
    if carried > 0 {
        log_line(&format!(
            "[build-import] the build marks {} of {} armaments as equipped; the other {carried} \
             are CARRIED ONLY and will be granted, not worn",
            doc.inventory.slots.len() - carried,
            doc.inventory.slots.len()
        ));
    }
    for missing in planned.unresolved.iter().take(12) {
        log_line(&format!(
            "[build-import]   UNRESOLVED {} {:?}",
            missing.kind.label(),
            missing.name
        ));
    }
    // A build can name two items for one position (the planner leaves the old row flagged); the
    // planner's rendering picks the winner, and the loser is logged.
    for contest in equips.contested.iter().take(12) {
        log_line(&format!(
            "[build-import]   CONTESTED {} -> {:?}, dropping {:?}",
            contest.position, contest.winner, contest.losers
        ));
    }

    let mut report = Report {
        build_name: doc.name.clone(),
        unresolved: planned.unresolved.len(),
        ..Report::default()
    };

    // Safety: game thread, character loaded (checked by the caller), verified RVAs.
    let outcome = unsafe { grant::grant_all(module_base, &planned.grants) };
    report.granted = (outcome.confirmed, outcome.attempted);
    report.discarded = outcome.discarded_to_free_pots;
    log_line(&format!(
        "[build-import] GRANTED: {}/{} confirmed AT THE REQUESTED QUANTITY ({} short, {} missing \
         entirely, {} already held and left alone)",
        outcome.confirmed,
        outcome.attempted,
        outcome.short.len(),
        outcome.missing.len(),
        outcome.already_held
    ));
    // Pulled items were the player's own copies; deposited ones were unwanted pot-group members.
    // Both are reversible. An unreachable box is said, since zero-and-unable is not
    // zero-and-nothing-to-do.
    if !outcome.storage_available {
        log_line(
            "[build-import] STORAGE: unreachable this run -- an item already in the box was \
             granted as a new copy instead of moved back, and no pot group could be freed",
        );
    } else if outcome.pulled_from_storage > 0 || outcome.deposited_to_storage > 0 {
        log_line(&format!(
            "[build-import] STORAGE: {} item(s) moved back out of the box instead of duplicated, \
             {} deposited into it to free pot-group capacity",
            outcome.pulled_from_storage, outcome.deposited_to_storage
        ));
    }
    // The irreversible count, always on its own line.
    if outcome.discarded_to_free_pots > 0 {
        log_line(&format!(
            "[build-import] DISCARDED: {} consumable(s) were DESTROYED, not stored. The storage \
             box refused them -- it was already at their maxRepositoryNum -- and their pot group \
             was what stopped the build's own pots from being carried. Nothing else this import \
             did is irreversible; this is",
            outcome.discarded_to_free_pots
        ));
    }
    // Short is not missing; printed first.
    for short in outcome.short.iter().take(12) {
        log_line(&format!(
            "[build-import]   SHORT {:?} item 0x{:08X}: {} of {} requested{}",
            short.label,
            short.item_id,
            short.held,
            short.requested,
            // A pot-capped shortfall names its cause; it recurs until the player carries more
            // vessels.
            match short.pot_group {
                Some(group) => format!(
                    " -- pot group {group} is full; the ceiling is the number of Cracked Pots \
                     the character carries, not something the import can raise"
                ),
                None => String::new(),
            }
        ));
    }
    for id in outcome.missing.iter().take(12) {
        log_line(&format!("[build-import]   MISSING item id 0x{id:08X}"));
    }

    // Armaments, read back off the minted instance: quantity cannot see an ash or a level, which
    // live on the gaitem. The arts id is what `GetSwordArtsParamForWeapon` reports.
    let wanted_ashes = planned
        .grants
        .iter()
        .filter(|grant| grant.weapon_skill != er_build_import_core::plan::NO_SKILL)
        .count();
    let ashes_mounted = outcome
        .armaments
        .iter()
        .filter(|arm| arm.wanted_gem.is_some() && arm.has_ash())
        .count();
    log_line(&format!(
        "[build-import] ARMAMENTS (read back off the gaitem): {ashes_mounted}/{wanted_ashes} ashes \
         mounted, {} armaments the build names -- {} minted, {} already in the pockets and \
         adopted rather than duplicated",
        outcome.armaments.len(),
        outcome.armaments.len() - outcome.armaments_adopted,
        outcome.armaments_adopted
    ));
    for arm in &outcome.armaments {
        log_line(&format!(
            "[build-import]   ARMAMENT {:?} item 0x{:08X} invIdx {} gem {} -> arts {} | +{} -> +{}",
            arm.label,
            arm.item_id,
            arm.inventory_index,
            arm.wanted_gem
                .map_or_else(|| "none".to_owned(), |row| row.to_string()),
            arm.arts_id
                .map_or_else(|| "NONE".to_owned(), |id| id.to_string()),
            arm.wanted_level,
            arm.level,
        ));
    }
    for arm in outcome.armaments_missing_their_ash() {
        log_line(&format!(
            "[build-import]   ASH NOT MOUNTED on {:?}: asked for gem {:?}, the instance reports no              sword-arts row",
            arm.label, arm.wanted_gem
        ));
    }

    // Between the grant and the equip: reorder, vacate, evict, so a re-import replaces the
    // previous build's worn gear and order instead of adding beside it.
    //
    // `apply_build_order` runs first: it takes worn items off to move them (a worn entry is named
    // by `EquipGameData.equipmentItemIdxList`) and does not put them back. The vacate then clears
    // what the build wants bare after everything that could disturb it.
    if let Some(egd) = unsafe { grant::equip_game_data() } {
        // Safety: game thread, character in the world (the caller proved it), grants applied.
        let reordered = unsafe { reorder::apply_build_order(module_base, egd, &planned.grants) };
        log_line(&format!("[build-import] {}", reordered.summary()));
        for (label, why) in reordered.declined.iter().take(12) {
            log_line(&format!("[build-import]   NOT REORDERED {label:?}: {why}"));
        }
        // A boxed item that did not come back costs the player something; never folded.
        for (label, deposited, retrieved) in &reordered.stranded {
            log_line(&format!(
                "[build-import]   STRANDED {label:?}: {deposited} went into the storage box and                  {retrieved} came back. The rest is in the box and can be collected at any grace"
            ));
        }
        // Repeats the grant ledger cannot see: `plan::plan` grants a talisman or armour piece one
        // each however often the build lists it, and the check asks for at least one. Measured on
        // build `b36964c2314bc5`, 2026-09-22: 493 of 493 confirmed while 80 talismans covered 72
        // names and 80 armour pieces 39.
        if reordered.repeats > 0 {
            log_line(&format!(
                "[build-import] REORDER SHORTFALL: the build lists {} more cop(ies) of gear than                  the character holds entries for. Armaments are minted one per listing, talismans                  and armour are granted one each however many times the build names them, so a                  build listing a talisman five times leaves the character holding it once",
                reordered.repeats
            ));
        }
        report.reordered = (reordered.restamped, reordered.attempted);

        let vacancies = equips.vacancies();
        // Safety: as above; the vacate pass reads every position back rather than counting calls.
        let vacated = unsafe { equip_native::vacate_all(module_base, egd, &vacancies) };
        log_line(&format!("[build-import] {}", vacated.summary()));
        for (kind, slot, holding) in vacated.still_occupied.iter().take(12) {
            log_line(&format!(
                "[build-import]   STILL WORN {} (slot {slot}): the build leaves this position                  empty and it holds {holding}",
                kind.label()
            ));
        }
        for (kind, slot) in vacated.unproven.iter().take(12) {
            log_line(&format!(
                "[build-import]   VACANCY UNPROVEN {} (slot {slot}): nothing on this build can                  read the position back, so whether it is empty is unknown",
                kind.label()
            ));
        }
        report.vacated = (vacated.cleared + vacated.already_empty, vacated.attempted);

        // Last of the three, before the equip: deposits shift the inventory indices the equip
        // resolves. Gear the previous build wore in a position the new build also names is still
        // worn here; the pass takes it off itself.
        //
        // An allowance, not a set of ids: the build asks for counts (five Crimson Seed
        // Talismans). `er_build_import_core::sweep::Allowance` spends one per copy and takes
        // `outcome.armaments` because minted copies are named by gaitem handle. The
        // classification is host-tested against the invariant.
        //
        // Quiver rows are excluded: a build keeps ammo in `items.ammo` with no inventory list
        // (build `b36964c2314bc5`, 2026-09-22: 68 of 68 surplus entries were quivers, 5785 arrows
        // dropped). Zero rows means the weapon table did not read, so it is logged.
        let ammunition = quivers.rows();
        let allowance = evict::allowance_for(
            &planned.grants,
            &outcome.armaments,
            ammunition.iter().copied(),
        );
        // Safety: game thread, character in the world, and the vacate above has run.
        let evicted = unsafe { evict::unlisted_gear(module_base, egd, &allowance) };
        log_line(&format!("[build-import] {}", evicted.summary()));
        log_line(&format!(
            "[build-import] EVICT SPARES AMMUNITION: {} EquipParamWeapon row(s) are quivers and \
             are outside this pass -- a build names at most the four it has nocked, so counting \
             the rest against its allowance would put them on the ground. A zero here is the \
             weapon table failing to read, not a character with no arrows",
            allowance.ammunition_rows()
        ));
        // One line each, uncapped: gear the build does not name still on the character.
        for (item, why) in &evicted.left_behind_names {
            log_line(&format!("[build-import]   LEFT BEHIND {item}: {why}"));
        }
        // The sweep deposited or destroyed the copy this import made: the natives resolve by item
        // id and cannot tell two copies apart.
        for item in &evicted.pinned_lost_names {
            log_line(&format!(
                "[build-import]   EVICTED THE BUILD'S OWN {item}: this import made or adopted this \
                 exact copy and it is no longer in the inventory"
            ));
        }
        if evicted.reconciles() {
            log_line(
                "[build-import] EVICT RECONCILED: the character holds no gear the build does not \
                 ask for",
            );
        }
        // Dropped items, named so the player can pick them up.
        for (item, quantity) in &evicted.dropped {
            log_line(&format!(
                "[build-import]   DROPPED {item} x{quantity}: the storage box would not take it, \
                 so it is on the ground where the character is standing, whole -- same upgrade \
                 level, same Ash of War"
            ));
        }
        // Destroyed items, named one by one.
        for (item, quantity, ash) in &evicted.discarded {
            log_line(&format!(
                "[build-import]   DESTROYED {item} x{quantity}: the storage box would not take it \
                 and already holds two or more of the same item. {}",
                if *ash {
                    "Its Ash of War was taken off first and is back in the inventory"
                } else {
                    "It had no Ash of War to recover"
                }
            ));
        }
        for (item, why) in &evicted.refused {
            log_line(&format!("[build-import]   NOT EVICTED {item}: {why}"));
        }
        // Kept because the build asked for it.
        for item in &evicted.kept_names {
            log_line(&format!("[build-import]   KEPT {item}"));
        }
        report.evicted = evicted.deposited_items;
        report.left_behind = evicted.left_behind;
        report.destroyed_gear = evicted.discarded_items;
    }

    // What each armament slot should hold, computed once for two jobs: which minted copy goes in
    // which hand, and the post-import read-back.
    let wants = er_build_import_core::plan::equipped_armament_skills(doc, &catalog);

    // Equip only what was granted; the outcome separates "not held" from real equip failures.
    if let Some(egd) = unsafe { grant::equip_game_data() } {
        // The ledger is opened over the plan before anything is written, so positions the pass
        // never reaches stay in the denominator.
        let mut ledger = EquipLedger::new(&equips);

        // The gaitem handles the grant minted, joined to the slots that should wear them.
        let mut instances = equip_native::WornInstances::new(&outcome.armaments, &wants);
        let mintable = instances.available();

        // Safety: game thread, character loaded, items granted above.
        let worn =
            unsafe { equip_native::equip_all(module_base, egd, &mut ledger, &mut instances) };

        // How each position was resolved: a minted handle names one instance, an item id names the
        // lowest-filed copy. Armament fallbacks are listed (only armaments have indistinguishable
        // copies); the rest are counted.
        let armament_fallbacks = worn
            .by_item_id
            .iter()
            .filter(|(kind, ..)| *kind == PositionKind::Armament);
        log_line(&format!(
            "[build-import] EQUIP RESOLUTION: {} position(s) found by minted gaitem handle, \
             {} by item id ({} of them armaments, where the id cannot tell copies apart); \
             {mintable} armament handle(s) were available",
            worn.by_handle,
            worn.by_item_id.len(),
            armament_fallbacks.clone().count()
        ));
        for (_, slot, item_id, why) in armament_fallbacks.take(12) {
            log_line(&format!(
                "[build-import]   ARMAMENT BY ITEM ID slot {slot} item 0x{item_id:08X} -- {why}; \
                 this position may hold a copy carrying another ash"
            ));
        }
        // An upgraded variant substituted for the build's row, said out loud so it is not
        // mistaken for a wrong item.
        for (kind, slot, wanted, held) in worn.by_upgrade_variant.iter().take(12) {
            log_line(&format!(
                "[build-import]   UPGRADED ROW {} slot {slot}: the build names 0x{wanted:08X}, \
                 the character owns 0x{held:08X} -- the same item at another upgrade level, so \
                 that is what was equipped",
                kind.label()
            ));
        }
        // Refused collisions: which slot kept the item and which position went without.
        if worn.index_collisions.is_empty() {
            log_line(
                "[build-import] EQUIP COLLISIONS: none -- every position named its own inventory entry",
            );
        } else {
            log_line(&format!(
                "[build-import] EQUIP COLLISIONS: {} position(s) REFUSED because an earlier slot \
                 already wears that exact inventory entry; equipping it again would have stripped \
                 the earlier slot",
                worn.index_collisions.len()
            ));
            for (slot, item_id, item_idx, held_by) in worn.index_collisions.iter().take(12) {
                log_line(&format!(
                    "[build-import]   COLLISION slot {slot} item 0x{item_id:08X} invIdx {item_idx} \
                     is already worn in slot {held_by}"
                ));
            }
        }

        // The final sweep: per-position read-backs only prove their own write landed.
        if worn.stripped_after_verifying.is_empty() {
            log_line(
                "[build-import] EQUIP FINAL SWEEP: no position that read back correctly was \
                 taken back off before the pass ended",
            );
        } else {
            log_line(&format!(
                "[build-import] EQUIP FINAL SWEEP: {} position(s) read back CORRECTLY and no \
                 longer hold that item -- something later in the pass took them back off",
                worn.stripped_after_verifying.len()
            ));
            for (slot, expected, actual) in worn.stripped_after_verifying.iter().take(12) {
                log_line(&format!(
                    "[build-import]   STRIPPED slot {slot} expected {expected} but holds {actual}"
                ));
            }
        }
        // The right armament at a different level: counted as placed, but logged.
        for (slot, expected, actual) in worn.level_differences.iter().take(12) {
            log_line(&format!(
                "[build-import]   LEVEL slot {slot}: the right armament at another upgrade level \
                 -- placed {expected}, holds {actual}"
            ));
        }

        if worn.no_inventory {
            log_line(
                "[build-import] EQUIP: the inventory pointer was null, so NOTHING was attempted",
            );
        }
        if !worn.unresolved_natives.is_empty() {
            // Named one by one: each is a constant to re-measure on that build.
            log_line(&format!(
                "[build-import] EQUIP: NOTHING WAS ATTEMPTED -- {} game function(s) are refused \
                 on the running build (only 2.7.2.0 is measured): {}. Every planned position is \
                 recorded as not attempted rather than dropped from the denominator.",
                worn.unresolved_natives.len(),
                worn.unresolved_natives.join(", ")
            ));
        }
        for (slot, permitted) in &worn.gate {
            log_line(&format!("[build-import]   gate(slot {slot}) = {permitted}"));
        }
        for (slot, expected, actual) in &worn.mismatches {
            log_line(&format!(
                "[build-import]   SLOT {slot} expected {expected} but holds {actual}"
            ));
        }

        // The read-back that answers the player's question. Grant and equip can both pass while
        // a hand holds a bare twin, so this walks slot -> gaitem handle -> instance -> gem -> arts.
        let mut correct = 0usize;
        let mut asked = 0usize;
        for want in &wants {
            let Some(gem) = (want.weapon_skill != er_build_import_core::plan::NO_SKILL)
                .then_some(want.weapon_skill & !er_build_import_core::plan::GEM_ITEM_CATEGORY)
            else {
                continue;
            };
            asked += 1;
            let wanted_arts = catalog::arts_row_for_gem(gem);
            // Safety: game thread, character in the world -- the caller's own preconditions.
            let worn_arm = unsafe { read_character::worn_armament(module_base, want.slot) };
            let held = worn_arm.and_then(|arm| arm.arts_id);
            let held_name = held.and_then(|arts| {
                // Safety: `msg` is the live repository this import already read from.
                unsafe {
                    catalog::name_for(
                        er_build_import_core::catalog::Kind::AshOfWar,
                        msg,
                        module_base,
                        arts,
                    )
                }
            });
            // Which armament the plan put here: a different item id is another armament; the right
            // id with the wrong arts row is another copy of it.
            let planned_item = er_build_import_core::equip::armament_planner_index(want.slot)
                .and_then(|index| equips.armaments.get(index as usize))
                .and_then(|entry| entry.as_ref())
                .map(|item| item.item_id);
            let verdict = match (wanted_arts, held) {
                (Some(wanted), Some(got)) if wanted == got => {
                    correct += 1;
                    "OK"
                }
                (_, None) if worn_arm.is_none() => "EMPTY -- no armament is worn in this slot",
                (_, None) => "NOT MOUNTED -- the worn armament reports no sword-arts row",
                // Compared without the upgrade level (the id's last two digits).
                _ if worn_arm.map(read_character::WornArmament::armament_identity)
                    != planned_item.map(|id| id / 100 * 100) =>
                {
                    "WRONG ARMAMENT -- the worn item id is not the one the plan placed in this slot"
                }
                // Same item id, wrong arts row: another copy, or an armament that takes no ash
                // (`EquipParamWeapon::canGemBeChanged` gates the read, so a mounted gem is
                // ignored).
                _ => "WRONG COPY OR NO GEM SLOT -- the right armament, carrying the wrong ash",
            };
            // The level off the worn instance; `GetReinforcement` is not it (it read 25 for a
            // session of +0 weapons).
            let worn_item = worn_arm.map_or_else(
                || "none".to_owned(),
                |arm| format!("0x{:08X} (+{})", arm.item_id, arm.level()),
            );
            log_line(&format!(
                "[build-import]   ASH slot {} {:?} wants {:?} (gem {gem} -> arts {:?}); \
                 worn item {worn_item} holds arts {:?} {:?} -- {verdict}",
                want.slot, want.weapon, want.art, wanted_arts, held, held_name
            ));
        }
        log_line(&format!(
            "[build-import] EQUIPPED ASHES (read back from the worn armament): \
             {correct}/{asked} correct"
        ));
        for (slot, id, idx, got) in &worn.dispatch {
            // Both ids in the same base; `-1` is empty.
            log_line(&format!(
                "[build-import]   QUICK/POUCH/RUNE slot {slot} (index {}) item 0x{id:08X} \
                 invIdx {idx} -> the position reads back {} ({})",
                slot - CHR_ASM_SLOT_QUICK_BASE,
                if *got < 0 {
                    "EMPTY".to_owned()
                } else {
                    format!("0x{got:08X}")
                },
                if *got == *id as i32 { "OK" } else { "WRONG" }
            ));
        }
        for id in worn.not_in_inventory.iter().take(12) {
            log_line(&format!("[build-import]   NOT-IN-INVENTORY 0x{id:08X}"));
        }
        // What the position holds instead of the wanted row, e.g. an upgraded flask.
        for (slot, wanted, actual) in worn.position_holds_instead.iter().take(12) {
            log_line(&format!(
                "[build-import]   POSITION slot {slot} wanted 0x{wanted:08X} and no row of that \
                 item is in the inventory; the position itself holds {}",
                if *actual < 0 {
                    "nothing".to_owned()
                } else {
                    format!("0x{actual:08X}")
                }
            ));
        }

        // Physick: log what the flask held before.
        // Safety: game thread, character loaded.
        let before = unsafe { equip_native::read_physick(module_base, egd) };
        let wanted_tears: Vec<(&str, u32)> = equips
            .physick
            .iter()
            .flatten()
            .map(|t| (t.name.as_str(), t.item_id))
            .collect();
        let filled = unsafe { equip_native::fill_physick(module_base, egd, &equips.physick) };
        let after = unsafe { equip_native::read_physick(module_base, egd) };
        report.physick = (filled.unwrap_or(0), wanted_tears.len());
        // `UNREADABLE` is not empty: `-1` is the flask's own empty, so a refusal must not render
        // as it.
        let render = |flask: Option<[i32; 2]>| match flask {
            Some(values) => format!("{:?}", values.map(|value| format!("0x{value:08X}"))),
            None => "UNREADABLE (GetPhysicTearBySlot is refused on this build)".to_owned(),
        };
        log_line(&format!(
            "[build-import] PHYSICK: {} verified out of {}. wants {:?}; flask was {} -> now {} \
             (-1 = empty)",
            match filled {
                Some(filled) => filled.to_string(),
                None => "UNVERIFIABLE -- the tears were written, the read-back native is \
                         unavailable, so 0"
                    .to_owned(),
            },
            wanted_tears.len(),
            wanted_tears,
            render(before),
            render(after)
        ));
        // The physick is the one planned position `equip_all` does not own, recorded here from the
        // read-back above.
        for (index, tear) in equips.physick.iter().enumerate() {
            let Some(tear) = tear else { continue };
            let expected = tear.item_id as i32;
            let result = match after.and_then(|flask| flask.get(index).copied()) {
                Some(actual) if actual == expected => PositionResult::Verified,
                Some(actual) => PositionResult::Mismatch { expected, actual },
                // Written, unprovable: not `Mismatch { actual: -1 }`, which would claim empty.
                None => PositionResult::NotAttempted(
                    "the tear was written but GetPhysicTearBySlot is refused on the running \
                     build, so nothing read it back",
                ),
            };
            if !ledger.record_kind(PositionKind::Physick, index, result) {
                log_line(&format!(
                    "[build-import] ACCOUNTING BUG: physick {index} was written but the plan \
                     never listed it"
                ));
            }
        }

        // Great rune: read the equipped rune back and light the rune arc.
        if let Some(rune) = equips.great_rune.as_ref() {
            // Safety: game thread; a native getter plus one bool in live save data.
            let equipped = unsafe { equip_native::equipped_great_rune(module_base, egd) };
            let active = unsafe { character::activate_rune_arc() };
            log_line(&format!(
                "[build-import] GREAT RUNE: {:?} -> GetEquippedGreatrune reports {}, \
                 runeArcActive={active}",
                rune.name,
                match equipped {
                    Some(equipped) => equipped.to_string(),
                    None => "NOTHING -- the getter is refused on the running build".to_owned(),
                }
            ));
        }

        // The one line, reconciled against the plan, naming every position that did not end up
        // holding the build's item.
        let counts = ledger.counts();
        report.equipped = (counts.verified + counts.already, counts.planned);
        log_line(&format!(
            "[build-import] EQUIP LEDGER: {}",
            ledger.headline()
        ));
        // The subtraction: planned minus verified minus each casualty, from the same ledger as the
        // headline so the two cannot disagree.
        log_line(&format!(
            "[build-import] EQUIP BALANCE: {}",
            ledger.balance(worn.stripped_after_verifying.len())
        ));
        for failure in ledger.failures() {
            log_line(&format!("[build-import]   NOT EQUIPPED: {failure}"));
        }

        // Measured last, over both halves, from the plan: the ledger reads at write time and the
        // vacate pass precedes the equip, so neither sees a later displacement.
        //
        // Safety: game thread, character in the world, `egd` live.
        let placement = unsafe {
            equip_native::audit_placement(
                module_base,
                egd,
                &equips.positions(),
                &equips.vacancies(),
            )
        };
        log_line(&format!("[build-import] {}", placement.summary()));
        for (kind, slot, expected, actual) in &placement.misplaced {
            log_line(&format!(
                "[build-import]   MISPLACED {} (slot {slot}): the build asks for {expected} and \
                 the position holds {actual}",
                kind.label()
            ));
        }
        for (kind, slot) in &placement.unreadable {
            log_line(&format!(
                "[build-import]   PLACEMENT UNPROVEN {} (slot {slot}): nothing on this build can \
                 read the position back, so whether it holds the build's item is unknown",
                kind.label()
            ));
        }
        // Named as a disagreement, not a wrong weapon: `ChrAsm` lags the equipment entries (on
        // 2026-09-11 it called three correct armaments wrong).
        for (slot, mirror, equipment) in &placement.mirror_disagreements {
            log_line(&format!(
                "[build-import]   MIRROR LAG slot {slot}: `ChrAsm` still reports {mirror} while \
                 the equipment entries report {equipment}. The equipment entries are what the \
                 equip wrote, so an ash read-back for this slot is reading a stale weapon"
            ));
        }
        report.misplaced = placement.misplaced.len() + placement.unreadable.len();
        if placement.reconciles() {
            log_line(
                "[build-import] PLACEMENT RECONCILED: every position the build has an opinion \
                 about holds what it asks for",
            );
        }
    }

    // Class before stats: the level-up menu derives its floors from the archetype's CharaInitParam
    // row.
    if let Some(pgd) = unsafe { character::player_game_data() } {
        match doc.character_class.as_deref() {
            Some(class) => match unsafe { character::set_class(pgd, class) } {
                Some((wanted, got)) => log_line(&format!(
                    "[build-import] CLASS: {class} -> archetype {wanted}, read back {got} ({})",
                    if wanted == got { "OK" } else { "MISMATCH" }
                )),
                None => log_line(&format!("[build-import] CLASS: unrecognised {class:?}")),
            },
            None => log_line("[build-import] CLASS: build names none, left alone"),
        }

        // Name before the stats, so the rename shows on the frame `ApplyMainPlayerStats` redraws.
        //
        // `CS::PlayerGameData::CopyChrName` is the sole writer of the name. It does not write the
        // save: ProfileSummary and the `.sl2` take it from `PlayerGameData` at the next save (under
        // the product DLL, the System>Quit "Save Game" row).
        //
        // Safety: game thread, character in the world (gated by the caller), `pgd` read above.
        let named = unsafe { chr_name::adopt_build_name(module_base, pgd, &doc.name) };
        report.name = named.adopted().map(str::to_owned);
        log_line(&format!("[build-import] NAME: {}", named.label()));

        // The appearance, beside the name: identity, in `PlayerGameData`, through one native.
        // Visible without a reload: `CS::PlayerIns::PrePhysicsSafe1` re-applies the face when the
        // generation stamp the native bumps changes (see `face`'s module header).
        //
        // Safety: game thread, character in the world (gated by the caller), `pgd` read above.
        let face = unsafe {
            face::adopt_build_face(
                module_base,
                pgd,
                doc.appearance().ok().map(|found| &found.sliders),
            )
        };
        report.face = face.adopted();
        log_line(&format!("[build-import] APPEARANCE: {}", face.label()));

        // Safety: game thread, character in the world (gated by the caller).
        match unsafe { character::apply_stats(module_base, pgd, doc) } {
            Some(stats) => {
                report.level = stats.level.1;
                report.attributes_wrong = stats.wrong.len();
                log_line(&format!(
                    "[build-import] STATS: level {} -> {} ({} attributes wrong after read-back)",
                    stats.level.0,
                    stats.level.1,
                    stats.wrong.len()
                ));
                for (name, want, got) in &stats.wrong {
                    log_line(&format!(
                        "[build-import]   {name}: wanted {want}, holds {got}"
                    ));
                }
                if stats.is_correct() {
                    log_line("[build-import] STATS: every attribute matches the build");
                }
            }
            // Said, not skipped: an inert stat pass must not read as a clean import.
            None => log_line(
                "[build-import] STATS: NOT APPLIED -- the level/attribute natives are refused on \
                 the running build (only 2.7.2.0 is measured). The character keeps the stats it \
                 had.",
            ),
        }
    }

    // Spells last: ApplyMainPlayerStats recomputes the memory-slot count from Mind.
    if let Some(egd) = unsafe { grant::equip_game_data() } {
        // Safety: game thread, character loaded.
        match unsafe { character::memorise_spells(module_base, egd, &equips.spells) } {
            Some(spells) => {
                report.spells = (spells.verified, spells.wanted);
                log_line(&format!(
                    "[build-import] SPELLS (read back): {}/{} memorised, capacity {}, {} over \
                     capacity, {} old slot(s) cleared first, {} NOT THE BUILD'S",
                    spells.verified,
                    spells.wanted,
                    spells.capacity,
                    spells.over_capacity,
                    spells.cleared,
                    spells.stale
                ));
                // The clear's two failure shapes, which a per-slot read-back cannot see.
                if spells.clear_declined {
                    log_line(
                        "[build-import]   SPELLS: the build names no spells, so nothing was \
                         cleared -- an absent `spells` key and an empty one are the same payload, \
                         and so is a build whose every spell was rejected by the catalog.",
                    );
                } else if spells.stale > 0 {
                    log_line(&format!(
                        "[build-import]   SPELLS: {} slot(s) past the build's list are still \
                         occupied -- the character keeps spells the build did not ask for.",
                        spells.stale
                    ));
                }
                for (slot, expected, actual) in &spells.mismatches {
                    log_line(&format!(
                        "[build-import]   SPELL slot {slot} expected {expected} but holds {actual}"
                    ));
                }
            }
            None => log_line(&format!(
                "[build-import] SPELLS: NOT MEMORISED -- the spell natives have no verified \
                 mapping for the running build. {} spell(s) in the build were left unmemorised.",
                equips.spells.len()
            )),
        }
    }

    Some(report)
}

/// Base address of the loaded game image.
fn module_base() -> usize {
    // Safety: a null module name asks for the process image, which always exists.
    unsafe { GetModuleHandleW(None) }
        .map(|handle| handle.0 as usize)
        .unwrap_or_default()
}

/// Append one line to the log beside the game executable, flushing immediately.
///
///
/// Per line, so a worker that dies partway leaves its evidence. `er_game_base::log` rotates the
/// previous run's log aside on first write.
pub fn log_line(line: &str) {
    er_game_base::log::append_line(&log_path(), format_args!("{line}"));
}

/// Where this run's import report lands: the artifact directory the launcher named, else beside the
/// game executable.
///
///
/// `er_game_base::log::begin_fresh_run` rotates `<name>` to `<name>.prev` on each process's first
/// write, so the report belongs with its run. Public because the standalone shell's panic hook
/// writes into the same file. With no env var set the report stays beside `eldenring.exe`.
pub fn log_path() -> PathBuf {
    // The knob is spelled inline: `scripts/er-artifact-redirect-audit.py` discovers launcher knobs
    // by this call shape with a string literal.
    er_game_base::log::redirected_artifact_path("ER_QUICKLOAD_BUILD_IMPORT_LOG_PATH", LOG_NAME)
}
