use super::*;

// The missing-save boot picker: its one-shot open, and the OS-native arm of it. The open routes
// through `open_picker_for_intent`, like the System>Quit intents, so `os_native_save_picker`
// governs the boot arm too.
//
// # Which thread blocks
//
// `GetOpenFileNameW` is synchronous (17.2 s of browsing in one System>Quit run). At System>Quit the
// blocked thread is the menu pump, which is the modality the dialog wants. At boot the two threads
// that reach the picker are the game's own: the D3D12 Present hook (`present_overlay.rs`, the only
// thread that reads OS keys under Wine; blocking it freezes the swapchain mid-submission) and the
// CSTaskImp recurring game task (`lifecycle.rs`; blocking it stalls its task group). So the dialog
// opens on a thread of ours, nothing of the game stalls, and `no_picker_cover` follows. Run
// pr109-boot-oscancel-20260730-110704 showed comdlg32 rendering and taking input from this thread
// under Wine/Proton (24.5 s of browsing, `result=cancelled`).
//
// # What cancel means at boot
//
// A cancelled System>Quit picker returns to the System menu; a cancelled boot picker quits the game
// ("OK -> choose a save, Cancel -> exit", the `path_hooks.rs` contract). There is no menu to fall
// back to, and `missing_save_selection_pending()` denies world entry (`title_tick_cover.rs` refuses
// `SetState(4/5)`) until a save is chosen. The in-game overlay browser has no cancel: its
// `PICKER_ACT_BACK` is `go_up()`, a no-op at a drive root. The exit is `ExitProcess(0)`, as for
// Return to Desktop and the quit teardown, with nothing to save first.
//
// # Why the picker thread performs the exit
//
// Handing it to the game task (which holds `EffectsState` and could flush telemetry) never worked:
// in run pr109-boot-oscancel-20260730-110704 the task had been silent for 12 s when the user
// cancelled (telemetry stale at tick 58, ~+16.8s), and only the 5 s backstop ran. Why it stopped
// is not established; `SAVE_PICKER_BOOT_GAME_TICKS_AT_OPEN`/`_AT_ANSWER` measure it. This thread,
// alive because it just returned from comdlg32, sets the counters, records the outcome on the
// lock-free bootstrap-event channel, tries the telemetry flush with `try_lock`, and exits.

pub(crate) use er_save_picker_core::{
    BOOT_PICKER_CANCEL_EXIT, BOOT_PICKER_FELL_BACK, BOOT_PICKER_IDLE, BOOT_PICKER_OPEN,
    BOOT_PICKER_PICKED, BootAbortAction, boot_abort_action,
};

pub(crate) use er_telemetry_core::counters::GAME_TASK_TICKS_TOTAL;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_BOOT_GAME_TICKS_AT_ANSWER;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_BOOT_GAME_TICKS_AT_OPEN;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_BOOT_TELEMETRY_FLUSHED;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_CANCEL_EXIT_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_DEFER_TICKS;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_EXIT_PERFORMED;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_FALLBACK_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_OPEN_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_PICK_COUNT;
pub(crate) use er_telemetry_core::counters::SAVE_PICKER_OS_BOOT_STATE;

/// Flush attempts the picker thread makes before quitting with a stale file.
///
/// Small on purpose: a tick holds the state mutex for microseconds, and a task that stopped
/// releasing it is not fixed by retries.
pub(crate) const BOOT_EXIT_FLUSH_ATTEMPTS: usize = 4;

/// How long the OS arm waits for the core `CreateFileW` detour before handing the pick to the
/// in-game browser.
///
/// A time bound, not a tick count: Present starves to ~4 fps during boot asset streaming while the
/// game task runs at frame rate. The detour, installed from a thread spawned in `DllMain`, is
/// normally live within a second; on expiry the user still gets the in-game picker.
pub(crate) const BOOT_OS_CORE_HOOK_WAIT: Duration = Duration::from_secs(20);

