#[allow(unused_imports)]
use crate::{config::*, constants::*, crashlog::*, ffi::*, hooks::*, telemetry::*};

#[derive(Default)]
pub(crate) struct SafeInputRuntime {
    // The `autoload`-gated fields belong to the confirm driver in `hooks.rs`; telemetry reports
    // `confirm_count` and `pulses_sent` in every build.
    #[cfg(feature = "autoload")]
    loaded: bool,
    confirm_count: u32,
    pulses_sent: u32,
    #[cfg(feature = "autoload")]
    interval_ticks: u64,
    #[cfg(feature = "autoload")]
    initial_delay_ticks: u64,
    #[cfg(feature = "autoload")]
    last_pulse_tick: u64,
    hooks_requested: bool,
    last_status: Option<String>,
}

pub(crate) struct EffectsState {
    current_animation_id: Option<i32>,
    /// Latched when the expected appear animation is observed either as current or as a queue write
    /// between task ticks; runtime proof needs the semantic event, not a one-frame sampling race.
    expected_animation_seen: bool,
    #[allow(dead_code)] // written by the appear-animation latch; not read yet
    applied_for_current_appear: bool,
    /// TimeAct queue write index at the previous tick; used to detect appear
    /// animations that were enqueued (and possibly finished) between ticks.
    last_write_idx: Option<u32>,
    last_telemetry_write: Option<Instant>,
    last_driver_command: Option<String>,
    autoload: SaveLoader,
    game_task_ticks: u64,
    safe_input: SafeInputRuntime,
}

impl Default for EffectsState {
    fn default() -> Self {
        Self {
            current_animation_id: None,
            expected_animation_seen: false,
            applied_for_current_appear: false,
            last_write_idx: None,
            last_telemetry_write: None,
            last_driver_command: None,
            autoload: SaveLoader::new(configured_save_load_request()),
            game_task_ticks: INITIAL_GAME_TASK_TICKS,
            safe_input: SafeInputRuntime::default(),
        }
    }
}

type DirectInput8CreateFn =
    unsafe extern "system" fn(HINSTANCE, u32, *const c_void, *mut *mut c_void, *mut c_void) -> i32;

static DIRECTINPUT8_CREATE_FORWARD: AtomicUsize = AtomicUsize::new(DIRECTINPUT_FORWARD_UNRESOLVED);

unsafe fn directinput8_create_forward() -> Option<DirectInput8CreateFn> {
    let cached = DIRECTINPUT8_CREATE_FORWARD.load(Ordering::SeqCst);
    if cached != DIRECTINPUT_FORWARD_UNRESOLVED {
        return Some(unsafe { std::mem::transmute::<usize, DirectInput8CreateFn>(cached) });
    }
    let module = unsafe { LoadLibraryA(PCSTR(DINPUT8_SYSTEM_DLL.as_ptr())) }.ok()?;
    let proc = unsafe { GetProcAddress(module, PCSTR(DIRECTINPUT8_CREATE_SYMBOL.as_ptr())) }?;
    let addr = proc as usize;
    DIRECTINPUT8_CREATE_FORWARD.store(addr, Ordering::SeqCst);
    Some(unsafe { std::mem::transmute::<usize, DirectInput8CreateFn>(addr) })
}

#[unsafe(no_mangle)]
/// # Safety
///
/// This is the DINPUT8.dll proxy export Elden Ring imports. It forwards to the
/// system DINPUT8 implementation after our repo-built DLL is loaded as dinput8.dll.
pub unsafe extern "system" fn DirectInput8Create(
    hinst: HINSTANCE,
    version: u32,
    riid: *const c_void,
    out: *mut *mut c_void,
    outer: *mut c_void,
) -> i32 {
    let Some(forward) = (unsafe { directinput8_create_forward() }) else {
        return DIRECTINPUT_FORWARD_ERROR_MOD_NOT_FOUND;
    };
    unsafe { forward(hinst, version, riid, out, outer) }
}

