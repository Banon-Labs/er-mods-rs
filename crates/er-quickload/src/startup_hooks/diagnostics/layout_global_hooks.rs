use super::*;

/// Install the System -> Quit Game duplicate-button proof hook once. The detour is a pass-through
/// for every `AddCancelButton` call except the first Quit Game tab row, where it invokes the
/// original trampoline again with native args for Load Profile and Open Save Folder rows.
pub(crate) fn install_system_quit_duplicate_button_hook() {
    // The Quit tab's GFx component index is not patched: switching the native one-slot GameEnd
    // component to the multi-slot controls component strips the character portrait/playtime/level
    // and poisons the shared OptionSetting GFx list as soon as the Quit tab is visited.
    append_autoload_debug(format_args!(
        "system-quit-dup: component-index patch disabled; preserving native Quit Game GFx component"
    ));
    install_scaleform_handler_lifecycle_guard();
    // The ~MenuWindowJob finalize runs its owningMenuWindow block on a doomed title window during
    // return-to-title (crashes rva 0x7aedb7 and 0x7aee58); the guard nulls it for a freed/reused
    // window.
    install_menu_window_job_dtor_guard();
    // The dtor guard covers only the finalize's 0x7ada50 caller; the switch crash arrives via
    // MenuWindowJob::Run.
    install_menu_window_job_finalize_guard();
    // The world teardown on quit unloads the MenuOffscrRendParam table and the rebuilt title's model
    // renderer DLPanics on it; this exits cleanly with ExitProcess(0) instead.
    install_quit_to_desktop_clean_kill_hook();
    // Telemetry only: dropping command lists on overflow corrupts the render, so this only names
    // the producers whose submissions grow per switch toward the 0x1aee465 overflow.
    install_gx_cmd_queue_telemetry();
    // MENU_WINDOW_JOB_RUN_RVA (0x7ae4f0) is also PAB_NODE_UPDATE_RVA and MinHook binds one detour
    // per address, so `pab_node_update_detour` is its sole owner and calls
    // `system_quit_menu_window_run_post` itself.
    #[cfg(feature = "quit-rows")]
    install_system_quit_window_list_push_hook();
    // Compiled out unless this build replaces the row; inside, a runtime predicate still leaves the
    // text alone for a build that never arms the row.
    #[cfg(feature = "save-game-row")]
    install_system_quit_save_game_text_hook();
    install_system_quit_save_game_confirm_hook();
    // The user's Yes/No on a Save Game confirm is read from the game's own `MenuJobResult` at
    // `CS::MenuJob::EmitResult`, not guessed from dialog fields.
    install_menu_job_emit_result_hook();
    // These carry a cloned row's press into the switch.
    #[cfg(feature = "quit-rows")]
    install_system_quit_profile_load_activate_hook();
    #[cfg(feature = "quit-rows")]
    install_system_quit_profile_load_confirmed_hook();
    #[cfg(feature = "quit-rows")]
    install_system_quit_profile_load_job_run_hook();
    // The picker's host-only steps (save-swap ledger, save flow, live-layout editor). They re-stage
    // browse rows at the native ProfileSelect list builder's entry, so an in-world save that rewrote
    // the active slot's record (MarkProfileIndexAsUsed + 0x140262280, 1.16.2 FUN_140262270) cannot
    // leak a character-name row into the browse list. Not gated on `save-picker`: the
    // `05_010_ProfileSelect` list is built through this hook in every composition, and without it
    // the title's character list came up empty (2026-09-13).
    super::super::save_picker::save_picker_menu::install_product_save_picker_hooks();
    install_save_picker_list_builder_hook();
    // Save Game is a vanilla row, not a cloned one, so without `quit-rows` its flow is still
    // registered here; unregistered, the renamed row forwarded to the vanilla save-and-return-to-
    // title (run br-20260912-185308-639d). `RowSet::NONE` clones nothing; it registers the action
    // table and puts this module's row handlers on the `er-hook` union.
    #[cfg(all(feature = "save-game-row", not(feature = "quit-rows")))]
    {
        let armed = unsafe {
            er_quit_menu_core::row_cloner::arm(
                er_quit_menu_core::row_cloner::RowSet::NONE,
                er_quit_menu_core::row_cloner::QuitRowActions {
                    save_game_start_flow: Some(crate::system_quit_save_game_start_flow),
                    save_game_request_save_only: Some(
                        crate::system_quit_save_game_request_save_only,
                    ),
                    ..Default::default()
                },
            )
        };
        if let Err(error) = armed {
            append_autoload_debug(format_args!(
                "system-quit-save: arming the vanilla Save Game row failed: {error:?} -- the row keeps the game's own text and action"
            ));
        }
        // The destination browser needs a pump: `system_quit_menu_window_run_post`, the only other
        // writer of the ProfileSelect window latch, is in `quit-rows`, and without one the flow
        // never leaves `SAVE_FLOW_STAGE_DEST_BROWSE` (run br-20260913-050924-8131). The core pump's
        // `note_picker_window_closed` ends the browse.
        er_quit_menu_core::menu_pump::set_save_game_row_armed(true);
        if !unsafe { er_quit_menu_core::menu_pump::install_quit_menu_window_run_hook() } {
            append_autoload_debug(format_args!(
                "system-quit-save: no MenuWindowJob::Run pump -- the Save Game row's destination browser will open and never close the flow"
            ));
        }
    }
    // Everything below clones rows onto the Quit tab.
    #[cfg(feature = "quit-rows")]
    {
        if SYSTEM_QUIT_DUPLICATE_INSTALLED.load(Ordering::SeqCst)
            != SYSTEM_QUIT_DUPLICATE_NOT_INSTALLED
        {
            return;
        }
        // The same arm call as the standalone `er-quit-menu` shell; every detour goes through the
        // `er-hook` union (`AddCancelButton` takes five arguments: `er_hook::UnionFn5`). The product
        // arms every row and supplies the flows; a shell arms `RowSet::BUILD_ROWS_ONLY`.
        let armed = unsafe {
            er_quit_menu_core::row_cloner::arm(
                er_quit_menu_core::row_cloner::RowSet::ALL,
                er_quit_menu_core::row_cloner::QuitRowActions {
                    open_profile_load_dialog: Some(system_quit_open_profile_load_dialog),
                    open_save_picker_menu: Some(open_save_picker_menu_for_row),
                    save_game_start_flow: Some(crate::system_quit_save_game_start_flow),
                    // `arm` drops this clone when the native takeover is supplied.
                    save_game_as_start_flow: Some(crate::system_quit_save_game_start_flow),
                    save_game_request_save_only: Some(
                        crate::system_quit_save_game_request_save_only,
                    ),
                    // The core reset clears the row table, the link field and the export latch.
                    row_table_reset: None,
                    note_drive_strip_click_event: Some(save_picker_note_drive_strip_click_event),
                },
            )
        };
        match armed {
            Ok(()) => SYSTEM_QUIT_DUPLICATE_INSTALLED
                .store(SYSTEM_QUIT_DUPLICATE_INSTALLED_YES, Ordering::SeqCst),
            // The flag is only raised on success, so a failure leaves it at
            // `SYSTEM_QUIT_DUPLICATE_NOT_INSTALLED` and a later call retries.
            Err(error) => append_autoload_debug(format_args!(
                "system-quit-dup: arming the Quit rows failed: {error:?} -- no rows will be cloned"
            )),
        }
    }
}

