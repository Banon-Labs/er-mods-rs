use std::{
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
};

use er_game_base::fnv1a::fnv1a64;
use er_save_redirect::{
    DIRECT_STAGE_ROOT_DIR_NAME, DirectStageNoSteamIdKind, DirectStageRequestPlan,
    SAVE_REDIRECT_ORIG_COPYFILEW, SAVE_REDIRECT_ORIG_CREATEFILEW, SAVE_REDIRECT_ORIG_FINDFIRSTW,
    SAVE_REDIRECT_ORIG_GETATTREXW, SAVE_REDIRECT_ORIG_GETATTRW, SaveDetourDepth,
    SaveHookInstallState, SavePathKind, SavePathTelemetryBucket, StagedEntryFate,
    TerminalRejectionGuard, TerminalRejectionObservation, classify_copyfile_endpoint,
    createfile_diag_hit_should_log, dedupe_dirs_by_identity, default_save_file_path,
    direct_stage_case_dirs, is_inside_direct_stage_root, plan_create_file_open,
    plan_direct_stage_request, plan_save_path_telemetry, plan_save_query_path,
    plausible_steam_id64, probe_direct_stage_file_status,
    redirect_wide_save_path_with_side_effects, save_detour_disk_io_allowed, save_file_is_readonly,
    staged_entry_fate, steam_id64_from_dir_name, steam_id64_from_wide_save_path,
};
use er_telemetry_core::counters::{
    BOOT_SAVE_CONTAINER_MATCHES_RUNTIME, SAVE_DIRECT_STAGE_CONTAINERS_WRITTEN,
    SAVE_DIRECT_STAGE_STALE_REMOVE_FAILED, SAVE_DIRECT_STAGE_STALE_REMOVED,
    SAVE_REDIRECT_DETOUR_MAX_DEPTH, SAVE_REDIRECT_DETOUR_REENTRANT_PASSTHROUGHS,
};
use windows::{Win32::System::LibraryLoader::GetModuleHandleA, core::PCSTR};

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{crashlog::*, ffi::*, hooks::*, telemetry::*};

use super::*;

// ===========================================================================
// save-source override / default-save fallback
// ===========================================================================
//
// An explicit save source comes from `save_file = "..."` in the game-directory
// `er-quickload.toml`, optionally overridden by the per-run sidecar (`<dll-stem>.toml`,
// `config.rs::apply_sidecar_overlay`), whose `save_file_default = true` clears it. With no source
// the product path falls back to `%APPDATA%/EldenRing/<SteamID64>/ER0000.sl2`; if that is missing
// the missing-save picker opens. Telemetry/observe-only mode is the only no-load exemption.
//
// The picker surface comes from `os_native_save_picker`, resolved in `save_picker_surface.rs`:
// off, the DLL-drawn overlay (`gpu_readback/save_picker_overlay.rs`, no cancel); on, the OS file
// dialog (`startup_hooks/save_picker_boot.rs`), whose Cancel calls `ExitProcess(0)`.
//
// Mechanism: a MinHook on Win32 `CreateFileW` (and `CopyFileW`), through which the game opens every
// save artifact (verified RE: `.sl2`, Seamless `.co2`, `.bak` all funnel
// `MicrosoftDiskFileOperator::OpenFile` -> `CreateFileW`; reads/writes reuse the handle). Save-file
// opens redirect to the configured file, and directory/existence probes to a private staged tree
// with an `EldenRing/<SteamID>` shape. Non-save opens pass through. ERSC does not replace this open.

/// Exact byte length of a real ER0000.sl2/.co2 (owned by the shared save-redirect core).
pub(crate) const SAVE_OVERRIDE_EXPECTED_BYTES: u64 = er_save_redirect::EXPECTED_SAVE_FILE_BYTES;

/// Telemetry/observe-only exemption: env `ER_QUICKLOAD_TELEMETRY_ONLY=1` or GAME_DIR file
/// `er-quickload-telemetry-only.txt`. Loads no character.
pub(crate) fn save_override_telemetry_only() -> bool {
    matches!(
        std::env::var("ER_QUICKLOAD_TELEMETRY_ONLY").as_deref(),
        Ok("1")
    ) || game_directory_path()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("er-quickload-telemetry-only.txt")
        .exists()
}

/// Save-IO trace gate (ER_QUICKLOAD_SAVE_TRACE=1 / er-quickload-save-trace.txt): install the
/// save-redirect hooks for CreateFileW + NtCreateFile path logging only, with no redirect.
pub(crate) fn save_trace_enabled() -> bool {
    matches!(std::env::var("ER_QUICKLOAD_SAVE_TRACE").as_deref(), Ok("1"))
        || game_directory_path()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("er-quickload-save-trace.txt")
            .exists()
}

pub(crate) use er_telemetry_core::counters::OBSERVED_ACTIVE_STEAM_ID64;

/// The SteamAPI answer, cached once it exists: the signed-in account cannot change inside one process.
static STEAM_API_ACTIVE_STEAM_ID64: AtomicU64 = AtomicU64::new(0);

/// SteamAPI's signed-in account, or `None` before `SteamAPI_Init` has run.
fn steam_api_active_steam_id64_cached() -> Option<u64> {
    let cached = STEAM_API_ACTIVE_STEAM_ID64.load(Ordering::SeqCst);
    if cached != 0 {
        return Some(cached);
    }
    let steam_id = steam_api_active_steam_id64()?;
    STEAM_API_ACTIVE_STEAM_ID64.store(steam_id, Ordering::SeqCst);
    Some(steam_id)
}

/// The account whose save folder this process owns: SteamAPI's answer when it has one, else the
/// first account observed in a save path.
pub(crate) fn active_account_steam_id64() -> Option<u64> {
    steam_api_active_steam_id64_cached()
        .or_else(|| plausible_steam_id64(OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst)))
}

/// Lines logged for save paths naming an account other than the active one.
static FOREIGN_ACCOUNT_PATHS_LOGGED: AtomicUsize = AtomicUsize::new(0);
const FOREIGN_ACCOUNT_PATHS_LOG_MAX: usize = 8;

fn log_foreign_account_path(path: &[u16], steam_id: u64, active: u64, what: &str) {
    if FOREIGN_ACCOUNT_PATHS_LOGGED.fetch_add(1, Ordering::SeqCst) >= FOREIGN_ACCOUNT_PATHS_LOG_MAX
    {
        return;
    }
    // UTF-8 Lossy: log-only decode of a Windows wide path.
    let shown = String::from_utf16_lossy(path);
    append_autoload_debug(format_args!(
        "save-override: '{shown}' names account {steam_id}, not the active account {active} -- {what}"
    ));
}

/// The redirect's question for a path naming `steam_id`: is that the active account's folder?
/// True while no account is known yet, so the first boot open still redirects.
fn save_redirect_account_is_active(path: &[u16], steam_id: u64) -> bool {
    match active_account_steam_id64() {
        Some(active) if active != steam_id => {
            log_foreign_account_path(
                path,
                steam_id,
                active,
                "not redirected; the open goes to the real file",
            );
            false
        }
        _ => true,
    }
}

/// Lines logged for failed primary opens after a world loaded.
static FAILED_OPENS_AFTER_WORLD_LOGGED: AtomicUsize = AtomicUsize::new(0);
const FAILED_OPENS_AFTER_WORLD_LOG_MAX: usize = 8;

fn log_failed_open_after_world(path: &[u16]) {
    if FAILED_OPENS_AFTER_WORLD_LOGGED.fetch_add(1, Ordering::SeqCst)
        >= FAILED_OPENS_AFTER_WORLD_LOG_MAX
    {
        return;
    }
    // UTF-8 Lossy: log-only decode of a Windows wide path.
    let shown = String::from_utf16_lossy(path);
    append_autoload_debug(format_args!(
        "save-override: redirected save open FAILED after a world loaded '{shown}' -- NOT arming the missing-save picker (the accepted save already loaded, so \"it did not load\" would be false); look at the stage share or whoever opened this path"
    ));
}

/// Learn the active account from a save path the game opened, and stage its save.
///
/// The latch is never overwritten by a different account: every `EldenRing\<id>` open passes here,
/// ours included (the quit menu stats other accounts' folders). SteamAPI is the truth when it
/// answers; before that, the first account seen is kept.
pub(super) fn observe_steam_id64_from_save_path(path: &[u16]) {
    if let Some(steam_id) = steam_id64_from_wide_save_path(path) {
        let accepted = match steam_api_active_steam_id64_cached() {
            Some(active) => active == steam_id,
            None => match OBSERVED_ACTIVE_STEAM_ID64.compare_exchange(
                0,
                steam_id,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => true,
                Err(latched) => latched == steam_id,
            },
        };
        if !accepted {
            let active = active_account_steam_id64().unwrap_or(0);
            log_foreign_account_path(
                path,
                steam_id,
                active,
                "the active-account latch keeps its value and nothing is staged",
            );
            return;
        }
        OBSERVED_ACTIVE_STEAM_ID64.store(steam_id, Ordering::SeqCst);
        // Both calls below open files, re-entering the CreateFileW detour this was called from.
        // Each is guarded by `save_detour_disk_io_allowed`, so a nested observation only records
        // the id and the outer one does the work.
        if let Ok(base) = game_module_base() {
            normalize_env_save_file_to_active_steam_id_once(base, "observed-steamid-before-stage");
        }
        ensure_direct_stage_for_steam_id(steam_id);
    }
}

/// Read the active signed-in account SteamID64 as observed from the native save path builder's output.
/// The direct native getter exists, but calling it too early can terminate under Arxan/me3; the path
/// builder has already done the native call safely by the time a save path is visible to our hooks.
pub(crate) unsafe fn active_steam_id64(_base: usize) -> Option<u64> {
    let observed = OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst);
    (observed != 0).then_some(observed)
}

fn log_save_steam_id_locations(bytes: &[u8], target: u64, source: &str) {
    match er_save_loader::bnd4::steam_id_locations(bytes) {
        Ok(locations) => {
            let mismatch_count = locations
                .iter()
                .filter(|location| location.value != target)
                .count();
            append_autoload_debug(format_args!(
                "save-steamid-normalize: prewrite source={source} target={target} locations={} mismatches={mismatch_count}",
                locations.len()
            ));
            for location in locations
                .iter()
                .filter(|location| location.value != target)
                .take(16)
            {
                append_autoload_debug(format_args!(
                    "save-steamid-normalize: mismatch source={source} entry={} body_off=0x{:x} file_off=0x{:x} current={} target={target}",
                    location.entry_name, location.body_offset, location.file_offset, location.value
                ));
            }
        }
        Err(err) => append_autoload_debug(format_args!(
            "save-steamid-normalize: prewrite inspect failed source={source}: {err:?}"
        )),
    }
}

pub(crate) fn normalize_save_bytes_to_active_steam_id(
    base: usize,
    bytes: &mut [u8],
    source: &str,
) -> Option<er_save_loader::bnd4::SteamIdNormalizeReport> {
    let Some(steam_id) = (unsafe { active_steam_id64(base) }) else {
        append_autoload_debug(format_args!(
            "save-steamid-normalize: skipped source={source} -- active SteamID64 unavailable"
        ));
        return None;
    };
    log_save_steam_id_locations(bytes, steam_id, source);
    match er_save_loader::bnd4::normalize_steam_id_in_place(bytes, steam_id) {
        Ok(report) => {
            append_autoload_debug(format_args!(
                "save-steamid-normalize: source={source} steam_id={steam_id} char_seen={} char_patched={} user_data10_seen={} user_data10_patched={} md5_rewritten={}",
                report.character_slots_seen,
                report.character_slots_patched,
                report.user_data10_seen,
                report.user_data10_patched,
                report.md5_rewritten
            ));
            Some(report)
        }
        Err(err) => {
            append_autoload_debug(format_args!(
                "save-steamid-normalize: failed source={source}: {err:?}"
            ));
            None
        }
    }
}

fn save_file_writeback_allowed(path: &Path) -> bool {
    let default_root = default_save_root();
    er_save_redirect::save_file_writeback_allowed(path, default_root.as_deref())
}

fn normalize_env_save_file_to_known_steam_id(path: &Path, steam_id: u64, reason: &str) {
    let Ok(mut bytes) = fs::read(path) else {
        append_autoload_debug(format_args!(
            "save-steamid-normalize: failed to read env file for early normalize reason={reason} path='{}'",
            path.display()
        ));
        return;
    };
    let before = fnv1a64(&bytes);
    log_save_steam_id_locations(&bytes, steam_id, reason);
    match er_save_loader::bnd4::normalize_steam_id_in_place(&mut bytes, steam_id) {
        Ok(report) => {
            append_autoload_debug(format_args!(
                "save-steamid-normalize: source={reason} steam_id={steam_id} char_seen={} char_patched={} user_data10_seen={} user_data10_patched={} md5_rewritten={} changed={} writeback_allowed={}",
                report.character_slots_seen,
                report.character_slots_patched,
                report.user_data10_seen,
                report.user_data10_patched,
                report.md5_rewritten,
                report.changed(),
                save_file_writeback_allowed(path)
            ));
            if !report.changed() || !save_file_writeback_allowed(path) {
                return;
            }
            match fs::write(path, &bytes) {
                Ok(()) => {
                    let after = fnv1a64(&bytes);
                    append_autoload_debug(format_args!(
                        "save-steamid-normalize: wrote normalized GAME save path='{}' reason={reason} before=0x{before:016x} after=0x{after:016x}",
                        path.display()
                    ));
                }
                Err(err) => append_autoload_debug(format_args!(
                    "save-steamid-normalize: FAILED to write normalized GAME save path='{}' reason={reason}: {err}",
                    path.display()
                )),
            }
        }
        Err(err) => append_autoload_debug(format_args!(
            "save-steamid-normalize: failed source={reason}: {err:?}"
        )),
    }
}

/// One-shot latch for the "no configured save file" log line.
pub(crate) static SAVE_STEAM_ID_NORMALIZE_NO_SOURCE_LOGGED: AtomicUsize = AtomicUsize::new(0);