/// Import a build planner link into the live character, as the `Load Build from URL` field does:
/// validate, start the import, and persist it as `build_url`. For tooling (the portrait batch).
/// Any thread may call it (the game task applies the import). Returns 1 when the import started,
/// 0 when refused; the autoload debug log says why.
///
/// # Safety
///
/// `url` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn er_quickload_request_build_url(url: *const std::ffi::c_char) -> i32 {
    use er_quit_menu_core::build_url_row::{
        BuildUrlPress, persist_build_url, system_quit_start_build_import_url,
    };

    if url.is_null() {
        return 0;
    }
    // A foreign pointer: `safe_read_cstr` fails closed on an unmapped page.
    let Some(bytes) = (unsafe { er_game_base::mem::safe_read_cstr(url as usize, 4096) }) else {
        append_autoload_debug(format_args!(
            "system-quit-build-url: export refused an unreadable link pointer"
        ));
        return 0;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        append_autoload_debug(format_args!(
            "system-quit-build-url: export refused a link that is not UTF-8"
        ));
        return 0;
    };
    let url = text.trim();
    if let Err(rejection) = er_build_import_core::validate_build_url(url) {
        append_autoload_debug(format_args!(
            "system-quit-build-url: export REFUSED {url:?} ({})",
            rejection.indicator()
        ));
        return 0;
    }
    let press = system_quit_start_build_import_url(url);
    append_autoload_debug(format_args!(
        "system-quit-build-url: export asked for {url:?} -> {press:?}"
    ));
    match press {
        BuildUrlPress::Started(_) => {
            persist_build_url(url);
            1
        }
        _ => 0,
    }
}

/// Write the live character's planner document to `path` as JSON, without building a link. Any
/// thread may call it; the file appears whole once the game-task read and worker write have run.
/// Returns 1 when the export was latched, 0 when refused.
///
/// # Safety
///
/// `path` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn er_quickload_request_build_document(path: *const std::ffi::c_char) -> i32 {
    use er_build_import_runtime::export;

    if path.is_null() {
        return 0;
    }
    let Some(bytes) = (unsafe { er_game_base::mem::safe_read_cstr(path as usize, 4096) }) else {
        return 0;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return 0;
    };
    if export::phase() != export::Phase::Idle && export::export_latch_is_stale() {
        export::reset();
    }
    let latched = export::request_document(std::path::PathBuf::from(text.trim()));
    append_autoload_debug(format_args!(
        "system-quit-generate-link: export asked for the document at {text:?} -> {latched:?}"
    ));
    i32::from(latched.is_ok())
}

fn game_main_window_handle_usize() -> usize {
    game_main_window().0 as usize
}

unsafe fn system_dialog_from_action_obj_usize(action_obj: usize) -> usize {
    unsafe { safe_read_usize(action_obj + SYSTEM_QUIT_ACTION_OBJECT_DIALOG_08_OFFSET) }.unwrap_or(0)
}

fn save_dest_start_dir_for_quit_menu() -> Option<er_quit_menu_core::SaveDestOrigin> {
    let origin = save_dest_start_dir()?;
    Some(er_quit_menu_core::SaveDestOrigin {
        start_dir: origin.start_dir,
        loaded_file_name: origin.loaded_file_name,
        loaded_path: origin.loaded_path,
    })
}

