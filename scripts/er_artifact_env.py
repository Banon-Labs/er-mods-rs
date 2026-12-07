"""The one place a launcher learns where this run's artifacts go.

Why this is a module and not five copies
----------------------------------------
The bug that started all of this was a launcher that redirected the autoload debug log and the crash
log out of the game directory, and not the continue trace. One line of env, missing from one array,
and the 11:09 run destroyed the 09:07 run's 5.4 MB `er-quickload-continue-trace.log` -- a whole day's
evidence, gone, with no error anywhere. Copying that array into every Python launcher would have set
the same trap five more times: the next artifact gets added to four of them.

A game-directory artifact is single-slot. `er_game_base::log::begin_fresh_run` renames `<name>` to
`<name>.prev` and truncates on the first write of each process -- One generation -- so two launches
lose the run before last, and several sessions launch concurrently in this repo, which makes that the
normal case rather than a race. Redirecting the writer at launch, into a directory unique to the run,
means two runs never share a path; a copy at teardown cannot help, because by then this run has
already clobbered the previous one's file, and a crashed or killed run never reaches the copy at all.

`scripts/er-artifact-redirect-audit.py` reads the knob table out of the Rust sources and fails when
this table is missing one, so a new DLL artifact cannot quietly stay unredirected.
"""

from __future__ import annotations

import os
from pathlib import Path

