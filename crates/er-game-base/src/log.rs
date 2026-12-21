//! Tier A: fresh-per-process file logger + game-directory resolver.
//!
//! The shared core, parameterized by target filename; callers keep their own named wrappers (e.g.
//! the product's `append_autoload_debug`, `append_continue_trace`).
//!
//! # A log describes exactly one process run
//!
//! Every log file is truncated by the first write of the process that owns it (an appended log
//! mixes runs and builds: twelve launches once piled into one 565 KB file). [`begin_fresh_run`] is
//! the one-shot that does it, and [`open_fresh_run_append`] is the only sanctioned way to open a
//! log for append; `scripts/check-fresh-run-logs.py` fails the build on any other `.append(...)`.

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Suffix the previous run's file is renamed to when this process freshens a log.
///
/// Exactly one generation is kept, and it is deliberately not `.prev.log`: a reader
/// or harness globbing `*.log` must not pick the stale generation up as if it were
/// live. This is not a rotation system -- run N-2 is gone.
///
/// `<name>.prev` holds the run immediately before the live file, or does not exist: when a
/// harness deleted the log before launching, the older `.prev` is dropped.
pub const PREVIOUS_RUN_SUFFIX: &str = ".prev";

/// Log paths this process has already freshened. One entry per log file (a handful
/// at most), touched only on the first write to each path.
static FRESHENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Appending handles kept by [`append_line`] after the first write to each path.
static APPEND_LINE_HANDLES: Mutex<Vec<(PathBuf, fs::File)>> = Mutex::new(Vec::new());

/// Serializes the slow path that opens a cached [`append_line`] handle.
static APPEND_LINE_OPEN: Mutex<()> = Mutex::new(());

std::thread_local! {
    /// True while this thread is inside [`begin_fresh_run`].
    static FRESHENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Directory the game exe lives in — everything writes artifacts relative to it.
pub fn game_directory_path() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from))
}

/// Where this run's copy of `default_name` goes: the launcher's `env_var` redirect if it set
/// one, otherwise `default_name` beside `eldenring.exe`.
///
/// A game-directory artifact is single-slot ([`begin_fresh_run`] keeps one previous generation),
/// so a launcher redirects it into a directory unique to the run; a run killed mid-write still
/// leaves what it wrote.
///
/// The fallback stays so a lost env (`launch.sh` -> me3 -> Proton) still writes somewhere; an empty
/// value counts as unset (`PathBuf::from("")` opens nothing). It resolves against the game
/// directory, never the CWD, which me3 launch wrappers set arbitrarily.
pub fn redirected_artifact_path(env_var: &str, default_name: &str) -> PathBuf {
    std::env::var_os(env_var)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| {
            game_directory_path()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(default_name)
        })
}

/// One-shot per (process, path): rotate the previous run's file aside and truncate,
/// so the file that follows describes this process run and nothing else.
///
/// Idempotent. The first call for a path does the work; every later call in the same
/// process is a short lookup, which is what makes "truncate once, append thereafter"
/// different from "truncate on every write" (the latter would lose the run's own
/// earlier lines).
///
/// Re-entrancy: both file operations reach `kernel32!CreateFileW`, which the product DLL detours
/// in every save mode, and the detour logs. Re-entering would deadlock on `FRESHENED`, so the
/// thread-local latch makes the nested call a no-op.
///
/// Failure is latched: a directory that refuses the truncating open refuses an appending one too.
pub fn begin_fresh_run(path: &Path) {
    let entered = FRESHENING
        .try_with(|freshening| !freshening.replace(true))
        .unwrap_or(false);
    if !entered {
        return;
    }
    struct ReleaseOnDrop;
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            let _ = FRESHENING.try_with(|freshening| freshening.set(false));
        }
    }
    let _release = ReleaseOnDrop;

    {
        let mut freshened = FRESHENED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if freshened.iter().any(|seen| seen == path) {
            return;
        }
        freshened.push(path.to_path_buf());
    }

    let mut previous: OsString = path.as_os_str().to_os_string();
    previous.push(PREVIOUS_RUN_SUFFIX);
    let previous = PathBuf::from(previous);
    // Unconditional, so `<name>.prev` is never older than one run: Windows `rename` refuses
    // an existing destination anyway, and when the live file is absent (a harness cleared it
    // pre-launch) there is nothing to preserve and the stale generation should not survive.
    let _ = fs::remove_file(&previous);
    if path.exists() {
        let _ = fs::rename(path, &previous);
    }
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
    {
        // The first line of every log says which binary wrote it; here, because every sanctioned
        // opener routes through this one-shot. Failure is ignored: a read-only game directory
        // degrades to fewer lines, never to a panic on the game thread.
        let _ = writeln!(file, "{}", crate::build_id::identity_line());
    }
}

