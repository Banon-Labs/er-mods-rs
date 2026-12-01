//! What the boot autoload may hide on its way to a world, one cover at a time:
//!
//! * the splash skip flips `STEP_BeginLogo`'s branch so the logo never plays;
//! * the online disable patches `GameMan::IsOnlineMode` to always-offline so the boot never raises
//!   `Unable to start in online mode`;
//! * the Wwise `PostEvent` mute drops pre-world sound so the title music does not play under a load.
//!
//! Each is a cover for a load, so each takes one term per consumer, as
//! [`crate::menu_window_run_gate`] does; without one, a build that cannot autoload got a silent,
//! splash-less, forced-offline title and then no load (run 2026-09-13 10:13:36, built
//! `--no-default-features --features quit-rows,menu-trace`). Pure functions outside the
//! `#[cfg(windows)]` half, for host tests.

/// Whether this build flips the `STEP_BeginLogo` branch so the logo splash never plays.
pub const fn splash_skip_required(boot_autoload: bool, own_load: bool) -> bool {
    boot_autoload || own_load
}

/// Whether this build patches `GameMan::IsOnlineMode` to always-offline.
///
/// The one lever here that changes what the player can do, so a build that drives no load leaves
/// the getter alone.
pub const fn online_disable_required(boot_autoload: bool, own_stepper: bool) -> bool {
    boot_autoload || own_stepper
}

/// Whether a `AK::SoundEngine::PostEvent` submission is dropped instead of forwarded.
///
/// * `switch_active`: a `System>Quit` switch is passing through the title (any build with the rows);
/// * `boot_autoload && !world_reached`: the boot autoload has not reached its world yet.
///
/// `world_reached` is the one-way `IN_WORLD_REACHED` latch, not a live player check, so a title the
/// player quits back to afterwards stays audible.
pub const fn pre_world_audio_mute_required(
    boot_autoload: bool,
    switch_active: bool,
    world_reached: bool,
) -> bool {
    switch_active || (boot_autoload && !world_reached)
}

#[cfg(test)]
mod autoload_cover_gates_tests {
    use super::{online_disable_required, pre_world_audio_mute_required, splash_skip_required};

    #[test]
    fn the_default_build_keeps_all_three_covers() {
        assert!(splash_skip_required(true, false));
        assert!(online_disable_required(true, false));
        assert!(pre_world_audio_mute_required(true, false, false));
    }

    #[test]
    fn a_build_that_drives_no_load_shows_the_logo_and_leaves_the_getter_live() {
        assert!(!splash_skip_required(false, false));
        assert!(!online_disable_required(false, false));
    }

    #[test]
    fn a_title_with_nothing_loading_behind_it_is_audible() {
        assert!(!pre_world_audio_mute_required(false, false, false));
    }

    #[test]
    fn a_switch_through_the_title_is_silent_in_every_composition() {
        assert!(pre_world_audio_mute_required(false, true, false));
        assert!(pre_world_audio_mute_required(false, true, true));
    }

    #[test]
    fn a_world_with_its_player_in_it_is_audible() {
        assert!(!pre_world_audio_mute_required(true, false, true));
    }

    #[test]
    fn a_title_the_player_walked_back_to_is_audible() {
        // `Quit to title` after the boot load: latch set, no switch running.
        assert!(!pre_world_audio_mute_required(true, false, true));
    }

    #[test]
    fn the_own_load_and_own_stepper_drives_keep_their_own_covers() {
        assert!(splash_skip_required(false, true));
        assert!(online_disable_required(false, true));
    }
}