# env var -> the filename it takes over. The filename matches the DLL's own game-directory default,
# so a run directory reads exactly like the game directory did.
ARTIFACT_ENV: dict[str, str] = {
    # `ER_QUICKLOAD_AUTOLOAD_DEBUG_PATH` also moves the `portrait-capture-slot*.bin` dumps, which
    # `er-loading-portrait-core` writes beside it (~63 MB on a portrait run).
    "ER_QUICKLOAD_AUTOLOAD_DEBUG_PATH": "er-quickload-autoload-debug.log",
    "ER_QUICKLOAD_CRASH_LOG_PATH": "er-quickload-crash-log.txt",
    "ER_QUICKLOAD_TRACE_CONTINUE_PATH": "er-quickload-continue-trace.log",
    "ER_QUICKLOAD_TELEMETRY_PATH": "er-quickload-telemetry.json",
    "ER_QUICKLOAD_INPUT_TRACE_PATH": "er-quickload-input-trace.jsonl",
    "ER_QUICKLOAD_BOOTSTRAP_PATH": "er-quickload-bootstrap.jsonl",
    "ER_QUICKLOAD_BOOTSTRAP_STATE_PATH": "er-quickload-bootstrap-state.json",
    "ER_QUICKLOAD_PROFILE_PATH": "er-quickload-profile.jsonl",
    # The other shells' artifacts. The reload trace is the largest producer in the repo
    # (~655 MB/hour).
    "ER_QUICKLOAD_RELOAD_TRACE_PATH": "er-reload-trace.log",
    "ER_QUICKLOAD_INPUT_HARNESS_LOG_PATH": "er-input-harness.log",
    "ER_QUICKLOAD_INVASION_WARP_LOG_PATH": "er-invasion-warp.log",
    "ER_QUICKLOAD_INVASION_WARP_TELEMETRY_PATH": "er-invasion-warp-telemetry.json",
    "ER_QUICKLOAD_INVASION_WARP_RUN_PATH": "er-invasion-warp-run.json",
    "ER_QUICKLOAD_INPUT_HARNESS_PHASES_PATH": "er-input-harness-phases.jsonl",
    "ER_QUICKLOAD_DIAG_HARNESS_PATH": "er-diag-harness.log",
    "ER_QUICKLOAD_TIMESERIES_PATH": "er-telemetry-timeseries.jsonl",
    # Zero generations kept in the game directory (a bare `fs::write`), so the previous run's dump
    # is gone the instant this one writes.
    "ER_QUICKLOAD_CPU_PROFILE_PATH": "er-cpu-profile.txt",
    # The badge shell's log.
    "ER_QUICKLOAD_ARMAMENT_ICONS_PATH": "er-armament-icons.log",
    # The standalone portrait shell's run log and crash log, one knob each, because
    # `run-portrait-dll-standalone-smoke.sh` reads them for different verdicts.
    "ER_QUICKLOAD_LOADING_PORTRAIT_PATH": "er-loading-portrait.log",
    "ER_QUICKLOAD_LOADING_PORTRAIT_CRASH_LOG_PATH": "er-loading-portrait-crash-log.txt",
    # The standalone crash-logging shell's four files, the output least reproducible by a rerun.
    "ER_QUICKLOAD_CRASH_LOGGING_LOG_PATH": "er-crash-log.txt",
    "ER_QUICKLOAD_CRASH_LOGGING_LATEST_PATH": "er-crash-latest.txt",
    "ER_QUICKLOAD_CRASH_LOGGING_BREADCRUMB_PATH": "er-crash-breadcrumb-latest.txt",
    "ER_QUICKLOAD_CRASH_LOGGING_MODULES_PATH": "er-crash-modules.txt",
    # The save-census shell's run log and its telemetry, both read back by
    # `run-save-census-probe.sh`. The telemetry is the run-stopping oracle for a save-suppression
    # proof (`escaped_write_sites` must be empty), published with a write-tmp-then-rename, so it
    # keeps no previous generation.
    "ER_QUICKLOAD_SAVE_DISABLE_LOG_PATH": "er-save-disable.log",
    "ER_QUICKLOAD_SAVE_DISABLE_TELEMETRY_PATH": "er-save-disable-telemetry.json",
    # The build importer's whole report -- what it fetched, what it planned, every item it granted
    # or could not, and the share link the export side produces. Written by
    # `er-build-import-runtime`, which both the
    # standalone `er-build-import` shell and the product's `Load Build from URL` row drive, so the
    # file exists for runs that load either one.
    "ER_QUICKLOAD_BUILD_IMPORT_LOG_PATH": "er-build-import.log",
    # er-quit-menu's log: the crash log's module backtrace names the shell, only the shell's own log
    # names the pointer it died on.
    "ER_QUICKLOAD_QUIT_MENU_LOG_PATH": "er-quit-menu.log",
    "ER_QUICKLOAD_FOCUS_INPUT_LOG_PATH": "er-focus-input.log",
    # er-cel-shade's telemetry: its stats, the decoded pixel probe and the hook timings, replaced
    # once a second with a write-tmp-then-rename, so the game-directory copy keeps no previous
    # generation at all. It is what the shader editor's probe check and window A/B proof read.
    "ER_QUICKLOAD_CEL_SHADE_TELEMETRY_PATH": "er-cel-shade-telemetry.json",
    # er-render-scale's telemetry: the divisor asked for and in force, the size the game drew and
    # whether it is exact, the GPU time and the menu's input capture, replaced once a second the
    # same way. It is what `check-render-scale-probe.py` reads.
    "ER_QUICKLOAD_RENDER_SCALE_TELEMETRY_PATH": "er-render-scale-telemetry.json",
}

# The name a watcher reads to find this run's artifacts. A reader still on the fixed game-directory
# path finds nothing for a redirected run and reports a perfectly healthy run as silent -- a false
# negative that looks exactly like a failed feature, which is the more dangerous half of this change.
RUN_ARTIFACT_DIR_ENV = "ER_RUN_ARTIFACT_DIR"


def artifact_env(directory: str | os.PathLike[str]) -> dict[str, str]:
    """Every redirect for a run whose artifacts live in `directory`, plus the watcher's pointer."""
    home = Path(directory)
    env = {name: str(home / filename) for name, filename in ARTIFACT_ENV.items()}
    env[RUN_ARTIFACT_DIR_ENV] = str(home)
    return env


