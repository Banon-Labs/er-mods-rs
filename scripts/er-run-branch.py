#!/usr/bin/env python3
"""Launch Elden Ring with the DLLs this branch changed, on a random decoded character.

Pipeline, in order, each step refusing rather than guessing:

  1. Garbage-collect dead runs. Cleanup is guaranteed by this step, not by the reaper.
  2. Steam PREFLIGHT via scripts/steam-running.sh. With Steam down the game still boots, but
     into a different environment (wineprefix, save dir, account id), so the logs land
     elsewhere and the run is not representative.
  3. Closure -- scripts/er-dll-closure.py. Refuses on a conflict it cannot rank.
  4. Provenance -- scripts/er-dll-provenance.py per selected DLL. A DLL with no provenance,
     or whose recorded source hash no longer matches this tree, is stale and stops the run.
     Nothing here builds: this tool's contract is that the DLL is already fresh, and if it is
     not, it says so loudly.
  5. Save -- scripts/er-pick-save.py. Random, but DECODED FIRST: the character's name, level
     and slot are known and printed before anything launches (AGENTS.md's Autoload Identity
     Launch Gate). `--seed` reproduces a pick exactly.
  6. Stage -- a temp .me3 plus a DLL-adjacent sidecar toml. The game-directory er-quickload.toml
     is never written.
  7. Launch -- ~/Elden/launch.sh with ME3_PROFILE, detached into its own session, and with every
     DLL artifact redirected into this run's own directory (ARTIFACT_ENV). A game-directory log is
     single-slot; two launches and the run before last is gone.
  8. Testimony -- the block is printed only after the DLL says, in its own debug log, that it
     loaded and read this run's sidecar. Otherwise a failed block is printed and the run is
     cleaned up.
  9. REAP -- a detached reaper removes the staged files when the game exits. It removes what the
     run staged, never what the run WROTE: the artifact directory survives.

Why the block waits for the DLL rather than the window
------------------------------------------------------
"The process started" is a weak claim -- me3 spawns through Proton and a crashing game is
briefly alive. "The window is up" is a strong claim but minutes away, well past the shell
budget. The DLL's own `runtime-config: loaded ... sidecar=...` line lands at DllMain, within
seconds, and proves three things at once: the process is up, our DLL is in it, and it read
our config. So the block cannot be printed for a run that did not really happen -- which
matters because a copy-pasted block is a promise to whoever reads it.

The block deliberately claims nothing about the window, the world, or readiness. `--status`
re-checks those later, honestly, once they exist.

Usage:
    python3 scripts/er-run-branch.py                      # random save, ersc loaded
    python3 scripts/er-run-branch.py --seed 4242          # reproduce a pick
    python3 scripts/er-run-branch.py --vanilla            # no ersc; .sl2 saves only
    python3 scripts/er-run-branch.py --default-save       # the player's own APPDATA save, the
                                                          # character its Continue would load
    python3 scripts/er-run-branch.py --monitor DP-1       # move the ER window when it appears
    python3 scripts/er-run-branch.py --dry-run            # stage and report, launch nothing
    python3 scripts/er-run-branch.py --with <pkg> --stamp-only   # stamp `HEAD` for a push, then close
    python3 scripts/er-run-branch.py --status <run-id>
    python3 scripts/er-run-branch.py --selftest
"""

from __future__ import annotations

import argparse
import json
import os
import re
import random
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import er_run_lib  # noqa: E402
from er_artifact_env import ARTIFACT_ENV  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = REPO_ROOT / "scripts"
LAUNCHER = Path.home() / "Elden" / "launch.sh"
PROFILE_DIR = Path.home() / "Elden"
AUTOLOAD_LOG_NAME = "er-quickload-autoload-debug.log"
# me3's own stdout/stderr for the run, kept beside the run state (see the Popen that writes it).
LAUNCHER_LOG_NAME = "me3-launcher.log"

# Every per-run artifact goes into this run'S own directory, keyed by the run id this tool already
# mints. A game-directory artifact is single-slot, not a log that accumulates: `er_game_base::log::
# begin_fresh_run` renames `<name>` to `<name>.prev` and truncates on the DLL's first write, one
# generation only, so two launches lose the run before last (several sessions launch concurrently
# here). Copying the files out at teardown would not fix that: by teardown this run has already
# clobbered the previous one's file, and a crashed or killed run never reaches teardown.
#
# The table lives in `scripts/er_artifact_env.py`, shared with every Python launcher. Add a new
# artifact there, once;
# `scripts/er-artifact-redirect-audit.py` fails when a knob the DLLs honour is missing from it, and
# this tool's own selftest asserts `ARTIFACT_ENV` covers every knob the audit finds in the Rust.

# `AUTOLOAD_LOG_NAME` above belongs to this DLL and no other. The sidecar-testimony contract is only
# available when it is loaded, because it is the only shell that reads the sidecar at all.
PRODUCT_DLL_NAME = "er_quickload.dll"

EXIT_OK = 0
EXIT_ERROR = 1
EXIT_NO_TESTIMONY = 4

# Each wait is one bounded slice, re-armed until a wall-clock deadline, so no single call
# approaches the 30s shell ceiling.
#
# The budget is wall-clock and not a count of slices: a slice ends on any inotify event in the
# game directory, which sees dozens of writes a second during boot.
TESTIMONY_SLICE_SECONDS = 4.0
# Launch -> DLL attach is 3.3-4.1s, median 3.7s (measured 2026-09-04 over 11 runs: the run id is
# the launch time and the crash-logging breadcrumb's mtime is the attach). 90s is a margin for a
# slow first-run shader compile, because a false `DID NOT START` is expensive.
# This budget is the wait for the first sign of life, not a runtime cap -- the run's own idle/stall
# backstop is `.auto/runtime_timeout_cap_seconds` (300s) and is untouched by this. It is also not a
# subprocess timeout, so it is outside `scripts/check-no-timeouts.py`'s 30s ceiling; `SUBPROCESS_TIMEOUT`
# below is the one that ceiling governs and it stays where it is. A launch waited on for this long
# must be run in the background by the caller, since an agent shell is capped at 30s.
TESTIMONY_BUDGET_SECONDS = 90.0
SUBPROCESS_TIMEOUT = 28

# `--stamp-only`: a run launched only so `scripts/check-runtime-evidence.sh` can pass for the tip
# before a push. The budget is the wait for the stamp, measured from the launch block; the game is
# closed when it lands or when the budget runs out, whichever is first.
STAMP_BUDGET_SECONDS = 120.0
# One wait between evidence checks, re-armed until the budget is spent. It returns early on any
# write in the watched directories, which is when a stamp can have appeared.
STAMP_SLICE_SECONDS = 4.0
EXIT_NO_STAMP = 5
# How long a WEDGED reading must hold before the stamp-only close believes it. er_quickload writes
# its `build git=` stamp at attach, inside the loader, so the stamp lands at the start of boot and
# the health check that follows samples a booting game. Run br-20261214-004942-1287 showed what
# boot can look like: er_quickload's DllMain logged at 16:49:47.50 and nothing more until
# 16:50:06.70, a 19.2 s stall with the main thread in `D wait_for_response` and 0 CPU ticks in the
# 3 s sample, so one sample read HUSK and the healthy game was left up (minutes later: 137 threads,
# 658 ticks, running). A real wedge stays wedged for the whole window; a boot stall does not.
STAMP_WEDGE_CONFIRM_SECONDS = 60.0


# The cdylib that actually presses buttons. `--harness-drive` selects a phase table inside it, so
# the flag is meaningless when this package is not in the closure.
HARNESS_PACKAGE = "er-input-harness"


def run_artifact_env(artifact_dir: Path, harness_drive: str | None) -> dict[str, str]:
    """The environment that points one run's DLL inputs and outputs at its own directory.

    Split out from the launch path so the selftest can check it without a game.
    """
    artifact_env = {env: str(artifact_dir / name) for env, name in ARTIFACT_ENV.items()}
    # Named once, for the watchers (`scripts/er-user-session-watch.py` and the other observers): with
    # the redirect the game directory holds nothing for this run.
    artifact_env["ER_RUN_ARTIFACT_DIR"] = str(artifact_dir)

    # The live command file (crates/er-input-harness/src/repl.rs), pointed at this run's directory
    # whether or not a drive was asked for. `crate::repl::on_frame` runs above every early return in
    # the harness's frame hook (`on_frame` in crates/er-input-harness/src/drive.rs), the Passive one
    # included, so a session with nothing driving it can still be asked questions; the session most
    # worth asking is a derailed one, which has no drive left. Keying this on --harness-drive left
    # the harness reading the game directory, where the question was never written. Measured on
    # br-20260911-164202-c4da: its nav_to_optionsetting derail could not be followed up because the
    # only path to `grid` ran through a flag the run did not carry.
    artifact_env["ER_HARNESS_CMD_PATH"] = str(artifact_dir / "er-harness-cmd.txt")

    # The markers must be named, not just written. `redirected_artifact_path` falls back to the game
    # directory when its env var is unset, so markers dropped in this run's directory are invisible
    # unless the variable points at them (the harness then logs `drive: mode='passive' phases=0`).
    # These are deliberately not in ARTIFACT_ENV: that set is the DLL's output redirect and its
    # selftest asserts an exact match against what the DLLs honour, while these are inputs.
    if harness_drive:
        artifact_env["ER_HARNESS_DRIVE_MODE_PATH"] = str(
            artifact_dir / "er-harness-drive-mode.txt"
        )
        artifact_env["ER_HARNESS_FORCE_DRIVE_PATH"] = str(
            artifact_dir / "er-harness-force-drive.txt"
        )
    return artifact_env


def harness_drive_refusal(harness_drive: str | None, packages: list[str]) -> str | None:
    """Why this run cannot drive input, or `None` when it can.

    Split out from the launch path so it is testable without a closure, a build or a game.
    """
    if not harness_drive or HARNESS_PACKAGE in packages:
        return None
    return (
        f"--harness-drive {harness_drive} was requested, but {HARNESS_PACKAGE} is not in this\n"
        "run's profile, so nothing would drive the input and the run would look passive.\n"
        "\nRelaunch with the harness pinned and the drive declared:\n"
        f"  python3 scripts/er-run-branch.py --agent-driven --with {HARNESS_PACKAGE} "
        f"--harness-drive {harness_drive}"
    )


def game_dir() -> Path:
    return er_run_lib.game_dir()


def target_dir() -> Path:
    return REPO_ROOT / "target/x86_64-pc-windows-msvc/release"


def run_script(script: str, *args: str) -> tuple[int, str, str]:
    proc = subprocess.run(
        [sys.executable, str(SCRIPTS / script), *args],
        text=True,
        capture_output=True,
        timeout=SUBPROCESS_TIMEOUT,
        cwd=REPO_ROOT,
    )
    return proc.returncode, proc.stdout, proc.stderr


# A save root on a systemd automount (`x-systemd.automount`, e.g. the CIFS share under
# /mnt/net/librus-home, idle-unmounted after 300 s) blocks its first access while the mount runs.
# Measured: "CIFS: Attempting to mount //LibrusNovus.local/home" at 12:39:17, the er-pick-save step
# killed by its 28 s bound at 12:39:45, the same command 0.08 s right after. So the root is listed
# first under its own budget, and the picker step keeps its 28 s bound for decoding only.
#
# Killing a blocked probe does not cancel the mount: systemd owns the mount job, so the next probe
# finds it further along. Each probe is one bounded slice; the budget is wall-clock, and the last
# slice can run past it by at most one slice.
SAVE_ROOT_PROBE_SLICE_SECONDS = 20
SAVE_ROOT_MOUNT_BUDGET_SECONDS = 120.0
SAVE_ROOT_PROBE = "import os, sys; os.listdir(sys.argv[1])"


def probe_save_root(path: Path) -> None:
    """List `path` in a child, raising `subprocess.TimeoutExpired` while it still blocks.

    A child, not this process: a listing stuck on a mounting share cannot be interrupted in-process.
    How the listing ends (found, missing, refused) is not judged here; er-pick-save reports that.
    """
    subprocess.run(
        [sys.executable, "-c", SAVE_ROOT_PROBE, str(path)],
        capture_output=True,
        timeout=SAVE_ROOT_PROBE_SLICE_SECONDS,
    )


def await_save_root(path: Path, probe=probe_save_root, clock=time.monotonic) -> int:
    """Wait until listing `path` stops blocking; return the number of probes it took.

    Raises RuntimeError naming the root when it is still blocking after the budget.
    """
    deadline = clock() + SAVE_ROOT_MOUNT_BUDGET_SECONDS
    probes = 0
    while True:
        probes += 1
        try:
            probe(path)
            return probes
        except subprocess.TimeoutExpired:
            if clock() >= deadline:
                raise RuntimeError(
                    f"the save root {path} still blocked after {probes} listings of "
                    f"{SAVE_ROOT_PROBE_SLICE_SECONDS}s ({SAVE_ROOT_MOUNT_BUDGET_SECONDS:.0f}s "
                    "budget): a network or automounted filesystem that never finished mounting"
                ) from None


def companion_artifacts(packages: list[str]) -> list[tuple[str, str]]:
    """`(package, file)` of every executable a shell in `packages` spawns beside it.

    `scripts/me3-dll-list.py --companions` names them: today `er-shader-compiler.exe`, which
    er_cel_shade.dll starts as the shader editor's compiler. A launch verifies their provenance as
    it verifies the DLLs', because a helper left from an earlier build fails the DLL's build-id
    handshake and leaves the editor with no compiler -- evidence for code that is not the code
    under test, the same as a stale DLL.
    """
    code, out, err = run_script("me3-dll-list.py", "--companions")
    if code != 0:
        raise RuntimeError(f"me3-dll-list.py --companions failed: {err.strip() or out.strip()}")
    wanted = set(packages)
    found: list[tuple[str, str]] = []
    for line in out.splitlines():
        shell, _, rest = line.strip().partition(":")
        package, _, artifact = rest.partition(":")
        if shell in wanted and package and artifact and (package, artifact) not in found:
            found.append((package, artifact))
    return found


# A booting Elden Ring took 17 X11 client slots before the server cut it off mid-boot, so it
# wants more than that. This is the refusal threshold, not the game's measured appetite.
X11_CLIENTS_REQUIRED = 40


# Where a fetched file is also looked for besides the shell's own directory, relative to the game
# directory: er_cel_shade.dll looks for dxcompiler.dll beside itself and then in
# `<Game>/er-shader-editor/compiler/` (`search_directories` in
# crates/er-cel-shade/src/editor/compiler.rs).
FETCHED_ALSO_AT = {"dxcompiler.dll": Path("er-shader-editor") / "compiler"}