/// When the OS arm first found the core detour not yet live.
pub(crate) static BOOT_OS_CORE_HOOK_WAIT_STARTED: OnceLock<Instant> = OnceLock::new();
/// One-shot guard for the dialog thread.
pub(crate) static BOOT_OS_THREAD_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Open the boot missing-save picker on whichever surface the config asks for, once.
///
/// Safe to call from every tick of every thread that reaches the boot picker: the pending gate and
/// the state latch make later calls no-ops. `IDLE` is restored when an arm did not take the pick
/// over, so "the core detour is not live yet" is retried.
pub(crate) fn boot_open_missing_save_picker_if_pending() {
    if !missing_save_selection_pending() {
        return;
    }
    // Compare-exchange: Present and the game task can both be in here at once.
    if SAVE_PICKER_OS_BOOT_STATE
        .compare_exchange(
            BOOT_PICKER_IDLE,
            BOOT_PICKER_OPEN,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
        .is_err()
    {
        return;
    }
    // The boot arms answer only `Opened` or `NotOpened` (a cancel is handled on the picker thread),
    // so the latch is released only when nobody owns the pick yet, to be re-asked next tick.
    if !unsafe { open_picker_for_intent(PickerOpenRequest::MissingSaveBoot) }.request_discharged() {
        SAVE_PICKER_OS_BOOT_STATE.store(BOOT_PICKER_IDLE, Ordering::SeqCst);
    }
}

/// OS-mode boot source: pick a save container through the OS dialog, on a thread of ours.
///
/// Returns whether the pick has been taken over. `false` means "not yet" -- the core `CreateFileW`
/// detour has not gone live -- and the caller retries on its next tick.
pub(crate) fn boot_os_open_missing_save_picker() -> bool {
    // Checked here, on a caller re-entered every tick, not inside `os_pick_validated`: the boot
    // picker arms within milliseconds of `DllMain`, before the detour is live, and the dialog thread
    // has no next tick to retry on.
    if !crate::save_file_core_hooks_live() {
        let waited = BOOT_OS_CORE_HOOK_WAIT_STARTED
            .get_or_init(Instant::now)
            .elapsed();
        SAVE_PICKER_OS_BOOT_DEFER_TICKS.fetch_add(1, Ordering::SeqCst);
        if waited < BOOT_OS_CORE_HOOK_WAIT {
            return false;
        }
        return boot_os_fall_back_to_in_game(&format!(
            "the core CreateFileW detour never went live within {}s",
            BOOT_OS_CORE_HOOK_WAIT.as_secs()
        ));
    }
    if BOOT_OS_THREAD_STARTED.swap(true, Ordering::SeqCst) {
        // The thread owns the state; the caller must not release the latch.
        return true;
    }
    let spawned = std::thread::Builder::new()
        .name("er-quickload-boot-os-picker".to_owned())
        .spawn(|| {
            if std::panic::catch_unwind(boot_os_picker_thread).is_err() {
                boot_os_fall_back_to_in_game("the boot OS picker thread panicked");
            }
        });
    if spawned.is_err() {
        BOOT_OS_THREAD_STARTED.store(false, Ordering::SeqCst);
        return boot_os_fall_back_to_in_game("the boot OS picker thread could not be spawned");
    }
    true
}

/// The dialog, and the one decision each outcome leads to. Runs on `er-quickload-boot-os-picker`.
pub(crate) fn boot_os_picker_thread() {
    // Same flavor filter and start directory as the in-game boot arm.
    let seamless = save_picker_seamless_mode_after_settle("boot-os-picker");
    let extensions: &[&str] = if seamless { &["co2", "sl2"] } else { &["sl2"] };
    let start_dir = crate::save_picker_title_start_dir();
    let Some(start_dir) = start_dir.to_str().map(save_picker_windows_path_string) else {
        boot_os_fall_back_to_in_game("the boot start directory is not representable as text");
        return;
    };
    SAVE_PICKER_OS_BOOT_OPEN_COUNT.fetch_add(1, Ordering::SeqCst);
    SAVE_PICKER_OPEN_COUNT.fetch_add(1, Ordering::SeqCst);
    // The game task's beat on both sides of the blocking call: its liveness across the dialog.
    SAVE_PICKER_BOOT_GAME_TICKS_AT_OPEN.store(
        GAME_TASK_TICKS_TOTAL.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    // Staging (a directory enumeration) runs after the claim drops: at boot no save-flow tick reads
    // `SAVE_PICKER_OS_DIALOG_OPEN`.
    let picked = os_pick_validated(
        false,
        start_dir,
        "",
        extensions,
        &er_save_picker_core::PickerIntent::LoadSource,
        no_picker_cover,
        str::to_owned,
    );
    SAVE_PICKER_BOOT_GAME_TICKS_AT_ANSWER.store(
        GAME_TASK_TICKS_TOTAL.load(Ordering::SeqCst),
        Ordering::SeqCst,
    );
    let ticks_at_open = SAVE_PICKER_BOOT_GAME_TICKS_AT_OPEN.load(Ordering::SeqCst);
    let ticks_at_answer = SAVE_PICKER_BOOT_GAME_TICKS_AT_ANSWER.load(Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "save-picker-boot-os: game task ticked {} times while the dialog was up (open={ticks_at_open} answer={ticks_at_answer}); 0 means the game was frozen for the dialog's whole life",
        ticks_at_answer.saturating_sub(ticks_at_open)
    ));
    match picked {
        Ok(path) => boot_os_stage_pick(PathBuf::from(path)),
        Err(abort) => match boot_abort_action(abort) {
            BootAbortAction::QuitGame => boot_os_perform_cancel_exit(),
            BootAbortAction::FallBackToInGame => {
                boot_os_fall_back_to_in_game(&format!(
                    "the OS dialog produced no usable answer ({abort:?})"
                ));
            }
        },
    }
}

/// Hand an accepted container to the character sub-picker -- the same second stage the in-game arm
/// reaches after its own file pick.
///
/// Required: `native_fullread_slot()` reads the slot the sub-picker records, else falls through to
/// the configured autoload slot and then slot 0, and an empty slot 0 trips the save watchdog's
/// `process::abort()`. The overlay's browser is rooted at the picked file's folder, so the
/// sub-picker's back lands somewhere real instead of reopening comdlg32.
pub(crate) fn boot_os_stage_pick(path: PathBuf) {
    if !crate::boot_stage_picked_save_for_character_choice(path.clone()) {
        // The pick predicate accepted it but the slot parse found nothing.
        boot_os_fall_back_to_in_game(&format!(
            "'{}' cleared the pick predicate but yielded no character slots",
            path.display()
        ));
        return;
    }
    SAVE_PICKER_OS_BOOT_PICK_COUNT.fetch_add(1, Ordering::SeqCst);
    SAVE_PICKER_PICK_COUNT.fetch_add(1, Ordering::SeqCst);
    SAVE_PICKER_OS_BOOT_STATE.store(BOOT_PICKER_PICKED, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "save-picker-boot-os: accepted '{}'; the character sub-picker owns the rest and the game task completes the pick",
        path.display()
    ));
}