def artifact_source_dirs(
    game_dir: str | os.PathLike[str], prefer: str | os.PathLike[str] | None = None
) -> list[Path]:
    """Every directory a reader should look in, in priority order.

    The redirect first, then the game directory -- because the env has to survive `launch.sh` -> me3
    -> Proton, and when it does not the DLL falls back to the game directory rather than writing
    nowhere. A reader that knows only one of the two calls a healthy run silent half the time, and
    "the DLL wrote nothing" is indistinguishable from "the feature is broken" in a report.

    `prefer` is the run directory a caller already knows, and it beats the environment because it is
    the stronger evidence. A shell launcher passes the redirects to the game with an `env VAR=... me3`
    prefix, which does not put them in the launcher's own environment -- so a monitor started as a
    sibling of that launch inherits nothing and would fall back to the game directory while the DLL
    writes somewhere else. Every such monitor is handed `--artifact-dir`; that is what to pass here.
    """
    redirected = os.environ.get(RUN_ARTIFACT_DIR_ENV)
    if not redirected:
        telemetry = os.environ.get("ER_QUICKLOAD_TELEMETRY_PATH")
        redirected = str(Path(telemetry).parent) if telemetry else None
    ordered = [prefer, redirected, str(game_dir)]
    seen: list[Path] = []
    for entry in ordered:
        if entry is None:
            continue
        path = Path(entry)
        if path not in seen:
            seen.append(path)
    return seen


def resolve_artifact_dir(
    game_dir: str | os.PathLike[str], prefer: str | os.PathLike[str] | None = None
) -> Path:
    """The single directory a reader should treat as this run's own."""
    return artifact_source_dirs(game_dir, prefer)[0]


def resolve_artifact(
    name: str,
    game_dir: str | os.PathLike[str],
    prefer: str | os.PathLike[str] | None = None,
    newer_than: float | None = None,
) -> Path:
    """This run's copy of `name`: the redirect if it exists on disk, else the game-directory copy.

    Existence decides, not configuration. The redirect is set from the launcher's side; whether the
    DLL honoured it depends on the environment surviving the whole launch chain, and returning a
    path that is not there would make a healthy run look silent.

    `newer_than` is the other half of that, and it is not optional for a reader that resolves at
    launch time. The game-directory copy of a redirected artifact is the previous run's file, sitting
    on disk with its final contents, and it exists for the whole window between the launcher starting
    the watcher and the DLL writing the redirect for the first time -- a couple of seconds. A reader
    that resolves inside that window binds to the last run's answers and never looks again.

    Measured 2026-08-31, run wedge-writers-20260831-a: the same-character watcher resolved at t=0,
    fell through to the game directory, read `system_quit_continue_confirm_fresh_deser_count = 2` and
    `oracle_player_present = true` from a run that had ended, declared "epoch 2: WORLD-STABLE reached"
    at elapsed 0.0s, wrote no switch-control file, and tore down a game that had not finished booting.
    The report said `NEVER ARMED ... Trigger never invoked`, which is true and reads as a product
    failure. The same shape explains a frozen-telemetry verdict: a stale file's mtime never changes,
    so a watcher bound to one reports `TELEMETRY_FROZEN_HUNG` against a perfectly healthy game.

    So pass the run's own start time and RE-resolve until it returns something: a candidate older
    than the run cannot be this run's, and returning the run directory's not-yet-existing path is the
    honest answer -- the caller reads nothing and waits, instead of reading someone else's evidence.
    """
    candidates = artifact_source_dirs(game_dir, prefer)
    for directory in candidates:
        candidate = directory / name
        try:
            if newer_than is not None and candidate.stat().st_mtime < newer_than:
                continue
        except OSError:
            continue
        if candidate.exists():
            return candidate
    return candidates[0] / name


