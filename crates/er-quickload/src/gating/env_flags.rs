use std::sync::atomic::{AtomicUsize, Ordering};

use windows::{Win32::System::LibraryLoader::GetModuleHandleA, core::s};

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use crate::{crashlog::*, ffi::*, hooks::*, telemetry::*};

use super::*;

pub(crate) fn product_autoload_enabled() -> bool {
    PRODUCT_AUTOLOAD_ARMED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC
}
/// Compile-time gate (default off) for the ProfileSelect load flow. Off, `product_core_autoload_tick`
/// takes the native Continue commit. On, it opens a live `ProfileLoadDialog` from the title's
/// Load-Game row (the context in which `ProfileSummary->saveSlotsStates[slot]` lets the portrait
/// refresh), holds the commit until the portrait is captured, then runs the same STAGE2 commit.
pub(crate) fn profile_select_load_flow_enabled() -> bool {
    PROFILE_SELECT_LOAD_FLOW_ENABLED
}
/// True on native Windows (Wine's `ntdll` exports `wine_get_version`). Cached. Driving the game's
/// offscreen model render mid-load crashes the strict native D3D12 driver (2026-07-15).
pub(crate) fn is_native_windows() -> bool {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    static CACHED: AtomicUsize = AtomicUsize::new(0); // 0=unknown, 1=native, 2=wine
    match CACHED.load(Ordering::SeqCst) {
        1 => return true,
        2 => return false,
        _ => {}
    }
    let is_wine = unsafe { GetModuleHandleW(windows::core::w!("ntdll.dll")) }
        .ok()
        .map(|h| unsafe { GetProcAddress(h, windows::core::s!("wine_get_version")) }.is_some())
        .unwrap_or(false);
    CACHED.store(if is_wine { 2 } else { 1 }, Ordering::SeqCst);
    !is_wine
}

/// Force the profile-portrait 3D model render at the title/menu phase (valid GxDrawContext):
/// `force_profile_render_tick` marks the target slot used (`MarkProfileIndexAsUsed`), kicks the
/// async model build, and captures the rendered CSGxTexture once the model latches. Menu phase only.
/// On for every real autoload run; off when autoload is disabled or the run is telemetry-only.
pub(crate) fn force_profile_render_enabled() -> bool {
    if autoload_disabled() {
        return false;
    }
    !save_override_telemetry_only()
}
/// Live-portrait D3D12 readback: once `maybe_capture_portrait_gxtexture` pins the offscreen
/// `CSGxTexture` (`LOADING_BG_PORTRAIT_GX_KEPT`), `readback_offscreen_rgba8` copies it to
/// `LOADING_BG_PORTRAIT_RGBA` for the now-loading forge. Also drives the offscreen size-table patch
/// (base 512x512, native x2 supersample, 1024x1024 RT). Same on/off rule as above.
pub(crate) fn portrait_real_pixels_enabled() -> bool {
    if autoload_disabled() {
        return false;
    }
    !save_override_telemetry_only()
}
/// Render-thread offscreen drive: the Present hook drives the profile renderer's offscreen draw
/// (`PROFILE_OFFSCREEN_DRIVE_RVA`) for the built slot-0 renderer after the menu's own driver dies
/// post-Continue; without it the RT holds the placeholder checker. From the game task it renders
/// black or crashes (wrong thread and frame phase). Same on/off rule as above.
pub(crate) fn portrait_render_drive_enabled() -> bool {
    if autoload_disabled() {
        return false;
    }
    !save_override_telemetry_only()
}
/// Measurement diagnostic: `er-quickload-measure-no-composite.txt` turns the overlay composite off
/// for a vanilla-parity comparison. Cached, because `portrait_overlay_enabled` runs every present.
pub(crate) fn measure_no_composite() -> bool {
    static CACHED: AtomicUsize = AtomicUsize::new(0); // 0=unknown, 1=off, 2=on
    match CACHED.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let v = std::path::Path::new("er-quickload-measure-no-composite.txt").exists();
            CACHED.store(if v { 2 } else { 1 }, Ordering::Relaxed);
            v
        }
    }
}