/// The sanctioned way to open a log for append in this repo.
///
/// Freshens the file on this process's first call for `path`, then hands back an
/// appending handle. Callers may keep the handle for the life of the process (hot
/// paths should) or drop it per line (low-frequency callers).
///
/// `scripts/check-fresh-run-logs.py` rejects `OpenOptions::…append(…)` anywhere but
/// this module, so a hand-rolled appender cannot come back.
pub fn open_fresh_run_append(path: &Path) -> Option<fs::File> {
    begin_fresh_run(path);
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

/// Append one line to `path`, creating it if absent and truncating it once per
/// process. Keeps one handle per path after the first write, so high-frequency
/// shared log sinks do not pay an open and close for every line.
pub fn append_line(path: &std::path::Path, args: std::fmt::Arguments<'_>) {
    if write_through_append_line_handle(path, args) {
        return;
    }
    let _opening = APPEND_LINE_OPEN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if write_through_append_line_handle(path, args) {
        return;
    }
    let Some(mut file) = open_fresh_run_append(path) else {
        return;
    };
    let _ = writeln!(file, "{args}");
    APPEND_LINE_HANDLES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((path.to_path_buf(), file));
}

fn write_through_append_line_handle(path: &std::path::Path, args: std::fmt::Arguments<'_>) -> bool {
    let mut handles = APPEND_LINE_HANDLES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_path, file)) = handles.iter_mut().find(|(seen, _file)| seen == path) {
        let _ = writeln!(file, "{args}");
        true
    } else {
        false
    }
}

/// Truncate-then-open `path` for a clean per-process log, invoking `header` to
/// write a banner line once. Returns the open handle so the caller can retain a
/// persistent `Mutex<Option<File>>` and avoid per-call open/close syscalls.
///
/// Routes through [`begin_fresh_run`] so the previous run's file is rotated aside
/// rather than destroyed, matching every other writer.
pub fn open_truncated_with_header(
    path: &std::path::Path,
    header: impl FnOnce(&mut fs::File),
) -> Option<fs::File> {
    begin_fresh_run(path);
    // APPEND, not truncate. `begin_fresh_run` has already emptied the file and written the
    // identity line into it; opening with `.truncate(true)` here would delete that line and
    // leave exactly the logs that most need identifying -- the ones with a persistent handle
    // and a banner -- as the only ones without it.
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()?;
    header(&mut file);
    Some(file)
}

/// Where a [`ShellLog`] file lives.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellLogBase {
    /// Beside the game executable ([`game_directory_path`]), or `.` when that cannot be resolved.
    GameDir,
    /// The bare file name, so it resolves against the process's current directory.
    Cwd,
}

/// One DLL's own fresh-per-process log, each line stamped `[+Nms]` from DLL attach.
///
/// Built with a `const` constructor so a shell holds it in a `static`. Shells keep their own
/// `fn(fmt::Arguments)` wrappers over it, because `report_panics_to` and `set_hook_logger` take
/// plain function pointers.
///
/// A line is `[+<ms>ms] <label>: <message>\n` with a label, or `[+<ms>ms] <message>\n` without.
pub struct ShellLog {
    file: &'static str,
    label: Option<&'static str>,
    base: ShellLogBase,
    start_ms: OnceLock<u128>,
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

impl ShellLog {
    pub const fn new(file: &'static str, label: Option<&'static str>, base: ShellLogBase) -> Self {
        Self {
            file,
            label,
            base,
            start_ms: OnceLock::new(),
        }
    }

    /// The file this log writes to.
    pub fn path(&self) -> PathBuf {
        match self.base {
            ShellLogBase::GameDir => game_directory_path()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(self.file),
            ShellLogBase::Cwd => cwd_log_path(self.file),
        }
    }

