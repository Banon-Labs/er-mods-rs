//! Whether this process may serve the derived `05_010_ProfileSelect` movie, as a pure decision.
//!
//! Its own module outside the `#[cfg(windows)]` half of the crate, so its tests run on the host.
//!
//! # What the derived movie does to the window
//!
//! `er_gfx::title_05_010::stats_panel` is not an additive edit. It hides the 128x128 face box
//! (`Icon_0`) behind an alpha-0 colour transform, shifts `PlayerName`, the `Level` FMG caption and
//! the `Level` value left into the freed strip, adds the `ErStats` / `ErCharStats` / `Backing` /
//! `DriveCell_*` / `CurrentPath` fields, and recompacts the row stack from five 156px rows in a
//! 780px viewport to ten rows at 52px pitch, rescaling each row's backing and cursor chrome to
//! match. Every one of those changes makes room for content something else has to write.
//!
//! # Why it is gated
//!
//! A host that opens `05_010_ProfileSelect` but fills none of the fields the edit adds (no
//! [`crate::profile_row_chrome::install_row_populate_hooks`] answers) would show the edit's layout
//! with the game's bare text in it: no portraits, ten cramped rows, the name and level shifted into
//! a gap nothing fills (measured live 2026-09-19). A host that decodes the `.sl2` behind its
//! character rows (`er-quickload`) can fill what it serves.
//!
//! # Why a browse row is reason enough on its own
//!
//! The picker's rows are files, not characters, so they need no decoded save -- their content is
//! the drive strip, the current-path bar and the file's last-saved time, and
//! `save_picker_menu::save_picker_row_slot_info` supplies all three from inside this crate. Those
//! fields exist only in the derived movie, so a host arming a browse row both needs the edit and
//! can dress what it asks for.

/// Whether this process serves the derived `05_010_ProfileSelect` movie.
///
/// `browse_rows_armed` is "this host puts the picker's own file rows on that window" -- **Load
/// Character from File** or the **Save Game** destination browser, both of which this crate
/// dresses itself. `host_dresses_character_rows` is a host having installed
/// [`crate::profile_row_chrome::RowPopulateHooks`] with a character-row answer in it.
///
/// Either is sufficient and neither can speak for the other. Neither means the window renders the
/// way the game ships it, which is the correct answer for a shell that cannot fill the edit rather
/// than a degraded one.
#[must_use]
pub fn profile_select_chrome_required(
    browse_rows_armed: bool,
    host_dresses_character_rows: bool,
) -> bool {
    browse_rows_armed || host_dresses_character_rows
}

#[cfg(test)]
mod profile_select_chrome_gate_tests {
    use super::profile_select_chrome_required;

    /// The regression: a shell arming only **Load Character** has no browse rows and no host to
    /// answer about a character, so it must leave the window alone rather than re-lay it out and
    /// write nothing into the space it made.
    #[test]
    fn load_character_alone_does_not_serve_the_edit() {
        assert!(!profile_select_chrome_required(false, false));
    }

    /// A browse row is dressed from inside this crate, so it needs no host.
    #[test]
    fn a_browse_row_is_reason_enough_by_itself() {
        assert!(profile_select_chrome_required(true, false));
    }

    /// A host with a decoded save fills the character fields, so it earns the edit with no picker
    /// row in the set.
    #[test]
    fn a_host_that_dresses_character_rows_is_reason_enough_by_itself() {
        assert!(profile_select_chrome_required(false, true));
    }

    #[test]
    fn both_reasons_together_still_serve_it() {
        assert!(profile_select_chrome_required(true, true));
    }
}