#[cfg(feature = "quit-rows")]
/// The row router's save-picker arm, adapted to the action table's shape.
///
/// # Safety
///
/// Menu thread, with the row's action object.
unsafe fn open_save_picker_menu_for_row(action_obj: usize) -> bool {
    matches!(
        unsafe { system_quit_open_save_picker_menu(action_obj) },
        er_save_picker_core::PickerOpenOutcome::Opened
    )
}

/// Install the MenuWindow-latch hook once (MinHook on the SceneObjProxy ctor 0x14074ba00). Must run
/// at process attach, before the title builds, so the ctor's rdx (the host MenuWindow*) is latched.
/// Idempotent; latch + passthrough.
pub(crate) fn install_menu_window_latch_hook() {
    if MENU_WINDOW_LATCH_INSTALLED.load(Ordering::SeqCst) != MENU_WINDOW_LATCH_NOT_INSTALLED {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "menuwindow-latch: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(ctor_addr) = game_rva_for_hook(SCENE_OBJ_PROXY_CTOR_RVA) else {
        append_autoload_debug(format_args!(
            "menuwindow-latch: failed to resolve SceneObjProxy ctor rva"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            ctor_addr as *mut c_void,
            scene_obj_proxy_ctor_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            SCENE_OBJ_PROXY_CTOR_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "menuwindow-latch: queue_enable ctor failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    MENU_WINDOW_LATCH_INSTALLED
                        .store(MENU_WINDOW_LATCH_INSTALLED_YES, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "menuwindow-latch: hooked SceneObjProxy ctor 0x{ctor_addr:x} (latch rdx=MenuWindow*)"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "menuwindow-latch: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "menuwindow-latch: MhHook::new ctor failed: {status:?}"
        )),
    }
}

/// Clean static splash-skip patch (flip je->jg in STEP_BeginLogo) so the game's
/// own flow advances past the logo via SetState instead of playing it. Validates
/// the expected opcode first (aborts if the binary differs), and restores page
/// protection after. Spawned early at DLL attach so it lands before state 2 runs.
pub(crate) fn apply_splash_skip() {
    let Some(address) = er_title_flow::splash_skip_je_address() else {
        append_autoload_debug(format_args!(
            "splash-skip: STEP_BeginLogo is refused on this build (not 2.7.2.0) -- not patching"
        ));
        return;
    };
    let target = address as *mut u8;
    let existing = unsafe { *target };
    if existing != SPLASH_SKIP_EXPECTED_JE {
        append_autoload_debug(format_args!(
            "splash-skip: ABORT -- byte at 0x{address:x} is 0x{existing:x}, expected 0x{SPLASH_SKIP_EXPECTED_JE:x}"
        ));
        return;
    }
    let mut old_protect = PAGE_PROTECT_UNSET;
    let protect_ok = unsafe {
        VirtualProtect(
            target as *mut c_void,
            SPLASH_PATCH_LEN,
            PAGE_EXECUTE_READWRITE,
            &mut old_protect,
        )
    };
    if protect_ok == HOOK_FALSE_RETURN as i32 {
        append_autoload_debug(format_args!("splash-skip: VirtualProtect failed"));
        return;
    }
    unsafe { *target = SPLASH_SKIP_REPLACEMENT_JG };
    let mut restored = PAGE_PROTECT_UNSET;
    unsafe {
        VirtualProtect(
            target as *mut c_void,
            SPLASH_PATCH_LEN,
            old_protect,
            &mut restored,
        )
    };
    append_autoload_debug(format_args!(
        "splash-skip: patched 0x{address:x} 0x{SPLASH_SKIP_EXPECTED_JE:x}->0x{SPLASH_SKIP_REPLACEMENT_JG:x}"
    ));
}

pub(crate) type SoundPostEventCoreFn =
    unsafe extern "system" fn(u32, u64, u32, usize, usize, *const c_void, u32) -> u32;

pub(crate) unsafe extern "system" fn sound_post_event_core_hook(
    event_id: u32,
    game_object: u64,
    flags: u32,
    callback: usize,
    cookie: usize,
    external_sources: *const c_void,
    event_type: u32,
) -> u32 {
    let in_world_seen = IN_WORLD_REACHED.load(Ordering::SeqCst) == IN_WORLD_REACHED_YES;
    let quickload_phase = SYSTEM_QUIT_QUICKLOAD_PHASE.load(Ordering::SeqCst);
    let quickload_active = quickload_phase != SYSTEM_QUIT_QUICKLOAD_PHASE_IDLE;
    let player_present = if in_world_seen {
        unsafe { PlayerIns::local_player_mut() }.is_ok()
    } else {
        false
    };
    let muted = crate::autoload_cover_gates::pre_world_audio_mute_required(
        crate::product_autoload_enabled(),
        quickload_active,
        in_world_seen,
    );
    let ret = if muted {
        0
    } else {
        let orig = SOUND_POST_EVENT_CORE_ORIG.load(Ordering::SeqCst);
        let call: SoundPostEventCoreFn = unsafe { std::mem::transmute(orig) };
        SOUND_POST_EVENT_FORWARDED_HITS.fetch_add(1, Ordering::SeqCst);
        unsafe {
            call(
                event_id,
                game_object,
                flags,
                callback,
                cookie,
                external_sources,
                event_type,
            )
        }
    };
    let hit = SOUND_POST_EVENT_HITS.fetch_add(1, Ordering::SeqCst) + 1;
    SOUND_POST_EVENT_FIRST_ID
        .compare_exchange(0, event_id as usize, Ordering::SeqCst, Ordering::SeqCst)
        .ok();
    SOUND_POST_EVENT_LAST_ID.store(event_id as usize, Ordering::SeqCst);
    if muted {
        SOUND_POST_EVENT_MUTED_HITS.fetch_add(1, Ordering::SeqCst);
        SOUND_POST_EVENT_FIRST_MUTED_ID
            .compare_exchange(0, event_id as usize, Ordering::SeqCst, Ordering::SeqCst)
            .ok();
        SOUND_POST_EVENT_LAST_MUTED_ID.store(event_id as usize, Ordering::SeqCst);
    }
    SOUND_POST_EVENT_LAST_PLAYING_ID.store(ret as usize, Ordering::SeqCst);
    SOUND_POST_EVENT_LAST_GAME_OBJECT.store(game_object as usize, Ordering::SeqCst);
    SOUND_POST_EVENT_LAST_FLAGS.store(flags as usize, Ordering::SeqCst);
    let caller_rva = trace_first_game_caller_rva();
    SOUND_POST_EVENT_LAST_CALLER_RVA.store(caller_rva, Ordering::SeqCst);
    if hit <= 64 || hit.is_power_of_two() {
        append_autoload_debug(format_args!(
            "sound-post-event: hit={hit} muted={muted} event_id={event_id} playing_id={ret} game_obj=0x{game_object:x} flags=0x{flags:x} event_type={event_type} in_world_seen={in_world_seen} player_present={player_present} quickload_phase={quickload_phase} caller_rva=0x{caller_rva:x}"
        ));
    }
    ret
}

pub(crate) fn install_sound_post_event_observer_hook() {
    if SOUND_POST_EVENT_CORE_INSTALLED.load(Ordering::SeqCst) != 0 {
        return;
    }
    match unsafe { MH_Initialize() } {
        MH_STATUS::MH_OK | MH_STATUS::MH_ERROR_ALREADY_INITIALIZED => {}
        status => {
            append_autoload_debug(format_args!(
                "sound-post-event: MH_Initialize failed: {status:?}"
            ));
            return;
        }
    }
    let Ok(addr) = game_rva_for_hook(SOUND_POST_EVENT_CORE_RVA as u32) else {
        append_autoload_debug(format_args!(
            "sound-post-event: failed to resolve rva 0x{SOUND_POST_EVENT_CORE_RVA:x}"
        ));
        return;
    };
    match unsafe {
        MhHook::new(
            addr as *mut c_void,
            sound_post_event_core_hook as *mut c_void,
        )
    } {
        Ok(hook) => {
            SOUND_POST_EVENT_CORE_ORIG.store(hook.trampoline() as usize, Ordering::SeqCst);
            if let Err(status) = unsafe { hook.queue_enable() } {
                append_autoload_debug(format_args!(
                    "sound-post-event: queue_enable failed: {status:?}"
                ));
                return;
            }
            match unsafe { MH_ApplyQueued() } {
                MH_STATUS::MH_OK => {
                    crate::mh::leak_installed_hook(hook);
                    SOUND_POST_EVENT_CORE_INSTALLED.store(1, Ordering::SeqCst);
                    append_autoload_debug(format_args!(
                        "sound-post-event: hooked AK::SoundEngine::PostEvent core 0x{addr:x}; pre-world startup/title-logo Wwise events will be muted and counted"
                    ));
                }
                status => append_autoload_debug(format_args!(
                    "sound-post-event: MH_ApplyQueued failed: {status:?}"
                )),
            }
        }
        Err(status) => append_autoload_debug(format_args!(
            "sound-post-event: MhHook::new failed at 0x{addr:x}: {status:?}"
        )),
    }
}
