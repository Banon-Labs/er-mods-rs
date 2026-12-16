//! Fresh-per-process log file for this DLL, resolved against the process's current directory.
//!
//! Its own file rather than a shared one: every cdylib here statically links its own copy of
//! `er-game-base`, so a "shared" log would be several processes' worth of interleaved writes to
//! one handle. `[+Nms]` stamps are relative to DLL attach, so a line's distance from boot is
//! readable without correlating clocks with the game's own log.

// Windows-only crate in practice; ungated so the config parser it serves stays host-testable.
#![cfg_attr(not(windows), allow(dead_code))]

use er_game_base::log::{ShellLog, ShellLogBase};

static LOG: ShellLog = ShellLog::new("er-npc-possess.log", None, ShellLogBase::Cwd);

/// Anchor the `[+Nms]` stamps to DLL attach and rotate the previous run's log aside.
pub(crate) fn reset_log_file() {
    LOG.reset();
}

pub(crate) fn possess_log(args: std::fmt::Arguments<'_>) {
    LOG.line(args);
}
