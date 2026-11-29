//! Attach-time installation for profile, System->Quit, and diagnostic hooks.

use super::*;

pub(crate) fn install_profile_and_system_quit_hooks() {
    // Keep the loaded character's portrait renderer alive past the Continue teardown so it can be
    // rendered post-Continue. Self-gates on product_autoload; spares only a renderer with a model.
    START_PROFILE_RENDERER_TEARDOWN_SPARE.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-portrait-spare".to_owned())
            .spawn(install_profile_renderer_teardown_spare_hook);
    });

    // Before the per-slot thumbnail builder runs: log a degraded 10-slot table, rebuild an empty one
    // with the engine's own setup (only the TitleTopDialog ctor calls it, so in-world ProfileSelect
    // reopens crashed on the empty table), and skip the builder if a slot would null-deref at
    // [entry+0x754].
    START_PROFILE_SELECT_TABLE_DIAG.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-profileselect-table-diag".to_owned())
            .spawn(install_profile_select_table_diag_hook);
    });

    // System -> Quit Game buttons: always-on multi-slot layout patch plus cloned rows for native
    // 05_010_ProfileSelect and opening the env-provided save folder. Slot activation from that
    // injected in-world route is separately guarded by the System-Quit load flow.
    START_SYSTEM_QUIT_DUPLICATE_BUTTON_HOOK.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-system-quit-load".to_owned())
            .spawn(install_system_quit_duplicate_button_hook);
    });

    // Continue confirm guard (0x140b0fd50): during a switch, feed-deserialize the picked slot once
    // before the confirm streams, so the reload loads the picked character rather than re-streaming
    // the old state. Also carries the continue-trace logging; passthrough outside a switch.
    #[cfg(feature = "quit-rows")]
    START_SYSTEM_QUIT_CONTINUE_CONFIRM_HOOK.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-system-quit-continue-confirm".to_owned())
            .spawn(install_system_quit_continue_confirm_hook);
    });

    // Read-only teardown-requester trace: EzChildStepBase::RequestFinish. Identifies who requests
    // the in-world MoveMapStep child's finish -- the post-switch reload bounce is a stale finish
    // request hitting the freshly-created map session.
    #[cfg(feature = "quit-rows")]
    START_SYSTEM_QUIT_CHILD_FINISH_TRACE_HOOK.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-system-quit-child-finish-trace".to_owned())
            .spawn(install_system_quit_child_finish_trace_hook);
    });
}

pub(crate) fn install_boot_diagnostics_and_trace_hooks() {
    // SceneObjProxy ctor hook (0x14074ba00), early enough to precede the title dialog build: latches
    // rdx (the host MenuWindow*) for the live-dialog Load-Game path.
    if product_autoload_enabled() {
        START_MENU_WINDOW_LATCH.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-menu-window-latch".to_owned())
                .spawn(install_menu_window_latch_hook);
        });
    }

    // Policy-window oracle on the TosTitle constructor: a hit means the Privacy/ToS surface was built.
    // Detection only.
    if product_autoload_enabled() {
        START_POLICY_TOS_TITLE_HOOK.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-policy-oracle".to_owned())
                .spawn(install_policy_tos_title_hook);
        });
        START_SERVER_STATUS_HOOK.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-server-status-oracle".to_owned())
                .spawn(install_server_status_hook);
        });
    }

    if safe_input_path().exists() {
        START_SAFE_INPUT_HOOKS.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-safe-input-hooks".to_owned())
                .spawn(install_safe_input_hooks);
        });
    }
    // Observe-only user32 window-reconfiguration timeline, from attach so CreateWindowExW is covered:
    // the mid-boot fullscreen transition blacks the surface for a few frames under XWayland.
    START_WINDOW_RECONFIG_OBSERVER.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-winreconfig-observer".to_owned())
            .spawn(install_window_reconfig_observer_hooks);
    });
    if trace_continue_enabled() {
        write_bootstrap_event(
            BOOTSTRAP_EVENT_CONTINUE_TRACE_REQUESTED,
            BOOTSTRAP_DETAIL_START,
        );
        START_CONTINUE_TRACE.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-continue-trace".to_owned())
                .spawn(install_continue_trace_hooks);
        });
    }
}
