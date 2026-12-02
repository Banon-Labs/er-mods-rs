#!/usr/bin/env python3
"""Tear down every process belonging to the Elden Ring Proton prefix, not just the obvious four.

Why this exists
---------------
bd `er-teardown-must-kill-wineserver-or-next-boot-hangs-2026-08-24` says to kill
`eldenring.exe`, `me3`, `me3-launcher.exe`, `wineserver` and `winedevice.exe`. That list is
incomplete, and the omission is what wedges the next launch.

A Wine prefix session also runs `services.exe`, `plugplay.exe`, `explorer.exe`, `svchost.exe`,
`rpcss.exe`, and (under Proton) `tabtip.exe` and `xalia.exe`. Killing only the five above leaves
about seven processes per launch alive, parented to the dead wineserver. They accumulate.

Measured 2026-08-25: after four "successful" teardowns that each verified their own list was
empty, the machine held **105** orphaned prefix processes across roughly fifteen sessions, some
days old. Every launch after the first came up as a two-thread `eldenring.exe` husk at 0% CPU --
the process exists, so a naive liveness check calls it running, and both the game's own log and
the mod DLLs' logs stop within ~100ms looking exactly like a DLL hang. It is not one.

The LIVENESS oracle, since it is the other half of the same mistake: a real Elden Ring has ~57
threads and burns CPU. Two threads at 0% is a husk. `--status` reports both rather than the
presence of a pid.

The hole that made the first version of this tool lie
-----------------------------------------------------
A Wine process's `comm` is the Windows executable name (`eldenring.exe`) while its `exe` symlink
points at `wine64-preloader`. Matching on `comm` therefore finds the Windows-side processes and
misses the entire container stack underneath them: `srt-bwrap`, `pv-adverb`, Proton's own
`python3.13`, `wine-preloader`, `wine64-preloader`. The first version of this script swept 101
processes, reported "clean -- zero prefix processes remain", and left **93** alive -- parented to
the Steam client itself, which is why the Steam UI sat on "Stopping" and every relaunch wedged.
"My list is empty" is not "the game is gone" unless the list was built the right way.

Scope
-----
The primary classifier is now the process ENVIRONMENT: `SteamGameId=1245620`,
`SteamAppId=1245620` or `STEAM_COMPAT_APP_ID=1245620`. Every process in the session inherits one,
whatever it renamed itself to, so the container layers are caught with the Windows ones. The
comm+prefix rule is kept as a second net for anything that lost its environment.

These are exact literals naming one appid. AGENTS.md forbids broad `wine`/`rsi` command-line
patterns because they match unrelated words (`rsi` matches `version`); an appid equality test in
`environ` has no such failure mode, and nothing here reads a command line.

A TEARDOWN that leaves no record is indistinguishable from a crash
------------------------------------------------------------------
`er-quickload` stamps `er-run-outcome.txt` with `outcome=running` the moment its exit hooks are
armed, and its hooks rewrite that line on the way out: `clean-exit`, `exit-unclassified`, or
`fatal-exception`. The file's own contract says that finding `running` after the process is gone
means no exit path ran -- "killed from outside (an agent teardown, `wineserver`, the OOM killer)".

Which was true and useless, because this script was one of those outside killers and said nothing.
Measured 2026-09-06: a run ended, the file read `outcome=running`, and there was no way to tell a
deliberate teardown-to-rebuild from a death nobody understood. Every agent teardown was a
permanent false positive in the one instrument built to answer "did it crash".

So this script now owns that line while it kills. It stamps before signalling -- after SIGKILL
there is no process left to write anything -- and again after the sweep, because the DLL's own
exit hooks may fire in between and overwrite the record with a code that on this target says
nothing (a normal quit exits `0xc0000005` under Proton). The `was=` field carries whatever the
file said beforehand, so nothing is destroyed by being superseded. `running` then finally means
what it claims: nobody admits to this one.

`was=` holds one level of history: the previous record's own fields, never that record's own
`was=`. Carrying the whole previous line made each stamp contain every stamp before it, and with
two stamps per teardown the line gained two levels of nesting every time -- `--status` on
2026-10-15 printed a record fourteen `was=` levels deep. The second stamp of one teardown also leaves the
file alone when nothing wrote to it since the first, because the first stamp's `was=` already
holds what the run said; superseding it with the teardown's own record would drop a
`fatal-exception` for an agent's footnote.

Usage:
    python3 scripts/er-teardown.py --status     # report, kill nothing
    python3 scripts/er-teardown.py              # SIGTERM, wait, SIGKILL survivors
    python3 scripts/er-teardown.py --reason rebuilding-er-invasion-warp
    python3 scripts/er-teardown.py --selftest
"""

from __future__ import annotations

import argparse
import glob
import datetime
import os
import re
import select
import signal
import subprocess
import sys

DEFAULT_PREFIX = os.path.expanduser(
    "~/.local/share/Steam/steamapps/compatdata/1245620"
)

# Wine/Proton per-session service processes. `eldenring.exe` and the launchers are listed with
# them because they belong to the same session and must go in the same sweep.
PREFIX_COMMS = frozenset(
    {
        "eldenring.exe",
        "explorer.exe",
        "plugplay.exe",
        "rpcss.exe",
        "services.exe",
        "start.exe",
        "svchost.exe",
        "tabtip.exe",
        "wineboot.exe",
        "winedevice.exe",
        "winemenubuilder.exe",
        "wineserver",
        "xalia.exe",
    }
)

# Launcher processes this repo starts. They have no exe inside the prefix, so they are matched by
# name alone -- which is safe because these names are ours.
LAUNCHER_COMMS = frozenset({"me3", "me3-launcher.exe"})

# The Steam appid for ELDEN RING, as it appears in the environment of every process in the game's
# session -- container shims included. This is the classifier that actually finds everything.
APPID_NEEDLES = (
    b"SteamGameId=1245620",
    b"SteamAppId=1245620",
    b"STEAM_COMPAT_APP_ID=1245620",
)

# A real Elden Ring runs far more threads than this. At or below it, the process is a husk.
HUSK_THREAD_CEILING = 4

# The run-outcome file `er-quickload` owns, and the `outcome=` value this script writes into it.
# The name and the one-line `key=value` shape are the DLL's contract -- see the module docs of
# `crates/er-quickload/src/crashlog/veh_exit_hooks.rs`; a second format here would mean a reader
# has to know which writer it is looking at, which is the guesswork the file exists to end.
RUN_OUTCOME_FILE_NAME = "er-run-outcome.txt"
RUN_OUTCOME_TORN_DOWN = "torn-down"
# What `--reason` defaults to. Deliberately not "unknown": the reason field exists to say why a
# process was killed, and a teardown run without one was still a deliberate act by an agent.
DEFAULT_TEARDOWN_REASON = "agent-teardown"

# Milliseconds to wait for SIGTERM to be honoured before escalating to SIGKILL, and again for the
# kill itself to land. Spent inside `poll()` on a pidfd -- a readiness wait on the actual event
# ("this process exited"), not a sleep polling for it. `scripts/check-no-timeouts.py` rejects the
# sleep form, and rightly: a sleep both wastes the time the process was already gone and races
# when it needs longer.
TERM_GRACE_MS = 12_000
KILL_GRACE_MS = 3_000
# Window over which CPU burn is sampled in `--status`. Also spent in `poll()`, so a process that
# dies mid-sample is reported as having died rather than silently scoring zero ticks.
CPU_SAMPLE_MS = 3_000


def _read(path: str) -> str | None:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            return handle.read()
    except OSError:
        return None


def _link(path: str) -> str:
    try:
        return os.readlink(path)
    except OSError:
        return ""


def _has_appid(entry: str) -> bool:
    """Does this process's environment name the Elden Ring appid?"""
    try:
        with open(f"{entry}/environ", "rb") as handle:
            environ = handle.read()
    except OSError:
        return False
    return any(needle in environ for needle in APPID_NEEDLES)


