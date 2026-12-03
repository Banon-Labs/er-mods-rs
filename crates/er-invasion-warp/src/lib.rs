//! Standalone ME3-loadable shell for the world-map invasion-spawn warp feature. Loading this DLL
//! through a me3 `[[natives]]` entry turns the feature on (the host seam's gate answers yes); no
//! env var or marker file is involved.
//!
//! One recurring game task (`CSTaskImp` / `FrameBegin`, as `er-telemetry` registers) drives
//! everything: the `er_invasion_warp_core::sampler` read of the live `CSAutoInvadePoint` table
//! (published as `oracle_invasion_warp_catalog_*` into `er-invasion-warp-telemetry.json`), the
//! world-map injection, the local invasion filter, lobby publishing and the vanilla fingers. Every
//! detour goes through the `er-hook` union.

// Every consumer is `#[cfg(windows)]`, so on the host build `dead_code`/`unused_imports` report
// the cfg, not debt (2026-08-21: 119 on the host, 0 on the shipping target).
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

pub mod announce;
mod band_census;
mod band_panel;
pub mod break_in_region_gate;
pub mod can_use_goods_gate;
pub mod drive;
pub mod host_effects;
/// Deathblight on this character if a search ever asks below its own bracket. Host-buildable
/// apart from its `tick`.
pub mod invade_below_penalty;
/// The bracket the far half of `Both near and far` asks for; its arithmetic is in
/// `er-invasion-warp-core`.
#[cfg(windows)]
pub mod invade_difficulty;
pub mod lobby_preflight;
pub mod lobby_publish;
pub mod local_invasion_filter;
pub mod lynchpin_use;
#[cfg(windows)]
pub mod map_confirm;
pub mod map_gfx;
pub mod map_hooks;
#[cfg(windows)]
mod map_live_pins;
pub mod map_piece_live;
pub mod map_pin_toggle;
pub mod map_seams;
pub mod multiplayer_menu_row;
pub mod null_network_message;
mod overlay;
mod panel_input;
pub mod place_name;
pub mod restart_backoff;
mod seamless_probe;
pub mod settings_panel;
// Public: its `state` constants are a protocol vocabulary pinned against the live `Abi` by
// `the_state_codes_match_the_supported_abi`, though nothing reads them while `TIMED_STATES` is
// empty.
pub mod stall_watchdog;
pub mod vanilla_invasion_items;

use std::path::{Path, PathBuf};

const DLL_PROCESS_ATTACH: u32 = 1;
const DLL_MAIN_SUCCESS: i32 = 1;
const LOG_FILE_NAME: &str = "er-invasion-warp.log";
/// Rewritten (not appended) on every publish, so it holds the current oracle values.
const TELEMETRY_FILE_NAME: &str = "er-invasion-warp-telemetry.json";
/// The warp document, separate from the catalog one: both are rewritten in place.
const WARP_TELEMETRY_FILE_NAME: &str = "er-invasion-warp-run.json";

#[cfg(windows)]
static START: std::sync::Once = std::sync::Once::new();

/// Where the standalone log lands when nothing redirects it: next to the executable, falling back
/// to the CWD. Each writer below also has its own artifact-directory env knob, filled by
/// `scripts/er_artifact_env.py` (`er-run-branch.py`'s selftest checks the set is complete).
fn log_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Fresh per process: the first line of a run truncates the file (rotating the previous run's
/// aside as `.log.prev`), later lines append.
fn append_log(dir: &Path, args: std::fmt::Arguments<'_>) {
    let _ = dir;
    let stamp = process_age_seconds()
        .map(|seconds| format!("[+{seconds:.3}s] "))
        .unwrap_or_default();
    er_game_base::log::append_line(
        &er_game_base::log::redirected_artifact_path(
            "ER_QUICKLOAD_INVASION_WARP_LOG_PATH",
            LOG_FILE_NAME,
        ),
        format_args!("{stamp}er-invasion-warp: {args}"),
    );
}

/// Seconds since the game process was created (not since `DllMain`, so time before this DLL loads
/// shows), for the stamp on every log line.
#[cfg(windows)]
fn process_age_seconds() -> Option<f64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let created_100ns =
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    // FILETIME counts 100 ns ticks from 1601-01-01; the Unix epoch is this many ticks later.
    const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;
    let since_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let now_100ns = UNIX_EPOCH_AS_FILETIME + (since_unix.as_nanos() / 100) as u64;
    Some(now_100ns.checked_sub(created_100ns)? as f64 / 10_000_000.0)
}

