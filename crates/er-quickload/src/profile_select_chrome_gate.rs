//! Who needs the `05_010_ProfileSelect` chrome, as a pure decision (host-testable, outside the
//! `#[cfg(windows)]` half of the crate).
//!
//! The chrome is two things armed together in `lifecycle::title_visual_startup`, under one
//! `START_PROFILE_STATS_TEXT` block:
//!
//! * `PROFILE_05_010_RUNTIME_EDIT_ARMED`, the only thing
//!   `profile_table_gfx_files::profile_05_010_swap_to_edited` checks before serving the edited movie
//!   at Scaleform file-open (face box removed, `ErStats` attribute field added);
//! * `install_profile_row_populate_hook`, which fills that field per slot.
//!
//! The System>Quit Load Character and Save Game rows open the same movie the title's `LOAD GAME`
//! does, so a build with the rows and no boot autoload needs it too (asking only the autoload
//! served those rows the vanilla movie, 2026-09-11, build `b9fe6da3`).

/// Whether this run serves the edited `05_010_ProfileSelect` movie and pushes row attributes into
/// it.
///
/// Either consumer suffices. `telemetry_only` (no character loaded, nothing to render) refuses over
/// both.
#[must_use]
pub fn profile_select_chrome_required(
    boot_autoload: bool,
    quit_rows: bool,
    telemetry_only: bool,
) -> bool {
    !telemetry_only && (boot_autoload || quit_rows)
}

#[cfg(test)]
mod profile_select_chrome_gate_tests {
    use super::profile_select_chrome_required;

    #[test]
    fn the_quit_rows_keep_the_chrome_when_the_boot_autoload_is_compiled_out() {
        assert!(profile_select_chrome_required(false, true, false));
    }

    #[test]
    fn the_boot_autoload_arms_it_without_the_quit_rows() {
        assert!(profile_select_chrome_required(true, false, false));
    }

    /// Both consumers is still one arm: `START_PROFILE_STATS_TEXT` is a `Once`.
    #[test]
    fn both_consumers_want_the_same_single_arm() {
        assert!(profile_select_chrome_required(true, true, false));
    }

    #[test]
    fn a_build_with_neither_consumer_arms_nothing() {
        assert!(!profile_select_chrome_required(false, false, false));
    }

    #[test]
    fn telemetry_only_refuses_whoever_is_asking() {
        for boot_autoload in [false, true] {
            for quit_rows in [false, true] {
                assert!(
                    !profile_select_chrome_required(boot_autoload, quit_rows, true),
                    "boot_autoload={boot_autoload} quit_rows={quit_rows}"
                );
            }
        }
    }

    /// This build's own feature set: with the rows compiled in, the chrome is always wanted.
    #[test]
    fn a_build_with_the_rows_wants_the_chrome_whatever_the_boot_autoload_does() {
        if !cfg!(feature = "quit-rows") {
            return;
        }
        for boot_autoload in [false, true] {
            assert!(
                profile_select_chrome_required(boot_autoload, true, false),
                "boot_autoload={boot_autoload}"
            );
        }
    }
}