std::thread_local! {
    /// How many [`DetourDepth`] tokens this thread holds: this crate's own view of the Win32
    /// detour depth `er_save_redirect::SaveDetourDepth` counts, which that crate keeps private.
    static WIN32_DETOUR_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The [`WIN32_DETOUR_DEPTH`] at which this thread entered the body of the OUTERMOST
    /// save-redirect detour entry (the one that passed its `is_reentrant()` check), or `None`.
    static OUTERMOST_DETOUR_BODY_DEPTH: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// `SaveDetourDepth` plus this crate's count of it, so [`stage_disk_io_allowed`] can tell the
/// outermost detour body from an entry nested under it. Every Win32 save detour and every helper
/// that takes its own token in this file takes it through here.
pub(super) struct DetourDepth {
    inner: SaveDetourDepth,
}

impl DetourDepth {
    pub(super) fn enter() -> Self {
        let inner = SaveDetourDepth::enter();
        let _ = WIN32_DETOUR_DEPTH.try_with(|cell| cell.set(cell.get().saturating_add(1)));
        Self { inner }
    }

    pub(super) fn is_reentrant(&self) -> bool {
        self.inner.is_reentrant()
    }
}

impl Drop for DetourDepth {
    fn drop(&mut self) {
        let _ = WIN32_DETOUR_DEPTH.try_with(|cell| cell.set(cell.get().saturating_sub(1)));
    }
}

/// RAII mark of the outermost save-redirect detour body on this thread.
///
/// The staging helper does disk I/O on the detour's behalf, and it is only ever called from detour
/// bodies: `observe_steam_id64_from_save_path` and `save_redirect_path` run after
/// the detour took its `SaveDetourDepth`/`SaveNtCreateDetourGuard` token. Its old check,
/// `save_detour_disk_io_allowed()`, is true only at depth 0, so it refused in every one of those
/// bodies and a configured save was never staged from a detour. Once `DllMain` stopped asking
/// SteamAPI for the account, it stopped staging too, and nothing staged at all: 24 of 24 `/mnt/net`
/// runs that log "SteamAPI not asked" carry no staging line, and run br-20261214-004942-1287's
/// telemetry reads `direct_stage_done_steam_id64 = 0`, `containers_written = 0` with a stale
/// 28967888-byte container being opened.
///
/// The outer entry is the right place: it holds the depth token, so every open the stage makes
/// re-enters as a nested entry and passes straight through (the recursion `reentry.rs` guards
/// against cannot start), and it runs before the game's open is redirected. The normalize one-shot
/// keeps the depth-0 check: it is refused in detours on main too, and opening it would start
/// in-place writes to the default-user save.
///
/// Wherever an access to the stage tree first names the account (an open, an attribute query or an
/// enumeration under `EldenRing\<steamid>`), the stage runs before that access goes through.
///
/// The mark records the depth it was taken at, and the permit holds only at exactly that depth: a
/// [`DetourDepth`] taken under it (an entry nested inside the body) is refused.
pub(super) struct OutermostDetourBody {
    previous: Option<usize>,
}

impl OutermostDetourBody {
    pub(super) fn enter() -> Self {
        let depth = WIN32_DETOUR_DEPTH.try_with(std::cell::Cell::get).ok();
        let previous = OUTERMOST_DETOUR_BODY_DEPTH
            .try_with(|cell| cell.replace(depth))
            .unwrap_or(None);
        Self { previous }
    }
}

impl Drop for OutermostDetourBody {
    fn drop(&mut self) {
        let previous = self.previous;
        let _ = OUTERMOST_DETOUR_BODY_DEPTH.try_with(|cell| cell.set(previous));
    }
}

/// Set once the stage root's case directories have been attempted.
static DIRECT_STAGE_CASE_DIRS_ATTEMPTED: AtomicUsize = AtomicUsize::new(0);

/// Create the direct-file stage root's `eldenring`/`EldenRing` directories before the game is told
/// the root, which `DllMain` no longer does because the root may be on a network share.
///
/// Called by the `SHGetFolderPathW(CSIDL_APPDATA)` detour before it returns the staged root. That
/// detour takes no depth token and none of our detours call `SHGetFolderPathW`, so it runs at
/// depth 0. One attempt per process: a dead share must not stall every later call. A failure is
/// logged; the stage pass creates the account directories again and reports its own failure.
pub(super) fn ensure_direct_stage_case_dirs() {
    if on_dll_attach_thread() || !save_detour_disk_io_allowed() {
        return;
    }
    let Some(root) = SAVE_DIRECT_STAGE_ROOT.get() else {
        return;
    };
    if DIRECT_STAGE_CASE_DIRS_ATTEMPTED.swap(1, Ordering::SeqCst) != 0 {
        return;
    }
    // Our own paths: the nested file detours pass them through unredirected.
    let _own_io = DetourDepth::enter();
    for dir in direct_stage_case_dirs(root) {
        if let Err(err) = fs::create_dir_all(&dir) {
            append_autoload_debug(format_args!(
                "save-override: could not create stage directory '{}': {err} (not retried)",
                dir.display()
            ));
        }
    }
}

/// Whether the staging helper may touch the disk here: outside every detour, or in the
/// outermost detour body ([`OutermostDetourBody`]) and not in an entry nested under it. Never on
/// the `DllMain` thread, which holds the loader lock and must not block on a network share.
fn stage_disk_io_allowed() -> bool {
    if on_dll_attach_thread() {
        return false;
    }
    if save_detour_disk_io_allowed() {
        return true;
    }
    let mark = OUTERMOST_DETOUR_BODY_DEPTH
        .try_with(std::cell::Cell::get)
        .ok()
        .flatten();
    let depth = WIN32_DETOUR_DEPTH.try_with(std::cell::Cell::get).ok();
    mark.is_some() && mark == depth
}

/// The stage's own depth token, taken only when no detour already holds one on this thread.
///
/// Inside an outermost detour body the detour's token already makes every open the stage makes
/// re-enter as a nested, pass-through entry at depth 2, the steady state `reentry.rs` documents.
/// A second token there would put those opens at depth 3, which the
/// `oracle_save_redirect_createfilew_max_depth` alarm (and the crash handler's stack-exhaustion
/// hint) reads as a lost pass-through decision. Outside every detour (the picker's re-pick on the
/// game-task thread, the `SHGetFolderPathW` detour) the token is what keeps the stage's own paths
/// from being redirected.
fn own_stage_io_token() -> Option<DetourDepth> {
    save_detour_disk_io_allowed().then(DetourDepth::enter)
}

pub(crate) fn normalize_env_save_file_to_active_steam_id_once(base: usize, reason: &str) {
    if SAVE_STEAM_ID_ENV_NORMALIZE_DONE.load(Ordering::SeqCst) != 0
        || OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst) == 0
    {
        return;
    }
    // Both call sites are inside a `CreateFileW`/`NtCreateFile` detour; refuse from a nested
    // context and let the outer entry do the read.
    if !save_detour_disk_io_allowed() {
        return;
    }
    let Some(path) = configured_save_file() else {
        // Logged once: in default mode this runs on every save-container open.
        if SAVE_STEAM_ID_NORMALIZE_NO_SOURCE_LOGGED.swap(1, Ordering::SeqCst) == 0 {
            append_autoload_debug(format_args!(
                "save-steamid-normalize: no configured save file for one-shot disk normalize reason={reason} (logged once)"
            ));
        }
        return;
    };
    // Claim the one-shot before the read: the read's own open re-enters this function. A failed
    // read is not retried, since the configured path is fixed for the process.
    if SAVE_STEAM_ID_ENV_NORMALIZE_DONE
        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let Ok(mut bytes) = fs::read(&path) else {
        append_autoload_debug(format_args!(
            "save-steamid-normalize: failed to read configured save file for one-shot disk normalize reason={reason} path='{}' (one-shot consumed; not retried)",
            path.display()
        ));
        return;
    };
    let before = fnv1a64(&bytes);
    let Some(report) = normalize_save_bytes_to_active_steam_id(base, &mut bytes, reason) else {
        return;
    };
    if !report.changed() || !save_file_writeback_allowed(&path) {
        append_autoload_debug(format_args!(
            "save-steamid-normalize: one-shot source normalize reason={reason} path='{}' changed={} writeback_allowed={}",
            path.display(),
            report.changed(),
            save_file_writeback_allowed(&path)
        ));
        return;
    }
    match fs::write(&path, &bytes) {
        Ok(()) => {
            let after = fnv1a64(&bytes);
            append_autoload_debug(format_args!(
                "save-steamid-normalize: wrote normalized GAME save path='{}' reason={reason} before=0x{before:016x} after=0x{after:016x}",
                path.display()
            ));
        }
        Err(err) => append_autoload_debug(format_args!(
            "save-steamid-normalize: FAILED to write normalized GAME save path='{}' reason={reason}: {err}",
            path.display()
        )),
    }
}

/// Redirect directory (UTF-16, NUL-free, no trailing separator) computed from the configured save
/// file's parent. Set once at init, before the CreateFileW hook is armed.
pub(super) static SAVE_REDIRECT_DIR_W: OnceLock<Vec<u16>> = OnceLock::new();
/// A loose `.sl2`/`.co2` source: read-only, copied into the private save tree, which save opens are
/// redirected to (never back to this path).
static SAVE_DIRECT_SOURCE_FILE: OnceLock<PathBuf> = OnceLock::new();
static SAVE_DIRECT_STAGE_ROOT: OnceLock<PathBuf> = OnceLock::new();
/// 1 once a picked save has been staged over the active stage tree; the boot-time source is never
/// staged again after that.
static SAVE_STAGE_OWNED_BY_PICK: AtomicUsize = AtomicUsize::new(0);
pub(crate) use er_telemetry_core::counters::SAVE_DIRECT_STAGE_DIAG_HITS;
pub(crate) use er_telemetry_core::counters::SAVE_DIRECT_STAGE_DONE_STEAM_ID;
pub(crate) use er_telemetry_core::counters::SAVE_DIRECT_STAGE_IN_PROGRESS_STEAM_ID;
pub(crate) use er_telemetry_core::counters::SAVE_DIRECT_STAGE_NO_STEAMID_HITS;
static SAVE_DIRECT_STAGE_LAST_NO_STEAMID_KIND: AtomicUsize =
    AtomicUsize::new(DirectStageNoSteamIdKind::None.as_usize());
static SAVE_REDIRECT_MODE: AtomicUsize = AtomicUsize::new(SAVE_REDIRECT_MODE_UNSET);
const SAVE_REDIRECT_MODE_UNSET: usize = 0;
const SAVE_REDIRECT_MODE_STAGED_ROOT: usize = 1;
const SAVE_REDIRECT_MODE_DIRECT_FILE: usize = 2;
const SAVE_REDIRECT_MODE_DEFAULT_USER: usize = 3;

/// Return value of `CreateFileW` when the open failed (`INVALID_HANDLE_VALUE`).
const INVALID_HANDLE_RETURN: isize = -1;

/// Owns the "a redirected save open failed, ask the player" one-shot.
static SAVE_REDIRECT_FAILED_PICKER: er_save_redirect::FailedRedirectPicker =
    er_save_redirect::FailedRedirectPicker::new();

/// Terminal own-load save-resolution rejection. After the picker gate released, a missing active
/// container cannot become valid (`SAVE_DIRECT_SOURCE_FILE` is write-once), so the first rejection
/// fails closed and a second identical one sets a nonzero recurrence semaphore.
static OWN_LOAD_SAVE_REJECTION: TerminalRejectionGuard = TerminalRejectionGuard::new();
static OWN_LOAD_SAVE_REJECTION_GUARD_CHECKS: AtomicU64 = AtomicU64::new(0);
static OWN_LOAD_SAVE_REJECTION_PROBE_ARMED: AtomicUsize = AtomicUsize::new(0);
static OWN_LOAD_SAVE_REJECTION_PROBE_FIRED: AtomicUsize = AtomicUsize::new(0);
static OWN_LOAD_SAVE_REJECTION_PROBE_EXPECTED_FINGERPRINT: AtomicU64 = AtomicU64::new(0);
const OWN_LOAD_UNRESOLVABLE_PROBE_ENV: &str = "ER_QUICKLOAD_PROBE_OWN_LOAD_UNRESOLVABLE";

pub(crate) fn own_load_save_rejection_terminal() -> bool {
    OWN_LOAD_SAVE_REJECTION_GUARD_CHECKS.fetch_add(1, Ordering::SeqCst);
    OWN_LOAD_SAVE_REJECTION.is_terminal()
}

pub(crate) fn own_load_save_rejection_fingerprint() -> u64 {
    OWN_LOAD_SAVE_REJECTION.fingerprint()
}

pub(crate) fn own_load_save_repeated_identical_rejections() -> u64 {
    OWN_LOAD_SAVE_REJECTION.repeated_identical()
}

pub(crate) fn record_own_load_save_rejection(fingerprint: u64) -> TerminalRejectionObservation {
    OWN_LOAD_SAVE_REJECTION.record(fingerprint)
}

pub(crate) fn own_load_save_rejection_signature(dir: &Path, candidates: &[&str]) -> u64 {
    let mut identity = dir.as_os_str().to_string_lossy().into_owned();
    for candidate in candidates {
        identity.push('|');
        identity.push_str(candidate);
    }
    fnv1a64(identity.as_bytes()).max(1)
}

/// Arm and fire the deterministic YK0J runtime proof seam exactly once.
///
/// Diagnostic only: the Rust-side own-load resolver rejects the configured source while the game's
/// native save path keeps reading the staged copy, so a run can still prove a live player.
pub(crate) fn own_load_save_rejection_probe(
    source: &Path,
    candidates: &[&str],
) -> Option<(u64, TerminalRejectionObservation)> {
    // Env-gated so a runtime proof can exercise the rejection without damaging a real save.
    if !matches!(
        std::env::var(OWN_LOAD_UNRESOLVABLE_PROBE_ENV).as_deref(),
        Ok("1")
    ) || !direct_save_file_source_active()
        || missing_save_selection_pending()
    {
        return None;
    }
    let fingerprint = own_load_save_rejection_signature(source, candidates);
    OWN_LOAD_SAVE_REJECTION_PROBE_ARMED.store(1, Ordering::SeqCst);
    OWN_LOAD_SAVE_REJECTION_PROBE_EXPECTED_FINGERPRINT.store(fingerprint, Ordering::SeqCst);
    if OWN_LOAD_SAVE_REJECTION_PROBE_FIRED
        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return None;
    }
    Some((fingerprint, record_own_load_save_rejection(fingerprint)))
}

pub(crate) fn write_save_redirect_telemetry(body: &mut String) {
    let mode = match SAVE_REDIRECT_MODE.load(Ordering::SeqCst) {
        SAVE_REDIRECT_MODE_STAGED_ROOT => "staged_root",
        SAVE_REDIRECT_MODE_DIRECT_FILE => "direct_file",
        SAVE_REDIRECT_MODE_DEFAULT_USER => "default_user_save",
        _ => "unset",
    };
    let observed_steam_id = OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst);
    let done_steam_id = SAVE_DIRECT_STAGE_DONE_STEAM_ID.load(Ordering::SeqCst);
    let in_progress_steam_id = SAVE_DIRECT_STAGE_IN_PROGRESS_STEAM_ID.load(Ordering::SeqCst);
    let direct_source_set = SAVE_DIRECT_SOURCE_FILE.get().is_some();
    let direct_stage_root_set = SAVE_DIRECT_STAGE_ROOT.get().is_some();
    let (direct_stage_file_exists, direct_stage_file_bytes) =
        direct_stage_file_status(observed_steam_id);
    let shgfp_requests = SAVE_REDIRECT_SHGFP_APPDATA_REQUESTS.load(Ordering::SeqCst);
    let shgfp_hits = SAVE_REDIRECT_SHGFP_LOGGED.load(Ordering::SeqCst);
    let shgfp_direct_blocks = SAVE_REDIRECT_SHGFP_DIRECT_FILE_BLOCKS.load(Ordering::SeqCst);
    let shgfp_first_load_blocks = SAVE_REDIRECT_SHGFP_FIRST_LOAD_DONE_BLOCKS.load(Ordering::SeqCst);
    let shgfp_no_root_blocks = SAVE_REDIRECT_SHGFP_NO_ROOT_BLOCKS.load(Ordering::SeqCst);
    let shgfp_decision = if shgfp_hits != 0 {
        "redirected"
    } else if shgfp_direct_blocks != 0 {
        "blocked_direct_file_mode"
    } else if shgfp_first_load_blocks != 0 {
        "blocked_first_load_done"
    } else if shgfp_no_root_blocks != 0 {
        "blocked_no_redirect_root"
    } else if shgfp_requests != 0 {
        "requested_but_no_decision"
    } else {
        "not_requested"
    };
    let no_steamid_kind = direct_stage_no_steamid_kind_label(
        SAVE_DIRECT_STAGE_LAST_NO_STEAMID_KIND.load(Ordering::SeqCst),
    );
    let last_save_like_kind =
        save_path_kind_label(SAVE_CREATEFILEW_LAST_SAVE_LIKE_KIND.load(Ordering::SeqCst));
    body.push_str(&format!(
        "  \"oracle_save_redirect_mode\": \"{mode}\",\n  \"oracle_save_redirect_observed_steam_id64\": {observed_steam_id},\n  \"oracle_save_redirect_env_normalize_done\": {},\n  \"oracle_save_redirect_first_load_done\": {},\n  \"oracle_save_redirect_shgetfolderpath_decision\": \"{shgfp_decision}\",\n  \"oracle_save_redirect_shgetfolderpath_appdata_requests\": {shgfp_requests},\n  \"oracle_save_redirect_shgetfolderpath_hits\": {shgfp_hits},\n  \"oracle_save_redirect_shgetfolderpath_direct_file_blocks\": {shgfp_direct_blocks},\n  \"oracle_save_redirect_shgetfolderpath_first_load_done_blocks\": {shgfp_first_load_blocks},\n  \"oracle_save_redirect_shgetfolderpath_no_root_blocks\": {shgfp_no_root_blocks},\n  \"oracle_save_redirect_createfilew_calls\": {},\n  \"oracle_save_redirect_createfilew_diag_hits\": {},\n  \"oracle_save_redirect_createfilew_max_depth\": {},\n  \"oracle_save_redirect_createfilew_reentrant_passthroughs\": {},\n  \"oracle_save_redirect_createfilew_last_save_like_kind\": \"{last_save_like_kind}\",\n  \"oracle_save_redirect_createfilew_stage_steamid_dir_hits\": {},\n  \"oracle_save_redirect_createfilew_stage_save_file_hits\": {},\n  \"oracle_save_redirect_createfilew_configured_file_hits\": {},\n  \"oracle_save_redirect_query_last_save_like_kind\": \"{}\",\n  \"oracle_save_redirect_query_stage_steamid_dir_hits\": {},\n  \"oracle_save_redirect_query_stage_save_file_hits\": {},\n  \"oracle_save_redirect_query_configured_file_hits\": {},\n  \"oracle_save_redirect_redir_hits\": {},\n  \"oracle_save_redirect_sl2_query_hits\": {},\n  \"oracle_save_redirect_ntcreate_diag_hits\": {},\n  \"oracle_save_redirect_direct_source_set\": {direct_source_set},\n  \"oracle_save_redirect_direct_stage_root_set\": {direct_stage_root_set},\n  \"oracle_save_redirect_direct_stage_done_steam_id64\": {done_steam_id},\n  \"oracle_save_redirect_direct_stage_in_progress_steam_id64\": {in_progress_steam_id},\n  \"oracle_save_redirect_direct_stage_diag_hits\": {},\n  \"oracle_save_redirect_direct_stage_no_steamid_hits\": {},\n  \"oracle_save_redirect_direct_stage_last_no_steamid_kind\": \"{no_steamid_kind}\",\n  \"oracle_save_redirect_direct_stage_file_exists\": {direct_stage_file_exists},\n  \"oracle_save_redirect_direct_stage_file_bytes\": {},\n  \"oracle_save_redirect_direct_stage_containers_written\": {},\n  \"oracle_save_redirect_direct_stage_stale_removed\": {},\n  \"oracle_save_redirect_direct_stage_stale_remove_failed\": {},\n  \"oracle_own_load_save_rejection_state\": {},\n  \"oracle_own_load_save_rejection_fingerprint\": {},\n  \"oracle_own_load_save_rejection_attempts\": {},\n  \"oracle_own_load_save_rejection_guard_checks\": {},\n  \"oracle_own_load_save_rejection_probe_armed\": {},\n  \"oracle_own_load_save_rejection_probe_fired\": {},\n  \"oracle_own_load_save_rejection_probe_expected_fingerprint\": {},\n  \"oracle_own_load_save_repeated_identical_rejections\": {},\n  \"oracle_own_load_save_repeated_different_rejections\": {},\n",
        SAVE_STEAM_ID_ENV_NORMALIZE_DONE.load(Ordering::SeqCst),
        SAVE_FIRST_LOAD_DONE.load(Ordering::SeqCst),
        SAVE_CREATEFILEW_CALLS.load(Ordering::SeqCst),
        SAVE_CREATEFILEW_DIAG_HITS.load(Ordering::SeqCst),
        // Stack-overflow semaphore: > 2 means a detour re-entered itself without passing through
        // (shows as the main thread exiting with an empty crash log). See `reentry.rs`.
        SAVE_REDIRECT_DETOUR_MAX_DEPTH.load(Ordering::SeqCst),
        SAVE_REDIRECT_DETOUR_REENTRANT_PASSTHROUGHS.load(Ordering::SeqCst),
        SAVE_CREATEFILEW_STAGE_STEAMID_DIR_HITS.load(Ordering::SeqCst),
        SAVE_CREATEFILEW_STAGE_SAVE_FILE_HITS.load(Ordering::SeqCst),
        SAVE_CREATEFILEW_CONFIGURED_FILE_HITS.load(Ordering::SeqCst),
        save_path_kind_label(SAVE_QUERY_LAST_SAVE_LIKE_KIND.load(Ordering::SeqCst)),
        SAVE_QUERY_STAGE_STEAMID_DIR_HITS.load(Ordering::SeqCst),
        SAVE_QUERY_STAGE_SAVE_FILE_HITS.load(Ordering::SeqCst),
        SAVE_QUERY_CONFIGURED_FILE_HITS.load(Ordering::SeqCst),
        SAVE_REDIRECT_HITS.load(Ordering::SeqCst),
        SAVE_SL2_QUERY_LOGGED.load(Ordering::SeqCst),
        SAVE_NTCREATE_DIAG_LOGGED.load(Ordering::SeqCst),
        SAVE_DIRECT_STAGE_DIAG_HITS.load(Ordering::SeqCst),
        SAVE_DIRECT_STAGE_NO_STEAMID_HITS.load(Ordering::SeqCst),
        direct_stage_file_bytes.map_or_else(|| "null".to_owned(), |bytes| bytes.to_string()),
        SAVE_DIRECT_STAGE_CONTAINERS_WRITTEN.load(Ordering::SeqCst),
        SAVE_DIRECT_STAGE_STALE_REMOVED.load(Ordering::SeqCst),
        // The stale-serve semaphore: nonzero means a leftover container survived the sweep and the
        // game may open it instead of the configured source.
        SAVE_DIRECT_STAGE_STALE_REMOVE_FAILED.load(Ordering::SeqCst),
        usize::from(OWN_LOAD_SAVE_REJECTION.is_terminal()),
        OWN_LOAD_SAVE_REJECTION.fingerprint(),
        OWN_LOAD_SAVE_REJECTION.attempts(),
        OWN_LOAD_SAVE_REJECTION_GUARD_CHECKS.load(Ordering::SeqCst),
        OWN_LOAD_SAVE_REJECTION_PROBE_ARMED.load(Ordering::SeqCst),
        OWN_LOAD_SAVE_REJECTION_PROBE_FIRED.load(Ordering::SeqCst),
        OWN_LOAD_SAVE_REJECTION_PROBE_EXPECTED_FINGERPRINT.load(Ordering::SeqCst),
        // Both recurrence fields must stay zero; the first fail-closed transition publishes state=1,
        // a nonzero fingerprint and attempts=1.
        OWN_LOAD_SAVE_REJECTION.repeated_identical(),
        OWN_LOAD_SAVE_REJECTION.repeated_different()
    ));
}