#[unsafe(no_mangle)]
/// # Safety
///
/// This is called by Windows when the DLL is loaded. Do not call it directly.
pub unsafe extern "C" fn DllMain(hmodule: HINSTANCE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason != DLL_PROCESS_ATTACH {
        return DLL_MAIN_SUCCESS;
    }
    // Everything below runs under the loader lock. The scope marks this thread so SteamAPI refuses
    // to be called from it for as long as the attach lasts.
    let _attach_scope = DllAttachScope::enter();
    // Panic messages and er-hook union/collision lines go to the autoload debug log, wired before
    // any hook is registered (a panic otherwise leaves only an anonymous 0xe06d7363 record).
    er_game_base::panic_report::report_panics_to(
        "er-quickload",
        crate::telemetry::append_autoload_debug,
    );
    er_hook::set_hook_logger(crate::telemetry::append_autoload_debug);
    // Wire each extracted crate's host seam before any hook install or task spawn can run its code;
    // the seams' neutral defaults gate their features off. Pure fn-pointer writes.
    er_loading_portrait_core::install_host(er_loading_portrait_core::PortraitHost {
        append_autoload_debug: crate::telemetry::append_autoload_debug,
        note_ls_portrait_capture: crate::telemetry::note_ls_portrait_capture,
        portrait_overlay_enabled: crate::portrait_overlay_enabled,
        portrait_render_drive_enabled: crate::portrait_render_drive_enabled,
        portrait_real_pixels_enabled: crate::portrait_real_pixels_enabled,
        system_quit_repro_enabled: crate::system_quit_repro_enabled,
        game_directory_path: crate::telemetry::game_directory_path,
        renderdoc_active: crate::renderdoc_active,
        portrait_loaded_slot: crate::portrait_loaded_slot,
        portrait_loaded_slot_confirmed: crate::portrait_loaded_slot_confirmed,
        portrait_target_slot: crate::portrait_target_slot,
        portrait_tear_score: crate::portrait_tear_score,
        count_live_profile_models: crate::count_live_profile_models,
        now_loading_active: crate::now_loading_active,
        portrait_pipeline_idle_in_gameplay: crate::portrait_pipeline_idle_in_gameplay,
        save_picker_overlay_active: crate::save_picker_overlay_active,
        boot_view_epoch_ms: crate::boot_view_epoch_ms,
        configured_autoload_slot: crate::config::configured_autoload_slot,
        ensure_profile_slot_stats_cached: crate::ensure_profile_slot_stats_cached,
        profile_slot_name: crate::profile_slot_name,
        profile_slot_level: crate::profile_slot_level,
        profile_slot_attributes: crate::profile_slot_attributes,
        profile_slot_vitals: crate::profile_slot_vitals,
        profile_slot_weapon_level: crate::profile_slot_weapon_level,
        game_data_man_ptr_or_null: crate::constants::game_data_man_ptr_or_null,
        boot_view_render_frame: crate::boot_view_render_frame,
    });
    er_profile_summary_core::host::install_host(
        er_profile_summary_core::host::ProfileSummaryHost {
            append_autoload_debug: crate::telemetry::append_autoload_debug,
            game_data_man_ptr_or_null: crate::constants::game_data_man_ptr_or_null,
            direct_save_file_source_active: crate::direct_save_file_source_active,
            active_save_file_for_system_quit: crate::active_save_file_for_system_quit,
            native_fullread_slot: crate::native_fullread_slot,
            load_profile_slot_caches_from_bytes: crate::load_profile_slot_caches_from_bytes,
        },
    );
    er_save_picker_core::install_host(er_save_picker_core::SavePickerHost {
        append_autoload_debug: crate::telemetry::append_autoload_debug,
        missing_save_selection_pending: crate::missing_save_selection_pending,
        complete_missing_save_selection_from_picker:
            crate::complete_missing_save_selection_from_picker,
        save_picker_seamless_mode_after_settle: crate::save_picker_seamless_mode_after_settle,
        picker_start_dir: crate::save_picker_title_start_dir,
        remember_picker_dir: crate::config::remember_preferred_save_picker_dir,
        game_main_window: game_main_window_handle_usize,
        save_file_core_hooks_live: crate::save_file_core_hooks_live,
        windows_path_for_log: er_quit_menu_core::row_text::system_quit_windows_path_for_log,
        save_dest_commit_window_armed: crate::save_dest_commit_window_armed,
        request_game_exit: crate::load_error_close_game,
    });
    er_quit_menu_core::install_host(er_quit_menu_core::QuitMenuHost {
        append_autoload_debug: crate::telemetry::append_autoload_debug,
        append_crash_log: crate::telemetry::append_crash_log,
        game_main_window: game_main_window_handle_usize,
        os_native_picker_active: crate::os_native_picker_active,
        // The seam default answers false, which would hide Seamless `.co2` containers.
        save_picker_seamless_mode_after_settle: crate::save_picker_seamless_mode_after_settle,
        windows_path_for_log: er_quit_menu_core::row_text::system_quit_windows_path_for_log,
        system_dialog_from_action_obj: system_dialog_from_action_obj_usize,
        // Without `quit-rows` the seam defaults fill the cloned-row fields.
        #[cfg(feature = "quit-rows")]
        system_quit_save_swap_restore_profile_summary:
            crate::system_quit_save_swap_restore_profile_summary,
        system_quit_save_swap_arm_original: crate::system_quit_save_swap_arm_original,
        save_picker_start_dir: crate::save_picker_start_dir,
        #[cfg(feature = "quit-rows")]
        system_quit_ingest_picked_save: crate::system_quit_ingest_picked_save,
        save_dest_start_dir: save_dest_start_dir_for_quit_menu,
        save_dest_set_target: crate::save_dest_set_target,
        install_msgbox_builder_capture: crate::install_auto_accept_hook,
        save_redirect_native_source_dir: crate::save_redirect_native_source_dir,
        // From this DLL's redirect state: the seam default takes the newest container under any
        // account folder in `%APPDATA%\EldenRing` (it once statted a second Steam account's folder).
        system_quit_env_save_path: crate::system_quit_env_save_path,
        system_quit_env_save_dir: crate::system_quit_env_save_dir,
        // Through the crate that owns the `GameDataMan+0x78` walk.
        system_quit_profile_summary_ptr:
            er_profile_summary_core::live_records::system_quit_profile_summary_ptr,
        save_picker_stage_row_records: crate::save_picker_stage_row_records,
        reset_path_editor_caret_latch: crate::reset_path_editor_caret_latch,
        #[cfg(feature = "quit-rows")]
        build_import_applied: crate::build_url_refresh_character_portrait,
        ..er_quit_menu_core::QuitMenuHost::defaults()
    });
    // `TitleFlowHost` has no struct update, so the off-feature value is named explicitly.
    #[cfg(feature = "quit-rows")]
    let save_swap_recommit_after_title_save =
        crate::system_quit_save_swap_recommit_after_return_title_save;
    #[cfg(not(feature = "quit-rows"))]
    let save_swap_recommit_after_title_save = er_title_flow::TitleFlowHost::defaults()
        .system_quit_save_swap_recommit_after_return_title_save;
    er_title_flow::install_host(er_title_flow::TitleFlowHost {
        append_autoload_debug: crate::telemetry::append_autoload_debug,
        append_crash_log: crate::telemetry::append_crash_log,
        timeline_event: crate::telemetry::timeline_event,
        game_data_man_ptr_or_null: crate::constants::game_data_man_ptr_or_null,
        game_man_ptr_or_null: crate::constants::game_man_ptr_or_null,
        runtime_heap_allocator_ptr_or_null: crate::constants::runtime_heap_allocator_ptr_or_null,
        ingamestep_request_code_name: crate::constants::ingamestep_request_code_name,
        movemapstep_step_name: crate::constants::movemapstep_step_name,
        title_step_state_name: crate::constants::title_step_state_name,
        autoload_disabled: crate::autoload_disabled,
        cleanup_title_dialog_after_world_enabled: crate::cleanup_title_dialog_after_world_enabled,
        // Permanently-off gates; er-title-flow still declares these fields.
        experimental_direct_menu_load_enabled: || false,
        fire_tfc_continue_enabled: || false,
        force_profile_render_enabled: crate::force_profile_render_enabled,
        native_profile_capture_enabled: || false,
        product_autoload_enabled: crate::product_autoload_enabled,
        profile_select_load_flow_enabled: crate::profile_select_load_flow_enabled,
        title_accept_byte_gate_enabled: || false,
        title_proceed_gate_enabled: || false,
        pab_advance_enabled: crate::pab_advance_enabled,
        outgoing_teardown_enabled: crate::outgoing_teardown_enabled,
        outgoing_teardown_suppresses_holds: crate::outgoing_teardown_suppresses_holds,
        switch_reload_ownload_disabled: crate::switch_reload_ownload_disabled,
        title_anim_speedup_factor: crate::title_anim_speedup_factor,
        direct_save_file_source_active: crate::direct_save_file_source_active,
        missing_save_selection_pending: crate::missing_save_selection_pending,
        save_override_telemetry_only: crate::save_override_telemetry_only,
        refresh_direct_source_profile_summary: crate::refresh_direct_source_profile_summary,
        direct_source_slot_summary_real: crate::direct_source_slot_summary_real,
        boot_slot_summary_real: er_profile_summary_core::picked_refresh::boot_slot_summary_real,
        create_continue_trace_hook: crate::create_continue_trace_hook,
        install_auto_accept_hook: crate::install_auto_accept_hook,
        decode_thunk_hop: crate::decode_thunk_hop,
        scan_dialog_for_loadgame: crate::scan_dialog_for_loadgame,
        resolve_menu_system_save_load: crate::resolve_menu_system_save_load,
        fire_product_title_load_action: crate::fire_product_title_load_action,
        product_continue_action_ready: crate::product_continue_action_ready,
        product_continue_autoload_tick: crate::product_continue_autoload_tick,
        native_fullread_tick: crate::native_fullread_tick,
        resolve_active_load_slot: crate::resolve_active_load_slot,
        mark_tfc_forced_continue_handoff: crate::mark_tfc_forced_continue_handoff,
        own_stepper_enter_s2_phase: crate::own_stepper_enter_s2_phase,
        own_stepper_stage2: crate::own_stepper_stage2,
        own_load_switch_reload_fire: crate::own_load_switch_reload_fire,
        blockres_stalecap_fix_enabled: crate::blockres_stalecap_fix_enabled,
        map_mount_guard_flip_tick: crate::map_mount_guard_flip_tick,
        run_ebl_mount_census: crate::run_ebl_mount_census,
        fake_loading_screen_visible: crate::fake_loading_screen_visible,
        now_loading_active: crate::now_loading_active,
        force_profile_render_tick: crate::force_profile_render_tick,
        system_quit_save_swap_recommit_after_return_title_save: save_swap_recommit_after_title_save,
        title_update_detour: crate::title_update_detour,
        pab_node_update_detour: crate::pab_node_update_detour,
    });
    er_d3d12_compositor::set_frame_provider(boot_view_d3d12_compositor_frame);
    write_bootstrap_event(BOOTSTRAP_EVENT_DLL_MAIN_ATTACH, BOOTSTRAP_DETAIL_START);
    init_runtime_config(hmodule);

    // Lets the crash logger tag faults in our relocated code as `self+0xRVA`.
    record_self_dll_base(hmodule.0 as usize);

    // Save suppression (opt-in, er-quickload.toml `save_suppression_enabled = true`): swallow
    // native SL save enqueues and answer the status poll with success, so the System->Quit "Save
    // Game" row's one-shot bypass is the only real writer. Hooks 0xe730b0/0xe71990/0x67bc80
    // (2.7.2.0), which nothing else here hooks; the product only calls 0xe72760 as a finalizer.
    // Never load er_save_disable.dll in the same me3 profile (two MinHooks on one prologue).
    // Own thread: no hook work inside DllMain.
    if save_suppression_enabled() {
        START_SAVE_SUPPRESS.call_once(spawn_save_suppress_install);
    } else {
        append_autoload_debug(format_args!(
            "save-suppress: disabled by default config guard (set save_suppression_enabled=true to opt in); native saves are not suppressed"
        ));
        // Read-only save-lane observers, so `oracle_save_dispatch_last_decline_reason` names why
        // a save was refused in the default configuration too (e.g. `GameMan+0xb72`/`+0xb73`
        // latched after a reload, the advancer's (1.16.2 `FUN_140afa6d0`) case-7 blocker).
        START_SAVE_OBSERVERS.call_once(spawn_save_observers_only);
    }

    // The save-destination redirect diverts the native writer's container write-open, so the
    // CreateFileW detour is needed in every save mode; without a redirect dir it only observes.
    START_SAVE_FILE_OPS_CORE.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-save-file-core".to_owned())
            .spawn(install_save_file_core_hooks);
    });

    // Boot profiler (ER_QUICKLOAD_PROFILE=1 / er-quickload-profile.txt): samples engine-init threads
    // before CSTaskImp exists. Read-only (QueryThreadCycleTime/GetThreadTimes).
    if er_boot_profiler::profiler_enabled() {
        START_BOOT_PROFILER
            .call_once(|| er_boot_profiler::spawn_boot_profiler(append_autoload_debug));
    }

    // Before the later subsystems, so it observes their faults. It logs and returns
    // `EXCEPTION_CONTINUE_SEARCH`, changing no game behaviour.
    install_crash_logger();

    // An explicit save_file source (ER_QUICKLOAD_SAVE_FILE / er-quickload.toml) installs the scoped
    // save-path redirect; else the Steam user's default %APPDATA%/EldenRing/<SteamID>/ER0000.sl2 is
    // read normally; with neither, enforce_save_override_or_abort shows a popup and exits.
    let save_override_mode = enforce_save_override_or_abort();
    let missing_save_gate_pending = missing_save_selection_pending();
    match save_override_mode {
        // Trace-only detours (no redirect dir) when the save-trace gate is on.
        SaveOverrideMode::TelemetryOnly => {
            if save_trace_enabled() {
                START_SAVE_REDIRECT.call_once(|| {
                    let _ = std::thread::Builder::new()
                        .name("er-quickload-save-trace".to_owned())
                        .spawn(install_save_redirect_hooks);
                });
            }
        }
        // `Deferred`: the container is decided on the first game-task tick, so the detours (pass-
        // throughs until a redirect is armed) must already be live.
        SaveOverrideMode::Redirect | SaveOverrideMode::Deferred => {
            START_SAVE_REDIRECT.call_once(|| {
                let _ = std::thread::Builder::new()
                    .name("er-quickload-save-redirect".to_owned())
                    .spawn(install_save_redirect_hooks);
            });
        }
        SaveOverrideMode::DefaultUserSave => {
            if save_trace_enabled() {
                START_SAVE_REDIRECT.call_once(|| {
                    let _ = std::thread::Builder::new()
                        .name("er-quickload-save-trace".to_owned())
                        .spawn(install_save_redirect_hooks);
                });
            }
        }
    }
    if missing_save_gate_pending {
        // The missing-save picker rides the native no-save title: the SetState detour denies the
        // world-entry states (4/5) while the pick is pending, and the show-progress hook lets the
        // save-data job finish. Installed early so the first title states are covered.
        if let Ok(base) = game_module_base() {
            unsafe { install_title_setstate_trace_hook(base) };
        }
        std::thread::Builder::new()
            .name("er-quickload-missing-save-progress-gate".to_owned())
            .spawn(install_show_progress_shortcircuit_hook)
            .ok();
    }

    let initial_state = EffectsState::default();
    arm_product_autoload_from_request(&initial_state.autoload);
    let state = Arc::new(Mutex::new(initial_state));
    // Lets a non-game-task thread (the boot picker's cancel path) flush telemetry before exiting.
    publish_effects_state(&state);

    // The BeginLogo branch flip must land before the title state machine runs state 2.
    if splash_skip_enabled() {
        START_SPLASH_SKIP.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-splash-skip".to_owned())
                .spawn(apply_splash_skip);
        });
    }

    // GameMan::IsOnlineMode -> always offline: no online login attempt and no "Unable to start in
    // online mode" modal on the way to the title.
    if online_disable_enabled() {
        START_ONLINE_DISABLE.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-online-disable".to_owned())
                .spawn(apply_online_disable);
        });
    }

    // Read-only Wwise PostEvent ID log for the startup/title-logo audio.
    START_SOUND_POST_EVENT_OBSERVER.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-sound-post-event".to_owned())
            .spawn(install_sound_post_event_observer_hook);
    });

    install_title_visual_startup_hooks();
    install_profile_and_system_quit_hooks();
    install_boot_diagnostics_and_trace_hooks();
    write_bootstrap_event(BOOTSTRAP_EVENT_GAME_TASK_REQUESTED, BOOTSTRAP_DETAIL_START);
    START_GAME_TASK.call_once({
        let state = Arc::clone(&state);
        move || spawn_game_task(state)
    });

    write_bootstrap_event(
        BOOTSTRAP_EVENT_OVERLAY_SKIPPED_AUTOLOAD,
        BOOTSTRAP_DETAIL_DONE,
    );
    DLL_MAIN_SUCCESS
}