def fetched_files(packages: list[str]) -> list[tuple[str, str, str]]:
    """`(shell, file, fetch script)` of every file a shell in `packages` needs beside it that
    nothing here builds: `scripts/me3-dll-list.py --fetched`, today er_cel_shade.dll's
    dxcompiler.dll, which `er-build-dlls.sh` fetches after building the shell."""
    code, out, err = run_script("me3-dll-list.py", "--fetched")
    if code != 0:
        raise RuntimeError(f"me3-dll-list.py --fetched failed: {err.strip() or out.strip()}")
    wanted = set(packages)
    found: list[tuple[str, str, str]] = []
    for line in out.splitlines():
        shell, _, rest = line.strip().partition(":")
        artifact, _, script = rest.partition(":")
        if shell in wanted and artifact and script:
            found.append((shell, artifact, script))
    return found


def missing_fetched(packages: list[str]) -> list[str]:
    """Why each fetched file of `packages` is not where its shell will look, one line each: the
    fetch script's own `--check --require` verdict beside the DLL, where `er-build-dlls.sh` puts
    it, and then at its `FETCHED_ALSO_AT` place in the game directory. Empty when every one is
    the pinned file in one of them."""
    problems: list[str] = []
    for shell, artifact, script in fetched_files(packages):
        places = [target_dir()]
        also = FETCHED_ALSO_AT.get(artifact)
        if also is not None:
            places.append(game_dir() / also)
        verdicts = []
        for place in places:
            code, out, err = run_script(script, "--check", "--require", "--dest", str(place))
            if code == 0:
                break
            verdicts.append((err or out).strip())
        else:
            problems.append(
                f"{shell} has no {artifact} it can load ({len(places)} places looked at):\n"
                + "\n".join(verdicts)
                + f"\n  Fetch it: python3 {SCRIPTS / script} --dest {target_dir()}"
            )
    return problems


def steam_ensure_signed_in() -> tuple[bool, str]:
    """Start Steam if it is down and wait for it to sign in, through the sanctioned helper.

    A bare `pgrep -x steam` is guarded, and a running client is not enough: one that lost its
    session keeps running while logged off. The helper reads the logon state from Steam's log.
    """
    helper = SCRIPTS / "steam-running.sh"
    if not helper.is_file():
        return True, "steam-running.sh absent"
    proc = subprocess.run(
        ["bash", str(helper), "--ensure"], capture_output=True, text=True, timeout=30
    )
    return proc.returncode == 0, proc.stdout.strip()


def x11_headroom() -> tuple[int, str]:
    """How many more X11 clients can connect, and who holds the rest.

    Wine opens one X11 connection per thread. When the server is at its client ceiling the game's
    early threads connect and a later one gets `NULL` from `XOpenDisplay`, which winex11
    dereferences inside `vkCreateSwapchainKHR`. The window is black, the process exits, and
    nothing is written anywhere -- so the failure reads as a bad DLL build. On 2026-09-14 it cost
    eight launches and a bisect against DLLs that were never involved. Returns `(-1, "")` when the
    probe cannot run, which is not a refusal: an unmeasurable server is not a starved one.
    """
    probe = SCRIPTS / "x11-client-headroom.py"
    if not probe.is_file():
        return -1, ""
    try:
        proc = subprocess.run(
            [sys.executable, str(probe), "--required", str(X11_CLIENTS_REQUIRED)],
            capture_output=True,
            text=True,
            timeout=SUBPROCESS_TIMEOUT,
        )
    except (OSError, subprocess.SubprocessError):
        return -1, ""
    found = re.search(r"(\d+) more clients can connect", proc.stdout)
    if not found:
        return -1, ""
    return int(found.group(1)), proc.stdout.strip()


def normalize_path(value: str) -> str:
    """Compare a Wine-reported path with a Linux one: `Z:\\home\\x` and `/home/x` are the same file."""
    text = value.strip().replace("\\", "/").lower()
    if len(text) > 1 and text[1] == ":":
        text = text[2:]
    return text


def parse_loaded_line(line: str) -> dict[str, str]:
    """Pull `key=value` pairs out of a `runtime-config: loaded ...` line."""
    fields: dict[str, str] = {}
    for token in ("sidecar", "save_file", "slot"):
        marker = f"{token}="
        start = line.find(marker)
        if start < 0:
            continue
        rest = line[start + len(marker) :]
        # Values are space-separated; a path with spaces would break this, and the tokens we
        # need (sidecar, slot) are tool-generated and space-free by construction.
        fields[token] = rest.split(" ")[0]
    return fields


class LogTail:
    """Read only what a run appended, surviving the DLL's startup log rotation.

    The DLL renames `<log>` to `<log>.prev` at startup, so an offset alone would either miss
    the new file or replay the old one. Remembering the inode as well makes "everything since
    launch" exact in both cases.
    """

    def __init__(self, path: Path) -> None:
        self.path = path
        try:
            stat = path.stat()
            self.inode, self.offset = stat.st_ino, stat.st_size
        except OSError:
            self.inode, self.offset = None, 0

    def new_text(self) -> str:
        try:
            stat = self.path.stat()
        except OSError:
            return ""
        # Two distinct rotations to survive:
        #  * replaced -- new inode, so read the whole new file;
        #  * truncated in place -- same inode, size drops below our offset. Seeking to the old
        #    offset then lands past EOF and reads nothing, so the DLL's startup lines are
        #    invisible and the run is reported "silent" while it is in fact running perfectly.
        rotated = stat.st_ino != self.inode or stat.st_size < self.offset
        start = 0 if rotated else self.offset
        try:
            with self.path.open("rb") as handle:
                handle.seek(min(start, stat.st_size))
                data = handle.read()
        except OSError:
            return ""
        # A line is evidence only once it is terminated. The DLL's `runtime-config: loaded` line
        # is ~540 bytes and is not written atomically, so a read landing mid-write returns a prefix
        # with the `sidecar=` field still unwritten, which reads like a DLL that named no sidecar.
        # Hand back only whole lines; the fragment arrives complete on the next poll.
        end = data.rfind(b"\n")
        if end < 0:
            return ""
        return data[: end + 1].decode("utf-8", errors="replace")


WatchSet = er_run_lib.WatchSet


def await_testimony(tails: list[LogTail], sidecar: Path, launcher_pid: int) -> dict:
    """Block until the DLL states it loaded this run's sidecar. Event-driven, never a sleep.

    Returns a verdict dict with `status`:
      confirmed      -- the DLL named our sidecar; this run is what it says it is.
      wrong-sidecar  -- the DLL loaded and logged, but named a different sidecar (or none).
                        Completely different from silence: the game is running our DLL, it just
                        ignored the overlay, so the character on screen is not the one picked.
                        Conflating the two sends you hunting a launch failure that did not happen.
      silent         -- no `runtime-config: loaded` line at all within the window.

    Several tails, on purpose. This run redirects the autoload debug log into its own artifact
    directory (see ARTIFACT_ENV), so that is where the testimony should land. But the redirect rides
    an environment variable through `launch.sh` -> me3 -> the Proton compat tool -> the game, and if
    any link drops it the DLL falls back to the game directory and logs there instead. Watching only
    the redirected path would then report a perfectly healthy run as silent -- the exact false
    negative this gate has produced twice before, for different reasons. So watch both, and let the
    verdict say which one spoke.
    """
    wanted = normalize_path(str(sidecar))
    seen: dict | None = None
    deadline = time.monotonic() + TESTIMONY_BUDGET_SECONDS
    with WatchSet([tail.path.parent for tail in tails]) as watch:
        while True:
            for tail in tails:
                for line in tail.new_text().splitlines():
                    if "runtime-config: loaded" not in line:
                        continue
                    fields = parse_loaded_line(line)
                    reported = normalize_path(fields.get("sidecar", ""))
                    if reported and reported == wanted:
                        return {
                            "status": "confirmed",
                            "line": line.strip(),
                            "log": str(tail.path),
                            **fields,
                        }
                    seen = {
                        "status": "wrong-sidecar",
                        "line": line.strip(),
                        "log": str(tail.path),
                        **fields,
                    }
            if seen:
                # The DLL has spoken and it did not name our file. Waiting longer cannot change
                # that -- it reads its config once, at DllMain.
                return seen
            if not er_run_lib.process_alive(launcher_pid):
                return {"status": "silent", "launcher_exited": True}
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return {"status": "silent", "launcher_exited": False}
            slice_seconds = min(TESTIMONY_SLICE_SECONDS, remaining)
            if not watch.available:
                # No inotify: fall back to the launcher-exit wait, which still blocks on an
                # event rather than spinning, and re-read afterwards.
                er_run_lib.wait_for_exit(launcher_pid, slice_seconds)
            else:
                watch.wait(slice_seconds)


def testimony_candidates(game_dir_path: Path):
    """Every file a shell might write to prove it is alive -- `.log` and `.txt`.

    `.log` alone was a false negative with teeth: `er_crash_logging.dll` writes only `.txt`
    (`er-crash-log.txt`, `er-crash-latest.txt`, `er-crash-modules.txt`), so a DLL set whose only
    logging shell was the crash logger could run for minutes, catch a fatal exception, write a full
    record -- and still be reported as `ELDEN RING DID NOT START`. The suffix a shell picks is not a
    contract anywhere; it is whatever its author typed.
    """
    for suffix in ("*.log", "*.txt"):
        yield from game_dir_path.glob(suffix)


def await_any_dll_log(watch_dirs, launcher_pid: int, started_at: float) -> dict:
    """Weaker witness, for a run whose DLL set does not include the product shell.

    Why this exists. The sidecar line proves three things at once -- process up, our DLL in it,
    our config read -- but only `er_quickload.dll` writes it, because it is the only shell that
    reads the sidecar. Once the launcher/watchdog/guard work merged to main, the closure started
    selecting DLL sets that legitimately exclude that shell, and the gate went on waiting for a
    witness the run never loaded. It then condemned a perfectly healthy game: run
    br-20260817-184836-d6a7 printed `ELDEN RING DID NOT START` while `eldenring.exe` was up and
    the invasion DLL was heartbeating into its own log.

    So when the strong witness is unavailable, ask a weaker question honestly rather than a
    strong one wrongly: has any log next to the executable gained bytes since we launched? That
    proves the process is up and one of our shells is running in it. It does not prove which
    sidecar was read, and the caller must not claim that it does.

    Matching is by mtime rather than by a DLL-name -> log-name table on purpose: those names do
    not follow a convention (`er_net_effects.dll` writes `er-net-effects.log`,
    `er_invasion_warp.dll` writes `er-invasion-warp.log`), so a table would be a second
    source of truth that silently rots every time a shell is added.

    Several directories, not one, and the reason is this tool's own success. Every artifact knob
    it sets moves a DLL's log out of the game directory and into the run directory -- which is the
    point -- so watching only the game directory means the better this redirect gets, the blinder
    this witness becomes. It went fully blind on 2026-09-04, the day `er_crash_logging` gained its
    knobs: a run whose only shell was the crash logger wrote all four of its files into the run
    directory, the game directory never changed, and this reported `ELDEN RING DID NOT START` for
    a game that was up and busy. Watch both, and let whichever one speaks be the witness.
    """
    if isinstance(watch_dirs, Path):
        watch_dirs = [watch_dirs]
    watch_dirs = [directory for directory in watch_dirs if directory is not None]
    deadline = time.monotonic() + TESTIMONY_BUDGET_SECONDS
    with WatchSet(watch_dirs) as watch:
        while True:
            candidates = sorted(
                candidate
                for directory in watch_dirs
                for candidate in testimony_candidates(directory)
            )
            for log in candidates:
                try:
                    if log.stat().st_mtime > started_at:
                        return {"status": "confirmed-weak", "log": log.name,
                                "line": f"{log.name} written after launch"}
                except OSError:
                    continue
            if not er_run_lib.process_alive(launcher_pid):
                return {"status": "silent", "launcher_exited": True}
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return {"status": "silent", "launcher_exited": False}
            slice_seconds = min(TESTIMONY_SLICE_SECONDS, remaining)
            if not watch.available:
                er_run_lib.wait_for_exit(launcher_pid, slice_seconds)
            else:
                watch.wait(slice_seconds)


def default_save_block_lines(save: dict) -> list[str]:
    """The `--default-save` part of the run block: what chose the character."""
    return [
        "  chosen by     --default-save. er-quickload.toml's save_file and slot are cleared for",
        "                this run only (sidecar save_file_default = true); the toml is not touched.",
        f"  slot rule     slot {save['slot']} is the slot this container stores as last used",
        "                (USER_DATA010 menu-save chunk 1 -> CSMenuSystemSaveLoad+0x1200), the one",
        "                the title's Continue loads. The sidecar pins it, because with no slot",
        "                configured er_quickload never presses Continue and nothing would load.",
    ]