def still_running(pids: list[int], timeout_ms: int) -> set[int]:
    """Block until every pid in `pids` has exited, or `timeout_ms` elapses. Returns the ones left.

    Uses `pidfd_open` + `poll`, which is the readiness primitive for this event: a pidfd becomes
    readable exactly when its process dies, including for processes that are not our children.
    A sleep-and-recheck loop would be both slower (it waits out the interval after the process is
    already gone) and less reliable (it races when the process needs longer than the interval),
    which is why `scripts/check-no-timeouts.py` rejects that form.

    "Dies" is the kernel's whole-thread-group test: the pidfd of an exited but unreaped process (a
    zombie) is readable at once, so a zombie counts as exited here, while a leader in state `Z`
    whose other threads still run (the 127-thread one `is_zombie` describes) does not.

    A pid that is already gone (ESRCH) is treated as exited. A pid whose pidfd cannot be opened
    for any other reason (EMFILE, EPERM, no pidfd support) is returned as still running: nothing
    here can tell whether it exited, and calling it exited would skip its SIGKILL and report a
    live game as closed. A `timeout_ms` of 0 polls once without blocking.
    """
    poller = select.poll()
    fds: dict[int, int] = {}
    unknown: set[int] = set()
    for pid in pids:
        try:
            fd = os.pidfd_open(pid, 0)
        except ProcessLookupError:
            continue
        except (OSError, AttributeError):
            unknown.add(pid)
            continue
        fds[fd] = pid
        poller.register(fd, select.POLLIN)

    try:
        remaining_ms = max(timeout_ms, 0)
        first = True
        while fds and (first or remaining_ms > 0):
            first = False
            ready = poller.poll(remaining_ms)
            if not ready:
                break
            for fd, _event in ready:
                poller.unregister(fd)
                os.close(fd)
                fds.pop(fd, None)
            # `poll` returns as soon as any pid exits, so the loop re-enters for the rest. The
            # budget is deliberately not decremented by observed elapsed time: shrinking it here
            # would need a clock, and the caller's contract is an upper bound on the wait, which
            # a re-entered poll with the same bound still satisfies for a set that is strictly
            # shrinking.
        return set(fds.values()) | unknown
    finally:
        for fd in fds:
            try:
                poller.unregister(fd)
                os.close(fd)
            except OSError:
                pass


def wait_for_exit(pids: list[int], timeout_ms: int) -> bool:
    """Block until every pid in `pids` has exited, or `timeout_ms` elapses. True if all exited.

    The all-or-nothing form of [`still_running`].
    """
    return not still_running(pids, timeout_ms)


def _steam_client_pids() -> set[int]:
    """The user's Steam client and its helpers -- Never targets.

    The Proton prefix contains a Windows `steam.exe` shim, and the client's own children can
    inherit the game's environment. Killing the client would log the user out of Steam to clean
    up after a game, which is not a trade this tool gets to make. Identified by the native
    executable name, which the Windows shim does not share.
    """
    client: set[int] = set()
    for entry in glob.glob("/proc/[0-9]*"):
        comm = _read(f"{entry}/comm")
        if comm is None:
            continue
        if comm.strip() in {"steam", "steamwebhelper"}:
            try:
                client.add(int(entry.rsplit("/", 1)[-1]))
            except ValueError:
                pass
    return client


def _env_names_prefix(entry: str, prefix: str) -> bool:
    """Whether this process's `WINEPREFIX` is the game's prefix.

    Read as bytes and matched on the variable rather than on the bare number: `1245620` alone
    appears in unrelated Steam paths, and matching it loosely is the class of mistake AGENTS.md
    bans for `rsi` and `wine`.
    """
    try:
        with open(f"{entry}/environ", "rb") as handle:
            environ = handle.read()
    except OSError:
        return False
    return b"WINEPREFIX=" + prefix.encode("utf-8", "replace") in environ


def survey(prefix: str = DEFAULT_PREFIX) -> list[dict[str, object]]:
    """Every prefix-owned process currently alive, with the evidence that classifies it."""
    found: list[dict[str, object]] = []
    protected = _steam_client_pids()
    for entry in glob.glob("/proc/[0-9]*"):
        pid_text = entry.rsplit("/", 1)[-1]
        comm = _read(f"{entry}/comm")
        if comm is None:
            continue
        comm = comm.strip()
        exe = _link(f"{entry}/exe")
        # `WINEPREFIX` is the third place a process can say it belongs to this game: `start.exe`
        # carries `WINEPREFIX=<prefix>/pfx` and none of the three Steam appid variables, while its
        # `exe` resolves into the Proton install rather than the prefix.
        in_prefix = (
            prefix in exe
            or prefix in _link(f"{entry}/cwd")
            or _env_names_prefix(entry, prefix)
        )
        by_appid = _has_appid(entry)
        # The game itself needs no corroboration. Launched through the Steam Linux Runtime its
        # /proc/<pid>/exe and cwd are inside the bwrap container, not the prefix, and the appid env
        # is not always readable -- so both of the other rules can be false for a process whose
        # comm is literally `eldenring.exe`. There is one ELDEN RING on this machine; its name is
        # enough.
        by_name = comm == "eldenring.exe"
        # A `WINEPREFIX` naming this game's prefix is enough on its own, whatever the comm. The
        # comm list only knows what Wine and Proton start, not e.g. `C:\frida-server-17.17.0.exe`
        # left behind by `er-frida-up.py`. The cwd and exe halves of `in_prefix` stay behind the
        # comm list, because a shell that merely `cd`s into the prefix is not part of the game.
        by_wineprefix = _env_names_prefix(entry, prefix)
        if not (
            by_appid
            or by_name
            or by_wineprefix
            or (comm in PREFIX_COMMS and in_prefix)
            or comm in LAUNCHER_COMMS
        ):
            continue
        # Hard exclusion, applied after classification so it cannot be reasoned around.
        if int(pid_text) in protected:
            continue
        stat = _read(f"{entry}/stat")
        state = stat.split()[2] if stat else "?"
        found.append(
            {
                "pid": int(pid_text),
                "comm": comm,
                "state": state,
                "threads": len(glob.glob(f"{entry}/task/*")),
                "in_prefix": in_prefix,
                # Which rule caught it, so a survey that misses something is diagnosable rather
                # than merely short.
                "matched_by": (
                    "appid"
                    if by_appid
                    else (
                        "name"
                        if by_name
                        else (
                            "wineprefix"
                            if by_wineprefix
                            else ("prefix" if in_prefix else "launcher")
                        )
                    )
                ),
                "exe": exe.rsplit("/", 1)[-1],
            }
        )
    found.sort(key=lambda row: row["pid"])
    return found


def survivors(
    prefix: str = DEFAULT_PREFIX,
    grace_ms: int = KILL_GRACE_MS,
    rows: list[dict[str, object]] | None = None,
) -> list[dict[str, object]]:
    """The `survey` rows whose process is still running after up to `grace_ms` of waiting.

    `survey` lists what `/proc` lists, and `/proc` keeps an exited process until its parent reaps
    it. Counting those rows as survivors failed both `er-run-branch.py --stamp-only` closes on
    2026-11-23 with "1 prefix process(es) survived the teardown", while `--status` seconds later
    found none. `launch.sh` ends in `exec env ... me3`, so the pid `er-run-branch.py` spawns is
    `me3` itself, its own child, which it does not reap while it runs. After SIGTERM that `me3` is
    a zombie whose comm is still `me3`, so the `LAUNCHER_COMMS` rule kept listing it until
    `er-run-branch.py` exited and init reaped it.

    So the verdict is the pidfd's, not the listing's: a zombie is dead, a process on its way out
    gets up to `grace_ms` to finish dying (a wait on its exit, not a sleep), and whatever still
    runs after that is a real survivor and is returned. `rows` judges a given list instead of a
    fresh `survey(prefix)`.
    """
    listed = survey(prefix) if rows is None else rows
    left = still_running([int(row["pid"]) for row in listed], grace_ms)
    return [row for row in listed if int(row["pid"]) in left]


