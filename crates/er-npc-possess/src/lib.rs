//! `er_npc_possess.dll` -- the "become an NPC" mod.
//!
//! Press the hotkey and you are the character you are looking at. `possess` is the engine; this
//! file is the shell: a hot-reloadable config in the game directory, keyboard and controller
//! hotkeys, a `FrameBegin` task that drives both, and a line in `er-npc-possess.log` per press.
//! [`spawn`] creates the creature `[spawn]` names instead of finding one; a chr id with no assets
//! waits forever rather than failing, so a deadline ends it.
//!
//! # Game footprint
//!
//! One recurring `FrameBegin` task with two Win32 input reads (see `input` for why polling), and
//! field writes on two `ChrIns` while possessing (see [`possess::game`]).
//!
//! Three game function addresses: `PlayAnimationByBehaviorName` ([`moveset`], for dodges) and
//! creating and removing a character ([`spawn`]). Two prologues:
//! `CS::CSFeManImp::UpdatePlayerComponents` ([`hud`], so the bars read the creature) and
//! `LookupLockCamParam` ([`camera`], so the follow camera gets this DLL's own row copy). All are
//! 2.7.2.0 rvas refused on any other build (`er-hook` logs `HOOK REFUSED`); recorded in
//! `scripts/me3-dll-conflicts.toml`.
//!
//! No param row is written: Seamless Co-op matches players on a fingerprint of the loaded param
//! tables. hudhook's DX12 `Present` is installed only when the picker opens or an attack-set panel
//! shows, arbitrated by `er_build_watermark_core::overlay_host`.
//!
//! The dangerous write is the creature's `ComManipulator` vptr, pointed at a patched table in a
//! page we free; every path that ends a possession (hotkey, death, despawn, `DLL_PROCESS_DETACH`)
//! goes through `possess::teardown`, which restores it whatever else failed.

// Pure-logic modules are ungated so their tests run on the host.
mod camera;
mod config;
mod engine;
mod hud;
mod input;
mod log;
mod moveset;
#[cfg(windows)]
mod overlay;
mod picker;
mod possess;
mod settings;
mod spawn;
mod toml;

#[cfg(windows)]
use std::sync::{
    Mutex, Once,
    atomic::{AtomicUsize, Ordering},
};

#[cfg(windows)]
use eldenring::{
    cs::{CSTaskGroupIndex, CSTaskImp},
    fd4::FD4TaskData,
};
#[cfg(windows)]
use er_hotkey_config::{chord_name, pad::pad_chord_name};
#[cfg(windows)]
use fromsoftware_shared::{FromStatic, SharedTaskImpExt};
#[cfg(windows)]
use windows::Win32::{
    Foundation::HINSTANCE,
    System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH},
};

#[cfg(windows)]
use crate::{input::Edges, log::possess_log};

const DLL_MAIN_SUCCESS: i32 = 1;

/// Frames between status lines. At 60fps this is roughly every ten seconds.
#[cfg(windows)]
const STATUS_LOG_TICKS: usize = 600;

#[cfg(windows)]
static START: Once = Once::new();
#[cfg(windows)]
static TICKS: AtomicUsize = AtomicUsize::new(0);
/// Presses seen, whatever the engine did with them, for the status line.
#[cfg(windows)]
static PRESSES_SEEN: AtomicUsize = AtomicUsize::new(0);
/// The edge latches; an uncontended `Mutex` (the FrameBegin task is the only writer).
#[cfg(windows)]
static EDGES: Mutex<Option<Edges>> = Mutex::new(None);

#[cfg(windows)]
fn wait_for_task_instance() -> Option<&'static CSTaskImp> {
    // Bounded: an unbounded spin starved the wineserver on 1.17; see er_game_base::wait.
    er_game_base::wait::poll_until(|| unsafe { CSTaskImp::instance() }.ok())
}