/// The live loading-screen portrait overlay (it does not track the cursor).
pub(crate) fn portrait_overlay_enabled() -> bool {
    if measure_no_composite() || autoload_disabled() {
        return false;
    }
    !save_override_telemetry_only()
}
pub(crate) fn trace_continue_enabled() -> bool {
    product_autoload_enabled()
}
pub(crate) fn own_stepper_enabled() -> bool {
    if missing_save_selection_pending() {
        return false;
    }
    product_autoload_enabled()
        || OWN_STEPPER_FILE_ARMED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC
}
/// Diagnostic marker: disable the menu-free switch reload (`own_load_switch_reload_fire`) so the only
/// reload path is the menu-driven quit->Continue, for an A/B of the two mechanisms.
pub(crate) fn switch_reload_ownload_disabled() -> bool {
    std::path::Path::new("er-quickload-disable-switch-reload-ownload.txt").exists()
}

/// Outgoing-world teardown (opt-in marker `er-quickload-enable-outgoing-teardown.txt`, cached): route
/// the pre-quit world through the native render release (`CS::InGameStep::_Common_Finalize`, reached
/// as STEP_MoveMap walks the child 18->Cleanup(19)->Finish(20)) before own_load rebuilds, instead of
/// reloading over live globals (the ~5x-heavier-render switch bug). Off by default: run
/// angre-phase3fix-1 softlocked load 1 at 8/11 with it on. Every behavior behind it is also scoped
/// by `switch_reload_active()`.
pub(crate) fn outgoing_teardown_enabled() -> bool {
    static CACHED: AtomicUsize = AtomicUsize::new(0); // 0=unknown, 1=on, 2=off
    match CACHED.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = std::path::Path::new("er-quickload-enable-outgoing-teardown.txt").exists();
            CACHED.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}

/// WorldResWait streaming-settle hold (opt-in marker `er-quickload-enable-worldreswait-hold.txt`,
/// cached): an armed in-world switch reload defers `CS::MoveMapStep::STEP_WorldResWait`'s release
/// (player warp + step advance) until `CS::CSWorldGeomMan` streaming settles, avoiding the ~20fps
/// movable-while-streaming dip. Reads passive fields only, releases on its cap. Unproven: whether
/// CSWorldGeomMan reports settle mid-reload is unknown. Never applies to boot/load 1.
pub(crate) fn worldreswait_hold_enabled() -> bool {
    static CACHED: AtomicUsize = AtomicUsize::new(0); // 0=unknown, 1=on, 2=off
    match CACHED.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = std::path::Path::new("er-quickload-enable-worldreswait-hold.txt").exists();
            CACHED.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}

/// True while a System->Quit->Load-Profile switch reload is in progress (`system_quit_arm_quickload_autoload`
/// advanced the phase to RETURN_TITLE_REQUESTED or later). False on the boot autoload, whose own
/// continue_confirm also sets FRESH_DESER_COUNT != 0 -- which is why the teardown hold-suppression
/// needs this gate (run angre-phase3fix-1 softlocked load 1 without it).
pub(crate) fn switch_reload_active() -> bool {
    er_telemetry_core::counters::SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst)
        >= crate::constants::SYSTEM_QUIT_QUICKLOAD_PHASE_RETURN_TITLE_REQUESTED
}

/// True while the outgoing teardown is driving a switch reload (enabled, switch active, not failed
/// soft): the only state in which the two in-place reload holds may be suppressed.
pub(crate) fn outgoing_teardown_suppresses_holds() -> bool {
    outgoing_teardown_enabled()
        && switch_reload_active()
        && er_telemetry_core::counters::OUTGOING_TEARDOWN_FAILSOFT.load(Ordering::SeqCst) == 0
}

