//! What a key press does to the settings panel.
//!
//! A plain function, so `cargo test` covers it on the host; [`crate::settings_panel`] reads the keys
//! and acts on the answer.

/// Whether the panel is open after this frame's key edges.
///
/// The same rule er-render-scale's menu and this DLL's band census panel keep: the settings key
/// toggles, Escape closes, and neither does anything while another application has focus, since
/// `GetAsyncKeyState` sees keys pressed in every window. `settings_pressed` and `escape_pressed` are
/// rising edges, not levels.
#[must_use]
pub const fn next_open(
    open: bool,
    focused: bool,
    settings_pressed: bool,
    escape_pressed: bool,
) -> bool {
    if !focused {
        return open;
    }
    if settings_pressed {
        return !open;
    }
    if escape_pressed {
        return false;
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_key_toggles_and_escape_only_closes() {
        assert!(next_open(false, true, true, false));
        assert!(!next_open(true, true, true, false));
        assert!(!next_open(true, true, false, true));
        // Escape on a closed panel leaves it closed rather than opening it.
        assert!(!next_open(false, true, false, true));
        // Both on one frame: the settings key wins, as in er-render-scale.
        assert!(next_open(false, true, true, true));
        // No edge: unchanged either way.
        assert!(next_open(true, true, false, false));
        assert!(!next_open(false, true, false, false));
    }

    #[test]
    fn a_key_pressed_in_another_window_does_nothing() {
        for (settings, escape) in [(true, false), (false, true), (true, true)] {
            assert!(!next_open(false, false, settings, escape));
            assert!(next_open(true, false, settings, escape));
        }
    }
}