fn save_path_kind_label(kind: usize) -> &'static str {
    SavePathKind::from_usize(kind).label()
}

fn record_save_like_createfile_path_kind(path: &[u16]) {
    let plan = plan_save_path_telemetry(path);
    SAVE_CREATEFILEW_LAST_SAVE_LIKE_KIND.store(plan.kind.as_usize(), Ordering::SeqCst);
    match plan.bucket {
        Some(SavePathTelemetryBucket::StageSteamIdDir) => {
            SAVE_CREATEFILEW_STAGE_STEAMID_DIR_HITS.fetch_add(1, Ordering::SeqCst);
        }
        Some(SavePathTelemetryBucket::StageSaveFile) => {
            SAVE_CREATEFILEW_STAGE_SAVE_FILE_HITS.fetch_add(1, Ordering::SeqCst);
        }
        Some(SavePathTelemetryBucket::ConfiguredSaveFile) => {
            SAVE_CREATEFILEW_CONFIGURED_FILE_HITS.fetch_add(1, Ordering::SeqCst);
        }
        None => {}
    }
}

fn record_save_like_query_path_kind(path: &[u16]) {
    let plan = plan_save_path_telemetry(path);
    SAVE_QUERY_LAST_SAVE_LIKE_KIND.store(plan.kind.as_usize(), Ordering::SeqCst);
    match plan.bucket {
        Some(SavePathTelemetryBucket::StageSteamIdDir) => {
            SAVE_QUERY_STAGE_STEAMID_DIR_HITS.fetch_add(1, Ordering::SeqCst);
        }
        Some(SavePathTelemetryBucket::StageSaveFile) => {
            SAVE_QUERY_STAGE_SAVE_FILE_HITS.fetch_add(1, Ordering::SeqCst);
        }
        Some(SavePathTelemetryBucket::ConfiguredSaveFile) => {
            SAVE_QUERY_CONFIGURED_FILE_HITS.fetch_add(1, Ordering::SeqCst);
        }
        None => {}
    }
}

fn direct_stage_no_steamid_kind_label(kind: usize) -> &'static str {
    DirectStageNoSteamIdKind::from_usize(kind).label()
}

/// Report the staged container the runtime will load, resolved from the active mode's candidate
/// list (not the source file's extension, which can differ from what was staged).
fn direct_stage_file_status(steam_id: u64) -> (bool, Option<u64>) {
    let status = probe_direct_stage_file_status(
        SAVE_DIRECT_STAGE_ROOT.get().map(PathBuf::as_path),
        active_default_save_file_names(),
        steam_id,
    );
    (status.exists, status.bytes)
}
/// Save-existence-check redirects: the game stats/enumerates the save file before opening it; if
/// these hit the (wiped) default dir the game concludes "no save" and never CreateFileW's it.
///
/// Primary redirect: the save-dir builder (`SAVE_DIR_BUILDER_RVA`, 0x140e11be0; 1.16.2 FUN_140e0e680)
/// calls SHGetFolderPathW(CSIDL_APPDATA), then formats `%APPDATA%/EldenRing/<steamid>/`. Returning our
/// staged root makes the game build and open the save path under our tree natively (Wine resolves
/// case-insensitively).
pub(crate) use er_telemetry_core::counters::SAVE_REDIRECT_SHGFP_APPDATA_REQUESTS;
pub(crate) use er_telemetry_core::counters::SAVE_REDIRECT_SHGFP_DIRECT_FILE_BLOCKS;
pub(crate) use er_telemetry_core::counters::SAVE_REDIRECT_SHGFP_FIRST_LOAD_DONE_BLOCKS;
pub(crate) use er_telemetry_core::counters::SAVE_REDIRECT_SHGFP_LOGGED;
pub(crate) use er_telemetry_core::counters::SAVE_REDIRECT_SHGFP_NO_ROOT_BLOCKS;
/// One-shot redirect latch: the staged Z: dir serves the first load, but writes to Z: fail (Wine
/// free-space). Once the profile is loaded (profile_slot_active != 0), SHGetFolderPathW reverts to
/// the real %APPDATA% for every later load/save.
pub(crate) static SAVE_FIRST_LOAD_DONE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// ntdll NtCreateFile diagnostic: the boot save read happens below Win32, so this logs the
/// ER0000.sl2 open's NT path form and whether it is relative to a RootDirectory handle.
pub(crate) use er_telemetry_core::counters::SAVE_NTCREATE_DIAG_LOGGED;
pub(super) const SAVE_NTCREATE_DIAG_MAX: usize = 120;
/// The save commit prechecks free space via GetDiskFreeSpaceExW(saveDir), which on the Wine
/// Z:->/home mapping reports zero, aborting the write ("Failed to save game / corrupted"). The hook
/// reports ample free space for the save dir.
pub(crate) use er_telemetry_core::counters::SAVE_DISKFREE_LOGGED;
/// Under Wine the free-space queries funnel to ntdll!NtQueryVolumeInformationFile instead, so the
/// available allocation units for FileFsSizeInformation(3)/FileFsFullSizeInformation(7) are
/// overridden there too.
pub(crate) use er_telemetry_core::counters::SAVE_VOLINFO_LOGGED;
/// One-shot/idempotency state for the core and redirect save-hook installers.
pub(super) static SAVE_HOOK_INSTALL_STATE: SaveHookInstallState = SaveHookInstallState::new();
/// Count of redirected save-path opens; the first `SAVE_REDIRECT_LOG_MAX` are logged.
pub(crate) use er_telemetry_core::counters::SAVE_REDIRECT_HITS;
pub(crate) use er_telemetry_core::counters::SAVE_STEAM_API_STEAM_ID_LOGGED;
pub(crate) use er_telemetry_core::counters::SAVE_STEAM_ID_ENV_NORMALIZE_DONE;
const SAVE_REDIRECT_LOG_MAX: usize = 8;
/// Total CreateFileW calls the detour observed (proves the hook is live under Wine's
/// kernel32->kernelbase forwarding), plus a bounded log of save-like paths.
pub(crate) use er_telemetry_core::counters::SAVE_CREATEFILEW_CALLS;
pub(crate) use er_telemetry_core::counters::SAVE_CREATEFILEW_DIAG_LOGGED;
const SAVE_CREATEFILEW_DIAG_MAX: usize = 200;
/// Sparse-sampling counter for the save-like CreateFileW diag line: logs the first 8 hits, then at
/// power-of-two counts.
pub(crate) use er_telemetry_core::counters::SAVE_CREATEFILEW_DIAG_HITS;
static SAVE_CREATEFILEW_LAST_SAVE_LIKE_KIND: AtomicUsize =
    AtomicUsize::new(SavePathKind::None.as_usize());
pub(crate) use er_telemetry_core::counters::SAVE_CREATEFILEW_CONFIGURED_FILE_HITS;
pub(crate) use er_telemetry_core::counters::SAVE_CREATEFILEW_STAGE_SAVE_FILE_HITS;
pub(crate) use er_telemetry_core::counters::SAVE_CREATEFILEW_STAGE_STEAMID_DIR_HITS;
static MISSING_SAVE_DIALOG_GATE: er_save_redirect::MissingSaveGate =
    er_save_redirect::MissingSaveGate::new();
pub(crate) use er_telemetry_core::counters::MISSING_SAVE_BLOCKED_IO_LOGGED;
static SAVE_QUERY_LAST_SAVE_LIKE_KIND: AtomicUsize =
    AtomicUsize::new(SavePathKind::None.as_usize());

fn set_missing_save_dialog_state(state: er_save_redirect::MissingSaveState) {
    MISSING_SAVE_DIALOG_GATE.set(state);
}

pub(crate) fn missing_save_selection_pending() -> bool {
    MISSING_SAVE_DIALOG_GATE.is_pending()
}

/// Arm the missing-save picker after boot, when a save the boot check accepted turns out to be
/// unloadable.
///
/// The boot arm (`enforce_save_override_or_abort`) only checks that a save source exists on disk;
/// this covers a source the game then cannot load, whatever the reason.
///
/// The picker overlay (via `boot_open_missing_save_picker_if_pending`), the title `SetState` detour
/// and the `TitleTopDialog::open_menu` suppression all read `missing_save_selection_pending()` per
/// call, so setting the gate is the whole arm.
///
/// Idempotent: `MissingSaveGate::try_arm` is a compare-exchange from `Idle`, so a browse already
/// `Pending` or a save already `Ready` is untouched. Returns whether this call armed.
pub(crate) fn arm_missing_save_picker_after_boot(
    reason: er_save_picker_core::reason::MissingSaveReason,
) -> bool {
    let tag = reason.log_tag();
    // Order: refuse, then reset, then arm. The Present hook and the game task can be inside
    // `boot_open_missing_save_picker_if_pending` the instant `try_arm` returns, so every reset
    // precedes it. The resets clear what could steer a retry at the rejected save:
    //   * MISSING_SAVE_PICKER_SELECTED_SLOT, consulted first by `native_fullread_slot` and the
    //     product-core callsite;
    //   * OWN_STEPPER_EXPECTED_SLOT, the guard phase's identity check for a load in flight;
    //   * SAVE_PICKER_OS_BOOT_STATE, the boot picker's one-shot open latch (Idle = unowned).
    // A non-`Idle` gate (e.g. `Ready` with a boot pick in MISSING_SAVE_PICKER_SELECTED_SLOT) is
    // refused before any reset, or the resets would wipe that pick.
    let state_before = MISSING_SAVE_DIALOG_GATE.state();
    if state_before != er_save_redirect::MissingSaveState::Idle {
        append_autoload_debug(format_args!(
            "save-override: late missing-save picker arm DECLINED (reason={tag}) -- selection state is already {state_before:?}; a pick in flight or already made is never restarted, revoked, or cleared"
        ));
        return false;
    }
    er_telemetry_core::counters::MISSING_SAVE_PICKER_SELECTED_SLOT
        .store(usize::MAX, Ordering::SeqCst);
    OWN_STEPPER_EXPECTED_SLOT.store(OWN_STEPPER_SLOT_NONE, Ordering::SeqCst);
    SAVE_PICKER_OS_BOOT_STATE.store(er_save_picker_core::BOOT_PICKER_IDLE, Ordering::SeqCst);
    // Before the gate: the overlay seeds its banner from the recorded reason.
    er_save_picker_core::reason::record_missing_save_reason(reason);
    if !MISSING_SAVE_DIALOG_GATE.try_arm() {
        append_autoload_debug(format_args!(
            "save-override: late missing-save picker arm REFUSED (reason={tag}) -- selection state is already {:?}; a pick in flight or already made is never restarted or revoked",
            MISSING_SAVE_DIALOG_GATE.state()
        ));
        return false;
    }
    append_autoload_debug(format_args!(
        "save-override: *** REJECTING the boot-accepted save and ARMING the missing-save picker LATE (reason={tag} fault={:?}) *** -- the autoload could not load what the boot check accepted; the 05_010 file browser presents itself over the boot cover, world entry stays denied, and the user's pick supersedes this selection",
        reason.fault()
    ));
    true
}