/// Autoload is the product default. Off when the `autoload` cargo feature is absent (the confirm
/// driver is compiled out, and disarming `PRODUCT_AUTOLOAD_ARMED` alone still let
/// `pab_advance_enabled` open the menu and take Continue), or with the diagnostic A/B marker
/// `er-quickload-diag-no-autoload.txt`.
pub(crate) fn autoload_disabled() -> bool {
    if !cfg!(feature = "autoload") {
        return true;
    }
    std::path::Path::new("er-quickload-diag-no-autoload.txt").exists()
}
/// The ProfileSelect stats panel: each 128x128 save-slot face box shows a neutral background
/// (injected into `SYSTEX_Menu_ProfileNN`, with each `menu_dummyprofileface_NN` bind redirected to
/// it) and the character's attributes as native `MenuFont_01` text. The portrait render itself stays
/// on: it also feeds the loading-screen portrait.
pub(crate) fn stats_panel_enabled() -> bool {
    // Not cosmetic: the boot autoload's path runs through the surface it arms. Gated out of an
    // `--features autoload` build, runs 2026-09-13 10:33-10:43 never left the title
    // (`c30=0xa010000 level=9 player=false`) while 10:23/10:29 loaded. Two consumers reach
    // `05_010_ProfileSelect`: the boot autoload via the title's `LOAD GAME`, and the cloned
    // System>Quit rows.
    crate::profile_select_chrome_gate::profile_select_chrome_required(
        !autoload_disabled(),
        cfg!(feature = "quit-rows"),
        save_override_telemetry_only(),
    )
}
pub(crate) fn native_continue_enabled() -> bool {
    if autoload_disabled() {
        return false;
    }
    !save_override_telemetry_only()
}
/// Commit sub-gate for the native full-save-read chain: without it the chain stops at the step-6
/// guard (deserialize + guard + log) and never fires continue_confirm 0x140b0fd50 -> SetState5, the
/// sole save write.
pub(crate) fn native_fullread_commit_enabled() -> bool {
    product_autoload_enabled()
}
/// Post-world native TitleTopDialog cleanup. 0x1409a9ee0 (2.7.2.0, static trace) clears active-screen
/// renderers and releases dialog-owned resources; it runs only after PlayerIns exists.
pub(crate) fn cleanup_title_dialog_after_world_enabled() -> bool {
    product_autoload_enabled()
}
// The `TitleFlowHost` fields for gates that could only be `false` (`experimental_direct_menu_load_enabled`,
// `fire_tfc_continue_enabled`, `title_accept_byte_gate_enabled`, `title_proceed_gate_enabled`,
// `native_profile_capture_enabled`) are wired to `|| false` in `lib_parts/dll_entry_parts/bootstrap.rs`
// rather than kept as functions here.

/// The can-move probe and XInput slot-0 force-connect run only when the input-harness DLL is loaded.
pub(crate) fn prove_movement_enabled() -> bool {
    harness_dll_present()
}

/// True when `er_input_harness.dll` is loaded (listed in the ME3 profile). A module-presence check,
/// not a marker file or env var: including the harness DLL is what turns the load2 flow on.
pub(crate) fn harness_dll_present() -> bool {
    static CACHED: AtomicUsize = AtomicUsize::new(0); // 0 = not-yet-seen, 1 = present
    if CACHED.load(Ordering::Relaxed) == 1 {
        return true;
    }
    let present = unsafe { GetModuleHandleA(s!("er_input_harness.dll")) }
        .map(|h| !h.is_invalid())
        .unwrap_or(false);
    if present {
        CACHED.store(1, Ordering::Relaxed);
    }
    present
}
/// True when `renderdoc.dll` is loaded. RenderDoc double-tracks the dummy swapchain (resource_manager
/// `ref>=0` assert, ER dies ~50s), so the render-thread hooks stand down.
pub(crate) fn renderdoc_active() -> bool {
    static CACHED: AtomicUsize = AtomicUsize::new(0);
    if CACHED.load(Ordering::Relaxed) == 1 {
        return true;
    }
    let present = unsafe { GetModuleHandleA(s!("renderdoc.dll")) }
        .map(|h| !h.is_invalid())
        .unwrap_or(false);
    if present {
        CACHED.store(1, Ordering::Relaxed);
    }
    present
}
pub(crate) fn system_quit_repro_enabled() -> bool {
    // Stand down while the harness drives the menu itself: two switch drivers in one process tore
    // the world down mid-nav on br-20260905-041435-e8d0.
    harness_dll_present() && !harness_force_drive_marker_present()
}