def running_block(context: dict) -> str:
    save = context.get("save")
    lines = [
        "```",
        "================ ELDEN RING IS RUNNING ================",
        f"  run           {context['run_id']}",
        f"  pid           {context['pid']} (me3 launcher)",
        f"  started       {context['started']}",
        "",
        f"  branch        {context['branch']} @ {context['head'][:12]}"
        + ("   WORKING TREE DIRTY" if context["dirty"] else ""),
        f"  base          {context['base_ref']} -> {context['merge_base'][:12]}",
        "",
        "  DLLs loaded (fresh, provenance-verified against this tree):",
    ]
    for name, sha in context["dlls"]:
        lines.append(f"    {name:34} {sha[:16]}")
    if context.get("ersc"):
        lines.append(f"    {'ersc.dll (game install)':34} referenced, not bundled")
    for entry in context.get("excluded", []):
        lines.append(f"    EXCLUDED {entry['artifact']:25} {entry['kind']} -- not tested in this run")
    # The mirror of the line above. A shell the diff never reached is in this process because
    # `scripts/me3-dll-conflicts.toml [always]` says it is on by default, and a reader deciding
    # what this run proved needs to know which half of the profile the branch actually selected.
    for package in context.get("added_by_default", []):
        lines.append(f"    DEFAULT-ON {package:23} not selected by this branch's changes")
    # A run that loads the input harness is one the player is not driving. The closure only lets
    # that through when --agent-driven declared it (kind `drives-input`), and the declaration is
    # worthless if the artifact does not carry it: AGENTS.md forbids claiming the user is in
    # control of a self-driving probe, and this block is what someone reads later to decide what
    # the run proved.
    for entry in context.get("accepted_conflicts", []):
        lines.append(
            f"    AGENT-DRIVEN {entry['package']:22} {entry['kind']} -- the PLAYER IS NOT IN CONTROL"
        )
    lines.append("")
    if save:
        lines += [
            f"  character     {save['name']}  RL{save['level']}"
            + (
                f"  weapon +{save['matchmaking_weapon_level']}"
                if save.get("matchmaking_weapon_level") is not None
                else "  weapon +?"
            )
            + f"  slot {save['slot']}",
            f"  save          {save['save_file']}",
            f"  container     .{save['container']}"
            + ("   SOURCE WRITABLE" if save.get("source_writable") else "   source read-only"),
        ]
        if save.get("save_file_default"):
            lines += default_save_block_lines(save)
        else:
            # No flag chose this character, so there is no flag to name. The toml did, and that
            # is where anyone wanting a different one has to go.
            lines.append(
                "  chosen by     er-quickload.toml -- no save_file, so the game's own APPDATA "
                "container,\n                which it also WRITES, so a save made this run survives it"
                if save.get("default_user_save")
                else f"  chosen by     er-quickload.toml  save_file + slot {save['slot']}"
            )
    else:
        # Unreachable by construction: every save path is decoded (see `--save`). A refusal, not
        # a placeholder, because the Autoload Identity Launch Gate requires a real name and slot.
        raise RuntimeError(
            "launch block has no decoded character -- refusing to print an identity placeholder"
        )
    lines += [
        "",
        f"  profile       {context['profile']}",
        f"  sidecar       {context['sidecar']}",
        f"  evidence      {context['evidence_class']}",
        "",
        # A block that overstates its own evidence is worse than no block, so the wording
        # tracks which witness was actually obtained rather than always claiming the strong one.
        (
            "  PROVEN BY     the DLL's own log line, not by the process existing:"
            if context.get("witness") != "weak"
            else "  PROVEN BY     one of this run's DLLs writing its log, not by the process\n"
            "                existing. This run does not load er_quickload.dll, which is the\n"
            "                only shell that reports a sidecar, so the sidecar was NOT verified:"
        ),
        f"    {context['testimony'][:96]}",
        "",
        (
            "  NOT claimed   window visible / world loaded / player able to move."
            if context.get("witness") != "weak"
            else "  NOT claimed   window visible / world loaded / player able to move / which\n"
            "                save the DLLs actually read."
        ),
        f"                re-check later: scripts/er-run-branch.py --status {context['run_id']}",
        f"  me3 log       {context.get('launcher_log', '(not captured)')}",
        # The artifact dir OUTLIVES the run on purpose. Cleanup removes the files this run staged
        # (profile, sidecar, run.json); it does not touch what the run wrote, and the directory
        # survives because it is not empty. That is what makes the run before last still readable.
        f"  artifacts     {context.get('artifact_dir', '(none)')}",
        f"                {len(ARTIFACT_ENV)} DLL log/telemetry paths redirected here, so the next",
        "                launch cannot overwrite them the way a game-directory log is overwritten.",
        "  cleanup       staged files only, when the game exits; the artifacts above are kept.",
        "=======================================================",
        "```",
    ]
    return "\n".join(lines)


def failed_block(run_id: str, reason: str, detail: list[str]) -> str:
    lines = [
        "```",
        "============ ELDEN RING DID NOT START ============",
        f"  run     {run_id}",
        f"  reason  {reason}",
    ]
    # No trailing "staged files were removed" line here: whether they were removed depends on
    # whether the process is still alive, and the caller states which.
    lines.extend(f"  {line}" for line in detail)
    lines += ["==================================================", "```"]
    return "\n".join(lines)


def stale_launchers() -> list[tuple[int, str]]:
    """Live `me3 launch` processes, as `(pid, profile)`.

    A launcher OUTLIVES the game it started. Measured 2026-09-09: three launches in a row failed
    with `no DLL testimony`, each after the full 90-second budget, because a previous run's `me3`
    was still alive holding the Wine prefix -- and `er-teardown.py --status` said `no eldenring.exe`
    and `clean-exit`, which reads as nothing running. So the condition is invisible to the game
    check and has to be asked for separately.

    Reads `/proc` directly rather than shelling out to a process-name tool, which this workspace
    forbids for reasons recorded in the Steam-detection guard.
    """
    found: list[tuple[int, str]] = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            argv = (entry / "cmdline").read_bytes().split(b"\0")
        except OSError:
            continue  # exited between listing and reading; not our business
        args_text = [part.decode(errors="replace") for part in argv if part]
        if len(args_text) < 2 or Path(args_text[0]).name != "me3":
            continue
        if "launch" not in args_text:
            continue
        profile = "<unnamed>"
        for flag in ("-p", "--profile"):
            if flag in args_text:
                index = args_text.index(flag)
                if index + 1 < len(args_text):
                    profile = args_text[index + 1]
        found.append((int(entry.name), profile))
    return found


def game_pid() -> int | None:
    """The live `eldenring.exe`, or `None`.

    Asked so the stale-launcher refusal can describe what is actually there. The refusal used to
    assert that the game had already exited, because that is the case the check was written for --
    but a launcher is also alive during a perfectly healthy run, and then the sentence told the
    reader the opposite of the truth and invited them to tear down a session someone was playing.
    Observed 2026-09-09 against pid 1574375, up and burning cpu, while the message said it was gone.

    A `/proc` walk (`er_run_lib.game_pid`), for the same reason as `stale_launchers`: this
    workspace forbids process-name tools.
    """
    return er_run_lib.game_pid()


def stale_launcher_state() -> str:
    """What the live launcher currently has under it, said as observed rather than assumed."""
    pid = game_pid()
    if pid is None:
        return (
            "Its game has already exited, so `er-teardown.py --status` reports `no eldenring.exe` "
            "and looks clean."
        )
    return (
        f"A game is still running under it: eldenring.exe pid {pid}. This is a live session, not "
        "a leftover -- clearing it ends whatever is on screen right now. If that session is "
        "someone's, leave it alone; the launch you are attempting would have taken it down."
    )


def preflight(args) -> tuple[dict, dict | None]:
    """Closure + provenance + save pick. Raises RuntimeError with a loud message on any refusal."""
    # Before anything expensive: a launcher from an earlier run still holds the prefix, and the
    # only symptom downstream is ninety seconds of silence followed by the wrong diagnosis.
    if not getattr(args, "allow_stale_launcher", False):
        held = stale_launchers()
        if held:
            raise RuntimeError(
                "REFUSING TO LAUNCH -- a previous run's me3 launcher is still alive and holding "
                "the Wine prefix:\n"
                + "\n".join(f"  pid {pid}  profile {profile}" for pid, profile in held)
                + "\n\n"
                + stale_launcher_state()
                + "\nClear it first:  python3 scripts/er-teardown.py --reason stale-launcher"
            )

    if not args.skip_steam_check:
        signed_in, steam_state = steam_ensure_signed_in()
        if not signed_in:
            raise RuntimeError(
                f"BLOCKED ON THE USER: Steam is not signed in ({steam_state}). Ask the user to "
                "sign in to Steam, and wait for it in the background:\n"
                f"  until bash {SCRIPTS / 'steam-running.sh'} --signed-in; do sleep 5; done\n"
                "Then rerun this launch. --skip-steam-check accepts a non-representative "
                "environment instead."
            )

    if not getattr(args, "skip_x11_check", False):
        headroom, report = x11_headroom()
        if 0 <= headroom < X11_CLIENTS_REQUIRED:
            raise RuntimeError(
                "REFUSING TO LAUNCH -- the X server has no room for the game:\n"
                + report
                + "\n\nThe launch would put a black window on screen and exit with no crash "
                "dump. Free slots (a long-lived Steam client is the usual holder), or pass "
                "--skip-x11-check to launch into it deliberately."
            )

    closure_args = ["--json"]
    if args.no_fetch:
        closure_args.append("--no-fetch")
    for package in args.pinned:
        closure_args += ["--with", package]
    for package in getattr(args, "dropped", []):
        closure_args += ["--without", package]
    if getattr(args, "agent_driven", False):
        closure_args.append("--agent-driven")
    code, out, err = run_script("er-dll-closure.py", *closure_args)
    if code == 2:
        raise RuntimeError(f"the changed DLLs cannot share one profile:\n{out or err}")
    if code != 0:
        raise RuntimeError(f"closure failed: {err.strip() or out.strip()}")
    closure = json.loads(out)

    # `--harness-drive` without the harness in the profile is a run that drives nothing and whose
    # log reads like a passive run. The declaration and the artifact are separate things (see the
    # marker comment below), and only the artifact can press a button.
    #
    # Refused rather than implied. `--agent-driven` is a claim about who is at the keyboard and
    # AGENTS.md requires it to be deliberate, so this names the invocation instead of assembling
    # one on the caller's behalf.
    refusal = harness_drive_refusal(getattr(args, "harness_drive", None), closure["packages"])
    if refusal:
        raise RuntimeError(refusal)

    stale: list[str] = []
    for package, artifact in zip(closure["packages"], closure["artifacts"]):
        dll = target_dir() / artifact
        code, out, err = run_script(
            "er-dll-provenance.py", "verify", "--package", package, "--artifact", str(dll)
        )
        if code != 0:
            stale.append((err or out).strip())
    # The executables those DLLs spawn, which `er-build-dlls.sh` builds and attests with them.
    for package, artifact in companion_artifacts(closure["packages"]):
        code, out, err = run_script(
            "er-dll-provenance.py",
            "verify",
            "--package",
            package,
            "--artifact",
            str(target_dir() / artifact),
        )
        if code != 0:
            stale.append((err or out).strip())
    if stale:
        raise RuntimeError(
            "REFUSING TO LAUNCH -- staged DLLs do not match this source tree:\n"
            + "\n".join(stale)
            + "\n\nRebuild them:  scripts/er-build-dlls.sh "
            + " ".join(closure["packages"])
        )
    # The files those DLLs need that nothing here builds, which `er-build-dlls.sh` fetches with
    # them. Without one the DLL loads and cannot do its job -- the shader editor says "no
    # compiler" and compiles nothing -- so the launch is refused instead.
    missing = missing_fetched(closure["packages"])
    if missing:
        raise RuntimeError(
            "REFUSING TO LAUNCH -- a DLL in this profile is missing a file it needs:\n"
            + "\n".join(missing)
        )

    if getattr(args, "default_save", False):
        return closure, resolve_default_save(vanilla=args.vanilla)
    return closure, resolve_configured_save()


def configured_save_selection() -> tuple[Path | None, int]:
    """`save_file` and `slot` as the game-directory `er-quickload.toml` states them.

    This tool does not choose a save. The DLL and its toml own that, and the launcher's only
    remaining job is to say which character the configuration already selects. A `save_file` that
    is absent is the supported shape, not a gap: the DLL then takes its `DEFAULT-USER-SAVE` path
    and the game reads and writes its own APPDATA container, so what it saves survives the run.
    """
    path = game_dir() / "er-quickload.toml"
    save_file: Path | None = None
    slot = 0
    if path.is_file():
        for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
            body = line.split("#", 1)[0].strip()
            key, sep, value = body.partition("=")
            if not sep:
                continue
            key, value = key.strip(), value.strip().strip("'\"")
            if key == "save_file" and value:
                save_file = Path(value).expanduser()
            elif key == "slot" and value:
                try:
                    slot = int(value)
                except ValueError:
                    pass
    return save_file, slot


def default_user_save_dir() -> Path:
    """The APPDATA directory the game itself saves into, for the account with the newest write.

    Env-overridable and derived from `$HOME`, matching `scripts/save-write-witness.py` -- nothing
    here names one machine or one account.
    """
    explicit = os.environ.get("APPDATA_ER_ROOT")
    if explicit:
        root = Path(explicit)
    else:
        compat = os.environ.get("STEAM_COMPAT_DATA_PATH") or str(
            Path(os.environ.get("HOME", "~")).expanduser()
            / ".local/share/Steam/steamapps/compatdata/1245620"
        )
        root = Path(compat) / "pfx/drive_c/users/steamuser/AppData/Roaming/EldenRing"
    accounts = [
        child
        for child in sorted(root.glob("*"))
        if child.is_dir() and child.name.isdigit() and any(child.glob("ER0000.*"))
    ]
    if not accounts:
        raise RuntimeError(
            f"no Elden Ring save directory under {root} -- cannot report which character will "
            "autoload, and AGENTS.md's Autoload Identity Launch Gate forbids launching without it"
        )
    return max(
        accounts,
        key=lambda child: max(item.stat().st_mtime for item in child.glob("ER0000.*")),
    )


def resolve_configured_save() -> dict:
    """Decode the character the configuration selects, without selecting one.

    The decode is not optional. AGENTS.md's Autoload Identity Launch Gate requires the character
    and slot to be known from current save evidence before a launch that will autoload, and a
    configured path proves neither. A slot that holds no character is refused here rather than
    discovered on a loading screen.
    """
    save_file, slot = configured_save_selection()
    default_user_save = save_file is None
    search_dir = save_file.parent if save_file else default_user_save_dir()

    # The configured root may sit on an automounted share that is still mounting; that wait has
    # its own budget so the bounded decode below is not what pays for it.
    await_save_root(search_dir)

    # `--slot`, not `--all`: this gate needs one character's identity, and decoding every occupied
    # slot of every eligible file took 67s of CPU against a 28s step bound (2026-09-17). The
    # bitmap still decides occupancy.
    code, out, err = run_script(
        "er-pick-save.py", "--json", "--slot", str(slot), "--root", str(search_dir)
    )
    # A non-zero exit carries er-pick-save's own one-line cause (an unreadable container, a short
    # read, a slot that would not decode), and that cause is what this refusal must say. An empty
    # `targets` below means the bitmap bit is clear and nothing else.
    if code != 0:
        raise RuntimeError(f"could not decode saves under {search_dir}: {err.strip() or out.strip()}")
    decoded = json.loads(out)["targets"]
    targets = decoded
    if save_file is not None:
        source = save_file.resolve()
        targets = [t for t in targets if Path(t["save_file"]) == source]
        # er-pick-save decodes the newest eligible container under the directory, which need not
        # be the configured one. Reporting that as an empty slot would be the same misattribution
        # as reporting a failed read as one.
        if decoded and not targets:
            raise RuntimeError(
                f"the container decoded under {search_dir} is {decoded[0]['save_file']}, not the "
                f"configured {save_file}, so the configured slot {slot} was never read. This "
                "launch is refused."
            )
    targets = [t for t in targets if t["slot"] == slot]
    if not targets:
        where = f"{save_file} slot {slot}" if save_file else f"{search_dir} slot {slot}"
        raise RuntimeError(
            f"no occupied character at {where}. Nothing will autoload, so this launch is refused. "
            f"Choose another slot in {game_dir() / 'er-quickload.toml'}."
        )
    chosen = targets[0]
    return {
        **chosen,
        "seed": None,
        "draws": 0,
        "eligible_files": 1,
        "occupied_slots_in_file": len(targets),
        "corpus_root": str(search_dir),
        "default_user_save": default_user_save,
    }


