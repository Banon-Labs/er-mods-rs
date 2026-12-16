//! Fresh-per-process log file for this DLL, resolved against the process's current directory.

// Windows-only in practice; ungated so the host-testable modules it serves still compile on Linux.
#![cfg_attr(not(windows), allow(dead_code))]

use er_game_base::log::{ShellLog, ShellLogBase};

static LOG: ShellLog = ShellLog::new("er-invasion-path.log", None, ShellLogBase::Cwd);

/// Anchor the `[+Nms]` stamps to DLL attach and rotate the previous run's log aside.
pub(crate) fn reset_log_file() {
    LOG.reset();
}

pub(crate) fn path_log(args: std::fmt::Arguments<'_>) {
    LOG.line(args);
}