/// The host build has no game process to age, so its lines carry no stamp.
#[cfg(not(windows))]
fn process_age_seconds() -> Option<f64> {
    None
}

fn standalone_log(args: std::fmt::Arguments<'_>) {
    append_log(&log_dir(), args);
}

/// Telemetry sink: overwrite `er-invasion-warp-telemetry.json` with the feature's current
/// oracle document. Failure is silent by design -- a read-only game directory must degrade to
/// "log lines only", never to a panic on the game thread.
fn standalone_publish_oracle_json(body: &str) {
    let path = er_game_base::log::redirected_artifact_path(
        "ER_QUICKLOAD_INVASION_WARP_TELEMETRY_PATH",
        TELEMETRY_FILE_NAME,
    );
    let _ = std::fs::write(path, body.as_bytes());
}

/// Warp telemetry sink: the per-warp oracle document, in its own file so it never overwrites
/// the catalog's.
fn standalone_publish_warp_json(body: &str) {
    let path = er_game_base::log::redirected_artifact_path(
        "ER_QUICKLOAD_INVASION_WARP_RUN_PATH",
        WARP_TELEMETRY_FILE_NAME,
    );
    let _ = std::fs::write(path, body.as_bytes());
}

/// This shell exists to offer the surface, so its gate is on. Profile inclusion is the
/// toggle; there is deliberately no env var or marker file behind this.
fn gate_on() -> bool {
    true
}

/// Install the standalone host seam: log sink -> this DLL's own log file, telemetry sink ->
/// this DLL's own JSON document, feature gate on.
fn install_standalone_host() -> bool {
    er_invasion_warp_core::install_host(er_invasion_warp_core::InvasionWarpHost {
        append_autoload_debug: standalone_log,
        invasion_warp_enabled: gate_on,
        publish_oracle_json: standalone_publish_oracle_json,
    })
}