VANILLA_SAVE_EXTENSION = "sl2"
# ERSC's shipped `save_file_extension`, a default and never an invariant -- mirrors
# `er_save_redirect::DEFAULT_SEAMLESS_SAVE_FILE_EXTENSION`.
DEFAULT_SEAMLESS_SAVE_EXTENSION = "co2"
# ERSC's own documented ceiling for that value ("limit = 120").
MAX_SAVE_FILE_EXTENSION_LEN = 120
# The extensions `er-pick-save.py --container` can name. A custom ERSC extension is refused
# rather than decoded under a name the tool cannot filter on.
DECODABLE_SAVE_EXTENSIONS = (VANILLA_SAVE_EXTENSION, DEFAULT_SEAMLESS_SAVE_EXTENSION)


def parse_ersc_save_file_extension(ini: str) -> str | None:
    """`[SAVE] save_file_extension` out of `ersc_settings.ini`, or None.

    A line-for-line mirror of `er_save_redirect::parse_ersc_save_file_extension`, because the
    question it answers -- which container a Seamless boot opens -- has to get the same answer here
    as in the DLL, or the character decoded before launch is not the one that loads.
    """
    in_save_section = False
    for raw in ini.splitlines():
        line = raw.split(";", 1)[0].strip()
        if line.startswith("["):
            in_save_section = line.lower() == "[save]"
            continue
        if not in_save_section:
            continue
        key, sep, value = line.partition("=")
        if not sep or key.strip().lower() != "save_file_extension":
            continue
        value = value.strip()
        usable = 1 <= len(value) <= MAX_SAVE_FILE_EXTENSION_LEN and value.isascii() and value.isalnum()
        return value if usable else None
    return None


def default_save_extension(vanilla: bool) -> str:
    """The extension of the container a no-`save_file` boot opens in this run's mode.

    The DLL's boot acceptance is container-exact (`default_save_boot_container_names`): vanilla
    opens `ER0000.sl2`, a Seamless boot opens ERSC's configured container and nothing else. The
    newest file in the account directory is not the answer -- on 2026-10-14 that was the `.sl2`,
    while every non-`--vanilla` run loads ersc and reads the `.co2`.
    """
    if vanilla:
        return VANILLA_SAVE_EXTENSION
    ini = game_dir() / "SeamlessCoop" / "ersc_settings.ini"
    try:
        text = ini.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return DEFAULT_SEAMLESS_SAVE_EXTENSION
    return parse_ersc_save_file_extension(text) or DEFAULT_SEAMLESS_SAVE_EXTENSION


def resolve_default_save(vanilla: bool) -> dict:
    """Decode the character a `--default-save` boot loads, before anything launches.

    The run ignores the toml's `save_file` (the sidecar sets `save_file_default = true`, which
    clears it and its slot), so the DLL takes `DEFAULT-USER-SAVE` and the game opens the active
    account's own container. The slot is the one that container stores as last used: chunk 1 of
    `USER_DATA010`'s menu-save blob, restored into `CSMenuSystemSaveLoad+0x1200`, which the
    title's Continue row passes to its LoadGame builder and which `cap_builder_hook` leaves alone
    when nothing configures a slot.

    Nothing configures one by default, and that is the catch: with no slot, `task_registration.rs`
    never calls `product_core_autoload_tick` and `maybe_accept_title_command_list` returns before
    its accept, so no code presses Continue at all. The sidecar therefore pins this slot (see
    `render_sidecar`). It names the character the game itself would continue, so the pin steers
    nothing the game would not have done; it only makes the autoload happen.

    Refuses -- the Autoload Identity Launch Gate -- when the container, the stored slot, or a
    character in that slot cannot be decoded.
    """
    account = default_user_save_dir()
    extension = default_save_extension(vanilla)
    if extension.lower() not in DECODABLE_SAVE_EXTENSIONS:
        raise RuntimeError(
            f"ersc_settings.ini names save_file_extension = {extension}, and only "
            f"{'/'.join(DECODABLE_SAVE_EXTENSIONS)} can be decoded before launch. Refusing rather "
            "than naming a character from a container this run will not open."
        )
    container = account / f"ER0000.{extension}"
    if not container.is_file():
        raise RuntimeError(
            f"{container} does not exist, so a {'vanilla' if vanilla else 'Seamless'} default-save "
            "boot has no save to load and would arm the missing-save picker. Refusing."
        )
    code, out, err = run_script(
        "er-pick-save.py", "--json", "--last-used", "--container", extension.lower(),
        "--root", str(account),
    )
    if code != 0:
        raise RuntimeError(f"could not decode {container}: {err.strip() or out.strip()}")
    result = json.loads(out)
    slot = result.get("last_used_slot")
    targets = [
        target
        for target in result.get("targets", [])
        if Path(target["save_file"]).resolve() == container.resolve() and target["slot"] == slot
    ]
    if not targets:
        raise RuntimeError(
            f"{container} stores slot {slot} as last used, and that slot holds no character "
            "(USER_DATA010.active_slot says it is empty). The game's Continue has nothing to load, "
            "so this launch is refused."
        )
    return {
        **targets[0],
        "seed": None,
        "draws": 0,
        "eligible_files": 1,
        "occupied_slots_in_file": len(targets),
        "corpus_root": str(account),
        "default_user_save": True,
        # Read by `er-gen-me3-profile.py::render_sidecar`: write `save_file_default = true` and pin
        # this slot.
        "save_file_default": True,
        "last_used_slot": slot,
        "seamless": not vanilla,
    }


def launch(args) -> int:
    collected = er_run_lib.collect_dead_runs()
    for run_id, removed in collected:
        print(f"[gc] collected dead run {run_id}: removed {len(removed)} staged file(s)")

    closure, save = preflight(args)

    run_id = f"br-{datetime.now(timezone.utc):%Y%m%d-%H%M%S}-{random.randrange(16**4):04x}"
    profile_path = PROFILE_DIR / f"{run_id}.me3"

    gen_args = [
        "--closure", "-",
        "--run-id", run_id,
        "--profile", str(profile_path),
        "--target-dir", str(target_dir()),
        "--json",
    ]
    closure_file = er_run_lib.RUN_STATE_ROOT / run_id / "closure.json"
    closure_file.parent.mkdir(parents=True, exist_ok=True)
    closure_file.write_text(json.dumps(closure), encoding="utf-8")
    gen_args[1] = str(closure_file)
    if args.vanilla:
        gen_args.append("--vanilla")
    if args.disable_arxan:
        gen_args.append("--disable-arxan")
    for package in args.asset_package:
        gen_args += ["--asset-package", package]
    # The decoded identity is reported to the generator, not configured by it: `render_sidecar`
    # writes it as comments only. The sidecar must never carry `save_file` or `slot`, because the
    # game-directory toml owns both and a second channel fights it. `--default-save` is the one
    # exception, and it is not a second channel: `save_file_default = true` clears the toml's
    # save_file and slot for this run before the sidecar's own slot is applied, so the pinned slot
    # is the only one left -- and it is the container's own stored slot, not a preference.
    save_json = closure_file.with_name("save.json")
    save_json.write_text(json.dumps(save), encoding="utf-8")
    gen_args += ["--save", str(save_json)]

    code, out, err = run_script("er-gen-me3-profile.py", *gen_args)
    if code != 0:
        raise RuntimeError(f"could not stage the profile: {err.strip() or out.strip()}")
    staged = json.loads(out)

    state = er_run_lib.RunState(
        run_id=run_id,
        pid=0,
        profile=staged["profile"],
        remove_paths=staged["remove_paths"] + [str(closure_file), str(save_json)],
        meta={"branch": args.branch, "evidence_class": staged["evidence_class"]},
    )
    state.save()

    if args.dry_run:
        print(json.dumps({**staged, "run_id": run_id, "save": save}, indent=2))
        print("\n--dry-run: staged only, nothing launched. Remove with:")
        print(f"  python3 scripts/er-run-reaper.py --run-id {run_id}")
        return EXIT_OK

    # This run's own artifact directory: the per-run directory that holds run.json, closure.json,
    # me3-launcher.log and every DLL artifact.
    artifact_dir = er_run_lib.RUN_STATE_ROOT / run_id
    artifact_dir.mkdir(parents=True, exist_ok=True)
    harness_drive = getattr(args, "harness_drive", None)
    if harness_drive:
        # Both markers are required and neither is sufficient. `er-harness-drive-mode.txt` picks the
        # phase table; `er-harness-force-drive.txt` is what stops `resolve_mode()` from returning
        # Passive because the product DLL is present. They resolve beside the DLL's log (me3 launches
        # the game with an arbitrary CWD, so a bare relative path silently answers false), which is
        # this directory.
        (artifact_dir / "er-harness-drive-mode.txt").write_text(harness_drive, encoding="utf-8")
        (artifact_dir / "er-harness-force-drive.txt").write_text("1", encoding="utf-8")
    artifact_env = run_artifact_env(artifact_dir, harness_drive)

    # Both candidate homes for the DLL's testimony -- the redirect, and the game directory it falls
    # back to if the environment does not survive the launch chain. See `await_testimony`.
    log_paths = [artifact_dir / AUTOLOAD_LOG_NAME, game_dir() / AUTOLOAD_LOG_NAME]
    tails = [LogTail(path) for path in log_paths]

    if not LAUNCHER.is_file():
        raise RuntimeError(f"launcher not found: {LAUNCHER}")

    started = datetime.now(timezone.utc).isoformat(timespec="seconds")
    # Monotonic-free on purpose: compared against file mtimes, which are wall clock.
    launched_at = time.time()
    # Keep me3's output: when the game exits with no coredump, OOM, fatal record or exit-hook
    # stamp, me3's own stdout/stderr is the only witness. Small, per-run, reaped with the rest.
    launcher_log = er_run_lib.RUN_STATE_ROOT / run_id / LAUNCHER_LOG_NAME
    launcher_log.parent.mkdir(parents=True, exist_ok=True)
    launcher_out = launcher_log.open("wb")
    # Every CPU the cgroup allows, not this agent's narrowed set: a game that inherited the agent's
    # 4-CPU mask died at MoWwiseMan.cpp line 0x373 about 9 s in, five times on 2026-12-02 (Wine
    # refuses thread masks outside the process mask, so Wwise's thread creation fails); see
    # `er_run_lib.game_cpu_affinity`. Selftest: "a launch from a thread narrowed to CPU ...".
    with er_run_lib.game_cpu_affinity():
        process = subprocess.Popen(
            # `-o`: offline/solo, no Seamless. launch.sh includes ersc.dll by default; this probe
            # wants the plain quicksave profile with ER_QUICKLOAD_SAVE_MODE_HINT=vanilla.
            ["bash", str(LAUNCHER), "-o"],
            env={**os.environ, "ME3_PROFILE": staged["profile"], **artifact_env},
            stdout=launcher_out,
            stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL,
            start_new_session=True,  # survives this shell, and this agent turn
            cwd=str(REPO_ROOT),
        )
    launcher_out.close()  # the child holds its own duplicate of the descriptor
    state.pid = process.pid
    state.save()

    # Which witness this run can actually produce. Asking for sidecar testimony from a DLL set
    # that does not contain the shell which writes it is how a healthy run gets condemned.
    loads_product_dll = any(
        Path(dll).name == PRODUCT_DLL_NAME for dll in staged["dlls"]
    )
    if loads_product_dll:
        testimony = await_testimony(tails, Path(staged["sidecar"]), process.pid)
    else:
        testimony = await_any_dll_log(
            [artifact_dir, game_dir()], process.pid, launched_at
        )
    if testimony["status"] not in ("confirmed", "confirmed-weak"):
        alive = er_run_lib.process_alive(process.pid)
        if testimony["status"] == "wrong-sidecar":
            reason = "the DLL loaded but IGNORED this run's overlay"
            detail = [
                f"expected sidecar  {staged['sidecar']}",
                f"DLL reported      sidecar={testimony.get('sidecar', '<absent>')}",
                f"DLL loaded save   {testimony.get('save_file', '<unset>')} slot={testimony.get('slot', '<unset>')}",
                "",
                "The game IS running this DLL -- it just did not read the staged sidecar, so the",
                "character in front of you is NOT the one this run picked. Do not cite this run.",
            ]
        else:
            reason = "no DLL testimony"
            detail = [
                f"launcher pid {process.pid} "
                + ("is alive but silent" if alive else "exited before saying anything"),
                (
                    f"waited {TESTIMONY_BUDGET_SECONDS:.0f}s (wall clock) for a "
                    f"'runtime-config: loaded' line in"
                    if loads_product_dll
                    else f"waited {TESTIMONY_BUDGET_SECONDS:.0f}s (wall clock) for ANY DLL log to "
                    f"be written in"
                ),
            ] + (
                # Name both watched paths. The DLL writes to the redirect when the environment
                # survives the launch chain and to the game directory when it does not, and a
                # failure report that names one of them leaves the reader guessing which.
                [f"  {path}" for path in log_paths]
                if loads_product_dll
                else [f"  {game_dir()}"]
            )

        # Only tear down staged files if nothing is using them. A game still booting will read
        # the sidecar after this point, and deleting it mid-boot both breaks that run and
        # destroys the evidence needed to explain the failure. When the process is alive the
        # reaper takes ownership and cleans up on exit, exactly as for a confirmed run.
        if alive:
            detail += [
                "",
                f"Process {process.pid} is STILL RUNNING -- staged files kept so it is not pulled",
                f"out from under a booting game. Cleanup on exit; force now with:",
                f"  python3 scripts/er-run-reaper.py --run-id {run_id}",
            ]
            _spawn_reaper(run_id, args.monitor)
        else:
            state.cleanup()
            detail += ["", "Process is gone; staged files were removed."]

        print(failed_block(run_id, reason, detail))
        if getattr(args, "stamp_only", False) and alive:
            # Silence from the testimony witness does not mean no shell stamped its log, and a game
            # left up here is held for nothing, which is the case this flag exists to end.
            sys.stdout.flush()
            stamp_and_close(run_id, process.pid, [artifact_dir, game_dir()])
        return EXIT_NO_TESTIMONY

    _spawn_reaper(run_id, args.monitor)

    print(
        running_block(
            {
                "run_id": run_id,
                "pid": process.pid,
                "started": started,
                "branch": args.branch,
                "head": closure["head"],
                "merge_base": closure["merge_base"],
                "base_ref": closure["base_ref"],
                "dirty": closure["dirty"],
                "dlls": [
                    (Path(dll).name, _sha(Path(dll))) for dll in staged["dlls"]
                ],
                "ersc": staged["ersc"],
                "excluded": closure.get("excluded", []),
                "added_by_default": closure.get("added_by_default", []),
                "accepted_conflicts": closure.get("accepted_conflicts", []),
                "save": save,
                "profile": staged["profile"],
                "sidecar": staged["sidecar"],
                "evidence_class": staged["evidence_class"],
                "testimony": testimony["line"],
                "launcher_log": str(launcher_log),
                "artifact_dir": str(artifact_dir),
                "witness": "weak" if testimony["status"] == "confirmed-weak" else "strong",
            }
        )
    )
    if getattr(args, "stamp_only", False):
        sys.stdout.flush()
        return stamp_and_close(run_id, process.pid, [artifact_dir, game_dir()])
    return EXIT_OK


