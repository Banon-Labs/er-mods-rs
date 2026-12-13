//! Fresh-per-process log file for this DLL, beside the game executable.

// Windows-only in practice; ungated so the host-testable modules it serves still compile on Linux.
#![cfg_attr(not(windows), allow(dead_code))]

use er_game_base::log::{ShellLog, ShellLogBase};

static LOG: ShellLog = ShellLog::new(
    "er-target-bars.log",
    Some("er-target-bars"),
    ShellLogBase::GameDir,
);

/// Anchor the `[+Nms]` stamps to DLL attach and rotate the previous run's log aside.
pub(crate) fn reset_log_file() {
    LOG.reset();
}

pub(crate) fn bars_log(args: std::fmt::Arguments<'_>) {
    LOG.line(args);
}