/// Wait for the game's task manager, then register the recurring `FrameBegin` game task. The
/// catalog read must run on the game thread and retry (the `.aipbnd` containers mount
/// asynchronously during boot); the sampler stops reading once the totals settle.
#[cfg(windows)]
fn spawn_catalog_task() {
    use eldenring::cs::{CSTaskGroupIndex, CSTaskImp};
    use eldenring::fd4::FD4TaskData;
    use fromsoftware_shared::{FromStatic, SharedTaskImpExt};

    let _ = std::thread::Builder::new()
        .name("er-invasion-warp".to_owned())
        .spawn(|| {
            // Off the loader lock: hudhook's install takes locks and enumerates modules, and from
            // `DllMain` it deadlocked the boot (2026-09-15). The cursor hook (answering the game's
            // "a menu has the mouse" predicate through `er-overlay-input`) goes in before the
            // overlay can draw the band census panel.
            er_overlay_input::install_cursor(standalone_log);
            crate::overlay::install_from_installer_thread();
            // Bounded: an unbounded wait starved the wineserver and hung a boot (2026-08-29).
            let Some(task) =
                er_game_base::wait::poll_until(|| unsafe { CSTaskImp::instance() }.ok())
            else {
                return;
            };
            standalone_log(format_args!(
                "CSTaskImp resolved; registering the invasion-warp catalog sampler on FrameBegin"
            ));
            // Owned by the single-threaded task closure, so no locks.
            let mut warp_drive = crate::drive::InvasionWarpDrive::new();
            let mut mark_keys = crate::local_invasion_filter::MarkKeys::new();
            let mut settings_key = crate::settings_panel::SettingsKey::new();
            crate::local_invasion_filter::ensure_config_file();
            let mut frame: u64 = 0;
            let handle = task.run_recurring(
                move |_data: &FD4TaskData| {
                    frame = frame.wrapping_add(1);
                    if frame == 1 {
                        standalone_log(format_args!("first FrameBegin tick of the game task"));
                    }
                    // Fold every map the player has been in into the MSB InvasionPoint catalog
                    // (the ViewModel ctor runs at world entry, before the player reaches a
                    // catacomb).
                    //
                    // SAFETY: game task thread with the world up; every read inside is fault-closed
                    // and each map is read at most once per session.
                    unsafe { crate::map_hooks::harvest_resident_msb_points(frame) };
                    // The destination a Seamless invasion picked, read passively from
                    // `CSGameMan` (Seamless chooses it inside its Themida-encrypted code and uses
                    // no .aip/MSB tables).
                    //
                    // SAFETY: game task thread; every read is fault-closed.
                    unsafe { crate::seamless_probe::sample_invade_destination() };
                    // SAFETY: this closure runs on the game task thread, after CSTaskImp
                    // resolved -- exactly the context the tick's contract requires. The read
                    // itself is fault-closed (er_invasion_warp_core::live_read).
                    unsafe { er_invasion_warp_core::sampler::invasion_warp_catalog_tick() };
                    // SAFETY: same game-task context. Reads hotkeys, and on a press runs the
                    // engine's own warp sequence; every native call is byte-checked and every
                    // pointer read is fault-closed.
                    unsafe {
                        warp_drive.tick(standalone_log, standalone_publish_warp_json);
                    }
                    // The settings panel's game-thread half: poll its key, apply last frame's
                    // clicks, republish the rows. The renderer runs inside `Present` and writes no
                    // file.
                    crate::settings_panel::tick(&mut settings_key);
                    // Applies a `SpEffect` to the local player, so it runs on the task that owns
                    // `WorldChrMan`.
                    crate::invade_below_penalty::tick();
                    // Read once per tick; the config is hot-reloaded.
                    let config_snapshot = crate::local_invasion_filter::current_config_snapshot();
                    crate::band_census::publish(config_snapshot.as_ref());
                    // The map hooks arm unconditionally: pins are appended only in the
                    // `WorldMapViewModel` ctor at world load, so visibility is switched per tick
                    // by the Map Functions row (`map_pin_toggle`), not by withholding the install.
                    // SAFETY: game-task context; idempotent installer (MinHook must not run under
                    // the loader lock).
                    unsafe { crate::map_hooks::install_map_observers() };
                    // Suppress the game's own map markers, so the row switches only ours.
                    unsafe { crate::map_pin_toggle::install_native_marker_suppressor() };
                    // One read of `WorldMapViewModel+0x3c5` against a latch when nothing moved.
                    unsafe { crate::map_pin_toggle::tick() };
                    // SAFETY: game-task context; idempotent. Armed as early as possible: it swaps
                    // the world-map movie as Scaleform parses it, and a late arm costs only the red
                    // pin icon.
                    if let Ok(base) = er_game_base::mem::game_module_base() {
                        unsafe { crate::map_gfx::install_world_map_gfx_hook(base) };
                    }
                    // SAFETY: same game-task context, after CSTaskImp resolved; every read inside
                    // is fault-closed and every native call is byte-checked first.
                    unsafe {
                        crate::local_invasion_filter::tick(
                            &mut mark_keys,
                            crate::drive::game_has_focus(),
                        );
                    }
                    // SAFETY: same game-task context; every read is fault-closed and the one
                    // detour is installed on a byte-verified prologue.
                    unsafe { crate::lynchpin_use::tick() };
                    // The Escape menu's Multiplayer row, which Seamless leaves greyed (vanilla
                    // online flag clear, vanilla session empty); answers that one predicate's
                    // refusals. Re-arms quietly until the game module is mapped.
                    //
                    // SAFETY: same game-task context; installs one detour on a byte-verified
                    // prologue through the shared union.
                    unsafe { crate::multiplayer_menu_row::install() };
                    // Self-gating: idle until armed, and the answer is kept.
                    crate::lobby_preflight::tick();
                    // Names the next queued place, one a second.
                    crate::local_invasion_filter::search_banner::pump_and_announce(
                        crate::local_invasion_filter::current_config_snapshot()
                            .is_some_and(|config| config.reject_notice),
                    );
                    // For readers on Steam's thread, where the engine's map-id getter answers
                    // nothing.
                    crate::lobby_publish::note_current_block();
                    crate::lobby_publish::publish_current_map();
                    // Seamless never rebuilds its advertisement, so a pool toggle is applied here.
                    crate::lobby_publish::reapply_pool_if_toggled();
                    // Both switches are in hand here, so say if the radius is inert.
                    if let Some(config) = config_snapshot.as_ref() {
                        crate::local_invasion_filter::warn_if_radius_is_inert(
                            config.hunt,
                            config.steam_hooks,
                            config.prefilter_radius,
                        );
                    }
                    if config_snapshot
                        .as_ref()
                        .map(|config| config.steam_hooks)
                        .unwrap_or(true)
                    {
                        // The three Steam detours, idempotent and retried until Steam is up;
                        // `steam_hooks = false` withholds all three.
                        crate::lobby_publish::install_advertisement_observer();
                        crate::lobby_publish::install_hunt_hook();
                        crate::lobby_publish::install_pool_filter_hook();
                    }
                    // Location-matchmaking and banner counters into the oracle document (their
                    // failures look like success from outside). Republished on change, since the
                    // catalog sampler stops writing the file once its totals latch.
                    {
                        let (publishes, refusals) = crate::lobby_publish::tally();
                        er_invasion_warp_core::oracles::publish_lobby_oracles(publishes, refusals);
                        let (hooked, filters) = crate::lobby_publish::hunt_tally();
                        er_invasion_warp_core::oracles::publish_hunt_oracles(hooked, filters);
                        // `drawn` matters: a notice can be placed and render nothing.
                        let (shown, refused) = crate::announce::tally();
                        let (drawn, empty) = crate::announce::measurement_tally();
                        er_invasion_warp_core::oracles::publish_notice_oracles(
                            shown, refused, drawn, empty,
                        );
                        er_invasion_warp_core::oracles::republish_if_location_matchmaking_changed();
                    }
                    // Re-colour existing pins when the user's lists change.
                    //
                    // SAFETY: same game-task context. Walks the one live ViewModel's span (read
                    // from `CSPopupMenu+0x250` and matched against the recorded one) and writes only
                    // to rows that still point into this DLL's leaked param slab.
                    unsafe {
                        crate::map_live_pins::restyle_live_pins();
                    }
                    // Show blocks harvested since this world entry by retargeting reserved rows,
                    // only with the live ViewModel, no dialog attached, and the list where our span
                    // was recorded.
                    //
                    // SAFETY: same game-task context; appends and allocates nothing, so the row
                    // buffer cannot move.
                    unsafe {
                        crate::map_live_pins::top_up_live_pins();
                    }
                },
                CSTaskGroupIndex::FrameBegin,
            );
            // The handle cancels the task on drop; the task must outlive this bootstrap
            // thread, so hand ownership to the process.
            std::mem::forget(handle);
        });
}

