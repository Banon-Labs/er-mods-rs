use er_game_base::log::{ShellLog, ShellLogBase};

static LOG: ShellLog = ShellLog::new("er-net-effects.log", None, ShellLogBase::Cwd);

/// Anchor the `[+Nms]` stamps to DLL attach and start this run's log clean.
///
/// The truncation is delegated rather than done here (this used to `fs::write("")`) so the
/// previous run's file is rotated aside as `.log.prev` instead of being destroyed, and so the
/// log still starts fresh even if a line somehow beats attach to the file.
pub(crate) fn reset_log_file() {
    LOG.reset();
}

pub(crate) fn net_effects_log(args: std::fmt::Arguments<'_>) {
    LOG.line(args);
}