/// Wire the er-save-suppress sinks and install the suppression hooks off the loader lock. The
/// publish sink is a no-op: the telemetry writer already exports the `oracle_save_*` counters.
fn spawn_save_suppress_install() {
    let _ = std::thread::Builder::new()
        .name("er-quickload-save-suppress".to_owned())
        .spawn(|| {
            er_save_suppress::set_log_sink(crate::telemetry::append_autoload_debug);
            er_save_suppress::set_publish_sink(|| {});
            // MinHook and the prologue verification need the image mapped.
            let mut attempts = 0_u64;
            loop {
                match er_game_base::mem::game_module_base() {
                    Ok(_) => break,
                    Err(err) => {
                        if attempts == 0 || attempts.is_multiple_of(SAVE_SUPPRESS_WAIT_LOG_INTERVAL)
                        {
                            crate::telemetry::append_autoload_debug(format_args!(
                                "save-suppress: waiting for game module base: {err}"
                            ));
                        }
                        attempts = attempts.saturating_add(1);
                        // User-space backoff: a bare yield per attempt can starve the wineserver.
                        er_game_base::wait::back_off(attempts);
                    }
                }
            }
            // `false` = never disarm.
            let installed = er_save_suppress::install(false);
            crate::telemetry::append_autoload_debug(format_args!(
                "save-suppress: install done hooks={installed}/{} armed={} -- all native \
                 saves suppressed; the Save Game row's one-shot bypass is the only real writer",
                er_save_suppress::SUPPRESSOR_HOOKS,
                er_save_suppress::is_armed()
            ));
        });
}