def is_zombie(pid: int) -> bool:
    """Has this pid exited but not been reaped?

    A zombie leader is dead no matter what else is true, and nothing here used to ask. Measured
    2026-09-04: `eldenring.exe` pid 3885401 sat in state `Z` with `Threads: 127` still listed and
    27 CPU ticks in the sample window, so the thread/CPU husk rule below passed it as `running`
    while `/proc/<pid>/stat` said it had already exited. A driver that trusted that verdict kept
    driving input into a corpse, and a human reading it was told the game was fine.
    """
    stat = _read(f"/proc/{pid}/stat")
    if stat is None:
        return False
    # "pid (comm) state ..." -- comm can contain spaces and parens, so split on the last ')'.
    try:
        return stat[stat.rindex(")") + 1 :].split()[0] == "Z"
    except (ValueError, IndexError):
        return False


def cpu_ticks(pid: int) -> int | None:
    """utime + stime for `pid`, or None if it is gone."""
    stat = _read(f"/proc/{pid}/stat")
    if stat is None:
        return None
    fields = stat.split()
    try:
        return int(fields[13]) + int(fields[14])
    except (IndexError, ValueError):
        return None


# The three verdicts `game_status` can reach. A caller that scores a launch decides on these
# rather than on `survey()` rows, so the husk rule lives here and nowhere else.
GAME_RUNNING = "running"
GAME_HUSK = "husk"
GAME_EXITED = "exited"
# A pid whose task entries are still listed but whose process is reaped-pending. It reads exactly
# like a wedged game to a thread-and-CPU test -- 130 threads, zero ticks -- and is the opposite:
# there is no memory to walk and nothing to diagnose, only a parent that has not called wait().
GAME_ZOMBIE = "zombie"


def game_status(
    prefix: str = DEFAULT_PREFIX, sample_ms: int = CPU_SAMPLE_MS
) -> list[dict[str, object]]:
    """Every `eldenring.exe` in the prefix, with the two facts that separate a game from a husk.

    Machine-readable half of [`game_health`]. It exists because a tool that scores a launch --
    an A/B, a bisect -- has to branch on the verdict, and re-deriving it from a formatted string
    would put a second copy of the husk rule outside this module.
    """
    rows: list[dict[str, object]] = []
    listed = survey(prefix)
    for row in (entry for entry in listed if entry["comm"] == "eldenring.exe"):
        pid = int(row["pid"])
        threads = int(row["threads"])
        before = cpu_ticks(pid)
        exited = wait_for_exit([pid], sample_ms)
        after = cpu_ticks(pid)
        if exited or before is None or after is None:
            rows.append(
                {
                    "pid": pid,
                    "threads": threads,
                    "cpu_ticks": None,
                    "verdict": GAME_EXITED,
                }
            )
            continue
        burned = after - before
        # Zombie first, and separately from husk: a zombie eldenring.exe keeps its task entries
        # and burns no CPU, like a husk, but it must be reaped, not walked (its /proc/<pid>/mem
        # is gone).
        verdict = (
            GAME_ZOMBIE
            if is_zombie(pid)
            else GAME_HUSK
            if threads <= HUSK_THREAD_CEILING or burned == 0
            else GAME_RUNNING
        )
        status: dict[str, object] = {
            "pid": pid,
            "threads": threads,
            "cpu_ticks": burned,
            "verdict": verdict,
        }
        if verdict == GAME_HUSK:
            # Recorded here, at the verdict, so every caller that classes a husk -- `--status`,
            # the walk-first gate, `er-run-branch`'s close, a bisect -- leaves the table on disk
            # before anything can tear the game down. See `HUSK_THREAD_TABLE_PREFIX`.
            wineservers = [int(entry["pid"]) for entry in listed if entry["comm"] == "wineserver"]
            status["thread_tables"] = record_husk_threads(pid, wineservers)
        rows.append(status)
    return rows


# The file name `record_husk_threads` writes. Deliberately not `stall-walk-*.txt`: that name is
# what `recent_walk_report` accepts as a walk, and a /proc table is not one, so it must not satisfy
# the walk-first gate. It lands beside the walk reports (and in the run's own artifact directory),
# so whatever tears the game down afterwards destroys nothing this table holds.
#
# Why it exists, measured on run br-20261202-024250-4fb5: a boot freeze with 21 threads,
# 0 CPU and a frida attach that timed out. Two causes fit that and nothing told them apart -- a
# loader-lock deadlock (every thread `S` in a futex, ntsync or pipe wait, wineserver idle) and a
# read blocked on the CIFS mount (one thread `D` with a cifs/smb2 wchan) -- because nothing
# recorded a wchan before the teardown. Both answers are in `/proc/<pid>/task/*/{stat,wchan}`,
# readable without root for one's own processes.
HUSK_THREAD_TABLE_PREFIX = "proc-threads-"
# Set by `er-run-branch.py` in the game's environment; read back from `/proc/<pid>/environ` so the
# table lands with the rest of that run's artifacts without this script having to know the run id.
RUN_ARTIFACT_DIR_ENV = "ER_RUN_ARTIFACT_DIR"
# Where the thread table reads `/proc` from. A module global so the selftest can point it at a
# fake tree; nothing else changes it.
PROC_ROOT = "/proc"


def thread_rows(pid: int) -> list[dict[str, object]]:
    """Every thread of `pid`: tid, name, state, CPU ticks and wchan, from `PROC_ROOT`.

    A field that cannot be read is `?`, never guessed. A thread that exits between the listing and
    the read simply reads as `?` too.
    """
    rows: list[dict[str, object]] = []
    tasks = glob.glob(f"{PROC_ROOT}/{pid}/task/[0-9]*")
    for task in sorted(tasks, key=lambda path: int(path.rsplit("/", 1)[-1])):
        tid = int(task.rsplit("/", 1)[-1])
        name, state, ticks = "?", "?", "?"
        stat = _read(f"{task}/stat")
        if stat and ")" in stat:
            # "tid (comm) state ..." -- comm can hold spaces and parens, so split on the last ')'.
            name = stat[stat.find("(") + 1 : stat.rindex(")")]
            rest = stat[stat.rindex(")") + 1 :].split()
            if rest:
                state = rest[0]
            try:
                ticks = str(int(rest[11]) + int(rest[12]))
            except (IndexError, ValueError):
                pass
        wchan = _read(f"{task}/wchan")
        rows.append(
            {
                "tid": tid,
                "name": name,
                "state": state,
                "ticks": ticks,
                "wchan": "?" if wchan is None else (wchan.strip() or "?"),
            }
        )
    return rows


def wchan_readable(pid: int) -> bool:
    """Whether the kernel will show us `pid`'s wait channels at all.

    `wchan` reads `0` both for a thread that is not sleeping and for one the reader lacks ptrace
    read access to, so a table of zeros means nothing until this says which. `environ` sits behind
    the same `PTRACE_MODE_READ_FSCREDS` check and fails to open when access is refused.
    """
    try:
        with open(f"{PROC_ROOT}/{pid}/environ", "rb"):
            return True
    except OSError:
        return False


def run_artifact_dir(pid: int) -> str | None:
    """The `ER_RUN_ARTIFACT_DIR` in `pid`'s environment, when it names an existing directory."""
    try:
        with open(f"{PROC_ROOT}/{pid}/environ", "rb") as handle:
            environ = handle.read()
    except OSError:
        return None
    needle = RUN_ARTIFACT_DIR_ENV.encode() + b"="
    for entry in environ.split(b"\0"):
        if entry.startswith(needle):
            path = entry[len(needle) :].decode("utf-8", "replace")
            return path if os.path.isdir(path) else None
    return None


