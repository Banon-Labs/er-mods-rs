//! Fresh-per-process log file for this DLL.

// Windows-only in practice; ungated so the config parser it serves stays host-testable.
#![cfg_attr(not(windows), allow(dead_code))]

use er_game_base::log::{ShellLog, ShellLogBase};

static LOG: ShellLog = ShellLog::new("er-enemynpc-effects.log", None, ShellLogBase::Cwd);

/// Anchor the `[+Nms]` stamps to DLL attach and rotate the previous run's log aside.
pub(crate) fn reset_log_file() {
    LOG.reset();
}

pub(crate) fn charm_log(args: std::fmt::Arguments<'_>) {
    LOG.line(args);
}