/// Hand the user the picker for `reason`, whatever state the selection is already in.
///
/// The entry point every give-up site calls:
///
/// | gate state | what it means | what happens |
/// |---|---|---|
/// | `Idle` | nobody has been asked yet | arm, banner names `reason` |
/// | `Pending` | the picker is already up | nothing; a browse is never restarted |
/// | `Ready` | the user picked, and that pick has now failed | revoke and re-arm, banner names the file |
///
/// The `Ready` re-arm records
/// [`MissingSaveReason::PickedSaveDidNotLoad`](er_save_picker_core::reason::MissingSaveReason::PickedSaveDidNotLoad),
/// with the caller's `reason` as its detail and in the log.
///
/// Returns whether this call put the picker up.
pub(crate) fn offer_missing_save_picker(
    reason: er_save_picker_core::reason::MissingSaveReason,
) -> bool {
    use er_save_picker_core::reason::MissingSaveReason;
    // The table above is `MissingSaveGate::offer` (host-tested). `AlreadyUp` still goes through
    // the arm so the decline is logged with its reason.
    if er_save_redirect::MissingSaveOffer::RearmAfterFailedPick != MISSING_SAVE_DIALOG_GATE.offer()
    {
        return arm_missing_save_picker_after_boot(reason);
    }
    let picked = er_save_picker_core::reason::picked_save_path();
    append_autoload_debug(format_args!(
        "save-override: *** THE SAVE THE USER PICKED DID NOT LOAD (measured as {}) *** -- picked='{}'; revoking the released selection and putting the picker back up rather than leaving a title with no way forward",
        reason.log_tag(),
        picked
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<unrecorded>".to_owned())
    ));
    // Carry the caller's measurement into the banner before the reason is replaced.
    er_save_picker_core::reason::record_reason_detail(format!(
        "What failed: {} ({}).",
        reason.banner().detail(),
        reason.log_tag()
    ));
    er_telemetry_core::counters::MISSING_SAVE_PICKER_REPICK_COUNT.fetch_add(1, Ordering::SeqCst);
    // Back to `Idle` so the arm's own compare-exchange opens the gate.
    set_missing_save_dialog_state(er_save_redirect::MissingSaveState::Idle);
    arm_missing_save_picker_after_boot(MissingSaveReason::PickedSaveDidNotLoad)
}

/// True after an explicit loose save source (`er-quickload.toml save_file`) or the in-game picker
/// activated direct-file staging: the user's save is read-only and native reads/writes target our
/// staged `%APPDATA%` tree. The load path then uses the full-read chain, since the native Continue
/// row/profile summary can be stale or empty for loose saves.
pub(crate) fn direct_save_file_source_active() -> bool {
    SAVE_DIRECT_SOURCE_FILE.get().is_some()
}

/// True once the boot check accepted the active Steam user's default save as this run's source --
/// the `save-override: DEFAULT-USER-SAVE` line, i.e. the product path with no `save_file` configured.
///
/// A validated source like [`direct_save_file_source_active`]'s (`active_default_save_file()` found a
/// readable container of the expected size for the live SteamID64), with nothing staged. The
/// full-read guard's level floor needs it: without it an RL7 character on the product path failed
/// the guard (2026-09-06, `~/Elden/launch.sh`: `level=7 level_real=false -> guard_pass=false`).
pub(crate) fn default_user_save_source_active() -> bool {
    SAVE_REDIRECT_MODE.load(Ordering::SeqCst) == SAVE_REDIRECT_MODE_DEFAULT_USER
}
pub(crate) use er_telemetry_core::counters::SAVE_QUERY_CONFIGURED_FILE_HITS;
pub(crate) use er_telemetry_core::counters::SAVE_QUERY_STAGE_SAVE_FILE_HITS;
pub(crate) use er_telemetry_core::counters::SAVE_QUERY_STAGE_STEAMID_DIR_HITS;
/// Separate log budget for save-file queries (.sl2 / .co2 / ER0000): the shared diag cap is used up
/// by early-boot `eldenring\` churn (GraphicsConfig.xml etc.) before the save read.
pub(crate) use er_telemetry_core::counters::SAVE_SL2_QUERY_LOGGED;
const SAVE_SL2_QUERY_MAX: usize = 40;

/// Frames of "profile summary present but ZERO active slots" tolerated before the save-load watchdog
/// aborts: ~15s at 60fps, past the boot transient and well under the runtime cap.
pub(crate) use er_telemetry_core::counters::SAVE_WATCHDOG_ZERO_FRAMES;
pub(crate) const SAVE_WATCHDOG_ZERO_BUDGET: usize = 900;

/// The configured save file, if any.
fn env_save_file_path() -> Option<PathBuf> {
    configured_save_file()
}

type SaveRedirectSource = er_save_redirect::SaveSourcePlan;

fn validated_save_file_path(path: PathBuf) -> Option<PathBuf> {
    let shown = path.display().to_string();
    match er_save_redirect::validate_save_file_path(path) {
        Ok(path) => Some(path),
        Err(err) => {
            append_autoload_debug(format_args!(
                "save-override: REJECTED save source '{shown}' -- {}",
                err.describe()
            ));
            None
        }
    }
}

fn picker_status_for_save_source_rejection(
    err: er_save_redirect::SaveSourceRejection,
) -> er_save_picker_core::PickerStatusMessage {
    // Wording lives on the rejection itself, shared by both picker surfaces.
    let (title, message) = err.picker_status();
    er_save_picker_core::PickerStatusMessage::new(title, message)
}

/// Read-only never refuses a save: loading is a pure read. Picked and configured saves are staged
/// (reads and writes go to the copy) and call `validated_save_file_path` directly.
///
/// The default save is written in place in `DEFAULT-USER-SAVE` mode, and a stray read-only bit makes
/// the title-flow "Updating save data" write fail ("Failed to save game. Save data is corrupted."),
/// so clear it when possible. When it cannot be cleared, still load: the picker would stage a copy
/// and silently divert the user's progress away from the save they meant to play.
fn validated_default_save_file(path: PathBuf, source_label: &str) -> Option<PathBuf> {
    let validated = validated_save_file_path(path)?;
    if save_file_is_readonly(&validated) {
        make_file_writable(&validated);
        if save_file_is_readonly(&validated) {
            append_autoload_debug(format_args!(
                "save-override: DEFAULT save '{}' source={source_label} is read-only and could NOT be made writable -- LOADING IT ANYWAY (the load is a pure read); expect the game's own save-failure popup at the first autosave/quit-save until the file is made writable",
                validated.display()
            ));
        } else {
            append_autoload_debug(format_args!(
                "save-override: cleared a stray read-only bit on the game-owned DEFAULT save '{}' source={source_label} (Elden Ring writes this file in place and requires it writable)",
                validated.display()
            ));
        }
    }
    Some(validated)
}

fn validated_configured_save_file() -> Option<PathBuf> {
    // Staged, never written in place -- read-only is valid, so no writability check here.
    let path = env_save_file_path()?;
    // The game's own `%APPDATA%` save (written in place, local disk) keeps the full read.
    if save_file_writeback_allowed(&path) {
        return validated_save_file_path(path);
    }
    validated_save_file_metadata(path)
}

/// The configured save checked from its metadata alone: it exists, is a file, and is exactly
/// [`SAVE_OVERRIDE_EXPECTED_BYTES`] long. No byte of it is read.
///
/// This runs in `DllMain` under the loader lock, and the configured save can sit on a network
/// share. The full check (`er_save_redirect::validate_save_file_path`) read all 28 MB and parsed
/// the BND4 table there: ~270 ms on every run from the `/mnt/net` CIFS share against ~10 ms for a
/// local save (168 and 68 runs under `~/.cache/er-me3-runs`), and 19.2 s in run
/// br-20261214-004942-1287, whose log is silent from the AssertWrapper hook (+63ms) to the next
/// save-override line (+19258ms) while the main thread sat in D state at CIFS `wait_for_response`.
///
/// The cost: a right-sized file that is not a readable BND4 container is accepted here instead of
/// arming the picker at boot; whether a later load failure puts the picker up for it
/// (`offer_missing_save_picker` callers) is unmeasured. A stat on an unresponsive share still
/// blocks; it is one round trip instead of a full read.
fn validated_save_file_metadata(path: PathBuf) -> Option<PathBuf> {
    use er_save_redirect::SaveSourceRejection;
    let verdict = match fs::metadata(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(SaveSourceRejection::MissingOrNotFile)
        }
        Err(err) => Err(SaveSourceRejection::Inaccessible {
            raw_os_error: err.raw_os_error(),
        }),
        Ok(meta) if !meta.is_file() => Err(SaveSourceRejection::MissingOrNotFile),
        Ok(meta) if meta.len() != SAVE_OVERRIDE_EXPECTED_BYTES => {
            Err(SaveSourceRejection::WrongSize {
                len: meta.len(),
                expected: SAVE_OVERRIDE_EXPECTED_BYTES,
            })
        }
        Ok(_) => Ok(()),
    };
    match verdict {
        Ok(()) => Some(path),
        Err(err) => {
            append_autoload_debug(format_args!(
                "save-override: REJECTED save source '{}' -- {}",
                path.display(),
                err.describe()
            ));
            None
        }
    }
}

fn configured_active_steam_id64_env() -> Option<u64> {
    [
        "ER_QUICKLOAD_ACTIVE_STEAMID",
        "ER_QUICKLOAD_ACTIVE_STEAM_ID64",
    ]
    .into_iter()
    .find_map(|name| {
        let raw = std::env::var(name).ok()?;
        let trimmed = raw.trim();
        let is_steam_id =
            (16..=20).contains(&trimmed.len()) && trimmed.as_bytes().iter().all(u8::is_ascii_digit);
        is_steam_id
            .then(|| trimmed.parse::<u64>().ok())
            .flatten()
            .and_then(plausible_steam_id64)
    })
}

type SteamApiSteamUserV021Fn = unsafe extern "system" fn() -> *mut c_void;
type SteamApiISteamUserGetSteamIdFn = unsafe extern "system" fn(*mut c_void) -> u64;

/// The thread running this DLL's `DLL_PROCESS_ATTACH`, or 0 when no attach is in progress.
///
/// That thread holds the loader lock, and Steam must not be asked anything from it. The first
/// `SteamAPI_SteamUser_v021` call goes through steam_api64's `SteamInternal_ContextInit`, which
/// takes a process-wide critical section and calls into steamclient while holding it (read out of
/// the installed `steam_api64.dll`: `EnterCriticalSection` at `+0x7b90`, the init callback at
/// `+0x7ba7`, `GetISteamGenericInterface` through the client vtable at `+0x7c67`). Any other thread
/// that holds that section and needs the loader lock -- Seamless or the game initialising a Steam
/// interface, steamclient starting a worker thread -- closes the cycle. Run
/// br-20261014-225918-1523 wedged in that window of `DllMain`: its log ends on the line before the
/// one the SteamAPI resolution writes, with 21 threads, no CPU, and no thread able to start.
static DLL_ATTACH_THREAD_ID: AtomicU32 = AtomicU32::new(0);

/// One-shot latch for the line saying Steam was not asked from `DllMain`.
static STEAM_API_REFUSED_IN_DLL_ATTACH_LOGGED: AtomicUsize = AtomicUsize::new(0);

/// Marks the calling thread as the one inside `DllMain` until it is dropped.
pub(crate) struct DllAttachScope(());

impl DllAttachScope {
    pub(crate) fn enter() -> Self {
        DLL_ATTACH_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
        Self(())
    }
}

impl Drop for DllAttachScope {
    fn drop(&mut self) {
        DLL_ATTACH_THREAD_ID.store(0, Ordering::SeqCst);
    }
}

/// True on the thread that is inside this DLL's `DllMain`, which holds the loader lock.
fn on_dll_attach_thread() -> bool {
    let attaching = DLL_ATTACH_THREAD_ID.load(Ordering::SeqCst);
    attaching != 0 && attaching == unsafe { GetCurrentThreadId() }
}

fn steam_api_active_steam_id64() -> Option<u64> {
    if on_dll_attach_thread() {
        if STEAM_API_REFUSED_IN_DLL_ATTACH_LOGGED.swap(1, Ordering::SeqCst) == 0 {
            append_autoload_debug(format_args!(
                "save-override: SteamAPI not asked for the active account -- this thread is in DllMain and holds the loader lock (er-effects-rs-7p5l); the account is learned off the lock"
            ));
        }
        return None;
    }
    let steam_user_addr =
        unsafe { module_proc(b"steam_api64.dll\0", b"SteamAPI_SteamUser_v021\0") };
    let get_steam_id_addr =
        unsafe { module_proc(b"steam_api64.dll\0", b"SteamAPI_ISteamUser_GetSteamID\0") };
    if steam_user_addr == HOOK_ORIGINAL_UNSET || get_steam_id_addr == HOOK_ORIGINAL_UNSET {
        return None;
    }
    let steam_user: SteamApiSteamUserV021Fn = unsafe { std::mem::transmute(steam_user_addr) };
    let get_steam_id: SteamApiISteamUserGetSteamIdFn =
        unsafe { std::mem::transmute(get_steam_id_addr) };
    let iface = unsafe { steam_user() };
    if iface.is_null() {
        return None;
    }
    let steam_id = plausible_steam_id64(unsafe { get_steam_id(iface) })?;
    if SAVE_STEAM_API_STEAM_ID_LOGGED.swap(1, Ordering::SeqCst) == 0 {
        append_autoload_debug(format_args!(
            "save-override: SteamAPI active SteamID64 resolved: {steam_id}"
        ));
    }
    Some(steam_id)
}

fn configured_active_steam_id64() -> Option<(u64, &'static str)> {
    configured_active_steam_id64_env()
        .map(|steam_id| (steam_id, "early-env-active-steamid"))
        .or_else(|| {
            steam_api_active_steam_id64()
                .map(|steam_id| (steam_id, "early-steamapi-active-steamid"))
        })
}

/// The game-side save directory whose write-opens this crate's general save redirect maps into
/// the staged tree, or `None` when no general redirect is installed (the default game-owned
/// APPDATA mode, where the game already opens the live save directly).
///
/// The save-destination commit matches write-opens by full path: in staged/direct-file mode the
/// native writer still opens `...\Roaming\EldenRing\<steamid>\ER0000.sl2`, which
/// `save_redirect_path` then rewrites.
pub(crate) fn save_redirect_native_source_dir() -> Option<PathBuf> {
    SAVE_REDIRECT_DIR_W.get()?;
    let steam_id = plausible_steam_id64(OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst))?;
    Some(default_save_root()?.join(steam_id.to_string()))
}

pub(crate) fn default_save_root() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|profile| PathBuf::from(profile).join("AppData").join("Roaming"))
        })
        .map(|appdata| appdata.join("EldenRing"))
}

/// The Seamless co-op container ERSC is configured with, read from its `ersc_settings.ini`.
/// `ER0000.co2` is only ERSC's default: the ini's save file extension is user-configurable.
///
/// Resolved once: the ini is on disk before the process starts, so staging can use it at
/// DllMain+~190ms while `seamless_coop_loaded()` is still false. Looked up beside `ersc.dll`, then
/// in the game's `SeamlessCoop/`, then ERSC's default extension.
pub(crate) fn seamless_save_container_name() -> &'static str {
    static NAME: OnceLock<&'static str> = OnceLock::new();
    NAME.get_or_init(|| {
        let (extension, source) = ersc_settings_path()
            .and_then(|path| {
                let ini = fs::read_to_string(&path).ok()?;
                let extension = er_save_redirect::parse_ersc_save_file_extension(&ini)?.to_owned();
                Some((extension, path.display().to_string()))
            })
            .unwrap_or_else(|| {
                (
                    er_save_redirect::DEFAULT_SEAMLESS_SAVE_FILE_EXTENSION.to_owned(),
                    "ersc default (no readable ersc_settings.ini)".to_owned(),
                )
            });
        let name = er_save_redirect::save_container_name_for_extension(&extension);
        append_autoload_debug(format_args!(
            "save-override: Seamless save container resolved to '{name}' from {source}"
        ));
        Box::leak(name.into_boxed_str())
    })
}

/// On-disk path of an already-loaded module, or None when it is not resident.
fn resident_module_path(module_name: &[u8]) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    let module = unsafe { GetModuleHandleA(PCSTR::from_raw(module_name.as_ptr())) }.ok()?;
    if module.0 as usize == 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let len = unsafe {
        crate::ffi::GetModuleFileNameW(module.0 as isize, buf.as_mut_ptr(), buf.len() as u32)
    };
    if len == 0 || len as usize >= buf.len() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(
        &buf[..len as usize],
    )))
}

/// `ersc_settings.ini` beside the resident `ersc.dll`, else under the game's `SeamlessCoop/`.
fn ersc_settings_path() -> Option<PathBuf> {
    const SETTINGS_FILE: &str = "ersc_settings.ini";
    let beside_module = resident_module_path(b"ersc.dll\0")
        .and_then(|path| path.parent().map(|dir| dir.join(SETTINGS_FILE)))
        .filter(|path| path.is_file());
    beside_module.or_else(|| {
        let path = game_directory_path()?
            .join("SeamlessCoop")
            .join(SETTINGS_FILE);
        path.is_file().then_some(path)
    })
}

/// The container the active runtime writes to. Not the acceptance list
/// ([`active_default_save_file_names`]) and not the staging names: staging runs at DllMain+~190ms,
/// before me3 loads `ersc.dll`, so it writes every name (`staged_save_container_names`).
pub(crate) fn active_default_save_file_name() -> &'static str {
    if save_picker_seamless_mode_after_settle("active-default-save-file-name") {
        seamless_save_container_name()
    } else {
        er_save_redirect::VANILLA_SAVE_CONTAINER_NAME
    }
}