def render_thread_table(label: str, pid: int, rows: list[dict[str, object]]) -> str:
    """One process's threads as a fixed-width table, headed by state counts and any `D` threads."""
    states: dict[str, int] = {}
    for row in rows:
        states[str(row["state"])] = states.get(str(row["state"]), 0) + 1
    readable = wchan_readable(pid)
    lines = [
        f"process {label} pid {pid}: {len(rows)} thread(s), wchan "
        + (
            "readable"
            if readable
            else "NOT readable (ptrace read access refused: every wchan below reads 0 because "
            "the kernel hides it, not because the thread runs)"
        ),
        "  states: " + (" ".join(f"{k}={v}" for k, v in sorted(states.items())) or "(no threads)"),
    ]
    blocked = [row for row in rows if row["state"] == "D"]
    if blocked:
        lines.append(
            "  D (uninterruptible, blocked inside the kernel): "
            + ", ".join(f"tid {row['tid']} wchan={row['wchan']}" for row in blocked)
        )
    lines.append(f"  {'tid':>8}  state  {'ticks':>7}  {'wchan':<28}  name")
    for row in rows:
        lines.append(
            f"  {row['tid']:>8}  {row['state']:<5}  {row['ticks']:>7}  "
            f"{row['wchan']:<28}  {row['name']}"
        )
    return "\n".join(lines) + "\n"


def husk_thread_table(game_pid: int, wineserver_pids: list[int]) -> str:
    """The full table for a husk: the game's threads, then every wineserver's."""
    parts = [
        f"proc thread table -- {datetime.datetime.now().isoformat(timespec='seconds')}\n"
        "Read from /proc/<pid>/task/*/{stat,wchan} without root. wchan 0 = not sleeping in the "
        "kernel (running or runnable) when wchan is readable.\n"
        "A loader-lock or wait-on-each-other deadlock reads as every thread S in a futex, ntsync "
        "or pipe wait with wineserver idle; a blocked filesystem read reads as a D thread whose "
        "wchan names the filesystem (cifs/smb2 for the network mount).\n",
        render_thread_table("eldenring.exe", game_pid, thread_rows(game_pid)),
    ]
    if not wineserver_pids:
        parts.append("process wineserver: none found for this prefix\n")
    for pid in wineserver_pids:
        parts.append(render_thread_table("wineserver", pid, thread_rows(pid)))
    return "\n".join(parts)


def record_husk_threads(
    game_pid: int, wineserver_pids: list[int], report_dir: str | None = None
) -> list[str]:
    """Write `husk_thread_table` beside the walk reports and into the run's artifact directory.

    Returns the paths written. A directory that cannot be written is skipped rather than raised:
    failing a status check because a diagnostic file could not be saved would be the instrument
    breaking the thing it measures.
    """
    text = husk_thread_table(game_pid, wineserver_pids)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    name = f"{HUSK_THREAD_TABLE_PREFIX}{stamp}-pid{game_pid}.txt"
    written: list[str] = []
    targets = [report_dir or WALK_REPORT_DIR]
    run_dir = run_artifact_dir(game_pid)
    if run_dir and run_dir not in targets:
        targets.append(run_dir)
    for directory in targets:
        path = os.path.join(directory, name)
        try:
            os.makedirs(directory, exist_ok=True)
            with open(path, "w", encoding="utf-8") as handle:
                handle.write(text)
        except OSError:
            continue
        written.append(path)
    return written


def game_health(prefix: str = DEFAULT_PREFIX, sample_ms: int = CPU_SAMPLE_MS) -> str:
    """Is there a real game running -- threads and CPU, not merely a pid?"""
    rows = game_status(prefix, sample_ms)
    if not rows:
        return "no eldenring.exe"
    lines = []
    for row in rows:
        pid = row["pid"]
        if row["verdict"] == GAME_EXITED:
            lines.append(f"pid={pid} EXITED during sampling -- it was already dying")
            continue
        verdict = {
            GAME_HUSK: "HUSK (wedged; walk it, then tear down)",
            GAME_ZOMBIE: "ZOMBIE (already dead, unreaped; nothing to walk -- tear down)",
        }.get(str(row["verdict"]), GAME_RUNNING)
        line = (
            f"pid={pid} threads={row['threads']} "
            f"cpu_ticks_in_{sample_ms}ms={row['cpu_ticks']} -> {verdict}"
        )
        if row["verdict"] == GAME_HUSK:
            tables = row.get("thread_tables") or []
            line += (
                f" [thread table: {', '.join(str(t) for t in tables)}]"
                if tables
                else " [thread table: NOT WRITTEN -- no writable directory]"
            )
        lines.append(line)
    return "; ".join(lines)


def game_directory(explicit: str | None = None) -> str:
    """Where the DLLs write their artifacts, matching `er_game_base::log::game_directory_path`.

    Env-overridable and current-user-aware rather than a hard-coded literal: AGENTS.md's
    reusable-tooling rule, and the reason the old WSL2 `/mnt/c/SteamLibrary/...` path is not
    written anywhere here -- it resolves to nothing on this machine, which reads as "the run
    wrote no outcome" instead of "you looked in the wrong place".
    """
    if explicit:
        return explicit
    direct = os.environ.get("ER_GAME_DIR")
    if direct:
        return direct
    steam = os.environ.get(
        "ME3_STEAM_DIR", os.path.join(os.path.expanduser("~"), ".local/share/Steam")
    )
    return os.path.join(steam, "steamapps/common/ELDEN RING/Game")


def read_run_outcome(game_dir: str | None = None) -> str | None:
    """The current `er-run-outcome.txt` line, or `None` when the file is not there.

    Absent is not the same as `running` and must not be reported as it: the DLL writes the file
    at install, so no file at all means the logger never started and the record says nothing
    about the game.
    """
    return _read(os.path.join(game_directory(game_dir), RUN_OUTCOME_FILE_NAME))


def carried_fields(previous: str | None) -> str:
    """What `was=` holds: the previous record's own fields, comma-joined, without its `was=`.

    Both writers separate fields with single spaces, and this script's `was=` value never
    contains one, so a previous record's history -- however deep an older version of this script
    nested it -- is exactly one whitespace-separated token and is dropped whole. That is what
    keeps the record bounded: a stamp holds its own fields plus one record's fields, never a
    chain.
    """
    if previous is None:
        return "-"
    own = [field for field in previous.split() if not field.startswith("was=")]
    return ",".join(own) or "-"


def format_run_outcome(reason: str, previous: str | None) -> str:
    """The line this script writes. One line, self-describing, same shape as the DLL's.

    `was=` carries what the file held before, so superseding a record never destroys one -- and
    on the second stamp it is how a DLL exit-path write that landed mid-sweep stays visible.
    """
    return (
        f"outcome={RUN_OUTCOME_TORN_DOWN} api=er-teardown code=- "
        f"reason={reason} was={carried_fields(previous)}\n"
    )


def stamp_run_outcome(
    reason: str, game_dir: str | None = None, ours: str | None = None
) -> str | None:
    """Record that this script is the reason the process is about to stop existing.

    Returns the line written, or `None` when there was nowhere to write it. A failure here is
    reported by the caller and never raises: refusing to tear down because a log could not be
    written would be the instrument breaking the thing it measures.

    `ours` is the line this same teardown already stamped. When the file still holds exactly
    that, nothing wrote in between and the line is returned untouched: its `was=` is the record
    the run left, and restamping would replace it with this teardown's own first stamp.
    """
    path = os.path.join(game_directory(game_dir), RUN_OUTCOME_FILE_NAME)
    previous = _read(path)
    if ours is not None and previous == ours:
        return ours
    line = format_run_outcome(reason, previous)
    try:
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(line)
    except OSError:
        return None
    return line


def x11_slots_left() -> int:
    """How many more clients the X server will accept, or `-1` when it cannot be measured.

    A teardown that kills every process and still leaves the server full has not finished the
    job: the next launch dies inside `vkCreateSwapchainKHR` with a black window and no crash
    dump, which reads as a broken build and was diagnosed as one for eight launches on
    2026-09-14. Measured that night, this path is already clean -- a launch takes the count from
    236 to 253 and back to 236 -- and this line is what keeps it that way instead of leaving it
    a fact somebody has to remember. See bd
    `xwayland-maxclients-starvation-kills-er-boot-2026-09-14`.
    """
    probe = os.path.join(os.path.dirname(os.path.abspath(__file__)), "x11-client-headroom.py")
    if not os.path.isfile(probe):
        return -1
    try:
        proc = subprocess.run(
            [sys.executable, probe, "--quiet", "--required", "0"],
            capture_output=True,
            text=True,
            timeout=20,
        )
    except (OSError, subprocess.SubprocessError):
        return -1
    found = re.search(r"(\d+) more clients can connect", proc.stdout)
    return int(found.group(1)) if found else -1


