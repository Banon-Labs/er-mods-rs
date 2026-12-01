//! Turning the live character into an `er-build-planner` share link.
//!
//! The same shape as [`crate::request`]/[`crate::tick`] with the slow half at the back: the `?i=`
//! share format carries the whole build in the URL (LZUTF8 over base64 over JSON), so nothing is
//! fetched. The game-thread step reads the character (microseconds of getters); a worker encodes,
//! copies and opens it (`ShellExecuteW` -> `winebrowser` -> `xdg-open` -> a browser).
//!
//! # The in-flight latch must lose to the player
//!
//! A press during an export is refused, or two workers race for the clipboard, but a flag alone
//! can strand the row. [`export_latch_is_stale`] answers from live evidence:
//!
//! * [`Phase::Reading`] is claimed by the per-frame game step; still `Reading` after
//!   [`STALE_TICKS`] of its ticks means it never will be.
//! * [`Phase::Opening`] belongs to a worker counted in `WORKERS_ALIVE` (released by a `Drop`
//!   guard, so a panic releases it too); `Opening` with no worker is unowned.
//!
//! Without proof of life the press wins: the worst case is two browser tabs, not a dead row.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::read_character::CharacterRead;

/// How many game-thread ticks may pass with a request unclaimed before it is considered stranded.
///
/// A count of ticks that ran, not a duration. Generous because the first frames after a menu
/// opens are the busiest.
pub const STALE_TICKS: usize = 240;

/// Where an export is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum Phase {
    /// Nothing in flight.
    Idle = 0,
    /// A press has asked; the game-thread step has not picked it up yet.
    Reading = 1,
    /// A worker holds the document and is encoding / copying / opening.
    Opening = 2,
    /// The last export finished. Not "busy".
    Done = 3,
    /// The last export failed; [`take_error`] says why, once.
    Failed = 4,
}

impl Phase {
    fn from_code(code: usize) -> Phase {
        match code {
            1 => Phase::Reading,
            2 => Phase::Opening,
            3 => Phase::Done,
            4 => Phase::Failed,
            _ => Phase::Idle,
        }
    }

    /// Whether a press may claim the machine from here.
    fn accepts_request(self) -> bool {
        matches!(self, Phase::Idle | Phase::Done | Phase::Failed)
    }
}

static PHASE: AtomicUsize = AtomicUsize::new(Phase::Idle as usize);
/// Ticks the game-thread step has run, ever.
static TICKS: AtomicUsize = AtomicUsize::new(0);
/// [`TICKS`] as it stood when the pending request was latched.
static REQUEST_TICK: AtomicUsize = AtomicUsize::new(0);
/// Workers currently inside [`spawn_worker`], released by a `Drop` guard even on panic.
static WORKERS_ALIVE: AtomicUsize = AtomicUsize::new(0);
/// The finished URL, for the caller that wants to log or show it.
static LAST_URL: Mutex<Option<String>> = Mutex::new(None);
/// Why the last export failed.
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);
/// Where the pending export writes its planner document instead of a link
/// ([`request_document`]).
static DOCUMENT_PATH: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// Current phase.
pub fn phase() -> Phase {
    Phase::from_code(PHASE.load(Ordering::SeqCst))
}

/// Take the reason the last export failed, clearing it (asynchronous, so polled, like the import).
pub fn take_error() -> Option<String> {
    LAST_ERROR.lock().ok().and_then(|mut slot| slot.take())
}

/// Take the URL the last export produced.
pub fn take_url() -> Option<String> {
    LAST_URL.lock().ok().and_then(|mut slot| slot.take())
}

fn set_error(reason: String) {
    crate::log_line(&format!("[build-export] FAILED: {reason}"));
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = Some(reason);
    }
    PHASE.store(Phase::Failed as usize, Ordering::SeqCst);
}

/// Whether a busy-looking latch cannot be shown to be live.
///
/// `true` only on positive evidence that nothing owns the phase.
pub fn export_latch_is_stale() -> bool {
    match phase() {
        // Unclaimed after this many chances.
        Phase::Reading => {
            TICKS
                .load(Ordering::SeqCst)
                .saturating_sub(REQUEST_TICK.load(Ordering::SeqCst))
                >= STALE_TICKS
        }
        // Owned only by a thread that is not running.
        Phase::Opening => WORKERS_ALIVE.load(Ordering::SeqCst) == 0,
        _ => false,
    }
}