/// One `FrameBegin` tick: sample the devices, take a reload if the engine will allow one, and turn
/// a press into a possession request.
#[cfg(windows)]
fn tick() {
    // Before the reload, so a rebind seeds its latch from the buttons down now.
    let buttons = input::read_pad_buttons();

    // The engine decides when a reload may land; see `engine::accepts_reload`.
    if engine::accepts_reload()
        && let Some(update) = config::poll_reload()
    {
        config::log_update(&update);
        if update.bindings_moved() {
            // The latches are re-seated below.
            possess_log(format_args!(
                "config: a hotkey binding moved; re-seating the latches"
            ));
        }
    }

    let bindings = config::bindings();
    let ticks = TICKS.fetch_add(1, Ordering::Relaxed);

    let mut guard = match EDGES.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let edges = guard.get_or_insert_with(|| Edges::new(&bindings));
    if edges.rebind(&bindings, buttons) {
        possess_log(format_args!(
            "hotkey: now listening for keyboard={} gamepad={} radial={}",
            bindings
                .keyboard
                .map_or_else(|| "(none)".to_owned(), chord_name),
            pad_chord_name(bindings.gamepad),
            pad_chord_name(bindings.radial)
        ));
    }
    let keyboard_pressed = match bindings.keyboard {
        Some(chord) => input::keyboard_edge(chord, edges.keyboard_latch()),
        None => false,
    };
    let sample = edges.feed(buttons, keyboard_pressed);
    // Latches advance whatever `enabled` says, so re-enabling mid-hold is not a press.
    drop(guard);

    // The picker ticks before the master-switch return, with the switch folded into its `enabled`:
    // a skipped tick would freeze its snapshot on screen (see `picker::tick`).
    let mut picker_settings = config::picker();
    picker_settings.enabled &= bindings.enabled;
    if picker::tick(picker_settings, buttons) {
        // Outside the picker's lock; it spawns a thread and returns.
        overlay::install_once();
    }

    // `[hud] pages`, mirrored for the render thread every tick so it is live.
    moveset::banner::set_enabled(config::hud().pages);

    if !bindings.enabled {
        return;
    }

    if sample.radial_changed {
        possess_log(format_args!(
            "radial: {} ({} held) -- RESERVED, there is no wheel to open until the mapping layer lands",
            if sample.radial_held { "DOWN" } else { "UP" },
            pad_chord_name(bindings.radial)
        ));
    }

    if let Some(source) = sample.possess_source() {
        PRESSES_SEEN.fetch_add(1, Ordering::Relaxed);
        // While the creature list is up, the possess hotkey confirms the pick.
        if let Some(creature) = picker::take_confirm() {
            let (from, to) = config::pick_target(creature.chr_id);
            possess_log(format_args!(
                "picker: chose {} (c{:04}) -- [target] staged {from} -> {to}. It applies at the \
                 NEXT press of the possess hotkey. To keep it past your next edit of \
                 {config}, put this in that file:  [target] mode = \"chr_id\"  chr_id = {}",
                creature.label(),
                creature.chr_id,
                creature.chr_id,
                config = config::CONFIG_FILE_NAME_FOR_LOG,
            ));
        } else {
            let (request, adopted) = config::take_request();
            if let Some((from, to)) = adopted {
                possess_log(format_args!("config: [target] ADOPTED {from} -> {to}"));
            }
            let report = engine::on_hotkey_edge(source, request);
            let binding = if source == "keyboard" {
                bindings
                    .keyboard
                    .map_or_else(|| "(none)".to_owned(), chord_name)
            } else {
                pad_chord_name(bindings.gamepad)
            };
            possess_log(format_args!("{}", report.line(&binding)));
        }
    }

    // Every frame, after the hotkey edge: the engine notices death and despawn on frames with no
    // press.
    engine::tick_engine();

    // The attack-set panel's own install trigger: the default `lock_on` mode never opens the
    // picker. Idempotent after the first call.
    if moveset::banner::showing() {
        overlay::install_once();
    }

    if ticks.is_multiple_of(STATUS_LOG_TICKS) {
        let (state, presses) = engine::snapshot();
        // `overlay_frames` counts the swapchain; `picker_panel_draws` and `banner_draws` the panels.
        possess_log(format_args!(
            "status: enabled={} keyboard={} gamepad={} radial={} engine_installed={} state={} presses_seen={} presses_handled={} pad_buttons=0x{buttons:04x} picker_open={} overlay_installed={} overlay_frames={} picker_panel_draws={} picker_rows={} banner_showing={} banner_draws={}",
            bindings.enabled,
            bindings
                .keyboard
                .map_or_else(|| "(none)".to_owned(), chord_name),
            pad_chord_name(bindings.gamepad),
            pad_chord_name(bindings.radial),
            engine::engine_installed(),
            state.name(),
            PRESSES_SEEN.load(Ordering::Relaxed),
            presses,
            picker::is_open(),
            overlay::installed(),
            overlay::frames(),
            picker::render::panel_draws(),
            picker::render::last_rows(),
            moveset::banner::showing(),
            overlay::banner_draws(),
        ));
    }
}

#[cfg(windows)]
fn spawn_game_task() {
    let _ = std::thread::Builder::new()
        .name("er-npc-possess-task".to_owned())
        .spawn(move || {
            possess_log(format_args!("game task thread waiting for CSTaskImp"));
            let Some(task) = wait_for_task_instance() else {
                possess_log(format_args!(
                    "CSTaskImp never appeared; this shell stays inert rather than spinning"
                ));
                return;
            };
            possess_log(format_args!("game task registering FrameBegin tick"));
            task.run_recurring(
                move |_data: &FD4TaskData| tick(),
                CSTaskGroupIndex::FrameBegin,
            );
        });
}