def _sha(path: Path) -> str:
    import hashlib

    return hashlib.sha256(path.read_bytes()).hexdigest()


def _launch_popen_is_widened(source: str) -> bool:
    """Is every `subprocess.Popen` naming `LAUNCHER` inside a `with er_run_lib.game_cpu_affinity():`?"""
    import ast

    tree = ast.parse(source)
    widened: set[int] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.With) and any(
            "game_cpu_affinity" in ast.unparse(item.context_expr) for item in node.items
        ):
            widened.update(id(inner) for inner in ast.walk(node))
    launches = [
        node
        for node in ast.walk(tree)
        if isinstance(node, ast.Call)
        and ast.unparse(node.func) == "subprocess.Popen"
        and any("LAUNCHER" in ast.unparse(arg) for arg in node.args)
    ]
    return bool(launches) and all(id(call) in widened for call in launches)


def _spawn_reaper(run_id: str, monitor: str | None) -> None:
    """Detach the reaper into its own session so it outlives this shell -- and this agent turn."""
    subprocess.Popen(
        [sys.executable, str(SCRIPTS / "er-run-reaper.py"), "--run-id", run_id]
        + (["--place-monitor", monitor] if monitor else []),
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        stdin=subprocess.DEVNULL,
        start_new_session=True,
    )


def checkout_head() -> str:
    """The full `HEAD` sha of the checkout this script runs from, which is what a push from it sends."""
    return subprocess.run(
        ["git", "rev-parse", "HEAD"],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
        timeout=SUBPROCESS_TIMEOUT,
    ).stdout.strip()


def stamp_evidence(sha: str) -> tuple[bool, str]:
    """Ask `check-runtime-evidence.sh` whether `sha` is proven, and return its own one-line reason.

    The script decides where the logs are -- the run root and the game directory both count, and a
    shell like er-npc-summons logs only to the game directory -- so this never names a log path.
    """
    proc = subprocess.run(
        ["bash", str(SCRIPTS / "check-runtime-evidence.sh"), sha],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
        timeout=SUBPROCESS_TIMEOUT,
    )
    lines = [line.strip() for line in (proc.stderr + proc.stdout).splitlines() if line.strip()]
    passed = proc.returncode == 0
    if passed:
        # Silent success is the script's answer for a tip that changes no crate.
        note = lines[-1] if lines else "check-runtime-evidence.sh exited 0 with nothing to say"
    else:
        # The refusal is a paragraph; its `evidence` row is the line that says what is missing.
        note = next(
            (line for line in lines if line.startswith("evidence")),
            lines[-1] if lines else f"exit {proc.returncode}",
        )
    return passed, note


def await_stamp(
    sha: str,
    watch_dirs: list[Path],
    launcher_pid: int,
    budget: float = STAMP_BUDGET_SECONDS,
    check=stamp_evidence,
    clock=time.monotonic,
) -> dict:
    """Re-run the evidence check after each write in `watch_dirs` until it passes or `budget` ends.

    Event-driven like the testimony waits: a stamp can only appear when a DLL writes a log, so the
    check is repeated on writes, and a quiet slice re-checks once before waiting again. The launcher
    exiting ends the wait too -- a game that is gone writes no stamp.
    """
    started = clock()
    deadline = started + budget
    with WatchSet(watch_dirs) as watch:
        while True:
            passed, note = check(sha)
            if passed:
                return {"landed": True, "note": note, "seconds": clock() - started}
            if not er_run_lib.process_alive(launcher_pid):
                return {"landed": False, "note": note, "seconds": clock() - started,
                        "launcher_exited": True}
            remaining = deadline - clock()
            if remaining <= 0:
                return {"landed": False, "note": note, "seconds": clock() - started}
            slice_seconds = min(STAMP_SLICE_SECONDS, remaining)
            if watch.available:
                watch.wait(slice_seconds)
            else:
                er_run_lib.wait_for_exit(launcher_pid, slice_seconds)