def teardown(
    prefix: str = DEFAULT_PREFIX,
    verbose: bool = True,
    reason: str = DEFAULT_TEARDOWN_REASON,
    game_dir: str | None = None,
) -> int:
    """SIGTERM every prefix process, wait, then SIGKILL whatever survived. Returns the count."""
    targets = survey(prefix)
    if verbose:
        print(f"[er-teardown] {len(targets)} prefix process(es) to remove")

    # Before the first signal, because SIGKILL leaves nobody to write anything afterwards, and
    # because a teardown that dies half way through should still have said why it started.
    first_stamp: str | None = None
    if targets:
        stamped = first_stamp = stamp_run_outcome(reason, game_dir)
        if verbose:
            print(
                f"[er-teardown] run outcome: {stamped.strip()}"
                if stamped
                else "[er-teardown] run outcome: NOT WRITTEN -- "
                f"{os.path.join(game_directory(game_dir), RUN_OUTCOME_FILE_NAME)} "
                "is not writable; this teardown will look like an unexplained kill"
            )

    for row in targets:
        try:
            os.kill(int(row["pid"]), signal.SIGTERM)
        except OSError:
            pass

    wait_for_exit([int(row["pid"]) for row in targets], TERM_GRACE_MS)

    # Only what is still running: an exited process its parent has not reaped yet is still listed
    # by `survey` and needs no signal (see `survivors`).
    killed = survivors(prefix, grace_ms=0)
    for row in killed:
        try:
            os.kill(int(row["pid"]), signal.SIGKILL)
            if verbose:
                print(f"[er-teardown] SIGKILL {row['comm']} {row['pid']}")
        except OSError:
            pass

    # Wait on the exits themselves rather than on a clock, so the final report cannot list a
    # process that is already gone (nor miss one that is not). Judged by exit, not by listing, for
    # the same reason as above.
    remaining = survivors(prefix, grace_ms=KILL_GRACE_MS)

    # Again, now that everything is gone. SIGTERM can reach the DLL's own exit hooks, which
    # rewrite this file with an exit code that on this target diagnoses nothing -- a normal quit
    # exits 0xc0000005 under Proton. Whatever they wrote is carried into `was=` rather than
    # dropped, and the final word is the one fact neither hook could know: an agent did this.
    # When nothing wrote, the first stamp stands as it is, still carrying what the run said.
    if targets:
        stamped = stamp_run_outcome(reason, game_dir, ours=first_stamp)
        if verbose and stamped:
            print(f"[er-teardown] run outcome: {stamped.strip()}")

    if verbose:
        if remaining:
            print(f"[er-teardown] STILL ALIVE: {remaining}")
        else:
            print("[er-teardown] clean -- zero prefix processes remain")
        # Processes are only half of what a run holds. The other half is X11 client slots, and
        # a server with none left fails the next launch in a way that looks nothing like this.
        slots = x11_slots_left()
        if slots >= 0:
            verdict = "room for the next launch" if slots >= 40 else "NOT ENOUGH for a launch"
            print(f"[er-teardown] x11 slots free: {slots} -- {verdict}")
    return len(targets)


def write_fake_process(
    root: str,
    pid: int,
    threads: list[tuple[int, str, str, str]],
    environ: bytes | None,
) -> None:
    """A fake `/proc/<pid>` for the thread-table selftest: `(tid, name, state, wchan)` per thread.

    `environ=None` leaves the file out, which is how a process the reader may not ptrace looks.
    """
    base = os.path.join(root, str(pid))
    os.makedirs(base, exist_ok=True)
    if environ is not None:
        with open(os.path.join(base, "environ"), "wb") as handle:
            handle.write(environ)
    for tid, name, state, wchan in threads:
        task = os.path.join(base, "task", str(tid))
        os.makedirs(task, exist_ok=True)
        with open(os.path.join(task, "stat"), "w", encoding="utf-8") as handle:
            # utime 7 and stime 3 sit in the 14th and 15th fields, so each thread reads 10 ticks.
            handle.write(f"{tid} ({name}) {state} 1 1 1 0 -1 4194560 0 0 0 0 7 3 0 0 20 0 1 0\n")
        with open(os.path.join(task, "wchan"), "w", encoding="utf-8") as handle:
            handle.write(wchan)


def thread_table_selftest(check) -> None:
    """The husk thread table, against fake `/proc` trees: the two causes it exists to separate."""
    import tempfile

    names = ("PROC_ROOT", "WALK_REPORT_DIR", "survey", "cpu_ticks", "wait_for_exit", "is_zombie")
    module = globals()
    saved = {name: module[name] for name in names}
    try:
        with tempfile.TemporaryDirectory() as scratch:
            proc = os.path.join(scratch, "proc")
            reports = os.path.join(scratch, "reports")
            run_dir = os.path.join(scratch, "br-20261202-024250-4fb5")
            os.makedirs(run_dir)
            module["PROC_ROOT"] = proc
            module["WALK_REPORT_DIR"] = reports

            # The blocked-read husk: 21 threads, one of them D in the SMB client.
            cifs = [(100, "eldenring.exe", "S", "futex_wait")]
            cifs += [(tid, f"wine_thread {tid} (x)", "S", "ntsync_schedule") for tid in range(101, 120)]
            cifs.append((120, "eldenring.exe", "D", "wait_for_response"))
            write_fake_process(
                proc, 100, cifs, b"HOME=/x\0" + f"{RUN_ARTIFACT_DIR_ENV}={run_dir}".encode() + b"\0"
            )
            write_fake_process(proc, 200, [(200, "wineserver", "S", "do_epoll_wait")], b"HOME=/x\0")
            # The deadlock husk, owned by someone whose wchan the kernel hides from us.
            write_fake_process(
                proc,
                300,
                [(300, "eldenring.exe", "S", "0"), (301, "eldenring.exe", "S", "0")],
                None,
            )

            rows = thread_rows(100)
            check("the thread table lists every task of the process", len(rows) == 21)
            check(
                "a thread name holding spaces and parens is parsed whole",
                rows[1]["name"] == "wine_thread 101 (x)" and rows[1]["state"] == "S",
            )
            check(
                "state, wchan and utime+stime are read per thread",
                rows[-1]["state"] == "D"
                and rows[-1]["wchan"] == "wait_for_response"
                and rows[-1]["ticks"] == "10",
            )
            check("a missing process reads as no threads, not an error", thread_rows(999) == [])

            table = husk_thread_table(100, [200])
            check(
                "a D thread is named in the header with its wchan",
                "D (uninterruptible, blocked inside the kernel): tid 120 wchan=wait_for_response"
                in table,
            )
            check("the state counts are in the header", "states: D=1 S=20" in table)
            check(
                "wineserver's threads are recorded beside the game's",
                "process wineserver pid 200: 1 thread(s), wchan readable" in table
                and "do_epoll_wait" in table,
            )
            check(
                "no wineserver is said, not left blank",
                "process wineserver: none found for this prefix" in husk_thread_table(100, []),
            )
            deadlock = render_thread_table("eldenring.exe", 300, thread_rows(300))
            check(
                "an all-S husk names no D thread",
                "states: S=2" in deadlock and "D (uninterruptible" not in deadlock,
            )
            check(
                "zeros the kernel hid are flagged as hidden, not read as running",
                "wchan NOT readable" in deadlock and not wchan_readable(300) and wchan_readable(100),
            )
            check(
                "the run's artifact dir is read from the game's own environment",
                run_artifact_dir(100) == run_dir
                and run_artifact_dir(200) is None
                and run_artifact_dir(300) is None,
            )

            # The verdict path end to end, with the sampling faked: a HUSK records the table and
            # says where, a running game records nothing.
            module["survey"] = lambda prefix=DEFAULT_PREFIX: [
                {"pid": 100, "comm": "eldenring.exe", "threads": 21},
                {"pid": 200, "comm": "wineserver", "threads": 1},
            ]
            module["wait_for_exit"] = lambda pids, timeout_ms: False
            module["is_zombie"] = lambda pid: False
            module["cpu_ticks"] = lambda pid: 5
            status = game_status(sample_ms=0)
            tables = status[0].get("thread_tables") or []
            check(
                "a HUSK verdict writes the table beside the walk reports and into the run dir",
                status[0]["verdict"] == GAME_HUSK
                and len(tables) == 2
                and os.path.dirname(tables[0]) == reports
                and os.path.dirname(tables[1]) == run_dir
                and all(os.path.basename(t).startswith(HUSK_THREAD_TABLE_PREFIX) for t in tables),
            )
            written = _read(tables[0]) if tables else None
            check(
                "the written table holds the D thread and wineserver",
                written is not None
                and "tid 120 wchan=wait_for_response" in written
                and "process wineserver pid 200" in written,
            )
            check(
                "a /proc table does not pass for a walk at the walk-first gate",
                recent_walk_report() is None,
            )
            health = game_health(sample_ms=0)
            check(
                "game_health names the table and still reads as wedged",
                "[thread table: " in health and wedged_and_walkable(health),
            )
            ticks = iter(range(0, 1000, 50))
            module["cpu_ticks"] = lambda pid: next(ticks)
            before = sorted(os.listdir(reports))
            status = game_status(sample_ms=0)
            check(
                "a running game records no thread table",
                status[0]["verdict"] == GAME_RUNNING
                and "thread_tables" not in status[0]
                and sorted(os.listdir(reports)) == before,
            )
            module["cpu_ticks"] = lambda pid: 5
            module["WALK_REPORT_DIR"] = "/proc/nonexistent-er-teardown-selftest"
            survived = game_status(sample_ms=0)[0].get("thread_tables") or []
            check(
                "an unwritable report dir degrades to the paths that could be written, no raise",
                len(survived) == 1 and os.path.dirname(survived[0]) == run_dir,
            )
    finally:
        module.update(saved)