#[cfg(windows)]
fn install() {
    log::reset_log_file();
    let config = config::init_config();
    let bindings = config.bindings();
    possess_log(format_args!(
        "er-npc-possess attach: enabled={} hotkey={:?} ({}) gamepad_hotkey={:?} ({}) radial={:?} ({}) config={} -- edits to that file take effect while the game runs, no restart",
        bindings.enabled,
        config.keyboard_text,
        bindings
            .keyboard
            .map_or_else(|| "(none)".to_owned(), chord_name),
        config.gamepad_text,
        pad_chord_name(bindings.gamepad),
        config.radial_text,
        pad_chord_name(bindings.radial),
        config.config_path.display()
    ));
    possess_log(format_args!(
        "settings in force: [target] {} | {}",
        config.target().summary(),
        config.tables.summary()
    ));
    possess_log(format_args!(
        "moveset table: {} creatures classified offline. {} is rewritten on every possession and \
         lists what the one you are wearing can do, plus the reason for anything withheld -- it \
         is OUTPUT, so corrections go in {} under [chr.cNNNN] instead",
        moveset::table::chr_ids().count(),
        config::DERIVED_CONFIG_FILE_NAME,
        config::CONFIG_FILE_NAME_FOR_LOG,
    ));
    possess_log(format_args!(
        "spawn: [target] mode = \"spawn\" CREATES c{:04} in front of you rather than looking for a \
         character to borrow. Any four-digit creature works -- assets load on demand and nothing \
         checks the id against the current map -- but an id with no chrbnd on disk does not fail, \
         it WAITS, so the {} ms deadline is what turns a bad pick into a message. {} names the \
         stage it died at",
        config.target().spawn.chr_id,
        config.target().spawn.readiness_ms,
        config::DERIVED_CONFIG_FILE_NAME,
    ));

    // Patched once, on this install thread; `[hud] enabled = false` skips it.
    hud::install(config.tables.hud.enabled);

    let installed = engine::install_engine(Box::new(possess::NpcPossessionEngine::new()));
    possess_log(format_args!(
        "possession engine: {} -- build={} | attacks fire by writing \
         CSChrEventModule::requestAnimationId, so this layer still resolves no game function \
         address. Lock-on and aiming are BOTH one field write each now: the worn creature goes \
         on teamType Charmed, which is what makes real enemies lockable instead of the player's \
         own body, and its wantToMoveTo is aimed from the camera every frame, which is the only \
         way to point an EnemyIns's attacks (the camera-to-aim path is gated on IsPlayerIns, a \
         vtable predicate the camera override cannot move). NOT in this layer: untargetable \
         (IsLockOnDisabled reads the SpEffect-accumulated modifier block, so it needs a SpEffect \
         row rather than a field write), and range is measured to the nearest enemy rather than \
         to a lock-on target",
        if installed {
            "INSTALLED"
        } else {
            "REFUSED -- one was already installed, and two engines writing one ChrIns is not \
             something to resolve by install order"
        },
        er_game_base::game_build::describe_build()
    ));
    spawn_game_task();
}

#[cfg(windows)]
#[unsafe(no_mangle)]
/// # Safety
/// Standard Windows `DllMain`; on attach it only starts an installer thread.
pub unsafe extern "system" fn DllMain(
    module: HINSTANCE,
    reason: u32,
    reserved: *mut core::ffi::c_void,
) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // Stashed for hudhook; the overlay installs only when needed.
        overlay::arm(module.0 as usize);
        // Otherwise a panic leaves only a 0xe06d7363 record naming the module; per-DLL.
        er_game_base::panic_report::report_panics_to("er-npc-possess", crate::possess_log);
        // The per-DLL refusal sink for `HOOK REFUSED` / `ADDRESS REFUSED`, installed before any
        // address resolves (both sinks, one call).
        er_hook::set_hook_logger(crate::possess_log);
        START.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-npc-possess-install".to_owned())
                .spawn(install);
        });
    }
    // A possession leaves the creature pointing into our memory, so it is released here. The
    // `LookupLockCamParam` detour stays (the hook union cannot remove a handler) and passes
    // through with nothing published; a real `FreeLibrary` would leave it jumping into unmapped
    // code.
    if reason == DLL_PROCESS_DETACH {
        engine::shutdown_engine();
        // `lpReserved` NULL is a real `FreeLibrary`: the HUD detour's patched bytes must be
        // reverted. Non-NULL is process exit, where MinHook's thread suspension under the loader
        // lock is the bigger hazard.
        hud::shutdown(!reserved.is_null());
    }
    DLL_MAIN_SUCCESS
}

// `overlay_host::register_with_host` finds the imgui host by this export, so a host without it
// leaves every other overlay drawing nothing.
#[cfg(windows)]
er_build_watermark_core::export_overlay_host!();

#[cfg(not(windows))]
#[unsafe(no_mangle)]
pub extern "C" fn er_npc_possess_host_stub() -> i32 {
    DLL_MAIN_SUCCESS
}
