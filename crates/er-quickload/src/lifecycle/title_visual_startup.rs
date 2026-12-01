//! Attach-time installation for title, portrait, and loading-surface hooks.

use super::*;
use er_quit_menu_core::install_picker_dim_overlay;

pub(crate) fn install_title_visual_startup_hooks() {
    // Stats-panel chrome (see `profile_select_chrome_gate`): arm the 05_010 GFX runtime edit and
    // install the row-populate and named-child binder hooks, so attributes render in MenuFont_01 in
    // their own row field. Independent of the title-cover conditions below.
    if stats_panel_enabled() {
        START_PROFILE_STATS_TEXT.call_once(|| {
            PROFILE_05_010_RUNTIME_EDIT_ARMED.store(1, Ordering::SeqCst);
            // Synchronously, before the first 05_010/System summary populate: a row built before a
            // helper thread runs caches the shortened `pgd+0x8e8` display name.
            install_profile_row_populate_hook();
            let _ = std::thread::Builder::new()
                .name("er-quickload-profile-stats-text".to_owned())
                .spawn(|| {
                    install_profile_row_populate_hook();
                    install_title_scene_obj_proxy_named_child_bind_hook();
                    // This observer serves the edited movie `PROFILE_05_010_RUNTIME_EDIT_ARMED` asks
                    // for; installed here too because the title-cover path below is off without the
                    // boot autoload (br-20260913-154820-c63f). Idempotent.
                    install_title_menu_resource_acquire_observer_hook();
                });
        });
    }
    // Title cover: hook BeginTitle `05_000_Title` before STEP_BeginTitle builds the title Scaleform.
    // Keeps the native MenuWindowJob and hides only its draw bit (not STEP_Wait or CSMenuMan+0x21).
    if title_native_menu_visual_suppression_enabled() {
        START_TITLE_NATIVE_MENU_VISUAL_SUPPRESS.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-cover-part-a".to_owned())
                .spawn(install_title_native_menu_visual_suppression_hook);
        });
        START_TITLE_NATIVE_MENU_VISUAL_RENDER_SUPPRESS.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-cover-render".to_owned())
                .spawn(install_title_native_menu_visual_render_suppression_hook);
        });
        START_TITLE_LOGO_FORCE_HIDDEN.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-logo-force-hidden".to_owned())
                .spawn(install_title_logo_force_hidden_hooks);
        });
        START_TITLE_LOGO_START_LOGIN_HIDE.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-logo-start-login-hide".to_owned())
                .spawn(install_title_logo_start_login_hide_hook);
        });
        START_TITLE_PAB_INFORMATION_COVER.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-pab-cover".to_owned())
                .spawn(install_title_pab_information_visual_hook);
        });
        START_TITLE_GFX_VALUE_SET_VISIBLE.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-gfx-visible".to_owned())
                .spawn(install_title_gfx_value_set_visible_hook);
        });
        START_TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-child-bind".to_owned())
                .spawn(install_title_scene_obj_proxy_named_child_bind_hook);
        });
        START_TITLE_SCALEFORM_BIND_OBSERVER.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-bind-observer".to_owned())
                .spawn(install_title_scaleform_bind_observer_hook);
        });
        START_TITLE_MENU_RESOURCE_ACQUIRE_OBSERVER.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-title-resource-observer".to_owned())
                .spawn(install_title_menu_resource_acquire_observer_hook);
        });
        // No independent cover MenuWindowJob: pumping a separate 01_900_Black job kept job+0x130 live
        // and stalled the title flow (product-continue-direct-20260628-121039).
        START_TITLE_FLOW_CONTEXT_RECORD_REGULATION.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-tfc-record-fix".to_owned())
                .spawn(install_title_flow_context_record_regulation_fix_hook);
        });
    }

    // Suppress the native loading tips (the overlay shows stats text). At attach, before the
    // KnowledgeLoadingScreen ctor's one-shot initial tip (~15s).
    if portrait_overlay_enabled() {
        START_TIP_SUPPRESSION.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-tip-suppress".to_owned())
                .spawn(install_tip_suppression_hook);
        });
    }
    // Always-on Scaleform descriptor-ring crash guard (native Windows, 1.16.2 0xec95d1): a mid hook
    // on the advance's page-roll branch, a passthrough unless the null occurs.
    START_SCALEFORM_GUARD.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("er-quickload-scaleform-guard".to_owned())
            .spawn(install_scaleform_descriptor_guard);
    });
    // D3D12 present overlay (`present_overlay`); also for telemetry-only cadence measurement, where
    // the composite itself stays off.
    if portrait_overlay_enabled() || save_override_telemetry_only() || crate::measure_no_composite()
    {
        START_PRESENT_OVERLAY.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("er-quickload-present-overlay".to_owned())
                .spawn(install_present_overlay_hook);
        });
    }
    // Native Windows: a separate topmost window with its own D3D12 device/swapchain covers boot and
    // loading screens (compositing on the game's device crashes the strict driver). Idempotent.
    if is_native_windows() {
        install_native_overlay();
    }
    // OS-picker dim cover, created now: once the dialog opens it blocks the menu thread. Self-gated
    // to `os_native_save_picker = true`.
    install_picker_dim_overlay();
}