def _teardown_module():
    """`scripts/er-teardown.py`, imported, so the close goes through its own sweep and outcome stamp.

    In-process rather than a subprocess because its SIGTERM grace alone is 12 s and a subprocess
    here must stay under `SUBPROCESS_TIMEOUT`.
    """
    import importlib.util

    spec = importlib.util.spec_from_file_location("er_teardown", SCRIPTS / "er-teardown.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def reap_own_child(pid: int | None) -> None:
    """Collect `pid`'s exit status if it is this process's exited child; never blocks.

    The launcher this script spawns is its own child, and `launch.sh` execs into `me3`, so after
    the teardown that pid is an exited `me3` nobody has reaped. Left alone it stays in `/proc`
    until this script exits, which is what `er-teardown.survivors` exists to see through; reaping
    it removes it outright. A pid that is not our child, or not exited yet, is left as it is.
    """
    if not pid:
        return
    try:
        os.waitpid(pid, os.WNOHANG)
    except ChildProcessError:
        pass


def still_wedged(
    module, prefix: str, confirm: float = STAMP_WEDGE_CONFIRM_SECONDS, clock=time.monotonic
) -> bool:
    """Whether the game reads WEDGED on every health sample for `confirm` seconds.

    One sample is not enough here: the stamp lands during boot, and boot has stalls of tens of
    seconds with zero CPU (see `STAMP_WEDGE_CONFIRM_SECONDS`). Any sample that is not wedged --
    running, exited, gone -- ends the wait with False. Each `game_health` call spends its own
    CPU sample window, so the loop needs no sleep of its own.
    """
    deadline = clock() + confirm
    while True:
        if not module.wedged_and_walkable(module.game_health(prefix)):
            return False
        if clock() >= deadline:
            return True


def stamp_teardown(
    reason: str,
    module=None,
    own_child: int | None = None,
    confirm: float = STAMP_WEDGE_CONFIRM_SECONDS,
    clock=time.monotonic,
) -> tuple[bool, str]:
    """Close the game the way `er-teardown.py --reason=<reason>` would. Returns (closed, detail).

    It keeps that script's one refusal: a WEDGED game whose threads were never walked is left up,
    because killing it destroys the only evidence that names the deadlock. WEDGED here means
    wedged for `confirm` seconds straight (`still_wedged`), not on one sample taken during boot.

    "Closed" is judged by `er-teardown.survivors`, which waits on each process's exit, not by
    `survey`, which also lists exited processes nobody has reaped. Counting those failed both
    stamp-only closes on 2026-11-23: the survivor was `own_child`, this script's own unreaped
    `me3`. A survivor that really runs is named in the detail, so the next failure says which.
    """
    module = module or _teardown_module()
    prefix = module.DEFAULT_PREFIX
    if module.recent_walk_report() is None and still_wedged(module, prefix, confirm, clock):
        return False, (
            f"the game stayed WEDGED for {confirm:.0f}s and its threads were never walked, so "
            "er-teardown refuses to kill "
            "it; walk it with scripts/er-frida-stall-walk.py, then run "
            f"scripts/er-teardown.py --reason={reason}"
        )
    module.teardown(prefix, verbose=False, reason=reason)
    reap_own_child(own_child)
    remaining = module.survivors(prefix)
    if remaining:
        named = ", ".join(f"{row['comm']} {row['pid']} ({row['state']})" for row in remaining)
        return False, f"{len(remaining)} prefix process(es) survived the teardown: {named}"
    return True, f"er-teardown --reason={reason}"


def stamp_line(sha: str, budget: float, waited: dict, closed: bool, detail: str) -> str:
    """The one line `--stamp-only` ends with."""
    short = sha[:8]
    if waited["landed"]:
        head = f"stamp-only: the stamp for {short} landed after {waited['seconds']:.0f}s ({waited['note']})"
    elif waited.get("launcher_exited"):
        head = (
            f"stamp-only: the game exited after {waited['seconds']:.0f}s and the stamp for {short} "
            f"never landed ({waited['note']})"
        )
    else:
        head = (
            f"stamp-only: the stamp for {short} did NOT land within {budget:.0f}s "
            f"({waited['note']})"
        )
    if closed:
        tail = "and the game was closed" if waited["landed"] else "and the game was closed anyway"
        return f"{head}, {tail} ({detail})."
    return f"{head}, and the game was NOT closed: {detail}."


def stamp_and_close(run_id: str, launcher_pid: int, watch_dirs: list[Path]) -> int:
    """`--stamp-only`'s tail: wait for the tip's stamp, then close the game whatever happened."""
    sha = checkout_head()
    if not sha:
        waited = {"landed": False, "note": "git rev-parse HEAD named no commit", "seconds": 0.0}
    else:
        waited = await_stamp(sha, watch_dirs, launcher_pid)
    closed, detail = stamp_teardown(f"stamped-{run_id}", own_child=launcher_pid)
    print(stamp_line(sha or "<no-head>", STAMP_BUDGET_SECONDS, waited, closed, detail))
    if not closed:
        return EXIT_ERROR
    return EXIT_OK if waited["landed"] else EXIT_NO_STAMP


def status(run_id: str) -> int:
    state = er_run_lib.RunState.load(er_run_lib.RUN_STATE_ROOT / run_id / "run.json")
    if state is None:
        # `run.json` is removed by cleanup; the artifacts are not, so a finished run still reports
        # its evidence rather than "no such run".
        finished = er_run_lib.RUN_STATE_ROOT / run_id
        if finished.is_dir():
            print(
                json.dumps(
                    {
                        "run_id": run_id,
                        "state": "finished (staged files cleaned up; artifacts kept)",
                        "artifact_dir": str(finished),
                        "artifacts": [
                            {"name": path.name, "bytes": path.stat().st_size}
                            for path in sorted(finished.iterdir())
                            if path.is_file()
                        ],
                    },
                    indent=2,
                )
            )
            return EXIT_OK
        print(f"no such run: {run_id}")
        return EXIT_ERROR
    alive = er_run_lib.process_alive(state.pid)
    game = er_run_lib.find_game_pids()
    artifact_dir = er_run_lib.RUN_STATE_ROOT / run_id
    artifacts = sorted(
        (path.name, path.stat().st_size)
        for path in artifact_dir.iterdir()
        if path.is_file()
    ) if artifact_dir.is_dir() else []
    print(
        json.dumps(
            {
                "run_id": run_id,
                "launcher_pid": state.pid,
                "launcher_alive": alive,
                "game_pids": game,
                "profile": state.profile,
                "meta": state.meta,
                "artifact_dir": str(artifact_dir),
                # Names and sizes: "the file exists" and "the file has anything in it" are different
                # claims, and a zero-byte log is the signature of a redirect that reached the DLL
                # while the run died before writing.
                "artifacts": [{"name": name, "bytes": size} for name, size in artifacts],
            },
            indent=2,
        )
    )
    return EXIT_OK


def selftest() -> int:
    ok = True

    def check(condition: bool, label: str) -> None:
        nonlocal ok
        if not condition:
            ok = False
        print(("  ok   " if condition else "  FAIL ") + label)

    check(
        normalize_path("Z:\\home\\banon\\x\\er_quickload.toml")
        == normalize_path("/home/banon/x/er_quickload.toml"),
        "a Wine Z:\\ path and its Linux path compare equal",
    )
    check(
        normalize_path("C:\\Other\\thing.toml") != normalize_path("/home/x/thing.toml"),
        "different files still compare unequal after normalisation",
    )

    line = (
        "runtime-config: loaded 'Z:/game/er-quickload.toml' sidecar=Z:/t/er_quickload.toml "
        "save_file=Z:/c/ER0000.sl2 slot=3 method=<unset>"
    )
    fields = parse_loaded_line(line)
    check(fields.get("slot") == "3", "the slot is parsed out of the loaded line")
    check(
        normalize_path(fields.get("sidecar", "")) == normalize_path("/t/er_quickload.toml"),
        "the sidecar path is parsed and normalises to the staged path",
    )
    check(parse_loaded_line("runtime-config: loaded 'x'") == {}, "a line with no fields yields none")

    # A shell's companion executable is verified with it: er_cel_shade.dll's compiler helper.
    check(
        companion_artifacts(["er-cel-shade"]) == [("er-shader-compiler", "er-shader-compiler.exe")],
        "the shader editor's compiler helper is verified with er_cel_shade.dll",
    )
    check(
        companion_artifacts(["er-quickload", "er-crash-logging"]) == [],
        "a shell with no companion adds nothing to verify",
    )

    # ...and its fetched compiler is required with it, where the DLL itself looks for it.
    check(
        fetched_files(["er-cel-shade"]) == [("er-cel-shade", "dxcompiler.dll", "fetch-dxcompiler.py")],
        "er_cel_shade.dll's dxcompiler.dll is required with it",
    )
    check(
        fetched_files(["er-quickload", "er-crash-logging"]) == [],
        "a shell with no fetched file requires nothing",
    )
    check(
        all((SCRIPTS / script).is_file() for _, _, script in fetched_files(["er-cel-shade"])),
        "the fetch script a shell names exists",
    )
    check(
        FETCHED_ALSO_AT["dxcompiler.dll"].as_posix() == "er-shader-editor/compiler"
        and '"compiler"'
        in (REPO_ROOT / "crates/er-cel-shade/src/editor/compiler.rs").read_text(encoding="utf-8"),
        "the game-directory place matches where er_cel_shade.dll looks (COMPILER_DIRECTORY)",
    )

    # The silent no-op this refusal closes: the mode accepted and the marker files written while the
    # closure excludes the harness.
    check(
        harness_drive_refusal(None, []) is None,
        "a run that asked for no drive is never refused",
    )
    check(
        harness_drive_refusal("buildimport", [HARNESS_PACKAGE, "er-quickload"]) is None,
        "a drive with the harness in the profile is allowed",
    )
    refusal = harness_drive_refusal("buildimport", ["er-quickload"])
    check(
        refusal is not None and HARNESS_PACKAGE in refusal and "--agent-driven" in refusal,
        "a drive without the harness is refused, and the refusal names the invocation to use",
    )

    # The harness's command loop runs even when nothing drives, so its command file must follow the
    # run either way; the drive markers stay tied to a drive.
    passive_env = run_artifact_env(Path("/runs/r1"), None)
    driven_env = run_artifact_env(Path("/runs/r1"), "buildimport")
    check(
        passive_env.get("ER_HARNESS_CMD_PATH") == str(Path("/runs/r1/er-harness-cmd.txt"))
        and driven_env.get("ER_HARNESS_CMD_PATH") == passive_env.get("ER_HARNESS_CMD_PATH"),
        "the harness command file points at the run's directory with or without --harness-drive",
    )
    check(
        "ER_HARNESS_FORCE_DRIVE_PATH" not in passive_env
        and "ER_HARNESS_DRIVE_MODE_PATH" not in passive_env
        and "ER_HARNESS_FORCE_DRIVE_PATH" in driven_env
        and "ER_HARNESS_DRIVE_MODE_PATH" in driven_env,
        "the drive markers are named only for a run that asked for a drive",
    )

    import tempfile

    with tempfile.TemporaryDirectory() as raw:
        log = Path(raw) / "a.log"
        log.write_text("old line\n", encoding="utf-8")
        tail = LogTail(log)
        check(tail.new_text() == "", "a tail started now sees none of the pre-existing log")
        with log.open("a", encoding="utf-8") as handle:
            handle.write("new line\n")
        check(tail.new_text().strip() == "new line", "the tail sees only what was appended after")

        # The DLL rotates the log at startup; the tail must read the replacement from byte 0.
        log.rename(Path(raw) / "a.log.prev")
        log.write_text("fresh run line\n", encoding="utf-8")
        check(
            "fresh run line" in tail.new_text(),
            "after a log rotation the tail reads the new file from the start",
        )

        # Truncation in place: same inode, size back to ~0, so the recorded offset sits past EOF.
        # Seeking there reads nothing and the run gets reported "silent" while the DLL logs.
        big = Path(raw) / "trunc.log"
        big.write_text("x" * 5000 + "\n", encoding="utf-8")
        trunc_tail = LogTail(big)
        check(trunc_tail.new_text() == "", "a tail on a large log starts with nothing new")
        with big.open("w", encoding="utf-8") as handle:  # truncate, same inode
            handle.write("line after in-place truncation\n")
        check(
            "line after in-place truncation" in trunc_tail.new_text(),
            "an IN-PLACE truncation is detected and re-read from byte 0, not silently skipped",
        )

        # A read landing mid-write must yield nothing rather than a prefix that parses as a
        # complete record with its later fields missing.
        partial = Path(raw) / "partial.log"
        partial.write_text("", encoding="utf-8")
        partial_tail = LogTail(partial)
        with partial.open("a", encoding="utf-8") as handle:
            handle.write("runtime-config: loaded 'S:/g/er-quickload.toml' side")
        check(
            partial_tail.new_text() == "",
            "a half-written line is withheld until its newline arrives",
        )
        with partial.open("a", encoding="utf-8") as handle:
            handle.write("car=Z:/t/er_quickload.toml slot=4\n")
        check(
            "sidecar=Z:/t/er_quickload.toml" in partial_tail.new_text(),
            "the completed line is delivered whole on the next read",
        )

    block = running_block(
        {
            "run_id": "r1",
            "pid": 42,
            "started": "now",
            "branch": "feat/x",
            "head": "a" * 40,
            "merge_base": "b" * 40,
            "base_ref": "origin/main",
            "dirty": False,
            "dlls": [("er_quickload.dll", "c" * 64)],
            "ersc": "/game/ersc.dll",
            "excluded": [{"artifact": "er_loading_bar.dll", "kind": "present-compositor"}],
            "save": {
                "name": "Bonky Bean",
                "level": 139,
                "slot": 0,
                "save_file": "/c/ER0000.sl2",
                "container": "sl2",
                "source_writable": False,
                "seed": 7,
            },
            "profile": "/p.me3",
            "sidecar": "/t/er_quickload.toml",
            "evidence_class": "explicit-save-source",
            "testimony": "runtime-config: loaded ...",
        }
    )
    check("ELDEN RING IS RUNNING" in block, "the block announces the run")
    check("Bonky Bean" in block and "RL139" in block, "the block names the decoded character")
    # No flag chose this character, so the block must point at the thing that did. Anyone wanting
    # a different one has to edit the toml, and the block is where they learn that.
    check(
        "er-quickload.toml" in block,
        "the block names the toml as what chose this character, since no flag can",
    )
    check("EXCLUDED er_loading_bar.dll" in block, "the block names excluded DLLs")
    check(
        "NOT claimed" in block and "world loaded" in block,
        "the block states what it does NOT claim, so it cannot be over-read",
    )
    check(block.startswith("```") and block.rstrip().endswith("```"), "the block is copy-pasteable")

    failure = failed_block("r2", "no DLL testimony", ["pid 9 exited"])
    check("DID NOT START" in failure, "the failure block cannot be mistaken for success")

    # The stale-launcher reader, against this process rather than a fixture: it must find the
    # live `me3 launch` processes and nothing else, and it must survive a pid that exits
    # mid-scan. Asserting the shape rather than a count, because whether a launcher happens to
    # be up while the selftest runs is not this function's business.
    for pid, profile in stale_launchers():
        check(isinstance(pid, int) and pid > 0, f"a launcher pid must be a pid: {pid!r}")
        check(isinstance(profile, str) and profile, f"a profile must be named: {profile!r}")
        check(er_run_lib.process_alive(pid), f"a reported launcher must be alive: {pid}")
    check(
        "me3" not in {Path(sys.argv[0]).name},
        "the reader must not be able to match the selftest's own process",
    )
    check("ELDEN RING IS RUNNING" not in failure, "the failure block never contains the running banner")

    # A DLL that loaded and ignored the overlay is not the same failure as a DLL that never spoke.
    with tempfile.TemporaryDirectory() as raw:
        log = Path(raw) / "auto.log"
        log.write_text("", encoding="utf-8")
        tail = LogTail(log)
        log.write_text(
            "runtime-config: loaded 'S:/g/er-quickload.toml' sidecar=<none> "
            "save_file=Z:/other/ER0000.sl2 slot=0\n",
            encoding="utf-8",
        )
        verdict = await_testimony([tail], Path("/t/er_quickload.toml"), os.getpid())
        check(
            verdict["status"] == "wrong-sidecar",
            f"a loaded-but-different-sidecar line is 'wrong-sidecar', not silence (got {verdict['status']})",
        )
        check(
            verdict.get("save_file") == "Z:/other/ER0000.sl2",
            "the wrong-sidecar verdict carries the save the DLL ACTUALLY loaded",
        )

        log2 = Path(raw) / "match.log"
        log2.write_text("", encoding="utf-8")
        tail2 = LogTail(log2)
        log2.write_text(
            "runtime-config: loaded 'S:/g/er-quickload.toml' sidecar=Z:/t/er_quickload.toml slot=3\n",
            encoding="utf-8",
        )
        verdict2 = await_testimony([tail2], Path("/t/er_quickload.toml"), os.getpid())
        check(verdict2["status"] == "confirmed", "a matching sidecar line confirms the run")

        # The redirect's own failure mode. The artifacts go to this run's directory via
        # ER_QUICKLOAD_*_PATH, which has to survive launch.sh -> me3 -> the compat tool -> the game.
        # If any link drops the environment the DLL falls back to the game directory, and a gate
        # watching only the redirected path would call a healthy run silent. Both are watched, and
        # the verdict must name whichever one actually spoke.
        redirected = Path(raw) / "run-dir"
        redirected.mkdir()
        fallback_dir = Path(raw) / "game-dir"
        fallback_dir.mkdir()
        for which, home in (("redirect", redirected), ("fallback", fallback_dir)):
            live = home / AUTOLOAD_LOG_NAME
            live.write_text("", encoding="utf-8")
            other = (fallback_dir if home is redirected else redirected) / AUTOLOAD_LOG_NAME
            other.write_text("", encoding="utf-8")
            both = [LogTail(redirected / AUTOLOAD_LOG_NAME), LogTail(fallback_dir / AUTOLOAD_LOG_NAME)]
            live.write_text(
                "runtime-config: loaded 'S:/g/er-quickload.toml' "
                "sidecar=Z:/t/er_quickload.toml slot=3\n",
                encoding="utf-8",
            )
            verdict_either = await_testimony(both, Path("/t/er_quickload.toml"), os.getpid())
            check(
                verdict_either["status"] == "confirmed"
                and verdict_either.get("log") == str(live),
                f"testimony written to the {which} path confirms, and the verdict names that path",
            )

        # A closure without er_quickload.dll (the only shell that writes a `runtime-config: loaded`
        # line): the weak witness, another shell's own log, must show the game is up.
        weak_dir = Path(raw) / "weakwitness"
        weak_dir.mkdir()
        launched = time.time()
        # A log that predates the launch must not count: it is last run's evidence.
        stale = weak_dir / "er-invasion-warp.log"
        stale.write_text("from a previous run\n", encoding="utf-8")
        os.utime(stale, (launched - 600, launched - 600))
        fresh_written = threading.Event()

        def write_fresh() -> None:
            (weak_dir / "er-net-effects.log").write_text("hello\n", encoding="utf-8")
            fresh_written.set()

        writer_weak = threading.Thread(target=write_fresh, daemon=True)
        writer_weak.start()
        try:
            weak = await_any_dll_log(weak_dir, os.getpid(), launched)
        finally:
            writer_weak.join(timeout=2)
        check(
            weak["status"] == "confirmed-weak",
            f"a run without er_quickload.dll confirms from any DLL's log (got {weak['status']})",
        )
        check(
            weak.get("log") == "er-net-effects.log",
            f"the FRESH log is the witness, not the stale one (got {weak.get('log')})",
        )

        # And the block must not borrow the strong claim when only the weak witness was had.
        weak_block = running_block(
            {
                "run_id": "r-weak", "pid": 1, "started": "now", "branch": "b",
                "head": "a" * 40, "merge_base": "b" * 40, "base_ref": "origin/main",
                "dirty": False, "dlls": [("er_invasion_warp.dll", "c" * 64)],
                "ersc": None, "excluded": [],
                # A decoded save is mandatory in every block; this case is about the witness being
                # weak, not the identity being unknown.
                "save": {
                    "name": "Selftest", "level": 1, "slot": 0, "container": "sl2",
                    "save_file": "/corpus/ER0000.sl2", "seed": 1, "source_writable": False,
                },
                "profile": "/p.me3",
                "sidecar": "/s.toml", "evidence_class": "x",
                "testimony": "er-net-effects.log written after launch", "witness": "weak",
            }
        )
        check(
            "sidecar was NOT verified" in weak_block,
            "the weak-witness block says outright that the sidecar was not verified",
        )

        # The loaded line is ~540 bytes and does not land in one write; its first write has no
        # `sidecar=` yet. `wrong-sidecar` is terminal (the DLL reads its config once), so the input
        # must be a whole line before it is judged.
        split_log = Path(raw) / "split.log"
        split_log.write_text("", encoding="utf-8")
        observed_partial = threading.Event()

        class SignallingTail(LogTail):
            """Fires the instant the partial line has been read, so the completing write is
            ordered by an observed event rather than by a sleep the timing gate would reject."""

            def new_text(self) -> str:
                text = super().new_text()
                observed_partial.set()
                return text

        split_tail = SignallingTail(split_log)
        with split_log.open("a", encoding="utf-8") as handle:
            handle.write("runtime-config: loaded 'S:/g/er-quickload.toml' side")

        def finish_line() -> None:
            observed_partial.wait(timeout=5)
            with split_log.open("a", encoding="utf-8") as handle:
                handle.write("car=Z:/t/er_quickload.toml save_file=Z:/c/ER0000.sl2 slot=4\n")

        writer = threading.Thread(target=finish_line, daemon=True)
        writer.start()
        try:
            verdict_split = await_testimony(
                [split_tail], Path("/t/er_quickload.toml"), os.getpid()
            )
        finally:
            writer.join(timeout=2)
        check(
            verdict_split["status"] == "confirmed",
            f"a loaded line arriving in two writes confirms instead of condemning the run "
            f"(got {verdict_split['status']})",
        )

    # The game directory is written to constantly during boot, so every inotify slice returns
    # instantly. The budget must be wall-clock: a directory churning with events must not shorten it.
    with tempfile.TemporaryDirectory() as raw:
        busy_dir = Path(raw)
        quiet_log = busy_dir / "never-written.log"
        quiet_log.write_text("", encoding="utf-8")
        tail3 = LogTail(quiet_log)

        stop = threading.Event()

        def churn() -> None:
            counter = 0
            while not stop.is_set():
                (busy_dir / f"noise-{counter % 8}.tmp").write_text(str(counter), encoding="utf-8")
                counter += 1
                stop.wait(0.01)

        global TESTIMONY_BUDGET_SECONDS
        previous_budget, TESTIMONY_BUDGET_SECONDS = TESTIMONY_BUDGET_SECONDS, 2.0
        worker = threading.Thread(target=churn, daemon=True)
        worker.start()
        try:
            started_at = time.monotonic()
            verdict3 = await_testimony(
                [tail3], Path("/t/er_quickload.toml"), os.getpid()
            )
            elapsed = time.monotonic() - started_at
        finally:
            stop.set()
            worker.join(timeout=2)
            TESTIMONY_BUDGET_SECONDS = previous_budget

        check(verdict3["status"] == "silent", "a genuinely silent log is reported silent")
        check(
            elapsed >= 1.8,
            f"a directory churning with events still consumes the FULL wall-clock budget "
            f"(waited {elapsed:.2f}s of 2.0s)",
        )

    # The artifact redirect, checked against the audit's view of what the DLLs actually honour.
    # Two lists that must agree, so neither can rot alone: the audit reads the knobs out of the Rust
    # sources, and this is the launcher that has to set them. A knob added to the DLLs and not here
    # means that artifact silently goes back to the single-slot game directory.
    import importlib.util

    spec = importlib.util.spec_from_file_location(
        "er_artifact_redirect_audit", SCRIPTS / "er-artifact-redirect-audit.py"
    )
    audit_module = importlib.util.module_from_spec(spec)
    # Registered before execution: `@dataclass` resolves its own module out of `sys.modules` while
    # the class body runs, and an unregistered module makes that lookup return None.
    sys.modules[spec.name] = audit_module
    spec.loader.exec_module(audit_module)
    honoured = {knob.env for knob in audit_module.discover_knobs()}
    check(
        len(honoured) >= 6,
        f"the audit found the DLLs' redirect knobs to compare against ({len(honoured)})",
    )
    check(
        honoured == set(ARTIFACT_ENV),
        "ARTIFACT_ENV redirects EVERY knob the DLLs honour "
        f"(missing here: {sorted(honoured - set(ARTIFACT_ENV))}; "
        f"here but not honoured: {sorted(set(ARTIFACT_ENV) - honoured)})",
    )
    check(
        len(set(ARTIFACT_ENV.values())) == len(ARTIFACT_ENV),
        "no two knobs are pointed at the same filename, which would have them overwrite each other",
    )

    # Two consecutive runs, end to end, with no game: the real ARTIFACT_ENV, the real per-run
    # directory, the real `RunState.cleanup`, and a stand-in writer that reproduces the DLL's
    # rotation (`er_game_base::log::begin_fresh_run`: drop `<name>.prev`, rename, truncate).
    # The claim under test is the only one that matters -- after run 2, run 1 is still readable.
    with tempfile.TemporaryDirectory() as raw:
        root = Path(raw)
        game_dir_stub = root / "Game"
        game_dir_stub.mkdir()
        previous_root, er_run_lib.RUN_STATE_ROOT = er_run_lib.RUN_STATE_ROOT, root

        def fake_dll_write(env: dict[str, str], marker: str) -> None:
            """One process's worth of writing, through the same rotation the DLL performs."""
            for path_text in env.values():
                path = Path(path_text)
                path.parent.mkdir(parents=True, exist_ok=True)
                previous = path.with_name(path.name + ".prev")
                previous.unlink(missing_ok=True)
                if path.exists():
                    path.rename(previous)
                path.write_text(f"{marker}\n", encoding="utf-8")

        try:
            run_dirs = []
            for marker in ("RUN-1 EVIDENCE", "RUN-2 EVIDENCE"):
                run_id = f"br-selftest-{marker[4]}"
                run_dir = er_run_lib.RUN_STATE_ROOT / run_id
                run_dir.mkdir(parents=True, exist_ok=True)
                fake_dll_write(
                    {env: str(run_dir / name) for env, name in ARTIFACT_ENV.items()}, marker
                )
                staged = root / f"{run_id}.me3"
                staged.write_text("profileVersion = \"v1\"\n", encoding="utf-8")
                state = er_run_lib.RunState(
                    run_id=run_id, pid=999_999_997, profile=str(staged),
                    remove_paths=[str(staged)],
                )
                state.save()
                state.cleanup()  # the reaper's job, run immediately
                run_dirs.append(run_dir)

            first = (run_dirs[0] / AUTOLOAD_LOG_NAME).read_text(encoding="utf-8").strip()
            second = (run_dirs[1] / AUTOLOAD_LOG_NAME).read_text(encoding="utf-8").strip()
            check(
                first == "RUN-1 EVIDENCE" and second == "RUN-2 EVIDENCE",
                f"after two runs BOTH are readable in their own directories (got {first!r}, "
                f"{second!r})",
            )
            check(
                all(
                    (run_dirs[0] / name).is_file() for name in ARTIFACT_ENV.values()
                ),
                f"all {len(ARTIFACT_ENV)} of run 1's artifacts survived run 2 and both cleanups",
            )
            check(
                not (run_dirs[0] / f"{AUTOLOAD_LOG_NAME}.prev").exists(),
                "run 1's file was never rotated, because run 2 never wrote to its path",
            )

            # The same two runs without the redirect -- the bug, reproduced, so the check above is
            # measuring the fix rather than an accident of the fixture.
            shared = {env: str(game_dir_stub / name) for env, name in ARTIFACT_ENV.items()}
            fake_dll_write(shared, "RUN-1 EVIDENCE")
            fake_dll_write(shared, "RUN-2 EVIDENCE")
            fake_dll_write(shared, "RUN-3 EVIDENCE")
            surviving = (game_dir_stub / f"{AUTOLOAD_LOG_NAME}.prev").read_text(encoding="utf-8")
            check(
                "RUN-1 EVIDENCE" not in surviving,
                "unredirected, run 1 is GONE two launches later -- the failure being fixed",
            )
        finally:
            er_run_lib.RUN_STATE_ROOT = previous_root

    redirect_block = running_block(
        {
            "run_id": "r3", "pid": 1, "started": "now", "branch": "b", "head": "a" * 40,
            "merge_base": "b" * 40, "base_ref": "origin/main", "dirty": False,
            "dlls": [("er_quickload.dll", "c" * 64)], "ersc": None, "excluded": [],
            # Every block carries a decoded character.
            "save": {
                "name": "Selftest", "level": 1, "slot": 0, "container": "sl2",
                "save_file": "/corpus/ER0000.sl2", "seed": 1, "source_writable": False,
            },
            "profile": "/p.me3", "sidecar": "/s.toml", "evidence_class": "x",
            "testimony": "runtime-config: loaded ...",
            "artifact_dir": "/cache/er-me3-runs/r3",
        }
    )
    check(
        "/cache/er-me3-runs/r3" in redirect_block,
        "the block tells the reader where this run's artifacts are",
    )
    check(
        "artifacts above are kept" in redirect_block,
        "the block states that cleanup does NOT remove the artifacts, so they can be relied on",
    )

    # The save gate's refusals must name what happened (a failed read of a save on an autofs CIFS
    # share is not an empty slot): er-pick-save exits non-zero with the cause; these pin that the
    # cause reaches the refusal, and that "no occupied character" is left for the one case it
    # describes.
    gate_save = Path("/selftest/corpus/ER0000.sl2")
    pick_cause = (
        f"er-pick-save: cannot decode slot 0: read 4096 bytes of {gate_save}, expected 28967888"
    )

    def gate_refusal(code: int, out: str, err: str) -> str | None:
        saved = {
            name: globals()[name]
            for name in ("run_script", "configured_save_selection", "game_dir", "await_save_root")
        }
        globals()["run_script"] = lambda *_args: (code, out, err)
        globals()["await_save_root"] = lambda _path: 1
        globals()["configured_save_selection"] = lambda: (gate_save, 0)
        globals()["game_dir"] = lambda: Path("/selftest/game")
        try:
            resolve_configured_save()
            return None
        except RuntimeError as refusal:
            return str(refusal)
        finally:
            globals().update(saved)

    refusal = gate_refusal(1, "", pick_cause + "\n")
    check(
        refusal is not None
        and pick_cause in refusal
        and "no occupied character" not in refusal,
        f"a failed save read is refused with er-pick-save's cause, not as an empty slot ({refusal})",
    )
    refusal = gate_refusal(0, json.dumps({"count": 0, "targets": []}), "")
    check(
        refusal is not None and "no occupied character" in refusal,
        "a slot er-pick-save found unoccupied is still refused as no occupied character",
    )
    other = {"save_file": "/selftest/corpus/sub/ER0000.co2", "slot": 0, "name": "Other", "level": 1}
    refusal = gate_refusal(0, json.dumps({"count": 1, "targets": [other]}), "")
    check(
        refusal is not None
        and other["save_file"] in refusal
        and "no occupied character" not in refusal,
        f"a decode of a different container than the configured one says so ({refusal})",
    )

    # A save root still automounting. The fake probe blocks (times out) for its first slices, as
    # the CIFS share did for 28 s; the fake clock moves one slice per probe, so no real mount and
    # no real wait is involved.
    def mount_wait(blocked_slices: int) -> tuple[int | None, str | None, int]:
        now = [0.0]
        calls = [0]

        def probe(_path: Path) -> None:
            calls[0] += 1
            now[0] += SAVE_ROOT_PROBE_SLICE_SECONDS
            if calls[0] <= blocked_slices:
                raise subprocess.TimeoutExpired("probe", SAVE_ROOT_PROBE_SLICE_SECONDS)

        try:
            return await_save_root(Path("/selftest/share"), probe, lambda: now[0]), None, calls[0]
        except RuntimeError as refusal:
            return None, str(refusal), calls[0]

    probes, refusal, _ = mount_wait(2)
    check(
        probes == 3 and refusal is None,
        f"a save root that blocks for {2 * SAVE_ROOT_PROBE_SLICE_SECONDS}s while mounting, longer "
        f"than the {SUBPROCESS_TIMEOUT}s step bound, is waited for (probes={probes}, {refusal})",
    )
    probes, refusal, _ = mount_wait(0)
    check(probes == 1 and refusal is None, "a save root already reachable costs one probe")
    _, refusal, calls = mount_wait(10_000)
    check(
        refusal is not None
        and "/selftest/share" in refusal
        and calls * SAVE_ROOT_PROBE_SLICE_SECONDS
        <= SAVE_ROOT_MOUNT_BUDGET_SECONDS + 2 * SAVE_ROOT_PROBE_SLICE_SECONDS,
        f"a save root that never finishes mounting is refused near the budget ({calls} probes, {refusal})",
    )
    check(
        0 < SAVE_ROOT_PROBE_SLICE_SECONDS <= SUBPROCESS_TIMEOUT
        and SAVE_ROOT_MOUNT_BUDGET_SECONDS > SUBPROCESS_TIMEOUT,
        "each mount probe stays under the step ceiling while the mount budget exceeds it",
    )
    with tempfile.TemporaryDirectory() as raw:
        check(await_save_root(Path(raw)) == 1, "the real probe lists a local directory in one probe")
        check(
            await_save_root(Path(raw) / "missing") == 1,
            "a missing root is not waited on; er-pick-save reports it",
        )
    # The wait runs before the bounded decode, on the directory the decode searches.
    order: list[str] = []
    saved = {name: globals()[name] for name in ("run_script", "configured_save_selection", "await_save_root")}
    globals()["configured_save_selection"] = lambda: (gate_save, 0)
    globals()["await_save_root"] = lambda path: order.append(f"wait {path}") or 1
    globals()["run_script"] = lambda *args: (
        order.append(f"decode {args[-1]}") or (0, json.dumps({"count": 0, "targets": []}), "")
    )
    try:
        try:
            resolve_configured_save()
        except RuntimeError:
            pass
    finally:
        globals().update(saved)
    check(
        order == [f"wait {gate_save.parent}", f"decode {gate_save.parent}"],
        f"the save root is waited for before er-pick-save decodes it ({order})",
    )

    # `--stamp-only`. Each fake evidence check writes into the watched directory, so every wait
    # returns on that write rather than on its slice, and the fake clock moves a second per read.
    with tempfile.TemporaryDirectory() as raw:
        watched = Path(raw)
        ticks = iter(range(10_000))
        calls: list[str] = []

        def fake_check(results):
            def check_sha(sha: str) -> tuple[bool, str]:
                calls.append(sha)
                (watched / f"write-{len(calls)}.log").write_text("x", encoding="utf-8")
                passed = results[min(len(calls), len(results)) - 1]
                return passed, "found" if passed else "no log names it"
            return check_sha

        waited = await_stamp(
            "a" * 40, [watched], os.getpid(), budget=60,
            check=fake_check([False, False, True]), clock=lambda: float(next(ticks)),
        )
        check(
            waited["landed"] and len(calls) == 3 and calls[0] == "a" * 40,
            f"the stamp wait re-checks after each write and stops at the first pass ({waited})",
        )
        calls.clear()
        waited = await_stamp(
            "b" * 40, [watched], os.getpid(), budget=5,
            check=fake_check([False]), clock=lambda: float(next(ticks)),
        )
        check(
            not waited["landed"] and 1 < len(calls) < 10 and not waited.get("launcher_exited"),
            f"a stamp that never lands ends the wait at the budget ({len(calls)} checks)",
        )

    landed_line = stamp_line("c" * 40, 120, {"landed": True, "note": "n", "seconds": 7}, True, "td")
    missed_line = stamp_line("c" * 40, 120, {"landed": False, "note": "n", "seconds": 120}, True, "td")
    stuck_line = stamp_line("c" * 40, 120, {"landed": False, "note": "n", "seconds": 120}, False, "why")
    check(
        "landed" in landed_line and "game was closed" in landed_line and "\n" not in landed_line,
        f"a landed stamp reports one line saying the game was closed ({landed_line})",
    )
    check(
        "did NOT land within 120s" in missed_line and "closed anyway" in missed_line,
        f"a missed stamp says so and that the game was closed anyway ({missed_line})",
    )
    check("NOT closed: why" in stuck_line, "a teardown that failed is not reported as a close")

    class FakeTeardown:
        DEFAULT_PREFIX = "/prefix"

        def __init__(self, wedged: bool, readings: list[str] | None = None) -> None:
            self.wedged = wedged
            self.readings = list(readings or [])
            self.samples = 0
            self.reasons: list[str] = []

        def game_health(self, _prefix):
            self.samples += 1
            if self.readings:
                return self.readings.pop(0)
            return "husk" if self.wedged else "ok"

        def wedged_and_walkable(self, health):
            return health == "husk"

        def recent_walk_report(self):
            return None

        def teardown(self, _prefix, verbose=True, reason=""):
            self.reasons.append(reason)
            return 1

        def survivors(self, _prefix):
            return []

    fake = FakeTeardown(wedged=False)
    closed, _detail = stamp_teardown("stamped-br-x", fake)
    check(closed and fake.reasons == ["stamped-br-x"], "the close goes through er-teardown with reason stamped-<run-id>")
    # Each fake health sample advances this clock by er-teardown's real 3 s CPU window.
    def sample_clock(fake_td: FakeTeardown):
        return lambda: 3.0 * fake_td.samples

    fake = FakeTeardown(wedged=True)
    closed, detail = stamp_teardown("stamped-br-x", fake, clock=sample_clock(fake))
    check(
        not closed and fake.reasons == [] and fake.samples > 1 and "stayed WEDGED for 60s" in detail,
        "an unwalked game WEDGED on every sample for the whole confirm window is left up, as "
        f"er-teardown would ({fake.samples} samples: {detail})",
    )
    # Run br-20261214-004942-1287: the stamp landed during a 19.2 s boot stall (main thread in
    # `D wait_for_response`, 0 ticks per 3 s sample), and the one sample taken then read HUSK and
    # left a healthy game up. Seven husk samples (~21 s), then the game runs: it must be closed.
    fake = FakeTeardown(wedged=False, readings=["husk"] * 7)
    closed, detail = stamp_teardown("stamped-br-x", fake, clock=sample_clock(fake))
    check(
        closed and fake.reasons == ["stamped-br-x"] and fake.samples == 8,
        "a game that reads WEDGED only during a boot stall is closed once a sample sees it run "
        f"({fake.samples} samples: {detail})",
    )

    # A false "1 prefix process(es) survived" on a stamp-only close, reproduced with a real launcher
    # child: this interpreter run under the name `me3`, spawned by this
    # process and not reaped, as `launch.sh`'s exec'd `me3` is. The fake teardown asks it to exit
    # the way SIGTERM does; the verdict comes from the real er-teardown, judging only that pid's
    # rows, so a real `me3` running beside the selftest is never touched or counted.
    real_teardown = _teardown_module()
    with tempfile.TemporaryDirectory() as raw:
        me3 = Path(raw) / "me3"
        me3.symlink_to(sys.executable)
        children: list[subprocess.Popen] = []

        def launcher_child() -> subprocess.Popen:
            child = subprocess.Popen(
                [str(me3), "-c", "import sys; sys.stdin.read()"],
                stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            children.append(child)
            return child

        class LauncherTeardown(FakeTeardown):
            def __init__(self, launcher: subprocess.Popen, exits: bool, grace_ms: int) -> None:
                super().__init__(wedged=False)
                self.launcher, self.exits, self.grace_ms = launcher, exits, grace_ms
                self.listed: list[dict] = []

            def teardown(self, prefix, verbose=True, reason=""):
                self.reasons.append(reason)
                if self.exits:
                    self.launcher.stdin.close()
                    real_teardown.wait_for_exit([self.launcher.pid], real_teardown.KILL_GRACE_MS)
                return 1

            def survivors(self, prefix):
                self.listed = [
                    row for row in real_teardown.survey(prefix) if row["pid"] == self.launcher.pid
                ]
                return real_teardown.survivors(prefix, grace_ms=self.grace_ms, rows=self.listed)

        try:
            no_prefix = str(Path(raw) / "no-prefix")
            launcher = launcher_child()
            fake = LauncherTeardown(launcher, exits=True, grace_ms=real_teardown.KILL_GRACE_MS)
            fake.DEFAULT_PREFIX = no_prefix
            closed, detail = stamp_teardown("stamped-br-x", fake)
            check(
                closed and [row["state"] for row in fake.listed] == ["Z"],
                "an exited launcher this process never reaped is listed as a zombie and does not "
                f"fail the close ({detail})",
            )
            reap_own_child(launcher.pid)
            check(
                not Path(f"/proc/{launcher.pid}").exists(),
                "reap_own_child removes this process's exited launcher from /proc",
            )

            launcher = launcher_child()
            fake = LauncherTeardown(launcher, exits=True, grace_ms=real_teardown.KILL_GRACE_MS)
            fake.DEFAULT_PREFIX = no_prefix
            closed, detail = stamp_teardown("stamped-br-x", fake, own_child=launcher.pid)
            check(
                closed and fake.listed == [],
                f"with own_child the exited launcher is reaped before the survivor check ({detail})",
            )

            launcher = launcher_child()
            fake = LauncherTeardown(launcher, exits=False, grace_ms=50)
            fake.DEFAULT_PREFIX = no_prefix
            closed, detail = stamp_teardown("stamped-br-x", fake, own_child=launcher.pid)
            check(
                not closed and f"me3 {launcher.pid}" in detail and "survived" in detail,
                f"a launcher that really keeps running fails the close and is named ({detail})",
            )
        finally:
            for child in children:
                if child.stdin and not child.stdin.closed:
                    child.stdin.close()
            real_teardown.wait_for_exit([child.pid for child in children], real_teardown.KILL_GRACE_MS)
            for child in children:
                if child.poll() is None:
                    child.kill()
                child.wait()
    check(
        callable(getattr(_teardown_module(), "teardown", None)),
        "the real er-teardown.py imports and exposes teardown()",
    )
    # The selftest's children run under windows of scripts/starved_or_hung.py: starved under the
    # check suite's SCHED_IDLE they get more; hung or spinning they raise.
    import starved_or_hung

    refused = starved_or_hung.run(
        [sys.executable, str(Path(__file__).resolve()), "--stamp-only", "--dry-run"],
        text=True, window=SUBPROCESS_TIMEOUT,
    )
    check(
        refused.returncode == 2 and "--dry-run launches nothing" in refused.stderr,
        "--stamp-only with --dry-run is refused before anything is staged",
    )
    check(
        "--stamp-only" in (REPO_ROOT / "AGENTS.md").read_text(encoding="utf-8"),
        "AGENTS.md's push section names --stamp-only",
    )

    # The launch inherits every allowed CPU even when this script runs narrowed (2026-12-02: a game
    # on the agent's 0xc0c0 mask dies in Wwise init). Narrow this thread the way the agent's process
    # is, start a child the way the launch does, and read the child's own affinity.
    allowed = er_run_lib.allowed_cpus()
    before = os.sched_getaffinity(0)
    narrow = {min(allowed)}
    os.sched_setaffinity(0, narrow)
    try:
        with er_run_lib.game_cpu_affinity():
            child_out = starved_or_hung.run(
                [sys.executable, "-c", "import os; print(','.join(map(str, sorted(os.sched_getaffinity(0)))))"],
                text=True, window=SUBPROCESS_TIMEOUT,
            ).stdout
        after = os.sched_getaffinity(0)
    finally:
        os.sched_setaffinity(0, before)
    child_cpus = {int(c) for c in child_out.strip().split(",") if c}
    check(
        len(allowed) > 1 and child_cpus == allowed,
        f"a launch from a thread narrowed to CPU {min(allowed)} runs on all {len(allowed)} allowed CPUs "
        f"(child got {sorted(child_cpus)})",
    )
    check(after == narrow, "the launching thread gets its own narrow mask back afterwards")
    check(
        _launch_popen_is_widened(Path(__file__).read_text(encoding="utf-8")),
        "the game's launch Popen (the one naming LAUNCHER) runs inside game_cpu_affinity()",
    )
    check(
        not _launch_popen_is_widened(
            "import subprocess\nsubprocess.Popen(['bash', str(LAUNCHER)])\n"
        ),
        "...and that check refuses a launch Popen outside it",
    )
    launcher_text = LAUNCHER.read_text(encoding="utf-8") if LAUNCHER.is_file() else ""
    check(
        "taskset -pc" in launcher_text,
        f"the user launcher widens CPU affinity itself before exec ({LAUNCHER})",
    )

    # `--default-save` decodes the container a no-save_file boot opens, so it has to name that
    # container the way the DLL does: ERSC's `[SAVE] save_file_extension`, else `.co2`, and `.sl2`
    # for a vanilla run. Mirrors `er_save_redirect::parse_ersc_save_file_extension`.
    check(
        parse_ersc_save_file_extension("[SAVE]\nsave_file_extension = co2\n") == "co2",
        "ersc's [SAVE] save_file_extension is read",
    )
    check(
        parse_ersc_save_file_extension("[MISC]\nsave_file_extension = co2\n") is None,
        "the key outside [SAVE] does not count",
    )
    check(
        parse_ersc_save_file_extension("[SAVE]\nsave_file_extension = ../x\n") is None,
        "a non-alphanumeric extension is refused, so it cannot steer a path",
    )
    check(
        parse_ersc_save_file_extension("[save]\n; note\nSave_File_Extension = sav ; tail\n") == "sav",
        "section and key are case-insensitive and ';' comments are stripped",
    )
    check(
        default_save_extension(vanilla=True) == VANILLA_SAVE_EXTENSION,
        "a --vanilla default-save run decodes the .sl2, the only container vanilla opens",
    )
    installed_ini = game_dir() / "SeamlessCoop" / "ersc_settings.ini"
    expected_extension = (
        parse_ersc_save_file_extension(installed_ini.read_text(encoding="utf-8", errors="replace"))
        if installed_ini.is_file()
        else None
    ) or DEFAULT_SEAMLESS_SAVE_EXTENSION
    check(
        default_save_extension(vanilla=False) == expected_extension,
        f"a Seamless default-save run names ersc's configured container (.{expected_extension})",
    )

    # The stored last-used slot, read off the real containers this flag targets when they exist.
    # A reader that returned None here would refuse every --default-save launch.
    try:
        account = default_user_save_dir()
    except RuntimeError:
        account = None
    if account is None:
        print("  skip  no APPDATA account directory, so no live container to read")
    else:
        spec = importlib.util.spec_from_file_location("save_slot_oracle", SCRIPTS / "save-slot-oracle.py")
        save_oracle = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(save_oracle)
        for extension in DECODABLE_SAVE_EXTENSIONS:
            live = account / f"ER0000.{extension}"
            if not live.is_file():
                continue
            live_bytes = live.read_bytes()
            # A container with no character stores no last-used slot (its menu-save blob is
            # empty), and `resolve_default_save` refuses it for that reason, so only an occupied
            # container is held to having one.
            occupied = save_oracle.active_slot_bitmap(live_bytes)
            if occupied is not None and not any(occupied):
                print(f"  skip  {live.name} in the live account holds no character")
                continue
            stored_slot = save_oracle.last_used_slot(live_bytes)
            check(
                stored_slot is not None and 0 <= stored_slot < save_oracle.SLOT_COUNT,
                f"{live.name} in the live account stores a readable last-used slot ({stored_slot})",
            )

    default_block = running_block(
        {
            "run_id": "r-default", "pid": 1, "started": "now", "branch": "b", "head": "a" * 40,
            "merge_base": "b" * 40, "base_ref": "origin/main", "dirty": False,
            "dlls": [("er_quickload.dll", "c" * 64)], "ersc": "/game/ersc.dll", "excluded": [],
            "save": {
                "name": "Ordinary Bean", "level": 713, "slot": 2, "container": "co2",
                "save_file": "/appdata/EldenRing/1/ER0000.co2", "seed": None,
                "source_writable": True, "default_user_save": True, "save_file_default": True,
                "last_used_slot": 2,
            },
            "profile": "/p.me3", "sidecar": "/s.toml", "evidence_class": "default-user-save",
            "testimony": "runtime-config: loaded ...",
        }
    )
    check(
        "save_file_default = true" in default_block and "stores as last used" in default_block,
        "a --default-save block names the sidecar key and the slot rule that chose the character",
    )
    check(
        "chosen by     er-quickload.toml" not in default_block,
        "a --default-save block does not claim the toml chose the character",
    )

    check(LAUNCHER.is_file(), f"the user launcher this delegates to exists ({LAUNCHER})")
    check((SCRIPTS / "er-run-reaper.py").is_file(), "the reaper it detaches exists")

    print("selftest:", "PASS" if ok else "FAIL")
    return EXIT_OK if ok else EXIT_ERROR


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--vanilla", action="store_true", help="omit ersc.dll; draw .sl2 saves only")
    parser.add_argument(
        "--default-save",
        action="store_true",
        help="ignore er-quickload.toml's save_file for this run (sidecar save_file_default = true), "
        "so the DLL takes DEFAULT-USER-SAVE and the game opens the active Steam user's own APPDATA "
        "container -- .co2 with ersc, .sl2 with --vanilla. The character is the slot that container "
        "stores as last used (what its Continue loads), decoded before launch and pinned in the "
        "sidecar, since with no slot er_quickload never presses Continue. The game writes that "
        "save in place.",
    )
    parser.add_argument("--monitor", help="Hyprland monitor to move the ER window to when it appears")
    parser.add_argument(
        "--harness-drive",
        metavar="MODE",
        choices=(
            "boot",
            "reload",
            "reload2",
            "full",
            "menureload",
            "menuchain",
            "probe",
            "equip",
            "inv",
            "buildimport",
        ),
        help=(
            "arm er-input-harness to drive the MENU with real key events instead of standing down. "
            "The harness resolves Passive whenever the product DLL is loaded, which is every run here, "
            "so its whole menu drive -- OpenPauseMenu, NavToOptionSetting, TabToQuit -- has been dead "
            "code in every launch (`drive: mode='passive' phases=0`). This writes the two markers that "
            "override that, into the run's artifact directory where the DLL resolves them beside its "
            "log. Use it whenever a run has to reproduce something through the menu: a switch armed by "
            "a load armed without the menu proves nothing about a menu bug -- and since 2026-09-05 "
            "there is no such arm left, so loads 2..N happen HERE or not at all. `menureload` "
            "drives one; `menuchain` drives three, which is what a load-3 defect needs. "
            "`buildimport` presses the third cloned row -- Load Build from URL -- and then holds "
            "until the carried inventory's acquisition counter stops moving, which is the import "
            "having finished; it needs a `build_url` in the game-directory er-quickload.toml, "
            "because the row reads the link from there and does nothing without one."
        ),
    )
    parser.add_argument(
        "--agent-driven",
        action="store_true",
        help="declare that the AGENT drives this run's input, which lets a --with-pinned "
        "er-input-harness through the drives-input conflict. The run block then says outright "
        "that the player was not in control, so no such run can be mistaken for a user-driven "
        "one. Pass it when the agent chooses to drive a run's input itself; without it the "
        "closure refuses the harness, which is the correct default.",
    )
    parser.add_argument("--with", dest="pinned", action="append", default=[], metavar="PACKAGE")
    parser.add_argument(
        "--asset-package",
        action="append",
        default=[],
        metavar="DIR",
        help="an me3 asset package folder (game-data layout: asset/, map/, ...) to load beside "
        "the DLLs, repeatable. Restaged files show on an in-game area reload.",
    )
    parser.add_argument(
        "--without",
        dest="dropped",
        action="append",
        default=[],
        metavar="PACKAGE",
        help="exclude a shell the closure would otherwise load (repeatable). The run block "
        "lists it under EXCLUDED with reason `withheld`, so an A/B pair cannot be confused "
        "for two identical runs. Needed for the param-patching class: any DLL that mutates a "
        "param row moves the Seamless lobby key and silently drops you out of matchmaking.",
    )
    parser.add_argument(
        "--disable-arxan",
        action="store_true",
        help="ask me3 to disable Arxan anti-tamper. DIAGNOSTIC A/B ONLY: me3 logs "
        "`arxan detected: true` and leaves it ARMED by default, so an ordinary run here carries "
        "live anti-tamper. Turning it off changes what the game IS, so a run with this flag is "
        "never product proof -- it answers one question: does the fault survive without Arxan?",
    )
    parser.add_argument("--no-fetch", action="store_true", help="skip refreshing origin/main")
    parser.add_argument("--skip-steam-check", action="store_true")
    parser.add_argument(
        "--skip-x11-check",
        action="store_true",
        help="launch even when the X server has no client slots left for the game",
    )
    parser.add_argument(
        "--allow-stale-launcher",
        action="store_true",
        help="launch even though another me3 launcher is alive (it will probably fail)",
    )
    parser.add_argument("--dry-run", action="store_true", help="stage everything, launch nothing")
    parser.add_argument(
        "--stamp-only",
        action="store_true",
        help="the run exists only to stamp this checkout's HEAD for a push: after the launch block, "
        f"wait up to {STAMP_BUDGET_SECONDS:.0f}s for scripts/check-runtime-evidence.sh <HEAD> to "
        "exit 0, then close the game through er-teardown (reason stamped-<run-id>) whether or not "
        f"it did. Exits {EXIT_NO_STAMP} when the stamp did not land. Run it in the background.",
    )
    parser.add_argument("--status", metavar="RUN_ID")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()

    if args.selftest:
        return selftest()
    if args.stamp_only and args.dry_run:
        parser.error("--stamp-only waits for a run's stamp, and --dry-run launches nothing")
    if args.status:
        return status(args.status)

    try:
        args.branch = subprocess.run(
            ["git", "rev-parse", "--abbrev-ref", "HEAD"],
            cwd=REPO_ROOT,
            text=True,
            capture_output=True,
            timeout=20,
        ).stdout.strip()
        return launch(args)
    except RuntimeError as err:
        print(f"\ner-run-branch: {err}\n", file=sys.stderr)
        return EXIT_ERROR
    except subprocess.TimeoutExpired as err:
        print(f"\ner-run-branch: a step exceeded its {SUBPROCESS_TIMEOUT}s bound: {err}\n", file=sys.stderr)
        return EXIT_ERROR


if __name__ == "__main__":
    sys.exit(main())