/// Bind only the read-only save-lane observers, without arming suppression (same module-base
/// wait as [`spawn_save_suppress_install`]). Native saves are untouched; a refused save says why.
fn spawn_save_observers_only() {
    let _ = std::thread::Builder::new()
        .name("er-quickload-save-observers".to_owned())
        .spawn(|| {
            er_save_suppress::set_log_sink(crate::telemetry::append_autoload_debug);
            // The caller RVA of whoever abandoned a save (else "caller unknown").
            er_save_suppress::set_caller_rva_sink(crate::crashlog::trace_first_game_caller_rva);
            // The log's own epoch, so `oracle_save_dispatch_first_latched_ms` aligns with log lines.
            er_save_suppress::set_clock_sink(save_suppress_elapsed_ms);
            let mut attempts = 0_u64;
            loop {
                match er_game_base::mem::game_module_base() {
                    Ok(_) => break,
                    Err(err) => {
                        if attempts == 0 || attempts.is_multiple_of(SAVE_SUPPRESS_WAIT_LOG_INTERVAL)
                        {
                            crate::telemetry::append_autoload_debug(format_args!(
                                "save-observers: waiting for game module base: {err}"
                            ));
                        }
                        attempts = attempts.saturating_add(1);
                        er_game_base::wait::back_off(attempts);
                    }
                }
            }
            let bound = er_save_suppress::install_observers_only();
            crate::telemetry::append_autoload_debug(format_args!(
                "save-observers: bound {bound}/4 save-lane attribution observers with suppression \
                 DISARMED -- native saves are untouched; oracle_save_dispatch_last_decline_reason \
                 now names a refusal instead of reading 'unsampled'"
            ));
        });
}