    /// Anchor the `[+Nms]` stamps to now (DLL attach) and rotate the previous run's log aside.
    pub fn reset(&self) {
        let _ = self.start_ms.set(now_ms());
        begin_fresh_run(&self.path());
    }

    /// Milliseconds since [`ShellLog::reset`], or since the first stamp if reset never ran.
    pub fn elapsed_ms(&self) -> u128 {
        let start = *self.start_ms.get_or_init(now_ms);
        now_ms().saturating_sub(start)
    }

    /// Append one stamped line.
    pub fn line(&self, args: std::fmt::Arguments<'_>) {
        let line = self.format_line(self.elapsed_ms(), args);
        self.write_line_to(&self.path(), &line);
    }

    fn format_line(&self, elapsed_ms: u128, args: std::fmt::Arguments<'_>) -> String {
        match self.label {
            Some(label) => format!("[+{elapsed_ms}ms] {label}: {args}\n"),
            None => format!("[+{elapsed_ms}ms] {args}\n"),
        }
    }

    fn write_line_to(&self, path: &Path, line: &str) {
        if let Some(mut file) = open_fresh_run_append(path) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

// Placed after every item a release build compiles, so adding it moved no `#[track_caller]`
// location in the shipped DLLs: rustc bakes each panic site's line into `.rdata`.

/// Where a [`ShellLogBase::Cwd`] log named `file` goes in a release build: the bare name.
#[cfg(not(any(test, feature = "test-log-sink")))]
fn cwd_log_path(file: &str) -> PathBuf {
    PathBuf::from(file)
}

/// Directory under [`std::env::temp_dir`] that a test build's [`ShellLogBase::Cwd`] logs go to.
///
/// `cargo test` runs a test binary with the crate's own directory as its current directory, so a
/// bare name dropped the log into the source tree (`crates/er-invasion-path/er-invasion-path.log`,
/// first line naming an `er_invasion_path-<hash>.exe` test binary).
///
/// Active for this crate's own tests and for any crate that turns on the `test-log-sink` feature,
/// which every crate using `ShellLogBase::Cwd` does through its `[dev-dependencies]` (the test
/// `every_cwd_shell_log_crate_enables_the_test_log_sink` holds them to it). Resolver 2 keeps a
/// dev-dependency's features out of `cargo build`, so a release DLL still writes the bare name.
///
/// One fixed directory rather than one per process: each file in it is rotated per run by
/// [`begin_fresh_run`] (one `.prev` kept), so it stays bounded, where a per-process directory
/// would add one for every test run. Nothing reads these files back; concurrent test binaries
/// sharing one costs nothing but interleaved lines in a log no test looks at.
#[cfg(any(test, feature = "test-log-sink"))]
pub const TEST_LOG_SINK_DIR: &str = "er-mods-rs-test-logs";

/// Where a test build's [`ShellLogBase::Cwd`] log named `file` goes, creating its directory.
#[cfg(any(test, feature = "test-log-sink"))]
fn cwd_log_path(file: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(TEST_LOG_SINK_DIR);
    let _ = fs::create_dir_all(&dir);
    dir.join(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second write in the same process must not lose the first: truncation is
    /// one-shot, not per-write. This is the bug the rule's shape is chosen to avoid.
    #[test]
    fn first_write_truncates_and_later_writes_append() {
        let dir = std::env::temp_dir().join(format!(
            "er-game-base-fresh-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("one-run.log");
        let _ = fs::write(&path, "STALE FROM AN EARLIER RUN\n");

        append_line(&path, format_args!("first"));
        append_line(&path, format_args!("second"));

        let body = fs::read_to_string(&path).expect("log written");
        // The identity line is written by the truncating open, so the run's own first line is
        // the second line of the file. Asserted as a suffix rather than by index so a future
        // header change cannot quietly turn this into a test of nothing.
        assert!(
            body.starts_with("build git="),
            "a fresh log did not open with its identity: {body:?}"
        );
        assert!(
            body.ends_with("first\nsecond\n"),
            "stale run survived, or a line was lost: {body:?}"
        );
        assert_eq!(
            body.lines().count(),
            3,
            "expected identity + two lines: {body:?}"
        );

        let previous = fs::read_to_string(dir.join("one-run.log.prev")).expect("rotated aside");
        assert_eq!(previous, "STALE FROM AN EARLIER RUN\n");
        let _ = fs::remove_dir_all(&dir);
    }

    /// `<name>.prev` must hold the run immediately before the live file, or nothing. A
    /// harness that clears the log pre-launch leaves nothing to rotate, and a `.prev` left
    /// over from an older run would read as "the run before this one" when it is not.
    #[test]
    fn a_cleared_log_does_not_leave_an_older_generation_behind() {
        let dir = std::env::temp_dir().join(format!(
            "er-game-base-cleared-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("cleared.log");
        // Live file absent (harness `rm -f`'d it), stale generation still on disk.
        let _ = fs::write(dir.join("cleared.log.prev"), "THREE RUNS AGO\n");

        append_line(&path, format_args!("only line"));

        let body = fs::read_to_string(&path).expect("log written");
        assert!(
            body.starts_with("build git=") && body.ends_with("only line\n"),
            "expected an identity line then the run's line: {body:?}"
        );
        assert!(
            !dir.join("cleared.log.prev").exists(),
            "a stale generation survived next to a fresh log"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// The launcher's redirect must win, or the artifact lands back in the single-slot game
    /// directory and the next launch destroys it. This is the whole point of the knob.
    #[test]
    fn a_launcher_redirect_wins_over_the_game_directory_default() {
        let key = format!("ER_QUICKLOAD_TEST_REDIRECT_{}", std::process::id());
        let wanted = std::env::temp_dir().join("run-42").join("artifact.log");
        // SAFETY: single-threaded within this test; the key is unique to this process and is
        // read back only here.
        unsafe { std::env::set_var(&key, &wanted) };
        assert_eq!(redirected_artifact_path(&key, "artifact.log"), wanted);
        unsafe { std::env::remove_var(&key) };
    }

    /// The env has to survive `launch.sh` -> me3 -> Proton. When it does not, the DLL must still
    /// write somewhere: a missing artifact reads as "the feature never fired", which is a worse
    /// failure than an artifact in the wrong directory.
    #[test]
    fn an_unset_or_empty_redirect_falls_back_to_the_game_directory() {
        let key = format!("ER_QUICKLOAD_TEST_FALLBACK_{}", std::process::id());
        // SAFETY: single-threaded within this test; the key is unique to this process.
        unsafe { std::env::remove_var(&key) };
        let expected = game_directory_path()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("artifact.log");
        assert_eq!(redirected_artifact_path(&key, "artifact.log"), expected);

        // An empty value is a mis-quoted shell variable, not a request to write into `""`.
        unsafe { std::env::set_var(&key, "") };
        assert_eq!(redirected_artifact_path(&key, "artifact.log"), expected);
        unsafe { std::env::remove_var(&key) };
    }

    /// The two line shapes the shells wrote before they shared [`ShellLog`], byte for byte.
    #[test]
    fn shell_log_lines_keep_both_shapes() {
        let labelled = ShellLog::new("x.log", Some("er-duel-rules"), ShellLogBase::GameDir);
        assert_eq!(
            labelled.format_line(42, format_args!("attach {}", 7)),
            "[+42ms] er-duel-rules: attach 7\n"
        );
        let bare = ShellLog::new("x.log", None, ShellLogBase::Cwd);
        assert_eq!(
            bare.format_line(0, format_args!("attach {}", 7)),
            "[+0ms] attach 7\n"
        );
    }

    #[test]
    fn shell_log_paths_keep_their_base() {
        let game_dir = ShellLog::new("er-a.log", None, ShellLogBase::GameDir);
        let expected = game_directory_path()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("er-a.log");
        assert_eq!(game_dir.path(), expected);
        // A test build never resolves `Cwd` against the current directory: that is the crate's
        // source directory under `cargo test`.
        let cwd = ShellLog::new("er-b.log", Some("er-b"), ShellLogBase::Cwd);
        let sink = std::env::temp_dir().join(TEST_LOG_SINK_DIR);
        assert_eq!(cwd.path(), sink.join("er-b.log"));
        assert!(sink.is_dir(), "the sink directory was not created");
    }

    /// Every crate whose source names `ShellLogBase::Cwd` must turn on `test-log-sink` in a
    /// `[dev-dependencies]` table, or its tests write their log into `crates/<name>/`.
    #[test]
    fn every_cwd_shell_log_crate_enables_the_test_log_sink() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates directory");
        let mut users = Vec::new();
        let mut missing = Vec::new();
        for entry in fs::read_dir(crates).expect("read crates/") {
            let dir = entry.expect("crates/ entry").path();
            if dir.file_name().is_some_and(|name| name == "er-game-base") {
                continue;
            }
            let src = dir.join("src");
            if !src.is_dir() || !tree_mentions(&src, "ShellLogBase::Cwd") {
                continue;
            }
            users.push(dir.clone());
            let manifest = fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
            if !dev_dependency_enables_sink(&manifest) {
                missing.push(dir.display().to_string());
            }
        }
        // The scan itself must be seeing the tree: five shells used `Cwd` when this was written.
        assert!(
            !users.is_empty(),
            "found no crate using ShellLogBase::Cwd under {}",
            crates.display()
        );
        assert!(
            missing.is_empty(),
            "these crates use ShellLogBase::Cwd but no [dev-dependencies] table enables \
             er-game-base's \"test-log-sink\" feature, so their tests write logs into the crate \
             directory; add `er-game-base = {{ path = \"../er-game-base\", features = \
             [\"test-log-sink\"] }}` under [dev-dependencies] (or the matching \
             [target.'cfg(..)'.dev-dependencies] when the log module is cfg-gated): {missing:?}"
        );
    }

    fn tree_mentions(dir: &Path, needle: &str) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                tree_mentions(&path, needle)
            } else {
                path.extension().is_some_and(|ext| ext == "rs")
                    && fs::read_to_string(&path).is_ok_and(|body| body.contains(needle))
            }
        })
    }

    /// True when some `[dev-dependencies]` or `[target.'..'.dev-dependencies]` table holds an
    /// `er-game-base` entry naming `test-log-sink`.
    fn dev_dependency_enables_sink(manifest: &str) -> bool {
        let mut in_dev_table = false;
        for line in manifest.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_dev_table = line.trim_end_matches(']').ends_with("dev-dependencies");
            } else if in_dev_table
                && line.starts_with("er-game-base")
                && line.contains("\"test-log-sink\"")
            {
                return true;
            }
        }
        false
    }

    #[test]
    fn the_sink_check_reads_both_dev_dependency_table_forms() {
        let plain = "[dependencies]\ner-game-base = { path = \"../er-game-base\" }\n\n\
                     [dev-dependencies]\ner-game-base = { path = \"../er-game-base\", \
                     features = [\"test-log-sink\"] }\n";
        assert!(dev_dependency_enables_sink(plain));
        let target = "[target.'cfg(windows)'.dev-dependencies]\ner-game-base = { path = \
                      \"../er-game-base\", features = [\"test-log-sink\"] }\n";
        assert!(dev_dependency_enables_sink(target));
        // The feature on a normal dependency would reach the release DLL: not accepted.
        let normal = "[dependencies]\ner-game-base = { path = \"../er-game-base\", \
                      features = [\"test-log-sink\"] }\n";
        assert!(!dev_dependency_enables_sink(normal));
        assert!(!dev_dependency_enables_sink(""));
    }

    /// Each shape lands after the identity line, and a second line appends to the first.
    #[test]
    fn shell_log_writes_after_the_identity_line() {
        let dir = std::env::temp_dir().join(format!(
            "er-game-base-shell-log-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::create_dir_all(&dir);
        for (name, label, expected) in [
            (
                "labelled.log",
                Some("er-x"),
                "[+5ms] er-x: one\n[+5ms] er-x: two\n",
            ),
            ("bare.log", None, "[+5ms] one\n[+5ms] two\n"),
        ] {
            let log = ShellLog::new(name, label, ShellLogBase::Cwd);
            let path = dir.join(name);
            log.write_line_to(&path, &log.format_line(5, format_args!("one")));
            log.write_line_to(&path, &log.format_line(5, format_args!("two")));
            let body = fs::read_to_string(&path).expect("log written");
            let (identity, rest) = body.split_once('\n').expect("identity line");
            assert!(identity.starts_with("build git="), "{body:?}");
            assert_eq!(rest, expected);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