/// Every container name a staging pass writes, cached for the process.
pub(crate) fn staged_save_container_names() -> &'static [&'static str] {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        er_save_redirect::staged_save_container_names_for(seamless_save_container_name())
            .into_iter()
            .map(|name| &*Box::leak(name.into_boxed_str()))
            .collect()
    })
}

/// Container names the active runtime will load, in priority order.
///
/// Asymmetric, matching every picker surface (`if seamless { ["co2","sl2"] } else { ["sl2"] }`):
///
/// * **Seamless** takes the co-op container ([`seamless_save_container_name`]) and `ER0000.sl2`,
///   preferring the co-op one; the picker can accept a vanilla `.sl2` there.
/// * **Vanilla** takes only `ER0000.sl2`, so an offline session never advances co-op progress.
///
/// With none present, discovery returns "no save" and the missing-save picker opens.
pub(crate) fn active_default_save_file_names() -> &'static [&'static str] {
    static VANILLA_ONLY: [&str; 1] = [er_save_redirect::VANILLA_SAVE_CONTAINER_NAME];
    static SEAMLESS: OnceLock<Vec<&'static str>> = OnceLock::new();
    if !save_picker_seamless_mode_after_settle("active-default-save-file-names") {
        return &VANILLA_ONLY;
    }
    SEAMLESS.get_or_init(|| {
        er_save_redirect::active_save_container_names_for(true, seamless_save_container_name())
            .into_iter()
            .map(|name| &*Box::leak(name.into_boxed_str()))
            .collect()
    })
}

/// Accept a default-save candidate only when it holds a readable character: the game creates a
/// full-size (28 MB) empty container on a no-save boot, which must read as "no save".
fn default_save_with_character(path: PathBuf) -> Option<PathBuf> {
    let bytes = fs::read(&path).ok()?;
    if save_bytes_have_any_character(&bytes) {
        return Some(path);
    }
    append_autoload_debug(format_args!(
        "save-override: default save '{}' has ZERO readable character slots (native empty container); treating as no save",
        path.display()
    ));
    None
}

/// `BOOT_SAVE_CONTAINER_MATCHES_RUNTIME`: the boot check accepted the container the runtime opens
/// (or accepted nothing and armed the picker, which is equally correct).
const BOOT_SAVE_CONTAINER_MATCH_YES: usize = 1;
/// `BOOT_SAVE_CONTAINER_MATCHES_RUNTIME`: the boot check validated a container the runtime will
/// never read. Unreachable once the check is container-exact; kept so a regression is visible.
const BOOT_SAVE_CONTAINER_MATCH_MISMATCH: usize = 2;

/// Container names the boot default-save check may accept, cached for the process.
///
/// Not [`active_default_save_file_names`]: the boot check has no redirect, and the runtime then
/// opens its own container by name, so under Seamless accepting `.sl2` would validate a file the
/// runtime never reads (and the title built its menu against an empty `ProfileSummary`).
/// See `er_save_redirect::default_save_container_names_for` (host-tested).
pub(crate) fn default_save_boot_container_names() -> &'static [&'static str] {
    static VANILLA_ONLY: [&str; 1] = [er_save_redirect::VANILLA_SAVE_CONTAINER_NAME];
    static SEAMLESS: OnceLock<Vec<&'static str>> = OnceLock::new();
    if !save_picker_seamless_mode_after_settle("default-save-boot-container-names") {
        return &VANILLA_ONLY;
    }
    SEAMLESS.get_or_init(|| {
        er_save_redirect::default_save_container_names_for(true, seamless_save_container_name())
            .into_iter()
            .map(|name| &*Box::leak(name.into_boxed_str()))
            .collect()
    })
}

/// Publish whether the boot check's answer names the container the runtime opens.
///
/// `accepted` is the container the check took, or `None` when it took nothing (picker armed --
/// correct, not a mismatch). A mismatch is unreachable with [`default_save_boot_container_names`];
/// the oracle makes a regression visible from RAM.
fn record_boot_save_container_match(accepted: Option<&str>) {
    let runtime = active_default_save_file_name();
    let matches = er_save_redirect::boot_save_container_matches_runtime(accepted, runtime);
    BOOT_SAVE_CONTAINER_MATCHES_RUNTIME.store(
        if matches {
            BOOT_SAVE_CONTAINER_MATCH_YES
        } else {
            BOOT_SAVE_CONTAINER_MATCH_MISMATCH
        },
        Ordering::SeqCst,
    );
    if !matches {
        append_autoload_debug(format_args!(
            "save-override: BOOT CONTAINER MISMATCH -- the default-save check accepted '{}' but the runtime opens '{runtime}'; that save will never be read",
            accepted.unwrap_or("<none>")
        ));
    }
}

fn default_save_file_for_steam_id64(steam_id: u64) -> Option<PathBuf> {
    let root = default_save_root()?;
    // Boot acceptance is container-exact; see `default_save_boot_container_names`.
    let found = default_save_boot_container_names().iter().find_map(|name| {
        validated_default_save_file(
            default_save_file_path(&root, steam_id, name),
            "active-default-save",
        )
        .and_then(default_save_with_character)
        .map(|path| (path, *name))
    });
    record_boot_save_container_match(found.as_ref().map(|(_, name)| *name));
    found.map(|(path, _)| path)
}

fn default_save_file_candidates() -> Vec<(PathBuf, u64)> {
    let Some(root) = default_save_root() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let steam_id = entry
                .file_name()
                .to_str()
                .and_then(steam_id64_from_dir_name)?;
            // Container-exact, as in `default_save_file_for_steam_id64`.
            default_save_boot_container_names()
                .iter()
                .find_map(|name| {
                    validated_default_save_file(
                        default_save_file_path(&root, steam_id, name),
                        "default-save-candidate",
                    )
                    .and_then(default_save_with_character)
                })
                .map(|path| (path, steam_id))
        })
        .collect()
}

fn active_default_save_file() -> Option<(PathBuf, u64, &'static str)> {
    if let Some((steam_id, reason)) = configured_active_steam_id64() {
        return match default_save_file_for_steam_id64(steam_id) {
            Some(path) => Some((path, steam_id, reason)),
            None => {
                append_autoload_debug(format_args!(
                    "save-override: no plausible default save for active SteamID64 {steam_id} ({reason})"
                ));
                None
            }
        };
    }
    let mut candidates = default_save_file_candidates();
    if candidates.len() == 1 {
        let (path, steam_id) = candidates.remove(0);
        return Some((path, steam_id, "single-default-save-dir"));
    }
    append_autoload_debug(format_args!(
        "save-override: active default save unresolved -- active SteamID64 unavailable and plausible default save candidate count={}",
        candidates.len()
    ));
    None
}

pub(crate) fn configured_or_default_save_file() -> Option<PathBuf> {
    configured_save_file().or_else(|| active_default_save_file().map(|(path, _, _)| path))
}

fn direct_mode_native_active_save_file() -> Option<PathBuf> {
    SAVE_DIRECT_SOURCE_FILE.get()?;
    let steam_id = OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst);
    plausible_steam_id64(steam_id)?;
    ensure_direct_stage_for_steam_id(steam_id);
    Some(default_save_file_path(
        &default_save_root()?,
        steam_id,
        active_default_save_file_name(),
    ))
}

/// Runtime-active save file for System->Quit character switching. For a direct/picked save this is
/// the native `%APPDATA%/EldenRing/<steamid>/ER0000.{co2|sl2}` path (redirected to the staged copy),
/// never `SAVE_DIRECT_SOURCE_FILE`, which would overwrite the user's save.
pub(crate) fn active_save_file_for_system_quit() -> Option<PathBuf> {
    if SAVE_DIRECT_SOURCE_FILE.get().is_some() {
        return direct_mode_native_active_save_file();
    }
    configured_or_default_save_file()
}

fn save_redirect_source_for_validated_file(path: PathBuf) -> SaveRedirectSource {
    // Explicit/picked saves are read-only sources even under an `EldenRing/<steamid>/ER0000.*`
    // layout, unless the planner proves this is the game-owned default-save root.
    let writeback_allowed = save_file_writeback_allowed(&path);
    er_save_redirect::plan_validated_save_source(path, writeback_allowed)
}

fn save_override_redirect_source() -> Option<SaveRedirectSource> {
    validated_configured_save_file().map(save_redirect_source_for_validated_file)
}

/// Outcome of `enforce_save_override_or_abort`. The abort path does not return.
pub(crate) enum SaveOverrideMode {
    /// Pure telemetry/observe-only: no save source required, no redirect installed.
    TelemetryOnly,
    /// A valid explicit save source was resolved; the redirect hook should be installed.
    Redirect,
    /// No explicit source was supplied; the active Steam user's default save exists and is used in place.
    DefaultUserSave,
    /// The container is not knowable yet: nothing accepted, no picker armed. Resolved on the first
    /// game-task tick by [`resolve_deferred_save_override`].
    Deferred,
}

/// One-shot latch for the deferred default-save decision: 1 = `enforce_save_override_or_abort`
/// deferred and [`resolve_deferred_save_override`] still owes an answer.
static SAVE_OVERRIDE_DECISION_DEFERRED: AtomicUsize = AtomicUsize::new(0);

fn activate_save_redirect_source(
    source: SaveRedirectSource,
    source_label: &'static str,
) -> SaveOverrideMode {
    match source {
        SaveRedirectSource::StagedRoot {
            file,
            steam_id,
            root_wide,
        } => {
            OBSERVED_ACTIVE_STEAM_ID64.store(steam_id, Ordering::SeqCst);
            normalize_env_save_file_to_known_steam_id(&file, steam_id, source_label);
            SAVE_STEAM_ID_ENV_NORMALIZE_DONE.store(1, Ordering::SeqCst);
            // UTF-8 Lossy: log-only decode of configured Windows wide path for probe confirmation.
            let shown = String::from_utf16_lossy(root_wide.as_slice());
            let _ = SAVE_REDIRECT_DIR_W.set(root_wide.into_vec());
            SAVE_REDIRECT_MODE.store(SAVE_REDIRECT_MODE_STAGED_ROOT, Ordering::SeqCst);
            append_autoload_debug(format_args!(
                "save-override: ENFORCED -- redirecting native save root to staged root '{shown}' source={source_label}"
            ));
            SaveOverrideMode::Redirect
        }
        SaveRedirectSource::DirectFile {
            file,
            stage_root,
            root_wide,
        } => {
            // Not under the loader lock: the stage root sits beside the source, which may be on a
            // network share. From `DllMain` the game's first `SHGetFolderPathW(CSIDL_APPDATA)`, the
            // call that hands it this root, creates them (`ensure_direct_stage_case_dirs`).
            let in_dll_attach = on_dll_attach_thread();
            if !in_dll_attach {
                for dir in direct_stage_case_dirs(&stage_root) {
                    let _ = std::fs::create_dir_all(dir);
                }
            }
            // UTF-8 Lossy: log-only decode of configured source/stage paths for probe confirmation.
            let shown = file.display().to_string();
            let stage_shown = String::from_utf16_lossy(root_wide.as_slice());
            let configured_file = file.clone();
            let explicit_steam_id = configured_active_steam_id64();
            let _ = SAVE_DIRECT_SOURCE_FILE.set(file);
            let _ = SAVE_DIRECT_STAGE_ROOT.set(stage_root);
            let _ = SAVE_REDIRECT_DIR_W.set(root_wide.into_vec());
            SAVE_REDIRECT_MODE.store(SAVE_REDIRECT_MODE_DIRECT_FILE, Ordering::SeqCst);
            if let Some((steam_id, reason)) = explicit_steam_id {
                OBSERVED_ACTIVE_STEAM_ID64.store(steam_id, Ordering::SeqCst);
                // From `DllMain` the source is not read: the normalize one-shot and the stage run
                // on the game's first save-path open naming this account, off the loader lock.
                if !in_dll_attach {
                    normalize_env_save_file_to_known_steam_id(&configured_file, steam_id, reason);
                    SAVE_STEAM_ID_ENV_NORMALIZE_DONE.store(1, Ordering::SeqCst);
                    ensure_direct_stage_for_steam_id(steam_id);
                }
            }
            // From `DllMain` only the env override can name the account (see `DLL_ATTACH_THREAD_ID`);
            // otherwise the save detours learn it from the game's first save-path open and stage
            // before redirecting that open (`observe_steam_id64_from_save_path`).
            let staging = if in_dll_attach {
                "staging waits for the game's first save-path open, off the loader lock"
            } else if explicit_steam_id.is_some() {
                "staged now"
            } else {
                "account not known yet, so staging waits for the first save-path open to name it"
            };
            append_autoload_debug(format_args!(
                "save-override: ENFORCED -- staging supplied save source '{shown}' into private native save root '{stage_shown}' source={source_label} active_steamid={} (source is never a write target); {staging}",
                explicit_steam_id.map(|(steam_id, _)| steam_id).unwrap_or(0)
            ));
            SaveOverrideMode::Redirect
        }
    }
}

/// Called early in `DllMain` (before any save IO). Explicit save sources still install the
/// redirect hook. With no explicit source, the default-save decision is deferred to the first
/// game-task tick ([`resolve_deferred_save_override`]) unless the env override already names the
/// active account, because naming it otherwise means asking SteamAPI, which this thread may not do
/// under the loader lock. If neither source exists, the user can choose a save file or quit.
pub(crate) fn enforce_save_override_or_abort() -> SaveOverrideMode {
    if save_override_telemetry_only() {
        append_autoload_debug(format_args!(
            "save-override: TELEMETRY-ONLY mode -- save source not enforced (loads nothing; no default-dir read for a character)"
        ));
        return SaveOverrideMode::TelemetryOnly;
    }
    // In DllMain, before me3 loads `ersc.dll`, `seamless_coop_loaded()` is a false negative and
    // would name `ER0000.sl2` on a Seamless run (2026-09-05: `.sl2` accepted at +51ms while the game
    // used `.co2`, and the boot parked at the title). Defer to the first game-task tick: me3 loads
    // every `[[natives]]` entry before `CSTaskImp` exists, and no save IO in between depends on it.
    if configured_save_file().is_none() && !crate::telemetry::seamless_coop_loaded() {
        SAVE_OVERRIDE_DECISION_DEFERRED.store(1, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "save-override: DEFERRED -- {}, and the ERSC module latch has not settled yet (ersc.dll loads after our DllMain, so a read here answers a false negative and would name ER0000.sl2 on a Seamless run). Accepting no default save and arming no picker; the first game-task tick decides.",
            configured_save_file_absence_reason()
        ));
        return SaveOverrideMode::Deferred;
    }
    // Only SteamAPI or the env override can name the active account, and SteamAPI may not be asked
    // from here (see `DLL_ATTACH_THREAD_ID`). The candidate-folder fallback is no substitute: with
    // two accounts' folders on disk it answers "unresolved" and would arm the picker for a save
    // that exists. So defer to the same tick as the container question above.
    if configured_save_file().is_none() && configured_active_steam_id64_env().is_none() {
        SAVE_OVERRIDE_DECISION_DEFERRED.store(1, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "save-override: DEFERRED -- {}, and the active account is SteamAPI's to name, which DllMain may not ask under the loader lock (er-effects-rs-7p5l). Accepting no default save and arming no picker; the first game-task tick decides.",
            configured_save_file_absence_reason()
        ));
        return SaveOverrideMode::Deferred;
    }
    if configured_save_file().is_none()
        && let Some((file, steam_id, reason)) = active_default_save_file()
    {
        OBSERVED_ACTIVE_STEAM_ID64.store(steam_id, Ordering::SeqCst);
        SAVE_REDIRECT_MODE.store(SAVE_REDIRECT_MODE_DEFAULT_USER, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "save-override: DEFAULT-USER-SAVE -- {}; using active SteamID64 {steam_id} ({reason}) default save '{}' with no redirect",
            configured_save_file_absence_reason(),
            file.display()
        ));
        return SaveOverrideMode::DefaultUserSave;
    }
    if let Some(source) = save_override_redirect_source() {
        return activate_save_redirect_source(source, "early-enforced-configured-save");
    }
    append_autoload_debug(format_args!(
        "save-override: no usable autoload save (a configured save was rejected -- the REJECTED line above names the file and the exact reason -- or there is no readable active default among {:?} at exactly {} bytes; read-only is NOT a rejection reason). config_error={}. Arming the IN-GAME missing-save picker: the title boots to its native no-save menu and the 05_010 file browser presents itself (save_picker_menu.rs); world entry stays denied until a save is picked.",
        default_save_boot_container_names(),
        SAVE_OVERRIDE_EXPECTED_BYTES,
        runtime_config_error().unwrap_or_else(|| "none".to_owned())
    ));
    er_save_picker_core::reason::record_missing_save_reason(
        er_save_picker_core::reason::MissingSaveReason::BootNoUsableSave,
    );
    set_missing_save_dialog_state(er_save_redirect::MissingSaveState::Pending);
    SaveOverrideMode::Redirect
}