/// Throttle for the (in practice never-taken) module-base wait log in
/// `spawn_save_suppress_install`.
const SAVE_SUPPRESS_WAIT_LOG_INTERVAL: u64 = 4096;

/// `er_save_suppress`'s clock sink: the process-log epoch as `u64`, clamped one below
/// [`er_save_suppress::ELAPSED_MS_UNAVAILABLE`] so it never impersonates the "no clock" sentinel.
fn save_suppress_elapsed_ms() -> u64 {
    u64::try_from(crate::telemetry::process_log_elapsed_ms())
        .unwrap_or(er_save_suppress::ELAPSED_MS_UNAVAILABLE)
        .min(er_save_suppress::ELAPSED_MS_UNAVAILABLE - 1)
}

/// The game's task manager, or `None` if it never turns up. Bounded: an unbounded `yield_now` loop
/// here starved the wineserver on 1.17 (2026-08-29: the game got 104 CPU ticks in three minutes).
pub(crate) fn wait_for_task_instance() -> Option<&'static CSTaskImp> {
    let mut wait_attempts = 0_u64;
    er_game_base::wait::poll_until(|| match unsafe { CSTaskImp::instance() } {
        Ok(instance) => Some(instance),
        Err(InstanceError::NotFound(_)) | Err(InstanceError::Null(_)) => {
            wait_attempts = wait_attempts.saturating_add(1);
            if wait_attempts == 1 || wait_attempts.is_multiple_of(TASK_INSTANCE_WAIT_LOG_INTERVAL) {
                let detail = format!("attempts={wait_attempts}");
                write_bootstrap_event(BOOTSTRAP_EVENT_GAME_TASK_WAITING_INSTANCE, &detail);
            }
            None
        }
    })
}