/// True when `er-input-harness` has been told to drive this run (the marker its
/// `force_drive_requested()` reads, resolved beside the DLL's log because me3 launches the game with
/// an arbitrary CWD). Read-only: used only to keep out of the harness's way.
pub(crate) fn harness_force_drive_marker_present() -> bool {
    matches!(std::env::var("ER_HARNESS_FORCE_DRIVE").as_deref(), Ok("1"))
        || er_game_base::log::redirected_artifact_path(
            "ER_HARNESS_FORCE_DRIVE_PATH",
            "er-harness-force-drive.txt",
        )
        .exists()
}
/// Cold char-mount experiment: with the stream worker registered, can the b80 save-IO read drain
/// so 0x67c590 mounts the real character. Reads the save only.
pub(crate) fn cold_char_mount_enabled() -> bool {
    COLD_CHAR_MOUNT_FILE_ARMED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC
}
/// Verify-only own-load (`own_load=1` in er-quickload-autoload.txt): `own_load_drive` hooks the
/// FSM-gated save read 0x67c400, feeds it the sliced plaintext .sl2 slot body, calls the native
/// parser 0x67c590(slot), and reads back GameMan+0xc30 and the PlayerGameData fingerprint.
pub(crate) fn own_load_enabled() -> bool {
    OWN_LOAD_FILE_ARMED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC
}
/// Arms the guarded `continue_confirm`/`SetState5` world-stream step (`own_load_continue=1`), which
/// writes the save (`SetState5` autosaves). The c30/fingerprint guard in `own_load_drive` still applies.
pub(crate) fn own_load_continue_enabled() -> bool {
    OWN_LOAD_CONTINUE_FILE_ARMED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC
}
/// Arms the m28 direct-enqueue lever (`AddDefaultFileLoadProcess`, `own_dispatch=1`). It also needs
/// `OWN_LOAD_CONTINUE_FIRED` at fire time, so a native menu load never dispatches. Reaches only
/// world-asset streaming (RequestDCX -> RSResourceFileRequest -> GLOBAL_LoadManager), never save IO.
pub(crate) fn own_dispatch_enabled() -> bool {
    OWN_DISPATCH_FILE_ARMED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC
}
/// Arms the menu-free LoadGame-job install (`own_load_install_job=1`, with `own_load`): after the
/// parse, build (0x1408279b0; 1.16.2 `FUN_140826510`) and install (0x1407aa890; 1.16.2
/// `FUN_1407a9560`) the native LoadGame `MenuJobWithContext` into the title owner's `+0x130` MenuJob
/// slot so `STEP_MenuJobWait` ticks it. No SetState5, no save write.
pub(crate) fn own_load_install_job_enabled() -> bool {
    OWN_LOAD_INSTALL_JOB_FILE_ARMED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC
}
/// Arms the private pump (`own_load_pump=1`, with `own_load`): build the LoadGame
/// `MenuJobWithContext` with mss-derived ctx, tick its `Run` from the game task until
/// `state==Success`, then fire the guarded SetState5 once. No owner+0x130 install, no dialog.
pub(crate) fn own_load_pump_enabled() -> bool {
    OWN_LOAD_PUMP_FILE_ARMED.load(Ordering::SeqCst) == OWN_STEPPER_CALL_INC
}