/// Answer the decision [`enforce_save_override_or_abort`] deferred. Called from the first game-task
/// tick and idempotent after it.
///
/// me3 loads every `[[natives]]` entry, `ersc.dll` included, before `CSTaskImp` exists, so here
/// `seamless_coop_loaded()` is settled. With no readable default save in the settled container,
/// the missing-save picker is armed.
pub(crate) fn resolve_deferred_save_override() {
    if SAVE_OVERRIDE_DECISION_DEFERRED.swap(0, Ordering::SeqCst) == 0 {
        return;
    }
    let seamless = crate::telemetry::seamless_coop_loaded();
    if let Some((file, steam_id, reason)) = active_default_save_file() {
        OBSERVED_ACTIVE_STEAM_ID64.store(steam_id, Ordering::SeqCst);
        SAVE_REDIRECT_MODE.store(SAVE_REDIRECT_MODE_DEFAULT_USER, Ordering::SeqCst);
        append_autoload_debug(format_args!(
            "save-override: DEFAULT-USER-SAVE (settled on the first game-task tick, seamless={seamless}) -- using active SteamID64 {steam_id} ({reason}) default save '{}' with no redirect",
            file.display()
        ));
        return;
    }
    append_autoload_debug(format_args!(
        "save-override: no usable autoload save once the container settled (seamless={seamless}; searched {:?} at exactly {} bytes). Arming the IN-GAME missing-save picker.",
        default_save_boot_container_names(),
        SAVE_OVERRIDE_EXPECTED_BYTES
    ));
    // The arm does the state transition and records the banner reason.
    arm_missing_save_picker_after_boot(
        er_save_picker_core::reason::MissingSaveReason::SettledNoUsableSave,
    );
}

/// Seamless vs vanilla for save selection, from the ERSC runtime module latch
/// (`seamless_coop_loaded()`). Only correct once ERSC has PEB-registered, which it may do after our
/// DllMain.
pub(crate) fn save_picker_seamless_mode_after_settle(reason: &str) -> bool {
    let seamless = crate::telemetry::seamless_coop_loaded();
    // Logged on change with an occurrence count -- this is re-derived per call from hot paths.
    crate::telemetry::log_save_picker_mode(seamless, reason);
    seamless
}

/// Complete the missing-save selection from the in-game title picker (menu thread): validate the
/// container, persist the picked directory, activate the redirect source, install the redirect hooks
/// (Once-guarded) and release the missing-save gate. A rejection carries the user-facing reason and
/// leaves state unchanged so the picker stays up.
pub(crate) fn complete_missing_save_selection_from_picker(
    path: &Path,
) -> er_save_picker_core::MissingSaveSelectionOutcome {
    use er_save_picker_core::MissingSaveSelectionOutcome;
    // No writability check: the pick is staged and the source is never a write target.
    let validated = match er_save_redirect::validate_save_file_path(path.to_path_buf()) {
        Ok(path) => path,
        Err(err) => {
            let message = picker_status_for_save_source_rejection(err);
            append_autoload_debug(format_args!(
                "save-override: title picker rejected invalid save '{}' -- {err:?} visible='{}: {}'",
                path.display(),
                message.headline(),
                message.detail()
            ));
            return MissingSaveSelectionOutcome::Rejected(message);
        }
    };
    // The same predicate the listing filters on (it also refuses `NoLoadableCharacter`), so the path
    // editor and the OS dialog cannot commit a container the browser would not list.
    let extensions: &[&str] = if save_picker_seamless_mode_after_settle("missing-save-completion") {
        &["co2", "sl2"]
    } else {
        &["sl2"]
    };
    let slots = match er_save_picker_core::save_picker_accepts(
        &validated,
        &er_save_picker_core::PickerIntent::LoadSource,
        extensions,
    ) {
        Ok(slots) => slots,
        Err(rejection) => {
            let message = rejection.status_message(extensions[0]);
            append_autoload_debug(format_args!(
                "save-override: title picker REFUSED '{}' -- {rejection:?} visible='{}: {}'",
                validated.display(),
                message.headline(),
                message.detail()
            ));
            return MissingSaveSelectionOutcome::Rejected(message);
        }
    };
    if autoupdate_preferred_picker_dir_enabled()
        && let Some(dir) = validated.parent().filter(|dir| !dir.as_os_str().is_empty())
    {
        remember_preferred_save_picker_dir(dir);
    }
    // A second selection cannot re-point the write-once redirect; it restages the bytes, or the
    // pick is refused on screen.
    if redirect_source_already_locked_in() {
        if !restage_picked_save_over_active_stage(&validated) {
            let message = er_save_picker_core::reason::redirect_already_committed_banner();
            append_autoload_debug(format_args!(
                "save-override: title picker could NOT commit '{}' -- the redirect is already activated and this run has no private stage tree to restage into; the pick is refused rather than silently loading the save it was meant to replace",
                validated.display()
            ));
            return MissingSaveSelectionOutcome::Rejected(message);
        }
    } else {
        let source = save_redirect_source_for_validated_file(validated.clone());
        let _ = activate_save_redirect_source(source, "title-picker-selection");
        // The game opens the staged container, and `SAVE_DIRECT_STAGE_DONE_STEAM_ID` is stored
        // only on a complete copy, so a mismatch means staging failed: refuse rather than release
        // the gate onto whatever was already staged.
        let staged_for = SAVE_DIRECT_STAGE_DONE_STEAM_ID.load(Ordering::SeqCst);
        let active = OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst);
        if SAVE_REDIRECT_MODE.load(Ordering::SeqCst) == SAVE_REDIRECT_MODE_DIRECT_FILE
            && staged_for != active
        {
            let detail = er_save_picker_core::reason::reason_detail().unwrap_or_else(|| {
                "This mod did not record which step failed, which is a defect in the mod and not in your save.".to_owned()
            });
            let message = er_save_picker_core::reason::stage_copy_failed_banner(&detail);
            append_autoload_debug(format_args!(
                "save-override: title picker could NOT commit '{}' -- staging did not complete (stage_done_steamid={staged_for} active_steamid={active}); the pick is refused rather than releasing the gate onto whatever is already staged",
                validated.display()
            ));
            return MissingSaveSelectionOutcome::Rejected(message);
        }
    }
    install_save_redirect_hooks();
    er_save_picker_core::reason::record_picked_save(&validated);
    set_missing_save_dialog_state(er_save_redirect::MissingSaveState::Ready);
    append_autoload_debug(format_args!(
        "save-override: title picker selected save '{}' with {} loadable character slot(s) {:?}; redirect active, missing-save gate released",
        validated.display(),
        slots.len(),
        slots
            .iter()
            .map(|slot| format!("{}:{} rl{}", slot.slot, slot.name, slot.level))
            .collect::<Vec<_>>()
    ));
    MissingSaveSelectionOutcome::Completed
}

/// Whether this process has already committed the redirect to a save source.
///
/// The pointers a commit sets are `OnceLock`s, so a second commit would be a silent no-op; a second
/// selection reads this and restages instead.
fn redirect_source_already_locked_in() -> bool {
    SAVE_DIRECT_SOURCE_FILE.get().is_some() || SAVE_REDIRECT_DIR_W.get().is_some()
}

/// Diagnostic-only observer for save-like IO while the missing-save selection is pending. The IO
/// must proceed: the title has to finish its no-save boot for the 05_010 file browser to present
/// itself, and the pick later fires a title reload, so nothing read now is committed.
pub(super) fn wait_for_missing_save_dialog_if_pending(path: &[u16]) {
    if !MISSING_SAVE_DIALOG_GATE.is_pending() {
        return;
    }
    let hit = MISSING_SAVE_BLOCKED_IO_LOGGED.fetch_add(1, Ordering::SeqCst);
    if hit < 8 {
        // UTF-8 Lossy: log-only decode of a Windows wide path for probe diagnosis.
        let p = String::from_utf16_lossy(path);
        append_autoload_debug(format_args!(
            "save-override: native save-file IO proceeding while the in-game missing-save picker is pending path='{p}'"
        ));
    }
}

/// Length of a NUL-terminated UTF-16 string at `ptr` (excludes the NUL). 0 on null pointer.
pub(super) unsafe fn wide_len(ptr: *const u16) -> usize {
    if ptr.is_null() {
        return 0;
    }
    let mut len = 0usize;
    // Bounded scan: a path longer than this is not a real Windows path; stop to stay safe.
    const WIDE_SCAN_MAX: usize = 0x8000;
    while len < WIDE_SCAN_MAX {
        if unsafe { *ptr.add(len) } == 0 {
            break;
        }
        len += 1;
    }
    len
}

/// Stage for the SteamID64 a requested save path names, or create the stage dirs when it names none.
fn ensure_direct_stage_for_requested_path(path: &[u16]) {
    let Some(root) = SAVE_DIRECT_STAGE_ROOT.get() else {
        return;
    };
    match plan_direct_stage_request(path) {
        DirectStageRequestPlan::SteamId(steam_id) => ensure_direct_stage_for_steam_id(steam_id),
        DirectStageRequestPlan::NoSteamId(kind) => {
            SAVE_DIRECT_STAGE_NO_STEAMID_HITS.fetch_add(1, Ordering::SeqCst);
            SAVE_DIRECT_STAGE_LAST_NO_STEAMID_KIND.store(kind.as_usize(), Ordering::SeqCst);
            let hit = SAVE_DIRECT_STAGE_DIAG_HITS.fetch_add(1, Ordering::SeqCst);
            if hit < 8 {
                // UTF-8 Lossy: log-only decode of a Windows wide path for probe diagnosis.
                let shown = String::from_utf16_lossy(path);
                let kind_label = kind.label();
                append_autoload_debug(format_args!(
                    "save-override: direct-file stage pending -- no SteamID64 in {kind_label} requested path '{shown}'"
                ));
            }
            for dir in direct_stage_case_dirs(root) {
                let _ = std::fs::create_dir_all(dir);
            }
        }
    }
}

fn make_file_writable(path: &Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            // Windows-only DLL: this clears FILE_ATTRIBUTE_READONLY; the lint is about Unix 0o666.
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

fn remove_file_for_overwrite(path: &Path) -> std::io::Result<()> {
    make_file_writable(path);
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Read the configured source once and stamp the active account's SteamID into it.
///
/// One read per staging pass; the same bytes go to every container name.
///
/// The bytes are validated here: `DllMain` checks the configured source from its metadata only
/// (`validated_save_file_metadata`), so the size and BND4 checks of
/// `er_save_redirect::validate_save_file_path` run on the bytes this pass reads anyway. A failed
/// open is `Inaccessible` (or `MissingOrNotFile`) and a failed read of an opened file is
/// `Unreadable`, the same split as that function's stat-then-read.
fn read_normalized_save_for_stage(
    source: &Path,
    steam_id: u64,
) -> Result<Vec<u8>, er_save_redirect::SaveSourceRejection> {
    use er_save_redirect::SaveSourceRejection;
    use std::io::Read as _;
    let mut file = fs::File::open(source).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            SaveSourceRejection::MissingOrNotFile
        } else {
            SaveSourceRejection::Inaccessible {
                raw_os_error: err.raw_os_error(),
            }
        }
    })?;
    let mut bytes = Vec::with_capacity(SAVE_OVERRIDE_EXPECTED_BYTES as usize);
    file.read_to_end(&mut bytes)
        .map_err(|err| SaveSourceRejection::Unreadable {
            raw_os_error: err.raw_os_error(),
        })?;
    validate_staged_source_bytes(&bytes)?;
    match er_save_loader::bnd4::normalize_steam_id_in_place(&mut bytes, steam_id) {
        Ok(report) if report.changed() => append_autoload_debug(format_args!(
            "save-override: direct-file staging normalized private copy source='{}' steam_id={steam_id} char_patched={} user_data10_patched={} md5_rewritten={}",
            source.display(),
            report.character_slots_patched,
            report.user_data10_patched,
            report.md5_rewritten
        )),
        Ok(_) => {}
        Err(err) => append_autoload_debug(format_args!(
            "save-override: direct-file staging normalization skipped source='{}' steam_id={steam_id}: {err:?}",
            source.display()
        )),
    }
    Ok(bytes)
}

/// Exactly [`SAVE_OVERRIDE_EXPECTED_BYTES`] long and a structurally readable BND4 container.
fn validate_staged_source_bytes(bytes: &[u8]) -> Result<(), er_save_redirect::SaveSourceRejection> {
    use er_save_redirect::SaveSourceRejection;
    if bytes.len() as u64 != SAVE_OVERRIDE_EXPECTED_BYTES {
        return Err(SaveSourceRejection::WrongSize {
            len: bytes.len() as u64,
            expected: SAVE_OVERRIDE_EXPECTED_BYTES,
        });
    }
    er_save_loader::bnd4::parse_entries(bytes).map_err(|_| SaveSourceRejection::NotBnd4)?;
    Ok(())
}

fn write_staged_save(bytes: &[u8], target: &Path) -> std::io::Result<u64> {
    remove_file_for_overwrite(target)?;
    std::fs::write(target, bytes)?;
    make_file_writable(target);
    Ok(bytes.len() as u64)
}

/// The SteamID64 whose boot stage failed, or 0. One attempt per account: a dead or read-only share
/// would otherwise stall every later save-path open on the same doomed read.
static SAVE_DIRECT_BOOT_STAGE_FAILED_STEAM_ID: AtomicU64 = AtomicU64::new(0);

/// Signalled by `release_stage_in_progress` each time a staging pass gives up the latch.
static STAGE_RELEASED: (std::sync::Mutex<()>, std::sync::Condvar) =
    (std::sync::Mutex::new(()), std::sync::Condvar::new());

/// Hard cap on one wait for a stage in flight. Run br-20261214-004942-1287 measured a 19.2 s read
/// of the configured save from the network share, so a real stage fits; past the cap the open goes
/// on rather than hang the game thread on a share that stopped answering.
const STAGE_WAIT_CAP: std::time::Duration = std::time::Duration::from_secs(30);

/// Give up the staging latch and wake every open waiting on it.
///
/// The store happens before the mutex is taken, so a waiter either sees the latch clear when it
/// checks under the mutex, or is already parked when the notify arrives.
fn release_stage_in_progress() {
    SAVE_DIRECT_STAGE_IN_PROGRESS_STEAM_ID.store(0, Ordering::SeqCst);
    let (lock, released) = &STAGE_RELEASED;
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    released.notify_all();
}

/// Block until no staging pass holds `SAVE_DIRECT_STAGE_IN_PROGRESS_STEAM_ID`, for at most
/// `STAGE_WAIT_CAP`.
///
/// The caller is an outermost detour body about to let the game read the stage tree, so it waits
/// rather than reading a missing or half-written container. Every exit of
/// `stage_save_source_into_root` releases the latch through `release_stage_in_progress` (directly
/// or through `stage_failed`), and the thread that holds it never waits here: its own opens
/// re-enter as nested detour entries, which `stage_disk_io_allowed` refuses before they reach this.
fn wait_for_stage_in_flight() {
    let (lock, released) = &STAGE_RELEASED;
    let guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_guard, waited) = released
        .wait_timeout_while(guard, STAGE_WAIT_CAP, |_| {
            SAVE_DIRECT_STAGE_IN_PROGRESS_STEAM_ID.load(Ordering::SeqCst) != 0
        })
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if waited.timed_out() {
        append_autoload_debug(format_args!(
            "save-override: a staging pass held the stage tree past {}s; this open goes on without it",
            STAGE_WAIT_CAP.as_secs()
        ));
    }
}

