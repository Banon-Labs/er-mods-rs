//! Who needs the product's `CS::MenuWindowJob::Run` detour, asked one consumer at a time.
//!
//! `pab_node_update_detour` is the product's only handler on `PAB_NODE_UPDATE_RVA` (0x7ae4f0), the
//! same address as `MENU_WINDOW_JOB_RUN_RVA` (`CS::MenuWindowJob::Run`, the menu pump running one
//! window). Several consumers ride it:
//!
//! * the boot autoload's press-any-button advance, `pab_advance_try`;
//! * the cloned System>Quit rows' post-run work, `system_quit_menu_window_run_post`, the only writer
//!   of the ProfileSelect window latch;
//! * the Save Game row's destination browser, `save_flow_menu_pump`, and the Load Build from URL
//!   row's link field, `build_url_editor_menu_pump`: their presses only stage requests, because
//!   submitting a `MenuJob` is legal only inside a menu-pump pass.
//!
//! Gated on the autoload alone, a rows-only build installed no detour and the Save Game request was
//! never consumed (run `br-20260913-154820-c63f`). The body self-gates per consumer
//! (`pab_advance_try` returns at once unless `pab_advance_enabled()`), so installing it for the
//! rows advances nothing.

/// Whether this build installs the product's own `MenuWindowJob::Run` detour.
///
/// One term per consumer: `boot_autoload` (press-any-button advance) and `quit_rows` (the rows'
/// post-run work and the Save Game browser). A `save-game-row` build without the cloned rows is not
/// a term: its pump is `er_quit_menu_core::menu_pump`'s own detour (`layout_global_hooks`), and a
/// second owner on the address would lose the `MH_CreateHook` race rather than chain.
pub const fn menu_window_run_detour_required(boot_autoload: bool, quit_rows: bool) -> bool {
    boot_autoload || quit_rows
}

#[cfg(test)]
mod tests {
    use super::menu_window_run_detour_required;

    #[test]
    fn the_boot_autoload_keeps_its_detour_in_a_build_with_no_cloned_rows() {
        assert!(menu_window_run_detour_required(true, false));
    }

    #[test]
    fn the_cloned_rows_get_a_pump_without_asking_the_boot_autoload() {
        assert!(menu_window_run_detour_required(false, true));
    }

    #[test]
    fn the_default_build_is_unchanged() {
        assert!(menu_window_run_detour_required(true, true));
    }

    #[test]
    fn a_build_with_neither_consumer_installs_nothing() {
        assert!(!menu_window_run_detour_required(false, false));
    }
}