/// One line describing the latch, for the debug log.
pub fn export_latch_state() -> String {
    format!(
        "phase={:?} ticks={} request_tick={} workers_alive={}",
        phase(),
        TICKS.load(Ordering::SeqCst),
        REQUEST_TICK.load(Ordering::SeqCst),
        WORKERS_ALIVE.load(Ordering::SeqCst),
    )
}

/// Force the machine back to idle. Called when a press finds a stale latch, and when the Quit
/// dialog is rebuilt.
pub fn reset() {
    PHASE.store(Phase::Idle as usize, Ordering::SeqCst);
    REQUEST_TICK.store(TICKS.load(Ordering::SeqCst), Ordering::SeqCst);
}

/// Why [`request`] refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RequestError {
    /// An export is still running, proven.
    Busy,
}

impl core::fmt::Display for RequestError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            RequestError::Busy => write!(f, "an export is already running"),
        }
    }
}

/// Ask for an export. Returns as soon as the request is latched; the game thread must keep calling
/// [`tick`] for anything to happen.
///
/// Safe to call from any thread, including a menu action handler: nothing here touches game state.
pub fn request() -> Result<(), RequestError> {
    request_with(None)
}

fn request_with(document: Option<std::path::PathBuf>) -> Result<(), RequestError> {
    if !phase().accepts_request() {
        return Err(RequestError::Busy);
    }
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = None;
    }
    REQUEST_TICK.store(TICKS.load(Ordering::SeqCst), Ordering::SeqCst);
    // Set before the phase moves, so the game step cannot claim the request first.
    if let Ok(mut slot) = DOCUMENT_PATH.lock() {
        *slot = document;
    }
    PHASE.store(Phase::Reading as usize, Ordering::SeqCst);
    Ok(())
}

/// Ask for an export whose planner document is written to `path` as JSON, in place of a link.
///
///
/// For tooling that stores the build itself (the portrait batch). No network, clipboard or
/// browser. Written beside `path` and renamed, so it appears whole.
pub fn request_document(path: std::path::PathBuf) -> Result<(), RequestError> {
    request_with(Some(path))
}

/// Write `doc` to `path` through a sibling file and a rename.
fn write_document(
    doc: &er_build_export::BuildExportDoc,
    path: &std::path::Path,
) -> Result<usize, String> {
    let json = serde_json::to_string(doc)
        .map_err(|err| format!("could not encode the document: {err}"))?;
    let partial = path.with_extension("partial");
    std::fs::write(&partial, &json)
        .map_err(|err| format!("could not write {}: {err}", partial.display()))?;
    std::fs::rename(&partial, path)
        .map_err(|err| format!("could not rename {} into place: {err}", partial.display()))?;
    Ok(json.len())
}

/// What one completed export did, measured from the encoded document.
#[derive(Clone, Debug, Default)]
pub struct ExportReport {
    /// The character's name, as the link will carry it.
    pub character: String,
    /// Every category the link carries, counted off the encoded document (see
    /// [`er_build_export::model::WrittenCategories`]).
    pub written: er_build_export::model::WrittenCategories,
    /// Equipment slots holding an item whose id resolved to no name.
    pub unnamed: usize,
    /// Carried items left out by design (see `read_character::read_carried`).
    pub skipped_goods: usize,
    pub skipped_ammunition: usize,
    /// Characters in the finished URL.
    pub url_len: usize,
    /// Whether the URL reached the clipboard, and whether a browser accepted it.
    pub clipboard: bool,
    pub opened: bool,
}

impl ExportReport {
    /// One line for a menu help field or a log.
    ///
    /// Every category is printed with its count, zeros included, and the two skipped on purpose
    /// are named as skipped, so a category that stops being written shows as `0`.
    pub fn summary(&self) -> String {
        let written = &self.written;
        format!(
            "wrote {} armaments, {} armour, {} talismans, {} spells, {} quickbar, {} pouch, \
             {} ammo, {} physick{}{}; skipped {} carried goods and {} carried ammunition rows \
             (not exported by design) -> {} char link{}{}",
            written.armaments,
            written.protectors,
            written.talismans,
            written.spells,
            written.quickbar,
            written.pouch,
            written.ammo,
            written.physick,
            if written.great_rune {
                ", great rune"
            } else {
                ""
            },
            if written.sliders { ", face" } else { "" },
            self.skipped_goods,
            self.skipped_ammunition,
            self.url_len,
            if self.clipboard { ", copied" } else { "" },
            if self.opened { ", opened" } else { "" },
        )
    }
}