fn ensure_direct_stage_for_steam_id(steam_id: u64) {
    // Staging opens files that re-enter the calling detour; the in-progress latch below only
    // catches the same id. Refuse from a nested context and from `DllMain`; the outer detour
    // entry stages (`stage_disk_io_allowed`).
    if !stage_disk_io_allowed() {
        return;
    }
    // Any pass in flight, the boot stage or a re-pick restage (which holds the same latch while it
    // deletes and rewrites the containers), finishes before this open goes on to read the tree.
    wait_for_stage_in_flight();
    if SAVE_DIRECT_BOOT_STAGE_FAILED_STEAM_ID.load(Ordering::SeqCst) == steam_id {
        return;
    }
    // A pick owns the staged tree once it restages it; `SAVE_DIRECT_SOURCE_FILE` still holds the
    // write-once boot-time source.
    if SAVE_STAGE_OWNED_BY_PICK.load(Ordering::SeqCst) != 0 {
        return;
    }
    let Some(source) = SAVE_DIRECT_SOURCE_FILE.get() else {
        let hit = SAVE_DIRECT_STAGE_DIAG_HITS.fetch_add(1, Ordering::SeqCst);
        if hit < 8 {
            append_autoload_debug(format_args!(
                "save-override: direct-file stage pending -- no configured source yet for SteamID64 {steam_id}"
            ));
        }
        return;
    };
    let Some(root) = SAVE_DIRECT_STAGE_ROOT.get() else {
        let hit = SAVE_DIRECT_STAGE_DIAG_HITS.fetch_add(1, Ordering::SeqCst);
        if hit < 8 {
            append_autoload_debug(format_args!(
                "save-override: direct-file stage pending -- no stage root yet for SteamID64 {steam_id}"
            ));
        }
        return;
    };
    let prior = SAVE_DIRECT_STAGE_DONE_STEAM_ID.load(Ordering::SeqCst);
    if prior == steam_id {
        return;
    }
    if !claim_stage_in_progress(steam_id) {
        // Another thread claimed it between the wait above and here.
        wait_for_stage_in_flight();
        return;
    }
    // A pass that finished between the done-check above and the claim must not be repeated: the
    // game may already hold the container it wrote.
    if SAVE_DIRECT_STAGE_DONE_STEAM_ID.load(Ordering::SeqCst) == steam_id
        || SAVE_DIRECT_BOOT_STAGE_FAILED_STEAM_ID.load(Ordering::SeqCst) == steam_id
    {
        release_stage_in_progress();
        return;
    }
    let hit = SAVE_DIRECT_STAGE_DIAG_HITS.fetch_add(1, Ordering::SeqCst);
    if hit < 16 {
        append_autoload_debug(format_args!(
            "save-override: direct-file staging begin for SteamID64 {steam_id}: '{}' -> root '{}'",
            source.display(),
            root.display()
        ));
    }
    // A failure latches `SAVE_DIRECT_BOOT_STAGE_FAILED_STEAM_ID` before it releases the in-progress
    // flag (`stage_failed`), so no waiter or later open retries it.
    stage_save_source_into_root(source, root, steam_id);
}

/// End a failed staging pass: for the boot-time configured source, latch the failure, clear what an
/// earlier run left in the stage tree and arm the missing-save picker; then release the latch.
///
/// The redirect cannot be withdrawn here: the game was handed the stage root by
/// `SHGetFolderPathW` before it built the path that triggered this stage. So the tree is emptied of
/// containers (the title then boots against no save, as it did when the boot check refused the save)
/// rather than left serving a stale copy, and a pick restages into it
/// (`restage_picked_save_over_active_stage`).
fn stage_failed(source: &Path, steam_id: u64, stage_dirs: &[PathBuf]) -> bool {
    let boot_source = SAVE_STAGE_OWNED_BY_PICK.load(Ordering::SeqCst) == 0
        && SAVE_DIRECT_SOURCE_FILE.get().map(PathBuf::as_path) == Some(source);
    if boot_source {
        SAVE_DIRECT_BOOT_STAGE_FAILED_STEAM_ID.store(steam_id, Ordering::SeqCst);
        // No container names: every save artifact in the directory counts as stale.
        for dir in stage_dirs {
            remove_stale_staged_saves(dir, source, &[]);
        }
        let armed = arm_missing_save_picker_after_boot(
            er_save_picker_core::reason::MissingSaveReason::BootNoUsableSave,
        );
        append_autoload_debug(format_args!(
            "save-override: the configured save could not be staged for SteamID64 {steam_id}; no later save open retries it, the stage tree holds no container, missing-save picker armed_by_this_call={armed}"
        ));
    }
    release_stage_in_progress();
    false
}

/// Take the staging lock for `steam_id`, or report that somebody else has it.
///
/// Shared by the boot stage and the picker's re-pick so both contend through one latch.
fn claim_stage_in_progress(steam_id: u64) -> bool {
    match SAVE_DIRECT_STAGE_IN_PROGRESS_STEAM_ID.compare_exchange(
        0,
        steam_id,
        Ordering::SeqCst,
        Ordering::SeqCst,
    ) {
        Ok(_) => true,
        Err(in_progress) => {
            let hit = SAVE_DIRECT_STAGE_DIAG_HITS.fetch_add(1, Ordering::SeqCst);
            if hit < 16 {
                append_autoload_debug(format_args!(
                    "save-override: direct-file stage deferred for SteamID64 {steam_id}; SteamID64 {in_progress} already staging"
                ));
            }
            false
        }
    }
}

/// Write `source`'s bytes over every staged container under `root` for `steam_id`, and release
/// the staging latch on every exit.
///
/// The caller holds the latch from [`claim_stage_in_progress`]. A re-pick restages an already-staged
/// root, so this is not gated on the done-latch.
fn stage_save_source_into_root(source: &Path, root: &Path, steam_id: u64) -> bool {
    // Every path here is one we computed and must not be redirected. The picker completes on the
    // game-task thread at depth 0, so without this token its stage read was rewritten into the
    // stage prefix and failed `Path not found` (2026-09-13). Inside a detour body the detour's own
    // token already does this (`own_stage_io_token`).
    let _own_io = own_stage_io_token();
    // Stage under every container name: at DllMain+~190ms, before me3 loads `ersc.dll`, the
    // Seamless latch still reads vanilla (2026-08-11: staged `.sl2`, runtime asked for `.co2`).
    // `.sl2` and `.co2` are the same 28 MB BND4 container, so the name is byte-safe.
    let stage_dirs: Vec<PathBuf> = direct_stage_case_dirs(root)
        .into_iter()
        .map(|dir| dir.join(steam_id.to_string()))
        .collect();
    for dir in &stage_dirs {
        if let Err(err) = std::fs::create_dir_all(dir) {
            append_autoload_debug(format_args!(
                "save-override: direct-file stage failed creating '{}': {err}",
                dir.display()
            ));
            er_save_picker_core::reason::record_reason_detail(format!(
                "The staging folder '{}' could not be created: {err}.",
                dir.display()
            ));
            // Both case spellings are swept: the other one may exist and hold an old container.
            // A directory that cannot be read is skipped by the sweep.
            return stage_failed(source, steam_id, &stage_dirs);
        }
    }
    // Under Wine the two case spellings resolve to one directory.
    let stage_dirs = dedupe_dirs_by_identity(stage_dirs, |dir| std::fs::canonicalize(dir).ok());

    let bytes = match read_normalized_save_for_stage(source, steam_id) {
        Ok(bytes) => bytes,
        Err(rejection) => {
            // Recorded for the picker's banner.
            er_save_picker_core::reason::record_reason_detail(format!(
                "The file could not be used: {}.",
                rejection.describe()
            ));
            append_autoload_debug(format_args!(
                "save-override: REJECTED save source '{}' at the staging read for SteamID64 {steam_id} -- {} -- nothing was staged",
                source.display(),
                rejection.describe()
            ));
            return stage_failed(source, steam_id, &stage_dirs);
        }
    };
    let container_names = staged_save_container_names();
    let mut staged: Vec<PathBuf> = Vec::new();
    for dir in &stage_dirs {
        for name in container_names {
            let target = dir.join(name);
            match write_staged_save(&bytes, &target) {
                Ok(bytes) => {
                    SAVE_DIRECT_STAGE_CONTAINERS_WRITTEN.fetch_add(1, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "save-override: direct-file staged {bytes} bytes for SteamID64 {steam_id}: '{}' -> '{}'",
                        source.display(),
                        target.display()
                    ));
                    staged.push(target);
                }
                Err(err) => {
                    append_autoload_debug(format_args!(
                        "save-override: direct-file stage copy FAILED for SteamID64 {steam_id}: '{}' -> '{}': {err}",
                        source.display(),
                        target.display()
                    ));
                    er_save_picker_core::reason::record_reason_detail(format!(
                        "The staged copy '{}' could not be written: {err}.",
                        target.display()
                    ));
                    return stage_failed(source, steam_id, &stage_dirs);
                }
            }
        }
    }
    for dir in &stage_dirs {
        remove_stale_staged_saves(dir, source, container_names);
    }
    SAVE_DIRECT_STAGE_DONE_STEAM_ID.store(steam_id, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "save-override: direct-file staging DONE for SteamID64 {steam_id}: '{}' now backs {} staged container(s) {:?}; stale_removed={} stale_remove_failed={}",
        source.display(),
        staged.len(),
        staged
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>(),
        SAVE_DIRECT_STAGE_STALE_REMOVED.load(Ordering::SeqCst),
        SAVE_DIRECT_STAGE_STALE_REMOVE_FAILED.load(Ordering::SeqCst)
    ));
    release_stage_in_progress();
    true
}

/// Replace the staged container bytes with a save the user picked, when the redirect has already
/// been activated and therefore cannot be re-pointed.
///
/// `SAVE_DIRECT_SOURCE_FILE`, `SAVE_DIRECT_STAGE_ROOT` and `SAVE_REDIRECT_DIR_W` are write-once
/// `OnceLock`s, so a second `activate_save_redirect_source` keeps the first source. The redirect dir
/// names our stage tree and stays; only the bytes underneath change.
///
/// Returns false when there is no private stage tree (the first selection was the game's own default
/// save, plan `StagedRoot`); the caller must surface that as a visible rejection.
fn restage_picked_save_over_active_stage(picked: &Path) -> bool {
    let Some(root) = SAVE_DIRECT_STAGE_ROOT.get() else {
        append_autoload_debug(format_args!(
            "save-override: re-pick '{}' cannot restage -- this run has no private stage tree (the redirect was activated against a root that is not ours), so the picked save cannot replace the active one",
            picked.display()
        ));
        return false;
    };
    let steam_id = OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst);
    if plausible_steam_id64(steam_id).is_none() {
        append_autoload_debug(format_args!(
            "save-override: re-pick '{}' cannot restage -- no plausible active SteamID64 ({steam_id}) to name the staged containers",
            picked.display()
        ));
        return false;
    }
    if !claim_stage_in_progress(steam_id) {
        return false;
    }
    append_autoload_debug(format_args!(
        "save-override: RESTAGING the picked save over the active stage for SteamID64 {steam_id}: '{}' -> root '{}' -- the redirect pointers are write-once, so the bytes move instead of the pointer",
        picked.display(),
        root.display()
    ));
    let staged = stage_save_source_into_root(picked, root, steam_id);
    if staged {
        // Stop `ensure_direct_stage_for_steam_id` writing the boot-time source back over the pick.
        SAVE_STAGE_OWNED_BY_PICK.store(1, Ordering::SeqCst);
    }
    staged
}

/// Delete every save artifact in a staged SteamID directory that this pass did not just write.
///
/// A staged container from an earlier run, or a `.bak` the game left, is not the configured save,
/// and the loader picks by the active mode's container name, not by age (2026-08-11: a run was
/// served a 33-minute-old `ER0000.co2` from another source). `is_inside_direct_stage_root` fails the
/// sweep closed outside the private stage tree.
fn remove_stale_staged_saves(dir: &Path, source: &Path, container_names: &[&str]) {
    if !is_inside_direct_stage_root(dir) {
        append_autoload_debug(format_args!(
            "save-override: REFUSING to sweep stale saves in '{}' -- not inside a '{DIRECT_STAGE_ROOT_DIR_NAME}' tree",
            dir.display()
        ));
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        // UTF-8 Lossy: staged file-name classification only; a name whose host bytes are not valid
        // UTF-8 was not written by staging and is classified from its lossy form deterministically.
        let name = entry.file_name().to_string_lossy().into_owned();
        if staged_entry_fate(&name, container_names) != StagedEntryFate::StaleRemove {
            continue;
        }
        let path = entry.path();
        match remove_file_for_overwrite(&path) {
            Ok(()) => {
                SAVE_DIRECT_STAGE_STALE_REMOVED.fetch_add(1, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "save-override: removed STALE staged save '{}' -- it is a leftover from an earlier run, not the configured source '{}'",
                    path.display(),
                    source.display()
                ));
            }
            Err(err) => {
                SAVE_DIRECT_STAGE_STALE_REMOVE_FAILED.fetch_add(1, Ordering::SeqCst);
                append_autoload_debug(format_args!(
                    "save-override: FAILED to remove STALE staged save '{}': {err} -- the game may load THIS file instead of the configured source '{}'",
                    path.display(),
                    source.display()
                ));
            }
        }
    }
}

/// If `path` is anywhere under the game's `%APPDATA%\Roaming\EldenRing` save root, return a
/// redirected (NUL-terminated) wide path. None = not the save root.
///
/// Directory opens and existence checks redirect to the private staged `EldenRing\<steamid>` tree,
/// populated from the configured file once the native path reveals the SteamID. Save-file and `.bak`
/// opens hit the staged copy too, never `SAVE_DIRECT_SOURCE_FILE`.
fn save_redirect_path(path: &[u16]) -> Option<Vec<u16>> {
    redirect_wide_save_path_with_side_effects(
        path,
        SAVE_REDIRECT_DIR_W.get().map(Vec::as_slice),
        observe_steam_id64_from_save_path,
        |steam_id| save_redirect_account_is_active(path, steam_id),
        ensure_direct_stage_for_requested_path,
    )
}

type CreateFileWFn =
    unsafe extern "system" fn(*const u16, u32, u32, *const c_void, u32, u32, isize) -> isize;
type CopyFileWFn = unsafe extern "system" fn(*const u16, *const u16, i32) -> i32;

/// CreateFileW detour: redirect save-file opens to the staged tree; pass everything else through.
/// Covers both read and write (the returned handle is reused by ReadFile/WriteFile).
pub(super) unsafe extern "system" fn save_redirect_createfilew_hook(
    lp_file_name: *const u16,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: isize,
) -> isize {
    let orig = SAVE_REDIRECT_ORIG_CREATEFILEW.load(Ordering::SeqCst);
    let call: CreateFileWFn = unsafe { std::mem::transmute::<usize, CreateFileWFn>(orig) };
    // Re-entrancy (see `reentry.rs`): the body's own file I/O (normalize read, staging, the debug
    // log) comes back through `CreateFileW` on this thread. A nested entry is our own open and gets
    // the original API untouched (doing the work again recursed 510 frames on 2026-07-30).
    // `SAVE_CREATEFILEW_CALLS` counts nested entries too.
    let calls = SAVE_CREATEFILEW_CALLS.fetch_add(1, Ordering::SeqCst);
    let depth = DetourDepth::enter();
    if depth.is_reentrant() {
        return unsafe {
            call(
                lp_file_name,
                access,
                share,
                security,
                disposition,
                flags,
                template,
            )
        };
    }
    // The outermost entry stages the account it observes before redirecting this open.
    let _outermost = OutermostDetourBody::enter();
    let len = unsafe { wide_len(lp_file_name) };
    if len != 0 {
        let path = unsafe { std::slice::from_raw_parts(lp_file_name, len) };
        // Save-destination write-open redirect, checked first and only inside the armed commit
        // window: the native BND4 writer emits the whole container in one write-open, so diverting
        // it writes to the chosen folder. Read-opens and the `.bak` CopyFileW pass through.
        if let Some(destination) = save_dest_redirect_for_open(path, access) {
            let ret = unsafe {
                call(
                    destination.as_ptr(),
                    access,
                    share,
                    security,
                    disposition,
                    flags,
                    template,
                )
            };
            save_dest_note_redirect_hit(ret != -1);
            return ret;
        }
        // Observe before any redirect decision: the `<steamid>` component populates the stage tree,
        // and unredirected paths still carry the account id.
        observe_steam_id64_from_save_path(path);
        // Save-like paths (contain "eldenring" or end .sl2/.co2/.bak) are logged even when the
        // redirect filter misses.
        let plan = plan_create_file_open(path, save_redirect_path);
        let diag = plan.diag;
        if diag.save_like {
            record_save_like_createfile_path_kind(path);
            // Attribution, not a gate: a modal OS file dialog's shell traffic passes through this
            // detour as save-like read opens; count the ones seen while a dialog was open.
            if er_telemetry_core::counters::SAVE_PICKER_OS_DIALOG_OPEN.load(Ordering::SeqCst) != 0 {
                er_telemetry_core::counters::SAVE_PICKER_OS_SAVELIKE_OPENS
                    .fetch_add(1, Ordering::SeqCst);
            }
        }
        if diag.should_capture_diag_log(calls) {
            // Rate-limit: log the first 8 save-like opens, then only at power-of-two hit counts.
            let hits = SAVE_CREATEFILEW_DIAG_HITS.fetch_add(1, Ordering::SeqCst) + 1;
            if createfile_diag_hit_should_log(hits) {
                // UTF-8 Lossy: log-only decode of a Windows wide path for probe diagnosis.
                let p = String::from_utf16_lossy(path);
                append_autoload_debug(format_args!(
                    "save-override: CreateFileW diag call#{calls} save_like={} diag_hits={hits} '{p}'",
                    diag.save_like
                ));
            }
        }
        if plan.should_wait_for_missing_save_dialog() {
            wait_for_missing_save_dialog_if_pending(path);
        }
        if plan.should_normalize_on_save_open()
            && let Ok(base) = game_module_base()
        {
            normalize_env_save_file_to_active_steam_id_once(base, "createfile-save-open");
        }
        if let Some(redirected) = plan.redirected {
            let ret = unsafe {
                call(
                    redirected.as_ptr(),
                    access,
                    share,
                    security,
                    disposition,
                    flags,
                    template,
                )
            };
            // Decision, one-shot and reasoning all live in `er_save_redirect`.
            let open_failed = ret == INVALID_HANDLE_RETURN;
            let in_world_seen = IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES;
            if in_world_seen && er_save_redirect::FailedRedirectPicker::counts(open_failed, path) {
                log_failed_open_after_world(path);
            }
            if SAVE_REDIRECT_FAILED_PICKER.should_arm(open_failed, path, in_world_seen) {
                append_autoload_debug(format_args!(
                    "save-override: redirected save open FAILED -- arming the missing-save picker"
                ));
                crate::offer_missing_save_picker(
                    er_save_picker_core::reason::MissingSaveReason::RedirectedSaveOpenFailed,
                );
            }
            let hit = SAVE_REDIRECT_HITS.fetch_add(1, Ordering::SeqCst);
            if hit < SAVE_REDIRECT_LOG_MAX {
                // UTF-8 Lossy: log-only decode of a Windows wide path for probe confirmation.
                let from = String::from_utf16_lossy(path);
                let to_end = redirected
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(redirected.len());
                // UTF-8 Lossy: log-only decode of the redirected wide path.
                let to = String::from_utf16_lossy(&redirected[..to_end]);
                // ok=false means the redirected path did not resolve; the picker arms above.
                let ok = ret != -1;
                append_autoload_debug(format_args!(
                    "save-override: REDIRECT #{hit} access=0x{access:x} disp={disposition} ok={ok} ret=0x{ret:x} '{from}' -> '{to}'"
                ));
            }
            return ret;
        }
    }
    unsafe {
        call(
            lp_file_name,
            access,
            share,
            security,
            disposition,
            flags,
            template,
        )
    }
}