/// Hand the boot pick to the in-game browser. Terminal for the OS arm: the user still gets a
/// picker, so this is a degraded surface rather than a failed boot.
pub(crate) fn boot_os_fall_back_to_in_game(reason: &str) -> bool {
    SAVE_PICKER_OS_BOOT_FALLBACK_COUNT.fetch_add(1, Ordering::SeqCst);
    SAVE_PICKER_OS_BOOT_STATE.store(BOOT_PICKER_FELL_BACK, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "save-picker-boot-os: falling back to the in-game browser -- {reason}"
    ));
    crate::boot_arm_missing_save_picker_in_game()
}

/// Record the cancel durably, then quit. Runs entirely on the picker thread.
///
/// Ordered so each step survives the game already being dead:
///
///  1. counters, so any flush carries the outcome;
///  2. bootstrap event: append-only and lock-free, the `bootstrap.jsonl` channel, the record that
///     cannot fail;
///  3. telemetry flush with `try_lock`; a failure records `boot_telemetry_flushed = 0`;
///  4. `ExitProcess(0)`.
///
/// `ExitProcess(0)` rather than the native quit, which rebuilds a title whose `MenuOffscrRendParam`
/// table the teardown has unloaded and `DLPanic`s. With no character to save, only the input
/// release carries over from the in-world quit.
pub(crate) fn boot_os_perform_cancel_exit() -> ! {
    SAVE_PICKER_OS_BOOT_CANCEL_EXIT_COUNT.fetch_add(1, Ordering::SeqCst);
    SAVE_PICKER_OS_BOOT_STATE.store(BOOT_PICKER_CANCEL_EXIT, Ordering::SeqCst);
    append_autoload_debug(format_args!(
        "save-picker-boot-os: the user CANCELLED the boot save picker -- at a missing-save boot that means quit (OK -> choose a save, Cancel -> exit)"
    ));
    // Before the flush, which depends on a thread that may already be gone.
    write_bootstrap_event(BOOTSTRAP_EVENT_BOOT_PICKER_CANCEL_EXIT, "cancelled");
    let flushed = try_write_telemetry_off_game_task(false, BOOT_EXIT_FLUSH_ATTEMPTS);
    SAVE_PICKER_BOOT_TELEMETRY_FLUSHED.store(usize::from(flushed), Ordering::SeqCst);
    SAVE_PICKER_OS_BOOT_EXIT_PERFORMED.store(1, Ordering::SeqCst);
    // A second flush carries `exit_performed = 1` and `telemetry_flushed = 1`; skipped when the lock
    // was unavailable.
    if flushed {
        let _ = try_write_telemetry_off_game_task(false, 1);
    }
    write_bootstrap_event(
        BOOTSTRAP_EVENT_BOOT_PICKER_CANCEL_EXIT,
        if flushed {
            "exiting_telemetry_fresh"
        } else {
            "exiting_telemetry_stale"
        },
    );
    release_input_block_now();
    append_autoload_debug(format_args!(
        "save-picker-boot-os: quitting -- released the input block and calling ExitProcess(0) (no character was ever loaded, so there is nothing to save and no world to tear down). telemetry_flushed={flushed}{}",
        if flushed {
            ""
        } else {
            " -- the state mutex was not available, so er-quickload-telemetry.json predates this cancel; er-quickload-bootstrap.jsonl carries the outcome"
        }
    ));
    unsafe { windows::Win32::System::Threading::ExitProcess(0) }
}

#[cfg(test)]
mod save_picker_boot_tests {
    use super::*;
    use std::time::Duration;

    /// The detour wait is finite, and the cancel path waits for nothing but a bounded `try_lock`
    /// flush whose failure is recorded.
    #[test]
    fn the_cancel_path_waits_for_nothing() {
        assert!(BOOT_OS_CORE_HOOK_WAIT > Duration::ZERO);
        const {
            assert!(
                BOOT_EXIT_FLUSH_ATTEMPTS >= 1,
                "at least one flush attempt, or a healthy run would never refresh the file"
            );
            assert!(
                BOOT_EXIT_FLUSH_ATTEMPTS <= 8,
                "the flush is best-effort; retrying a lock nobody releases only delays the user's quit"
            );
        }
    }
}