/// What the worker must be able to do, supplied by the caller.
///
///
/// The clipboard and browser belong to Windows, and this crate links into several DLLs, so they
/// are passed in as function pointers from callers that already declare the `windows` features.
#[derive(Clone, Copy)]
pub struct Sinks {
    /// Put the URL on the clipboard. Returns whether it landed. `None` when there is no clipboard.
    pub clipboard: Option<fn(&str) -> bool>,
    /// Hand the URL to the OS to open. Returns whether it was accepted. `None` means no browser,
    /// which is not a failed export.
    pub open: Option<fn(&str) -> bool>,
}

impl Sinks {
    /// Sinks for a log-only caller: the harness DLL.
    #[must_use]
    pub const fn log_only() -> Self {
        Self {
            clipboard: None,
            open: None,
        }
    }
}

/// One frame of the exporter. Does nothing until a press has asked and the game can be read.
///
///
/// Returns the report only once the worker has finished; `None` in between.
///
/// # Safety
///
/// Game task thread. Every step is precondition-checked, but the thread cannot be verified.
pub unsafe fn tick(sinks: Sinks) -> Option<ExportReport> {
    TICKS.fetch_add(1, Ordering::SeqCst);
    if phase() != Phase::Reading {
        return None;
    }
    if !crate::catalog::params_ready() {
        return None;
    }
    // Safety: game thread; the helper is fault-checked and returns false at the title screen.
    if !unsafe { crate::grant::player_present() } {
        return None;
    }
    let msg = crate::catalog::msg_repository()?;
    // Safety: game thread, character present.
    let egd = unsafe { crate::grant::equip_game_data() }?;
    let module_base = crate::module_base();

    // Safety: game task thread, params streamed, character in the world -- all three just checked.
    let Some(read) = (unsafe { crate::read_character::read_character(module_base, msg, egd) })
    else {
        set_error("the character could not be read".to_owned());
        return None;
    };
    crate::log_line(&format!(
        "[build-export] read character={:?} class={:?} armaments={} armour={} talismans={} \
         spells={} quickbar={} pouch={} worn_ammo={} tears={} rune={:?} 2h={} flasks={}+{} \
         upgrade={:?} unnamed={} whole_inventory={} ammunition_skipped={} \
         goods_carried_not_exported={}",
        read.name,
        read.character_class,
        read.armaments.len(),
        read.protectors.len(),
        read.talismans.len(),
        read.spells.len(),
        read.quickbar.iter().flatten().count(),
        read.pouch.iter().flatten().count(),
        read.ammo.iter().flatten().count(),
        read.crystal_tears.iter().flatten().count(),
        read.great_rune,
        read.two_handing,
        read.flask_crimson,
        read.flask_cerulean,
        read.weapon_upgrade,
        read.unnamed_slots,
        read.read_whole_inventory,
        read.carried_ammunition,
        read.carried_goods,
    ));
    // Per-armament levels and the appearance, on their own line.
    crate::log_line(&format!(
        "[build-export] worn or ash-carrying armaments (name, +level, equip slot, ash, gaitem \
         handle) {:?}; face data {}",
        read.armaments
            .iter()
            .filter(|item| item.weapon_art.is_some() || item.equip_index.is_some())
            .map(|item| {
                (
                    item.name.as_str(),
                    item.upgrade,
                    item.equip_index,
                    item.weapon_art.as_deref(),
                    item.gaitem_handle.map(|handle| format!("{handle:#010x}")),
                )
            })
            .collect::<Vec<_>>(),
        match read.face_data.as_deref() {
            Some(bytes) => format!("{} bytes", bytes.len()),
            None => "NOT READ".to_owned(),
        }
    ));

    PHASE.store(Phase::Opening as usize, Ordering::SeqCst);
    spawn_worker(read, sinks);
    None
}

/// Hand the finished document to a worker for the parts that must not run on the game thread.
fn spawn_worker(read: CharacterRead, sinks: Sinks) {
    /// Releases the alive count on every exit path, panic included, so `Opening` cannot look owned
    /// forever.
    struct Alive;
    impl Drop for Alive {
        fn drop(&mut self) {
            WORKERS_ALIVE.fetch_sub(1, Ordering::SeqCst);
        }
    }

    WORKERS_ALIVE.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
        let _alive = Alive;
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| export_inner(read, sinks)))
            .is_err()
        {
            set_error("export worker PANICKED".to_owned());
        }
    });
}