/// CopyFileW detour: redirect either save-artifact endpoint (the `.bak` routine copies ER0000.sl2 ->
/// ER0000.sl2.bak), so backups follow the save into the staged tree.
pub(super) unsafe extern "system" fn save_redirect_copyfilew_hook(
    existing: *const u16,
    new_file: *const u16,
    fail_if_exists: i32,
) -> i32 {
    let orig = SAVE_REDIRECT_ORIG_COPYFILEW.load(Ordering::SeqCst);
    let call: CopyFileWFn = unsafe { std::mem::transmute::<usize, CopyFileWFn>(orig) };
    // Re-entrancy (see `reentry.rs`): nested entries pass straight through.
    let depth = DetourDepth::enter();
    if depth.is_reentrant() {
        return unsafe { call(existing, new_file, fail_if_exists) };
    }
    let _outermost = OutermostDetourBody::enter();
    let existing_red = {
        let len = unsafe { wide_len(existing) };
        (len != 0)
            .then(|| unsafe { std::slice::from_raw_parts(existing, len) })
            .and_then(|path| {
                let plan = classify_copyfile_endpoint(path, save_redirect_path);
                if plan.should_wait_for_missing_save_dialog {
                    wait_for_missing_save_dialog_if_pending(path);
                }
                plan.redirected
            })
    };
    let new_red = {
        let len = unsafe { wide_len(new_file) };
        (len != 0)
            .then(|| unsafe { std::slice::from_raw_parts(new_file, len) })
            .and_then(|path| {
                let plan = classify_copyfile_endpoint(path, save_redirect_path);
                if plan.should_wait_for_missing_save_dialog {
                    wait_for_missing_save_dialog_if_pending(path);
                }
                plan.redirected
            })
    };
    let existing_ptr = existing_red.as_ref().map_or(existing, |v| v.as_ptr());
    let new_ptr = new_red.as_ref().map_or(new_file, |v| v.as_ptr());
    unsafe { call(existing_ptr, new_ptr, fail_if_exists) }
}

/// Shared diag + redirect decision for a save-existence-check API taking a wide path arg1. Logs
/// "eldenring"-containing paths (capped) and returns the redirected NUL-terminated path when the
/// save filter matches.
fn save_path_api_redirect(api: &str, path: &[u16]) -> Option<Vec<u16>> {
    let plan = plan_save_query_path(path, save_redirect_path);
    let diag = plan.diag;
    if diag.should_record_path_kind() {
        record_save_like_query_path_kind(path);
    }
    if diag.should_capture_save_file_query_log(
        SAVE_SL2_QUERY_LOGGED.load(Ordering::SeqCst),
        SAVE_SL2_QUERY_MAX,
    ) {
        let d = SAVE_SL2_QUERY_LOGGED.fetch_add(1, Ordering::SeqCst);
        if d < SAVE_SL2_QUERY_MAX {
            // UTF-8 Lossy: log-only decode of the save-file query path for probe diagnosis.
            let p = String::from_utf16_lossy(path);
            let did = if plan.redirected.is_some() {
                "REDIRECT"
            } else {
                "pass"
            };
            append_autoload_debug(format_args!("save-override: {api} SL2-QUERY {did} '{p}'"));
        }
    }
    if diag.should_capture_general_query_log(
        SAVE_CREATEFILEW_DIAG_LOGGED.load(Ordering::SeqCst),
        SAVE_CREATEFILEW_DIAG_MAX,
    ) {
        let d = SAVE_CREATEFILEW_DIAG_LOGGED.load(Ordering::SeqCst);
        if d < SAVE_CREATEFILEW_DIAG_MAX {
            SAVE_CREATEFILEW_DIAG_LOGGED.store(d + 1, Ordering::SeqCst);
            // UTF-8 Lossy: log-only decode of a Windows wide path for probe diagnosis.
            let p = String::from_utf16_lossy(path);
            let did = if plan.redirected.is_some() {
                "REDIRECT"
            } else {
                "pass"
            };
            append_autoload_debug(format_args!("save-override: {api} diag {did} '{p}'"));
        }
    }
    plan.redirected
}

/// GetFileAttributesW detour: redirect save-path existence checks to the staged tree.
pub(super) unsafe extern "system" fn save_redirect_getattrw_hook(lp_file_name: *const u16) -> u32 {
    let orig = SAVE_REDIRECT_ORIG_GETATTRW.load(Ordering::SeqCst);
    let call: unsafe extern "system" fn(*const u16) -> u32 =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(*const u16) -> u32>(orig) };
    // Re-entrancy (see `reentry.rs`): the redirect decision opens files in this detour family.
    let depth = DetourDepth::enter();
    let len = unsafe { wide_len(lp_file_name) };
    if len != 0 && !depth.is_reentrant() {
        let path = unsafe { std::slice::from_raw_parts(lp_file_name, len) };
        let _outermost = OutermostDetourBody::enter();
        if let Some(red) = save_path_api_redirect("GetFileAttributesW", path) {
            return unsafe { call(red.as_ptr()) };
        }
    }
    unsafe { call(lp_file_name) }
}

/// GetFileAttributesExW detour: same redirect for the Ex existence check.
pub(super) unsafe extern "system" fn save_redirect_getattrexw_hook(
    lp_file_name: *const u16,
    info_level: i32,
    info: *mut c_void,
) -> i32 {
    let orig = SAVE_REDIRECT_ORIG_GETATTREXW.load(Ordering::SeqCst);
    let call: unsafe extern "system" fn(*const u16, i32, *mut c_void) -> i32 = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*const u16, i32, *mut c_void) -> i32>(
            orig,
        )
    };
    // RE-ENTRANCY (see `reentry.rs`): same hazard as `GetFileAttributesW` above.
    let depth = DetourDepth::enter();
    let len = unsafe { wide_len(lp_file_name) };
    if len != 0 && !depth.is_reentrant() {
        let path = unsafe { std::slice::from_raw_parts(lp_file_name, len) };
        let _outermost = OutermostDetourBody::enter();
        if let Some(red) = save_path_api_redirect("GetFileAttributesExW", path) {
            return unsafe { call(red.as_ptr(), info_level, info) };
        }
    }
    unsafe { call(lp_file_name, info_level, info) }
}

/// FindFirstFileW detour: redirect save-path enumeration/existence checks to the staged tree.
pub(super) unsafe extern "system" fn save_redirect_findfirstw_hook(
    lp_file_name: *const u16,
    find_data: *mut c_void,
) -> isize {
    let orig = SAVE_REDIRECT_ORIG_FINDFIRSTW.load(Ordering::SeqCst);
    let call: unsafe extern "system" fn(*const u16, *mut c_void) -> isize = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*const u16, *mut c_void) -> isize>(
            orig,
        )
    };
    // RE-ENTRANCY (see `reentry.rs`): same hazard as `GetFileAttributesW` above.
    let depth = DetourDepth::enter();
    let len = unsafe { wide_len(lp_file_name) };
    if len != 0 && !depth.is_reentrant() {
        let path = unsafe { std::slice::from_raw_parts(lp_file_name, len) };
        let _outermost = OutermostDetourBody::enter();
        if let Some(red) = save_path_api_redirect("FindFirstFileW", path) {
            return unsafe { call(red.as_ptr(), find_data) };
        }
    }
    unsafe { call(lp_file_name, find_data) }
}

#[cfg(test)]
mod save_container_mode_lock_tests {
    use super::*;
    use er_save_redirect::is_staged_save_container_name;

    /// The mode lock is asymmetric. With no live ERSC module under test this pins the vanilla half:
    /// a Seamless `.co2` loaded offline would advance co-op progress.
    #[test]
    fn vanilla_loads_only_sl2_and_never_a_seamless_co2() {
        let names = active_default_save_file_names();
        assert_eq!(
            names,
            &["ER0000.sl2"],
            "vanilla must accept exactly one container and it must be .sl2"
        );
        assert!(
            !names.iter().any(|n| n.eq_ignore_ascii_case("ER0000.co2")),
            "a vanilla run must never load a Seamless .co2"
        );
    }

    /// The write target is the preferred load candidate, so the loaded and written container are
    /// one file.
    #[test]
    fn the_write_target_is_the_preferred_load_candidate() {
        let names = active_default_save_file_names();
        assert_eq!(
            active_default_save_file_name(),
            names[0],
            "the staged/native write name must be the preferred load candidate"
        );
        assert!(
            !names.is_empty(),
            "every mode must name at least one loadable container"
        );
    }

    /// Staging runs before `ersc.dll` is resident and writes every container name; that set must
    /// cover whatever the mode resolves to.
    #[test]
    fn staging_covers_every_container_the_active_mode_can_ask_for() {
        let staged = staged_save_container_names();
        assert!(
            is_staged_save_container_name(active_default_save_file_name(), staged),
            "staging must write the container the native writer targets"
        );
        for name in active_default_save_file_names() {
            assert!(
                is_staged_save_container_name(name, staged),
                "staging must write every container the loader may open: {name}"
            );
        }
        assert!(
            staged.contains(&er_save_redirect::VANILLA_SAVE_CONTAINER_NAME),
            "the vanilla container is always staged, whatever ERSC is configured with"
        );
    }
}

#[cfg(test)]
mod save_redirect_product_reentry_tests {
    use super::*;

    /// The stage may run outside every detour and in the outermost detour body, never in a nested
    /// entry. Before the permit existed it was refused in every detour body, so no configured save
    /// was staged from one.
    #[test]
    fn stage_io_runs_in_the_outermost_detour_body_and_nowhere_nested() {
        assert!(stage_disk_io_allowed(), "refused outside every detour");
        {
            let _outer = DetourDepth::enter();
            assert!(
                !stage_disk_io_allowed(),
                "allowed inside a detour token with no outermost-body mark"
            );
            let _body = OutermostDetourBody::enter();
            assert!(
                stage_disk_io_allowed(),
                "refused in the outermost detour body, where the stage must run"
            );
            {
                let nested = DetourDepth::enter();
                assert!(
                    nested.is_reentrant(),
                    "an entry under the body is not nested"
                );
                assert!(
                    !stage_disk_io_allowed(),
                    "allowed in an entry nested under the outermost body"
                );
            }
            assert!(
                stage_disk_io_allowed(),
                "the outermost body lost its permit after a nested entry returned"
            );
        }
        assert!(
            stage_disk_io_allowed(),
            "the outermost mark leaked past its scope"
        );
        let token = DetourDepth::enter();
        assert!(
            !stage_disk_io_allowed(),
            "the outermost mark leaked into a later detour on this thread"
        );
        drop(token);
    }

    /// The stage's own opens inside a detour body sit at depth 2, the steady state, not 3: a
    /// second token there would trip the max-depth alarm on every healthy stage.
    #[test]
    fn stage_takes_no_second_token_inside_a_detour_body() {
        assert!(
            own_stage_io_token().is_some(),
            "no token outside every detour"
        );
        let _outer = DetourDepth::enter();
        let _body = OutermostDetourBody::enter();
        assert!(
            own_stage_io_token().is_none(),
            "a second token inside the detour body would put the stage's opens at depth 3"
        );
    }

    /// A failed open is told apart from a failed read, and the bytes are validated before staging.
    #[test]
    fn stage_read_names_why_a_source_is_refused() {
        use er_save_redirect::SaveSourceRejection;
        let dir =
            std::env::temp_dir().join(format!("er-quickload-stage-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            read_normalized_save_for_stage(&dir.join("absent.sl2"), 76_561_197_960_265_729),
            Err(SaveSourceRejection::MissingOrNotFile)
        );
        let tiny = dir.join("tiny.sl2");
        std::fs::write(&tiny, b"BND4").unwrap();
        assert_eq!(
            read_normalized_save_for_stage(&tiny, 76_561_197_960_265_729),
            Err(SaveSourceRejection::WrongSize {
                len: 4,
                expected: SAVE_OVERRIDE_EXPECTED_BYTES,
            })
        );
        assert_eq!(
            validate_staged_source_bytes(&vec![0_u8; SAVE_OVERRIDE_EXPECTED_BYTES as usize]),
            Err(SaveSourceRejection::NotBnd4)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The production one-shot must refuse to touch the disk from inside a detour. With no
    /// configured save file it normally reaches the "no configured save file" one-shot log; held
    /// inside a depth token it must bail before even resolving the path, so that latch stays 0.
    #[test]
    fn normalize_one_shot_bails_before_resolving_a_path_inside_a_detour() {
        if configured_save_file().is_some() {
            // A configured save takes the read-the-file arm; this latch is not the observable.
            return;
        }
        let prior_steam_id = OBSERVED_ACTIVE_STEAM_ID64.load(Ordering::SeqCst);
        let prior_done = SAVE_STEAM_ID_ENV_NORMALIZE_DONE.load(Ordering::SeqCst);
        let prior_logged = SAVE_STEAM_ID_NORMALIZE_NO_SOURCE_LOGGED.load(Ordering::SeqCst);
        OBSERVED_ACTIVE_STEAM_ID64.store(76_561_197_960_265_729, Ordering::SeqCst);
        SAVE_STEAM_ID_ENV_NORMALIZE_DONE.store(0, Ordering::SeqCst);
        SAVE_STEAM_ID_NORMALIZE_NO_SOURCE_LOGGED.store(0, Ordering::SeqCst);

        {
            let _inside_detour = SaveDetourDepth::enter();
            normalize_env_save_file_to_active_steam_id_once(0, "unit-test-reentrant");
            assert_eq!(
                SAVE_STEAM_ID_NORMALIZE_NO_SOURCE_LOGGED.load(Ordering::SeqCst),
                0,
                "the one-shot ran its body from inside a save-redirect detour"
            );
        }
        normalize_env_save_file_to_active_steam_id_once(0, "unit-test-outside-detour");
        assert_eq!(
            SAVE_STEAM_ID_NORMALIZE_NO_SOURCE_LOGGED.load(Ordering::SeqCst),
            1,
            "the one-shot did not run its body outside a detour"
        );

        OBSERVED_ACTIVE_STEAM_ID64.store(prior_steam_id, Ordering::SeqCst);
        SAVE_STEAM_ID_ENV_NORMALIZE_DONE.store(prior_done, Ordering::SeqCst);
        SAVE_STEAM_ID_NORMALIZE_NO_SOURCE_LOGGED.store(prior_logged, Ordering::SeqCst);
    }
}
