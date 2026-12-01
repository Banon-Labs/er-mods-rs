//! When a title menu window has outlived the title, as a pure decision (host-testable, outside the
//! `#[cfg(windows)]` half of the crate).
//!
//! After a System>Quit character switch, `PRESS ANY BUTTON` and the publisher footer stayed over
//! the loaded world (run `br-20260913-162421-3421`). The surviving window is the `TitleTopDialog`
//! at `TitleStep+0xe0`; its `MenuWindow+0x3b0` re-entry latch read 0, so `MenuWindow::Close` never
//! ran. (`TITLE_TOP_DIALOG_CLEANUP_RVA` is `CS::TitleTopDialog::~TitleTopDialog` in the 1.16.2
//! decompile: it deregisters and closes nothing.)
//!
//! Addresses are 2.7.2.0 unless marked 1.16.2. `STEP_BeginTitle` (state 3, 1.16.2 `0x140b0c5b0`)
//! builds the title `MenuJob` chain (`FUN_140820d20` builds `05_000_Title`) and submits it through
//! (1.16.2) `FUN_140b0e530` into `TitleStep+0x130`, requesting state 10, `STEP_MenuJobWait`
//! (`0x140b0efd0`), which calls `ExecuteMenuJob(&TitleStep->field85_0x130, dt)`. Two reapers fire
//! only on a terminal result:
//! * `ExecuteMenuJob` (`0x1407aa930`) unrefs the job and nulls `TitleStep+0x130` when
//!   `MenuJobResult::ShouldContinue` (1.16.2 `0x1407a9200`: `CMP dword ptr [RCX],0x1; SETA AL;
//!   RET`, i.e. `state > Continue(1)`) is true;
//! * `CS::MenuWindowJob::Run` (`0x1407ae4f0`) reads its window's result at `MenuWindow+0x1e8` and on
//!   the same test calls (1.16.2) `FUN_1407ada40`, which deregisters the window from `CSMenuMan`.
//!
//! `continue_confirm` (`0x140b0fd50`) ends with `FUN_140b0f530(titleStep, 5)` (`requestedState =
//! STEP_PlayGame`), so `STEP_MenuJobWait` is never run again and neither reaper fires; vanilla runs
//! it from inside the job chain, where the dialog job terminates on the same tick.
//!
//! The fix asks each window to close through the game's own per-window close, `FUN_1407ac890(
//! MenuWindow*)`: it builds a `Failed` `MenuJobResult` and calls the window's virtual at
//! `vtable+0x60`, as `MenuWindowJob::Run` does when its close policy at `job+0xf0` says so. The
//! commit must then wait for `STEP_MenuJobWait` to run the deregistration
//! (`title_menu_drained_for_commit` in `own_load::loaders::load_drive`): closed but still
//! registered, the window swallowed player input (2026-09-11 19:57). Overwriting `TitleStep+0x130`
//! with a fresh job instead faulted in `CS::DLFixedVector::push_back 0x140733fea`.

/// Resource names (the game's `MenuWindowJob` filenames at `job+0x60`) of the title surfaces this
/// crate will ask to close: `05_000_Title` (`PressStart` / `StaticSystemText_101000`, the
/// `PRESS ANY BUTTON` prompt), `05_020_TitleInformation` (publisher footer), and
/// `05_001_Title_Logo` (acquired 1ms after `05_000_Title`). Exhaustive: every other window belongs
/// to someone else.
pub const TITLE_SURFACE_RESOURCE_NAMES: &[&str] = &[
    "05_000_Title",
    "05_001_Title_Logo",
    "05_020_TitleInformation",
];

/// Close requests per switch before the gate gives up: covers the three windows plus a few frames
/// of latency. Past it the orphan stays rather than call into menu code every frame.
pub const MAX_CLOSE_REQUESTS_PER_SWITCH: usize = 16;

/// The map id `GameMan+0xc30` holds when no real world is mounted. Same as
/// `FULLREAD_C30_M10_DEFAULT`, restated because this module cannot import `#[cfg(windows)]` constants.
pub const C30_TITLE_DEFAULT: i32 = 0xa01_0000;

/// Whether the pump is looking at one of the title's own surfaces.
#[must_use]
pub fn is_title_surface(resource: &str) -> bool {
    TITLE_SURFACE_RESOURCE_NAMES.contains(&resource)
}

/// Whether this crate should ask the native owner to close the window running under `resource`.
///
/// * `resource` is a title surface;
/// * `c30` (a live read of `GameMan+0xc30`) names a real map: during the switch's own return to
///   title it is `C30_TITLE_DEFAULT` and the switch is waiting on the title;
/// * `switch_committed` (`SYSTEM_QUIT_CONTINUE_CONFIRM_FRESH_DESER_DONE`): a switch of ours
///   committed;
/// * the close budget is not spent.
#[must_use]
pub fn orphan_title_window_close_required(
    resource: &str,
    c30: i32,
    switch_committed: bool,
    close_requests_spent: usize,
) -> bool {
    is_title_surface(resource)
        && c30 != C30_TITLE_DEFAULT
        && switch_committed
        && close_requests_spent < MAX_CLOSE_REQUESTS_PER_SWITCH
}