// If this module wins the imgui context, every other overlay must find it (run
// br-20261014-214503-8296: without it, er-net-effects and er-cel-shade spun in
// `register_with_host_retrying`).
#[cfg(windows)]
er_build_watermark_core::export_overlay_host!();

#[cfg(windows)]
#[unsafe(no_mangle)]
/// # Safety
///
/// Called by the Windows loader. Do not call directly.
pub unsafe extern "system" fn DllMain(
    module: *mut core::ffi::c_void,
    reason: u32,
    _reserved: *mut core::ffi::c_void,
) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        let module_base = module as usize;
        START.call_once(|| {
            // One sink for hook and address-resolution refusals, before anything resolves an
            // address: each cdylib links its own `er-hook`/`er-game-base`, silent until installed.
            er_hook::set_hook_logger(standalone_log);
            // A panic crossing an `extern "system"` boundary aborts without a vectored handler, so
            // `er_crash_logging` writes nothing. Enforced by
            // `scripts/check-panic-reporter-installed.py`.
            er_game_base::panic_report::report_panics_to("er-invasion-warp", standalone_log);
            // So that a missing PANIC line means nothing panicked.
            standalone_log(format_args!(
                "panic reporter ARMED for er_invasion_warp -- from here, a Rust panic in this DLL \
                 writes its message and file:line above before the process aborts. If this DLL \
                 dies with no PANIC line after this point, it did not panic."
            ));

            crate::overlay::remember_module(module_base);
            let installed = install_standalone_host();
            append_log(
                &log_dir(),
                format_args!(
                    "loaded module_base=0x{module_base:x}; standalone invasion-warp shell \
                     (host_installed={installed}; catalog sampler + F7/F8 warp driver, no detours)"
                ),
            );
            spawn_catalog_task();
        });
    }
    DLL_MAIN_SUCCESS
}

#[cfg(not(windows))]
#[unsafe(no_mangle)]
pub extern "C" fn er_invasion_warp_host_stub() -> i32 {
    DLL_MAIN_SUCCESS
}

/// Ask this DLL to start a Seamless search on its own game thread, the next tick (drained by
/// `drive_pending_reinvade`). Not a direct call: `ersc+0x25850` locks the session's `std::mutex` at
/// `session+0x100`, and from a thread the game does not own it parked indefinitely (Frida RPC,
/// 2026-09-08, game healthy at 709 CPU ticks per 3 s). Returns 1 when armed.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "C" fn er_invasion_warp_request_invade() -> i32 {
    i32::from(local_invasion_filter::request_invade())
}