/// The encode, the clipboard and the browser. Runs on the worker; touches no game state.
fn export_inner(read: CharacterRead, sinks: Sinks) {
    let doc = crate::export_doc::document_from(&read);
    let written = doc.written_categories();
    // The document's own account of itself before encoding: every category with its count, the
    // two left out named as such.
    crate::log_line(&format!(
        "[build-export] document WRITES armaments={} armour={} talismans={} spells={} \
         quickbar={} pouch={} tools_unassigned={} ammo={} physick={} greatRune={} face={}; \
         SKIPS BY DESIGN carried goods={} carried ammunition rows={}",
        written.armaments,
        written.protectors,
        written.talismans,
        written.spells,
        written.quickbar,
        written.pouch,
        written.tools_unassigned,
        written.ammo,
        written.physick,
        written.great_rune,
        written.sliders,
        read.carried_goods,
        read.carried_ammunition,
    ));
    if let Some(path) = DOCUMENT_PATH.lock().ok().and_then(|mut slot| slot.take()) {
        match write_document(&doc, &path) {
            Ok(bytes) => {
                crate::log_line(&format!(
                    "[build-export] document for {:?} written to {} ({bytes} bytes); no link built",
                    read.name,
                    path.display()
                ));
                PHASE.store(Phase::Done as usize, Ordering::SeqCst);
            }
            Err(reason) => set_error(reason),
        }
        return;
    }
    let (url, stored) = share_link(&doc);
    let mut report = ExportReport {
        character: read.name.clone(),
        written,
        unnamed: read.unnamed_slots,
        skipped_goods: read.carried_goods,
        skipped_ammunition: read.carried_ammunition,
        url_len: url.chars().count(),
        ..ExportReport::default()
    };
    crate::log_line(&format!(
        "[build-export] {} link, {} characters, for {:?}",
        if stored {
            "STORED ?b="
        } else {
            "self-contained ?i="
        },
        report.url_len,
        report.character
    ));
    // The whole URL, so the offline oracle can decode exactly what the game produced.
    crate::log_line(&format!("[build-export] URL {url}"));

    report.clipboard = sinks.clipboard.is_some_and(|copy| copy(&url));
    report.opened = sinks.open.is_some_and(|open| open(&url));
    crate::log_line(&format!(
        "[build-export] clipboard={} browser={}",
        match sinks.clipboard {
            Some(_) => report.clipboard.to_string(),
            None => "n/a".to_owned(),
        },
        match sinks.open {
            Some(_) => report.opened.to_string(),
            None => "n/a".to_owned(),
        }
    ));

    if let Ok(mut slot) = LAST_URL.lock() {
        *slot = Some(url);
    }
    // A browser that refused is reported; a caller with no browser (the harness) is not.
    if sinks.open.is_some() && !report.opened {
        set_error(format!(
            "the link was built ({} characters){} but no browser would open it",
            report.url_len,
            if report.clipboard {
                " and copied to the clipboard"
            } else {
                ""
            },
        ));
    } else {
        PHASE.store(Phase::Done as usize, Ordering::SeqCst);
    }
    if let Ok(mut slot) = LAST_REPORT.lock() {
        *slot = Some(report);
    }
}

/// The link to hand the player: the self-contained one when it fits, a stored one when it does not.
///
///
/// The `?i=` form carries every copy of every armament; one character came to 87 KB of JSON and a
/// 22,663-character link no browser sends. Past [`crate::upload::MAX_SELF_CONTAINED_URL_CHARS`]
/// the build is stored on the planner and the link becomes `?b=<id>`. A failed store falls back
/// to the long link.
fn share_link(doc: &er_build_export::BuildExportDoc) -> (String, bool) {
    let self_contained = er_build_export::share_url(doc);
    if self_contained.chars().count() <= crate::upload::MAX_SELF_CONTAINED_URL_CHARS {
        return (self_contained, false);
    }
    crate::log_line(&format!(
        "[build-export] the self-contained link is {} characters, past the {} a browser will \
         carry -- storing the build on the planner instead",
        self_contained.chars().count(),
        crate::upload::MAX_SELF_CONTAINED_URL_CHARS,
    ));
    match crate::upload::store(doc) {
        Ok(id) => (
            format!("{}{id}", er_build_import_core::BUILD_URL_PREFIX),
            true,
        ),
        Err(err) => {
            crate::log_line(&format!(
                "[build-export] the upload FAILED ({err}); falling back to the long \
                 self-contained link, which this browser may refuse"
            ));
            (self_contained, false)
        }
    }
}

/// The finished report, waiting for whichever thread asks next.
static LAST_REPORT: Mutex<Option<ExportReport>> = Mutex::new(None);

/// Take the report of the last completed export.
pub fn take_report() -> Option<ExportReport> {
    LAST_REPORT.lock().ok().and_then(|mut slot| slot.take())
}