/// Whether the switch drive may ask the engine to close the title menu it made the game rebuild,
/// judged by the title owner's window count at `owner+0x128` (the caller checks the `owner+0xe0`
/// window's vtable separately). `switch_committed` keeps the boot autoload, which also reaches
/// `own_load_continue_fire`, from closing the boot title. Same budget as above.
#[must_use]
pub fn switch_title_menu_close_required(
    window_count: usize,
    switch_committed: bool,
    close_requests_spent: usize,
) -> bool {
    window_count > 0 && switch_committed && close_requests_spent < MAX_CLOSE_REQUESTS_PER_SWITCH
}

#[cfg(test)]
mod orphan_title_window_tests {
    use super::{
        C30_TITLE_DEFAULT, MAX_CLOSE_REQUESTS_PER_SWITCH, is_title_surface,
        orphan_title_window_close_required, switch_title_menu_close_required,
    };

    /// The map `br-20260913-162421-3421` mounted.
    const C30_REAL_MAP: i32 = 0x0e00_0000;

    /// The defect itself: `05_000_Title` still pumping after the switch put a real world up.
    #[test]
    fn the_press_any_button_window_is_closed_once_the_switch_has_a_world() {
        assert!(orphan_title_window_close_required(
            "05_000_Title",
            C30_REAL_MAP,
            true,
            0
        ));
    }

    /// The footer arrives with the prompt and has to leave with it, so it is named separately.
    #[test]
    fn the_publisher_footer_is_closed_on_the_same_terms() {
        assert!(orphan_title_window_close_required(
            "05_020_TitleInformation",
            C30_REAL_MAP,
            true,
            0
        ));
    }

    /// Between the world loss and the feed the switch is waiting on the title.
    #[test]
    fn the_title_is_left_alone_while_the_switch_is_still_returning_to_it() {
        assert!(!orphan_title_window_close_required(
            "05_000_Title",
            C30_TITLE_DEFAULT,
            true,
            0
        ));
    }

    /// A title surface on screen in a real world that this crate did not switch into is not ours to
    /// close.
    #[test]
    fn a_title_surface_outside_a_committed_switch_is_not_touched() {
        assert!(!orphan_title_window_close_required(
            "05_000_Title",
            C30_REAL_MAP,
            false,
            0
        ));
    }

    /// Every non-title window is refused, including the ones this crate builds.
    #[test]
    fn no_other_window_the_pump_offers_is_ever_closed() {
        for resource in [
            "02_000_IngameTop",
            "02_040_OptionSetting",
            "05_010_ProfileSelect",
            "02_990_textinput_patheditor",
            "01_900_Black",
            "",
        ] {
            assert!(
                !is_title_surface(resource),
                "{resource} is not a title surface"
            );
            assert!(
                !orphan_title_window_close_required(resource, C30_REAL_MAP, true, 0),
                "{resource} must never be closed by this crate"
            );
        }
    }

    /// An exhausted budget refuses, so a window that never answers cannot be asked every frame.
    #[test]
    fn the_budget_stops_the_gate_asking_forever() {
        assert!(!orphan_title_window_close_required(
            "05_000_Title",
            C30_REAL_MAP,
            true,
            MAX_CLOSE_REQUESTS_PER_SWITCH
        ));
        assert!(orphan_title_window_close_required(
            "05_000_Title",
            C30_REAL_MAP,
            true,
            MAX_CLOSE_REQUESTS_PER_SWITCH - 1
        ));
    }

    #[test]
    fn the_switch_asks_for_a_close_only_while_the_title_still_holds_a_window() {
        assert!(switch_title_menu_close_required(1, true, 0));
        assert!(
            !switch_title_menu_close_required(0, true, 0),
            "a drained owner is the pass condition, not a reason to ask again"
        );
    }

    /// The boot autoload reaches the same commit; its title is not ours to close.
    #[test]
    fn the_switch_never_asks_before_its_own_reload_has_committed() {
        assert!(!switch_title_menu_close_required(1, false, 0));
    }

    #[test]
    fn the_switch_close_budget_is_the_same_one_the_pump_uses() {
        assert!(switch_title_menu_close_required(
            1,
            true,
            MAX_CLOSE_REQUESTS_PER_SWITCH - 1
        ));
        assert!(
            !switch_title_menu_close_required(1, true, MAX_CLOSE_REQUESTS_PER_SWITCH),
            "a load must never be held hostage to a teardown that is not answering"
        );
    }
}