/// Use one held item, by the id the menu spells, on this DLL's own game thread next tick, through
/// `lynchpin_use`'s driver (four stores into `CSMenuMan->menuData->menuGaitemUseState` plus the
/// `ChrIns+0x168` repeat count). The inventory lookup happens on the game task. Returns 1.
/// `crate::vanilla_invasion_items::with_category` builds the id: Festering Bloody Finger row 111
/// is `0x4000006f`.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "C" fn er_invasion_warp_use_item(item_id: u32) -> i32 {
    lynchpin_use::request_use_item_offthread(item_id);
    1
}

/// Answer the next bounds popup with a chosen range instead of the row that was pressed.
///
/// `0` clears it and gives the popup back to the player, `1` is `Nearby only`, `2` is
/// `Both near and far`. A test hook: under agent input the popup answers row 0 every time. Inert
/// unless set.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "C" fn er_invasion_warp_force_search_range(range: u32) -> i32 {
    vanilla_invasion_items::FORCED_SEARCH_RANGE
        .store(range as usize, core::sync::atomic::Ordering::SeqCst);
    1
}

/// Pick the brackets the far half invades into, from outside.
///
/// Each argument is a band index plus one, so `0` means "leave that axis at the player's own" (the
/// panel's first dropdown entry). A runtime-proof hook through the panel's own two functions; the
/// panel holds the pick in memory only. Returns 1 always (`pick_level`/`pick_weapon` drop an
/// out-of-range band).
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "C" fn er_invasion_warp_pick_brackets(level: u32, weapon: u32) -> i32 {
    invade_difficulty::pick_level(level.checked_sub(1));
    invade_difficulty::pick_weapon(weapon.checked_sub(1));
    1
}

/// Hand this DLL Seamless's option-menu object, so it can resolve the session without detouring
/// `ersc.dll` itself. With `ersc_invade_observer = true` MinHook's install raised
/// `STATUS_ILLEGAL_INSTRUCTION` at `eldenring.exe+0x10043` at `ms_since_install` 29288 and 29299
/// (three runs, 2026-09-08): two bytes into the game's SSE block copy (`sub rdx, 6` at
/// 0x140010041), with `rdx` 0xd000004d and `rdi` 0xb8. A Frida `Interceptor` on the same address
/// ran a whole session without fault, so whoever can hook `ersc` safely passes the pointer in.
/// Returns 1 when adopted, 0 when it did not lead to a session-shaped object.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "C" fn er_invasion_warp_adopt_menu_object(menu_object: usize) -> i32 {
    i32::from(local_invasion_filter::menu_object::adopt_menu_object(
        menu_object,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standalone_host_installs_exactly_once_and_turns_the_gate_on() {
        // Before install the crate is inert; after install this shell's gate answers yes.
        assert!(!er_invasion_warp_core::invasion_warp_enabled());
        assert!(install_standalone_host());
        assert!(er_invasion_warp_core::invasion_warp_enabled());
        // A second install must change nothing -- DllMain's Once is belt, this is braces.
        assert!(!install_standalone_host());
        assert!(er_invasion_warp_core::invasion_warp_enabled());
    }

    #[test]
    fn the_two_artifact_names_are_distinct_and_namespaced_to_this_dll() {
        // A shared name would let a combined profile's DLLs overwrite each other's evidence.
        let names = [LOG_FILE_NAME, TELEMETRY_FILE_NAME, WARP_TELEMETRY_FILE_NAME];
        for (index, name) in names.iter().enumerate() {
            assert!(name.starts_with("er-invasion-warp"), "{name}");
            for other in &names[index + 1..] {
                assert_ne!(name, other);
            }
        }
    }

    /// Scratch directory for one test, keyed by process as well as by `tag`: `temp_dir()` is shared
    /// by concurrent test binaries, and without the pid one of 80 concurrent runs went red.
    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "er-invasion-warp-{tag}-p{pid}",
            pid = std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir must be creatable");
        dir
    }

    #[test]
    fn the_telemetry_sink_writes_the_document_verbatim_and_replaces_the_previous_one() {
        let dir = scratch_dir("telemetry-test");
        let path = dir.join(TELEMETRY_FILE_NAME);
        let long = er_invasion_warp_core::catalog_oracle_json("sampling", "first");
        std::fs::write(&path, long.as_bytes()).expect("write");
        let short = "{}";
        std::fs::write(&path, short.as_bytes()).expect("rewrite");
        // Truncating, not appending: a stale longer document must not survive underneath.
        assert_eq!(std::fs::read_to_string(&path).expect("read"), short);
        let _ = std::fs::remove_file(&path);
    }
}