def resolve_telemetry(
    name: str,
    env_var: str,
    explicit: Path | None = None,
    artifact_dir: Path | None = None,
    *,
    game_dir: Path | None = None,
    run_state_root: Path | None = None,
) -> Path:
    """Where this run's copy of a once-a-second telemetry file `name` (redirected by `env_var`) is.

    An explicit path wins, then a run directory the caller names, then the launcher's own redirect.
    Otherwise the newest copy among every run directory and the game directory: the DLL rewrites
    its file once a second, so the newest one is the run that is writing now, and an older copy is
    a finished run's last word. `game_dir` and `run_state_root` default to er_run_lib's (imported
    here rather than at the top, so loading this module still pulls in nothing).
    """
    if explicit is not None:
        return explicit
    if game_dir is None or run_state_root is None:
        import er_run_lib

        game_dir = er_run_lib.game_dir() if game_dir is None else game_dir
        run_state_root = er_run_lib.RUN_STATE_ROOT if run_state_root is None else run_state_root
    if artifact_dir is not None:
        return resolve_artifact(name, game_dir, prefer=artifact_dir)
    if os.environ.get(env_var):
        return Path(os.environ[env_var])
    candidates = []
    if os.environ.get(RUN_ARTIFACT_DIR_ENV):
        candidates.append(Path(os.environ[RUN_ARTIFACT_DIR_ENV]) / name)
    if run_state_root.is_dir():
        candidates.extend(run_state_root.glob(f"*/{name}"))
    candidates.append(game_dir / name)
    newest: tuple[float, Path] | None = None
    for candidate in candidates:
        try:
            mtime = candidate.stat().st_mtime
        except OSError:
            continue
        if newest is None or mtime > newest[0]:
            newest = (mtime, candidate)
    return newest[1] if newest is not None else game_dir / name


def selftest() -> int:
    """`resolve_telemetry`'s order, on temporary directories and a scrubbed environment."""
    import tempfile

    failures = []
    name, env_var = "t.json", "ER_ARTIFACT_ENV_SELFTEST_TELEMETRY_PATH"
    saved = {k: os.environ.pop(k, None) for k in (env_var, RUN_ARTIFACT_DIR_ENV, "ER_QUICKLOAD_TELEMETRY_PATH")}
    try:
        with tempfile.TemporaryDirectory() as tmp:
            game, runs, run_dir = Path(tmp, "game"), Path(tmp, "runs"), Path(tmp, "runs", "r2")
            game.mkdir()
            Path(runs, "r1").mkdir(parents=True)
            run_dir.mkdir()

            def resolve(*args):
                return resolve_telemetry(name, env_var, *args, game_dir=game, run_state_root=runs)

            def case(label, ok):
                if not ok:
                    failures.append(label)

            case("nothing on disk falls back to the game directory", resolve() == game / name)
            case("an explicit path wins", resolve(Path("/x.json"), run_dir) == Path("/x.json"))
            (game / name).write_text("{}")
            os.utime(game / name, (1000, 1000))
            (runs / "r1" / name).write_text("{}")
            os.utime(runs / "r1" / name, (2000, 2000))
            case("the newest copy wins", resolve() == runs / "r1" / name)
            case("a named run dir without a copy falls through to the game copy",
                 resolve(None, run_dir) == game / name)
            os.environ[env_var] = "/redirected.json"
            case("the launcher's redirect beats the newest copy", resolve() == Path("/redirected.json"))
            case("a named run dir beats the redirect", resolve(None, runs / "r1") == runs / "r1" / name)
    finally:
        for key, value in saved.items():
            os.environ.pop(key, None)
            if value is not None:
                os.environ[key] = value
    for label in failures:
        print(f"FAIL {label}")
    print("selftest: " + ("FAILED" if failures else "ok"))
    return 1 if failures else 0


if __name__ == "__main__":
    import sys

    sys.exit(selftest() if sys.argv[1:] == ["--selftest"] else (print("usage: er_artifact_env.py --selftest") or 2))
