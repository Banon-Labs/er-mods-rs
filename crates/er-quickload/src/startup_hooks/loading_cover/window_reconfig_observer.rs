//! Observe-only user32 window-reconfiguration hooks: product facade.
//!
//! The hooks live in `er_loading_portrait_core::window_reconfig_observer`. This is the entry point
//! `lifecycle/hook_installers.rs` spawns, wrapped so the loading-cover seam (through which that
//! module reaches `trace_first_game_caller_rva`, `safe_input_proc`, `own_window` and
//! `create_absolute_hook`) is installed first.

use super::ensure_loading_cover_host;

/// Install all observe-only user32 window-reconfiguration hooks. Runs from its own attach thread
/// (same early-attach pattern as the safe-input hooks) so CreateWindowExW is covered before the
/// game builds its startup window.
pub(crate) fn install_window_reconfig_observer_hooks() {
    ensure_loading_cover_host();
    er_loading_portrait_core::window_reconfig_observer::install_window_reconfig_observer_hooks()
}