def selftest() -> int:
    failures = 0

    def check(name: str, condition: bool) -> None:
        nonlocal failures
        print(f"  {'ok  ' if condition else 'FAIL'} {name}")
        if not condition:
            failures += 1

    check(
        "the service processes the old teardown missed are all targets",
        {"services.exe", "plugplay.exe", "explorer.exe", "svchost.exe", "rpcss.exe"}
        <= PREFIX_COMMS,
    )
    check("proton's helpers are targets", {"tabtip.exe", "xalia.exe"} <= PREFIX_COMMS)
    check(
        "the originally-documented five are still targets",
        {"eldenring.exe", "wineserver", "winedevice.exe"} <= PREFIX_COMMS
        and {"me3", "me3-launcher.exe"} <= LAUNCHER_COMMS,
    )
    check(
        "a two-thread game counts as a husk and a full one does not",
        HUSK_THREAD_CEILING >= 2 and HUSK_THREAD_CEILING < 57,
    )
    # No matching on command lines -- `rsi` matches `version`, `wine` matches anything. Checked by
    # behaviour, not source text: every row survey() returns was classified by comm plus prefix.
    rows = survey()
    # The run-outcome contract. These are the cases that make `running` mean something: a
    # teardown must be distinguishable from a death nobody explains, and an absent file must not
    # be reported as either.
    import tempfile

    with tempfile.TemporaryDirectory() as game_dir:
        outcome_path = os.path.join(game_dir, RUN_OUTCOME_FILE_NAME)

        check("an absent outcome file reads as None, never as running", read_run_outcome(game_dir) is None)

        # The live shape the DLL stamps at install.
        with open(outcome_path, "w", encoding="utf-8") as handle:
            handle.write("outcome=running api=- code=-\n")
        written = stamp_run_outcome("rebuilding-a-dll", game_dir)
        check("a teardown stamps outcome=torn-down", written is not None and "outcome=torn-down" in written)
        check("...naming er-teardown as the api", written is not None and "api=er-teardown" in written)
        check("...carrying the reason it was given", written is not None and "reason=rebuilding-a-dll" in written)
        check(
            "...and superseding rather than destroying what was there",
            written is not None and "was=outcome=running,api=-,code=-" in written,
        )
        check(
            "the file on disk holds exactly that one line",
            _read(outcome_path) == written,
        )
        check(
            "a torn-down record no longer reads as running",
            "outcome=running" not in (read_run_outcome(game_dir) or "").split("was=")[0],
        )

        # The second stamp: a DLL exit hook fired mid-sweep and overwrote us. Its verdict is
        # carried, and the deliberate teardown is still the final word.
        with open(outcome_path, "w", encoding="utf-8") as handle:
            handle.write("outcome=exit-unclassified api=NtTerminateProcess code=0xc0000005\n")
        second = stamp_run_outcome("rebuilding-a-dll", game_dir, ours=written)
        check(
            "a mid-sweep exit-hook write is carried into was=, not lost",
            second is not None and "was=outcome=exit-unclassified,api=NtTerminateProcess,code=0xc0000005" in second,
        )
        check(
            "...while the final outcome is still the teardown",
            second is not None and second.startswith("outcome=torn-down "),
        )

        # One level of history. Three successive outcomes, each superseding the last with nothing
        # written between them: the shape that nested fourteen levels deep on 2026-10-15.
        with open(outcome_path, "w", encoding="utf-8") as handle:
            handle.write("outcome=running api=- code=-\n")
        records = []
        # Equal-length reasons, so a record that stopped growing measures the same length.
        for reason in ("teardown-a", "teardown-b", "teardown-c"):
            before = _read(outcome_path)
            stamp_run_outcome(reason, game_dir)
            record = _read(outcome_path) or ""
            records.append(record)
            check(
                f"after the {reason} the stored record holds exactly one was=",
                record.count("was=") == 1 and record.count("\n") == 1,
            )
            check(
                f"...and that was= is the previous record's own fields ({reason})",
                record.strip().endswith(" was=" + carried_fields(before))
                and "was=" not in carried_fields(before),
            )
        check(
            "the record stops growing once it is superseding records of its own shape",
            len(records[2]) == len(records[1]),
        )
        check(
            "...and the third names the second teardown, not the first or the run",
            records[2].strip().endswith(
                "was=outcome=torn-down,api=er-teardown,code=-,reason=teardown-b"
            ),
        )

        # A record an older version of this script nested before the fix is flattened by the
        # next stamp rather than carried forward.
        nested = "outcome=running api=- code=-"
        for _ in range(14):
            nested = (
                "outcome=torn-down api=er-teardown code=- reason=agent-teardown was="
                + nested.replace(" ", ",")
            )
        with open(outcome_path, "w", encoding="utf-8") as handle:
            handle.write(nested + "\n")
        flattened = stamp_run_outcome("agent-teardown", game_dir) or ""
        check(
            "a fourteen-level record left by the old writer is flattened to one level",
            flattened.count("was=") == 1
            and flattened.strip().endswith(
                "was=outcome=torn-down,api=er-teardown,code=-,reason=agent-teardown"
            ),
        )

        # The second stamp of one teardown with nothing written between the two: the run's own
        # verdict must survive it, which is the case a crashed game torn down as a husk lands in.
        with open(outcome_path, "w", encoding="utf-8") as handle:
            handle.write("outcome=fatal-exception code=0xc0000005 rip=0x141ebb799\n")
        opening = stamp_run_outcome("husk", game_dir)
        closing = stamp_run_outcome("husk", game_dir, ours=opening)
        check(
            "a second stamp over an untouched first one keeps the run's fatal verdict in was=",
            opening is not None
            and closing == opening
            and _read(outcome_path) == opening
            and "was=outcome=fatal-exception,code=0xc0000005,rip=0x141ebb799" in opening,
        )

    # An unwritable directory must degrade to a report, never to an exception: refusing to kill
    # because a log failed would be the instrument breaking the thing it measures.
    check(
        "an unwritable game directory returns None rather than raising",
        stamp_run_outcome("whatever", "/proc/nonexistent-er-teardown-selftest") is None,
    )
    check(
        "the game directory is env-overridable rather than a hard-coded literal",
        game_directory("/explicit") == "/explicit"
        and "ELDEN RING/Game" in game_directory(None),
    )

    check(
        "every row records which rule caught it",
        # `name` belongs in this set: a zombie eldenring.exe has an unreadable `environ`, so the
        # appid classifier cannot see the 1245620 needle and its `comm` is what catches it -- the
        # process a teardown must still reap.
        all(row["matched_by"] in {"appid", "prefix", "launcher", "name"} for row in rows),
    )
    check(
        "the real Steam client is never a target",
        not any(int(row["pid"]) in _steam_client_pids() for row in rows),
    )
    check(
        "survey reports the evidence a caller needs to judge liveness",
        all({"pid", "comm", "state", "threads", "matched_by"} <= set(row) for row in rows),
    )
    check(
        "the appid classifier exists and names exactly one game",
        len(APPID_NEEDLES) >= 3 and all(b"1245620" in n for n in APPID_NEEDLES),
    )
    check(
        "a container shim is reachable by appid though its comm is in no list",
        not {"srt-bwrap", "pv-adverb", "wine64-preloader", "wine-preloader"} & PREFIX_COMMS,
    )
    check("this process is not its own target", "python3" not in PREFIX_COMMS)
    check(
        "waiting on an already-dead pid returns immediately",
        wait_for_exit([2**22], 50) is True,
    )
    check(
        "waiting on a LIVE pid times out rather than reporting it gone",
        wait_for_exit([os.getpid()], 50) is False,
    )
    check(
        "a zero budget polls once and still reports a live pid as running",
        still_running([os.getpid()], 0) == {os.getpid()},
    )
    real_pidfd_open = os.pidfd_open

    def refused_pidfd_open(pid: int, flags: int = 0) -> int:
        raise PermissionError(1, "Operation not permitted")

    os.pidfd_open = refused_pidfd_open
    try:
        refused = still_running([os.getpid()], 0)
    finally:
        os.pidfd_open = real_pidfd_open
    check(
        "a pid whose pidfd cannot be opened (EPERM) is still running, not exited",
        refused == {os.getpid()},
    )
    # The `--stamp-only` false survivor of 2026-11-23, reproduced with real processes. Each child
    # is this interpreter run under the name `me3`, so its comm is `me3` and the `LAUNCHER_COMMS`
    # rule lists it exactly as it lists the `me3` that `launch.sh` execs into; and each is our
    # unreaped child, as that `me3` is `er-run-branch.py`'s. Only rows naming these pids are
    # judged, so a real `me3` running beside the selftest is neither waited on nor reported.
    import tempfile

    with tempfile.TemporaryDirectory() as raw:
        me3 = os.path.join(raw, "me3")
        os.symlink(sys.executable, me3)
        no_prefix = os.path.join(raw, "no-prefix")
        children: list[subprocess.Popen] = []

        def launcher_child() -> subprocess.Popen:
            # Blocks on stdin, so closing its stdin is the request to exit, like a SIGTERM.
            child = subprocess.Popen(
                [me3, "-c", "import sys; sys.stdin.read()"],
                stdin=subprocess.PIPE,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            children.append(child)
            return child

        def rows_for(pid: int) -> list[dict[str, object]]:
            return [row for row in survey(no_prefix) if row["pid"] == pid]

        try:
            exited = launcher_child()
            exited.stdin.close()
            wait_for_exit([exited.pid], KILL_GRACE_MS)
            listed = rows_for(exited.pid)
            check(
                "an exited, unreaped `me3` child is still listed by survey (what the old check counted)",
                [row["state"] for row in listed] == ["Z"],
            )
            check(
                "that zombie is not a survivor",
                survivors(no_prefix, grace_ms=KILL_GRACE_MS, rows=listed) == [],
            )

            # The race itself: listed while it is being asked to go, judged after. Survey lists it
            # whether it is still running or already a zombie, because nothing has reaped it.
            exiting = launcher_child()
            listed = rows_for(exiting.pid)
            exiting.stdin.close()
            check(
                "a `me3` on its way out is listed at the moment it is asked to exit",
                len(listed) == 1,
            )
            check(
                "it is waited for, not reported as a survivor",
                survivors(no_prefix, grace_ms=KILL_GRACE_MS, rows=listed) == [],
            )

            running = launcher_child()
            listed = rows_for(running.pid)
            check(
                "a `me3` that really keeps running is still reported as a survivor",
                [row["pid"] for row in survivors(no_prefix, grace_ms=50, rows=listed)]
                == [running.pid],
            )
        finally:
            for child in children:
                if child.stdin and not child.stdin.closed:
                    child.stdin.close()
            wait_for_exit([child.pid for child in children], KILL_GRACE_MS)
            for child in children:
                if child.poll() is None:
                    child.kill()
                child.wait()
    # Structural, not textual (a source scan matches the check's own text): the module does not
    # import `time`, so a reintroduced sleep must import it, and this fails.
    check("the module has no time facility to sleep on", "time" not in globals())
    # The WINEPREFIX classifier, exercised against this process rather than a fixture: it must say
    # no for a prefix nothing is running under, and the matching must be on the variable rather
    # than the bare appid, which appears in unrelated Steam paths.
    check(
        "a process is not claimed for a prefix it does not name",
        not _env_names_prefix(f"/proc/{os.getpid()}", "/nonexistent-er-teardown-prefix"),
    )
    # The husk refusal: the difference between a diagnosable deadlock and a dead one. Exercised
    # through the predicate rather than through `main`, because `game_health` costs a real 3s
    # sample and needs a live prefix, and neither is available to a selftest.
    check(
        "a wedged game refuses teardown, while a healthy or absent one does not",
        wedged_and_walkable(
            "pid=1706030 threads=130 cpu_ticks_in_3000ms=13 -> HUSK (wedged; tear down)"
        )
        and not wedged_and_walkable("pid=1706030 threads=130 cpu_ticks_in_3000ms=9000 -> running")
        and not wedged_and_walkable("no eldenring.exe")
        and not wedged_and_walkable(
            "pid=1742210 threads=130 cpu_ticks_in_3000ms=12 -> "
            "ZOMBIE (already dead, unreaped; nothing to walk -- tear down)"
        ),
    )
    # The walk-report reader, which is what turned `--walked` from an assertion into a check.
    # Exercised against a temp directory rather than the real cache so a selftest run cannot be
    # satisfied -- or broken -- by whatever a previous wedge left behind.
    import tempfile

    global WALK_REPORT_DIR  # noqa: PLW0603 -- redirected for the duration of these cases only
    real_dir = WALK_REPORT_DIR
    try:
        with tempfile.TemporaryDirectory() as scratch:
            WALK_REPORT_DIR = scratch
            check("no walk report at all reads as none", recent_walk_report() is None)

            good = os.path.join(scratch, "stall-walk-20260915-030000.txt")
            with open(good, "w", encoding="utf-8") as handle:
                handle.write("thread 0x1  ntdll.dll!NtWaitForSingleObject\n")
            found = recent_walk_report()
            check(
                "a fresh report satisfies the gate and reads as a real walk",
                found is not None and found[0] == good and found[1] is False,
            )

            # The case the gate exists to allow: the walk ran, could not attach, and said so.
            failed = os.path.join(scratch, "stall-walk-20260915-030100.txt")
            with open(failed, "w", encoding="utf-8") as handle:
                handle.write(WALK_FAILED_MARKER + "\npid 2005094\n")
            os.utime(good, (0, datetime.datetime.now().timestamp() - 5))
            found = recent_walk_report()
            check(
                "a report recording a failed attach still satisfies the gate, and is flagged",
                found is not None and found[0] == failed and found[1] is True,
            )

            # An old report describes a previous wedge. Accepting it would let one walk authorise
            # every teardown for the rest of the machine's uptime.
            stale = datetime.datetime.now().timestamp() - WALK_REPORT_MAX_AGE_SECONDS - 60
            os.utime(failed, (0, stale))
            os.utime(good, (0, stale))
            check("a stale report does not satisfy the gate", recent_walk_report() is None)
    finally:
        WALK_REPORT_DIR = real_dir

    # Counts its failures through `check`, like every case above.
    thread_table_selftest(check)

    # The marker is duplicated across two scripts because neither imports the other; this is what
    # keeps the duplicate honest. A drift here means a failed walk stops satisfying the gate and
    # the wedge becomes untearable again except through --walked.
    walk_script = os.path.join(os.path.dirname(os.path.abspath(__file__)), "er-frida-stall-walk.py")
    try:
        with open(walk_script, encoding="utf-8") as handle:
            walk_source = handle.read()
    except OSError:
        walk_source = ""
    check(
        "the failed-walk marker matches the script that writes it",
        f'WALK_FAILED_MARKER = "{WALK_FAILED_MARKER}"' in walk_source,
    )
    print("selftest:", "PASS" if failures == 0 else "FAIL")
    return 1 if failures else 0


# Kept verbatim in step with scripts/er-frida-stall-walk.py, whose selftest asserts the match.
WALK_FAILED_MARKER = "STALL WALK FAILED -- could not attach to the wedged process"
WALK_REPORT_DIR = os.path.join(os.path.expanduser("~"), ".cache", "er-frida")
# A report older than this describes a previous wedge, not this one. Ten minutes is far longer than
# the walk takes and far shorter than the gap between two sessions wedging.
WALK_REPORT_MAX_AGE_SECONDS = 600


def recent_walk_report(now: float | None = None) -> tuple[str, bool] | None:
    """The newest stall-walk report if one was written recently, and whether it records a failure.

    This is what turns `--walked` from an assertion into a check. It used to be a bare flag: the
    caller said the walk had happened and nothing verified it, so the gate protected the evidence
    only from an agent willing to be honest about not having collected it.

    A report that records a failed attach counts. That is the whole point -- measured 2026-09-15,
    `dev.attach()` times out on a freeze total enough to leave no thread able to service the
    injection, so demanding a successful walk demands something the wedge itself forbids, and the
    only exit left was the unchecked flag this replaces.
    """
    # `datetime` rather than `time`, deliberately. This module refuses to import `time` so that a
    # sleep cannot be reintroduced without the selftest noticing -- see "the module has no time
    # facility to sleep on" -- and `datetime` gives a clock with no way to block on one.
    now = datetime.datetime.now().timestamp() if now is None else now
    try:
        names = os.listdir(WALK_REPORT_DIR)
    except OSError:
        return None
    newest: tuple[float, str] | None = None
    for name in names:
        if not (name.startswith("stall-walk-") and name.endswith(".txt")):
            continue
        path = os.path.join(WALK_REPORT_DIR, name)
        try:
            age = now - os.path.getmtime(path)
        except OSError:
            continue
        if age > WALK_REPORT_MAX_AGE_SECONDS or age < 0:
            continue
        if newest is None or os.path.getmtime(path) > newest[0]:
            newest = (os.path.getmtime(path), path)
    if newest is None:
        return None
    path = newest[1]
    try:
        head = open(path, encoding="utf-8", errors="replace").read(400)
    except OSError:
        return None
    return path, WALK_FAILED_MARKER in head


def wedged_and_walkable(health: str) -> bool:
    """Whether `game_health` describes a live-but-wedged game, i.e. one there is still time to walk.

    Split out of `main` so the refusal has a predicate the selftest can exercise without a game.
    The two strings that must not match are the ones where walking is meaningless: a healthy
    running game, and one that has already exited.
    """
    # A zombie's line also starts with `pid=`, and it must not match: there is no memory behind it
    # to walk, so refusing its teardown would be a refusal nothing can satisfy.
    return (
        health.startswith("pid=")
        and GAME_HUSK in health.lower()
        and GAME_ZOMBIE not in health.lower()
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", default=DEFAULT_PREFIX)
    parser.add_argument("--status", action="store_true", help="report only, kill nothing")
    parser.add_argument(
        "--reason",
        default=DEFAULT_TEARDOWN_REASON,
        help="why this teardown is happening; recorded in er-run-outcome.txt",
    )
    parser.add_argument(
        "--game-dir",
        default=None,
        help="where er-run-outcome.txt lives (default: ER_GAME_DIR, else ME3_STEAM_DIR)",
    )
    parser.add_argument(
        "--walked",
        action="store_true",
        help=(
            "tear down a HUSK even though no walk report can be found. The gate normally "
            "satisfies itself from the report scripts/er-frida-stall-walk.py leaves behind, "
            "including one that records a failed attach, so this is the last resort rather "
            "than the ordinary path."
        ),
    )
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()

    if args.selftest:
        return selftest()

    if args.status:
        rows = survey(args.prefix)
        by_comm: dict[str, int] = {}
        for row in rows:
            by_comm[str(row["comm"])] = by_comm.get(str(row["comm"]), 0) + 1
        print(f"[er-teardown] {len(rows)} prefix process(es)")
        for comm, count in sorted(by_comm.items()):
            print(f"    {count:3d}  {comm}")
        print(f"[er-teardown] game health: {game_health(args.prefix)}")
        # The outcome file answers "did it crash?"; process absence does not.
        outcome = read_run_outcome(args.game_dir)
        if outcome is None:
            print(
                "[er-teardown] run outcome: NO FILE at "
                f"{os.path.join(game_directory(args.game_dir), RUN_OUTCOME_FILE_NAME)} "
                "-- the DLL's exit hooks never installed, so this says nothing about the game"
            )
        else:
            print(f"[er-teardown] run outcome: {outcome.strip()}")
        return 0

    # A wedged game is the only artifact that can answer "which two threads are waiting on each
    # other", and killing it destroys that artifact permanently. `/proc` shows only thread states
    # (`ntsync_schedule`, `futex_wait`); Frida attaches to a wedged process and `Thread.backtrace`
    # names the frames.
    #
    # So a HUSK refuses here rather than dying quietly. A live game and an already-dead one are
    # unaffected: there is nothing to walk in either.
    if wedged_and_walkable(game_health(args.prefix)):
        report = recent_walk_report()
        if report is None and not args.walked:
            print(
                "[er-teardown] REFUSING to tear down a WEDGED game -- its threads have not been "
                "walked, and killing it destroys the only evidence that can name the deadlock.\n"
                "  walk it first:  uv run --with frida python3 scripts/er-frida-stall-walk.py\n"
                "  (bring the server up first if needed: python3 scripts/er-frida-up.py)\n"
                "  a walk that cannot attach still writes a report, and that report satisfies\n"
                "  this gate -- so --walked is only for when even that produced nothing",
                file=sys.stderr,
            )
            return 3
        if report is None:
            print(
                "[er-teardown] tearing down a WEDGED game with no walk report at all, on "
                "--walked. Nothing was verified; whatever this game was doing is now unknowable."
            )
        else:
            path, failed = report
            if failed:
                print(
                    f"[er-teardown] walk report {path} records that the attach itself failed. "
                    "That is the finding -- a freeze total enough to block its own diagnosis -- "
                    "and it is on disk, so this teardown destroys nothing that was recoverable."
                )
            else:
                print(f"[er-teardown] walk report {path} -- threads were walked, clearing the game")

    teardown(args.prefix, reason=args.reason, game_dir=args.game_dir)
    return 0


if __name__ == "__main__":
    sys.exit(main())
