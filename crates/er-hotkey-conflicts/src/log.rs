//! Fresh-per-process log file for this DLL, resolved against the process's current directory.

// Windows-only in practice; ungated so the host-testable modules it serves still compile on Linux.
#![cfg_attr(not(windows), allow(dead_code))]

use er_game_base::log::{ShellLog, ShellLogBase};

static LOG: ShellLog = ShellLog::new("er-hotkey-conflicts.log", None, ShellLogBase::Cwd);

/// Seconds since attach, for the report's own "observed for N" line.
pub(crate) fn elapsed_seconds() -> u64 {
    const MS_PER_SECOND: u128 = 1000;
    (LOG.elapsed_ms() / MS_PER_SECOND) as u64
}

/// Anchor the `[+Nms]` stamps to DLL attach and rotate the previous run's log aside.
pub(crate) fn reset_log_file() {
    LOG.reset();
}

/// Append one line. Never called from an input detour: this DLL's hot path writes to memory only,
/// because a file append inside `GetAsyncKeyState` would cost the game a disk write per key per
/// frame -- and a diagnostic tool that makes the thing it observes stutter is not passive.
pub(crate) fn conflict_log(args: std::fmt::Arguments<'_>) {
    LOG.line(args);
}
