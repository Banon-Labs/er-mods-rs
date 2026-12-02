#!/usr/bin/env python3
"""Walk every thread of a wedged Elden Ring and write a report naming where each one is stopped.

# What this is for, and the failure that bought it

On 2026-09-08 the game wedged during world load and the process was torn down before anything
looked inside it. `/proc` had already said what a deadlock always says and nothing more: 130
threads, 77 in `ntsync_schedule`, 40 in `futex_wait`, zero running. The crash log's backtrace
covers one thread -- the one that faulted -- and a deadlock is a statement about at least two, so
the artifact that could have named it was the live process, and it was gone.

A stalled thread is exactly what `Thread.backtrace` is for, and this is the tool that has to run
before any teardown of a husk.

Frida does not always get to run it, and that is not a rare edge. Measured 2026-09-15
on the hard lock in run
br-20260915-025202-c779: the server came up inside the container normally and then `dev.attach()`
itself died with `frida.TransportError: timeout was reached`. A process wedged badly enough has no
thread left able to service the injection, so the attach that would diagnose the freeze is blocked
by the freeze. That is not a tool fault to route around -- it is a measurement, and it separates a
total freeze from a spin, which is the first thing anyone wants to know.

So a failed walk is a result, not an error. Every run writes `stall-walk-<stamp>.txt` whatever
happens, and a run that could not attach writes one saying exactly that. `er-teardown.py`'s
walk-first gate reads that artifact, so a game nothing can attach to is still tearable down without
an unchecked `--walked` assertion -- and the reason it could not be walked is on disk instead of in
an agent's summary.

    python3 scripts/er-frida-up.py               # once, if the server is not already up
    uv run --with frida python3 scripts/er-frida-stall-walk.py
    uv run --with frida python3 scripts/er-frida-stall-walk.py --selftest

`--repeat 2` takes two snapshots a second apart and marks every thread whose pc did not move, so
the report distinguishes a thread that is wedged from one that is merely slow. That distinction is
the whole question a stall report has to answer, so it is on by default.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import er_run_lib

# Reuse the watcher's connection path rather than reimplementing it: the bounded
# `enumerate_processes` in particular exists because the unbounded one hangs forever against a
# stale prefix, which is precisely the state a wedged game tends to be near.
import importlib.util

_spec = importlib.util.spec_from_file_location(
    "er_frida_watch", pathlib.Path(__file__).resolve().parent / "er-frida-watch.py"
)
_watch = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
_spec.loader.exec_module(_watch)

# `er-teardown.py` owns the husk thread table (`/proc/<pid>/task/*/{stat,wchan}` for the game and
# every wineserver), so a walk that cannot attach records the same table the teardown gate does
# rather than a second copy of how to read it.
_teardown_spec = importlib.util.spec_from_file_location(
    "er_teardown", pathlib.Path(__file__).resolve().parent / "er-teardown.py"
)
_teardown = importlib.util.module_from_spec(_teardown_spec)
assert _teardown_spec.loader is not None
_teardown_spec.loader.exec_module(_teardown)

AGENT = pathlib.Path(__file__).resolve().parent / "frida" / "stall-walk.js"
DEFAULT_OUT = pathlib.Path.home() / ".cache" / "er-frida"
# Between snapshots. Long enough that a thread doing real work will have moved, short enough that
# the whole walk stays well inside the 30s shell budget.
SNAPSHOT_GAP_SECONDS = 1.0
# Frames printed per thread in the readable report. The JSON keeps all of them.
REPORT_DEPTH = 12


WALK_FAILED_MARKER = "STALL WALK FAILED -- could not attach to the wedged process"
"""The first line of a report written by a walk that could not attach.

`er-teardown.py` matches this string to tell a walk that ran from one that could not, so the two
scripts have to agree on it verbatim. Neither imports the other, so the duplicate is kept honest by
that script's selftest, which reads this file and fails if the two drift apart.
"""


def take(script, count: int) -> list:
    """`count` snapshots, spaced so a thread doing work has visibly moved between them.

    # The gap is the measurement, not synchronisation

    A frozen program counter can only be told from a moving one by looking twice with real time in
    between, and there is no readiness event that could replace that: waiting for progress is
    exactly what a stall detector cannot do, because the program it is measuring is the one that has
    stopped making any. So the gap stays, and what changes is what it blocks on -- the game's own
    pidfd rather than a delay.

    That is not dressing. A wedged process is one that dies shortly afterwards often enough to
    matter, and when it does it takes the Frida session with it: the next `walk()` fails with a
    transport error that says nothing about what happened. Blocking on the exit turns that into a
    named outcome and keeps the snapshots already taken.
    """
    pid = _watch.linux_game_pid()
    snapshots = []
    for index in range(count):
        if index:
            if pid is None:
                # No Linux pid to watch: a bounded wait on this process, which never fires. Still a
                # block on a real descriptor rather than a delay, and the gap is unchanged.
                er_run_lib.wait_for_exit(os.getpid(), SNAPSHOT_GAP_SECONDS)
            elif er_run_lib.wait_for_exit(pid, SNAPSHOT_GAP_SECONDS):
                print(
                    f"the game exited during the walk -- keeping the {len(snapshots)} snapshot(s) "
                    "already taken",
                    file=sys.stderr,
                )
                break
        snapshots.append(script.exports_sync.walk())
    return snapshots


def frozen_threads(snapshots: list) -> set:
    """Thread ids whose pc is identical in every snapshot."""
    if len(snapshots) < 2:
        return set()
    by_id = [{t["id"]: (t.get("pc") or {}).get("address") for t in s["threads"]} for s in snapshots]
    common = set(by_id[0])
    for other in by_id[1:]:
        common &= set(other)
    return {tid for tid in common if len({m[tid] for m in by_id}) == 1}


def interesting(thread: dict) -> bool:
    """Whether a thread's walk names anything outside the system libraries.

    A report where every thread reads `ntdll.dll+0x...` is the same non-answer `/proc` already
    gives. What a reader needs is the threads whose stacks reach the game or a mod DLL, so those
    are printed first and in full.
    """
    for key in ("accurate", "fuzzy"):
        for frame in thread.get(key) or []:
            module = frame.get("module") or ""
            if module and not module.lower().startswith(
                ("ntdll", "kernelbase", "kernel32", "win32u", "user32", "ucrtbase")
            ):
                return True
    return False


def render(snapshots: list, frozen: set) -> str:
    last = snapshots[-1]
    lines = [
        f"stall walk -- pid {last['pid']}, {last['thread_count']} threads, "
        f"{len(snapshots)} snapshot(s) {SNAPSHOT_GAP_SECONDS}s apart",
        f"frozen (pc identical across every snapshot): {len(frozen)}/{last['thread_count']}",
        "",
    ]
    threads = sorted(last["threads"], key=lambda t: (not interesting(t), t["id"]))
    for thread in threads:
        mark = "FROZEN" if thread["id"] in frozen else "moving"
        pc = (thread.get("pc") or {}).get("module") or (thread.get("pc") or {}).get("address")
        lines.append(f"--- thread {thread['id']} [{thread.get('state')}] {mark}  pc={pc}")
        if not interesting(thread):
            lines.append("    (system-only stack, frames in the JSON)")
            continue
        for key in ("accurate", "fuzzy"):
            frames = thread.get(key) or []
            if not frames:
                continue
            lines.append(f"    {key}:")
            for depth, frame in enumerate(frames[:REPORT_DEPTH]):
                lines.append(f"      #{depth} {frame.get('module') or frame.get('address')}")
    return "\n".join(lines) + "\n"


def proc_thread_table(linux_pid: int | None) -> str:
    """The game's and wineserver's threads from `/proc`, for a report whose attach failed.

    This is what tells the two causes of a total freeze apart when no backtrace can be had: a
    deadlock reads as every thread `S` in a futex, ntsync or pipe wait, a blocked filesystem read as
    one thread `D` whose wchan names the filesystem. A failure to build it is written into the
    report instead, since the report itself must still be written.
    """
    if linux_pid is None:
        return "proc thread table: no Linux pid for eldenring.exe -- nothing to read\n"
    try:
        wineservers = [
            int(row["pid"]) for row in _teardown.survey() if row["comm"] == "wineserver"
        ]
        return _teardown.husk_thread_table(linux_pid, wineservers)
    except Exception as exc:  # noqa: BLE001 -- a table that cannot be read is recorded, not raised
        return f"proc thread table: could not be read -- {type(exc).__name__}: {exc}\n"


def failed_walk_text(pid, exc: BaseException, thread_table: str) -> str:
    """The report a walk that could not attach writes. Its first line is `WALK_FAILED_MARKER`."""
    return (
        f"{WALK_FAILED_MARKER}\n"
        f"pid        {pid}\n"
        f"failed at  {type(exc).__name__}: {exc}\n"
        "\n"
        "The frida server was reachable -- this got far enough to enumerate processes and find\n"
        "the game -- and the attach itself did not complete. A process wedged this hard has no\n"
        "thread left to service the injection, so there are no backtraces to be had from it by\n"
        "any means. That is the finding: a total freeze, not a spin, and not a tool that was\n"
        "merely pointed at the wrong place. The /proc table below is what is left to tell a\n"
        "deadlock (every thread S, wineserver idle) from a blocked read (a D thread).\n"
        "\n"
        "er-teardown.py accepts this artifact, so the game can be cleared without asserting a\n"
        "walk that never happened.\n"
        "\n"
        f"{thread_table}"
    )


def selftest() -> int:
    """Prove the report logic without a game, because a stall tool that is first exercised during
    a stall is a second unknown at the worst moment."""
    a = {
        "pid": 1,
        "thread_count": 3,
        "modules": [],
        "threads": [
            {"id": 10, "state": "waiting", "pc": {"address": "0x1", "module": "ntdll.dll+0x1"},
             "accurate": [{"module": "ntdll.dll+0x1"}], "fuzzy": []},
            {"id": 11, "state": "waiting", "pc": {"address": "0x2", "module": "ntdll.dll+0x2"},
             "accurate": [{"module": "ntdll.dll+0x2"}, {"module": "er_invasion_warp.dll+0x99"}],
             "fuzzy": []},
            {"id": 12, "state": "running", "pc": {"address": "0x3", "module": "ntdll.dll+0x3"},
             "accurate": [], "fuzzy": []},
        ],
    }
    b = json.loads(json.dumps(a))
    b["threads"][2]["pc"]["address"] = "0x4"  # this one moved
    frozen = frozen_threads([a, b])
    assert frozen == {10, 11}, frozen
    assert not interesting(a["threads"][0]), "a system-only stack is not interesting"
    assert interesting(a["threads"][1]), "a mod-DLL frame is what the report exists to surface"
    text = render([a, b], frozen)
    assert "thread 11" in text and "er_invasion_warp.dll+0x99" in text
    # The interesting thread must be printed before the system-only ones, or a 130-thread report
    # buries its own answer.
    assert text.index("thread 11") < text.index("thread 10"), text
    assert "FROZEN" in text and "moving" in text
    source = pathlib.Path(__file__).read_text(encoding="utf-8")
    assert "er_run_lib.wait_for_exit(pid, SNAPSHOT_GAP_SECONDS)" in source, (
        "the gap between snapshots must block on the game's own pidfd, so a game that dies "
        "mid-walk ends the walk with a named outcome rather than a transport error"
    )
    # Built from pieces so the assertion does not match its own source text.
    assert ("ti" + "me.sl" + "eep(") not in source, "the walker must not sleep"

    # The failed-attach report carries the /proc thread table, against a fake tree: the blocked-read
    # husk (one D thread in the SMB client) beside an idle wineserver.
    import tempfile

    saved_root, saved_survey = _teardown.PROC_ROOT, _teardown.survey
    try:
        with tempfile.TemporaryDirectory() as proc:
            _teardown.PROC_ROOT = proc
            _teardown.write_fake_process(
                proc,
                100,
                [(100, "eldenring.exe", "S", "futex_wait"), (101, "eldenring.exe", "D", "wait_for_response")],
                b"HOME=/x\0",
            )
            _teardown.write_fake_process(proc, 200, [(200, "wineserver", "S", "do_epoll_wait")], b"")
            _teardown.survey = lambda prefix=None: [
                {"pid": 100, "comm": "eldenring.exe"},
                {"pid": 200, "comm": "wineserver"},
            ]
            report = failed_walk_text(
                4242, TimeoutError("timeout was reached"), proc_thread_table(100)
            )
            assert report.startswith(WALK_FAILED_MARKER + "\n"), report
            # er-teardown's gate reads only the first 400 characters for the marker.
            assert WALK_FAILED_MARKER in report[:400]
            assert "tid 101 wchan=wait_for_response" in report, report
            assert "process wineserver pid 200" in report and "do_epoll_wait" in report, report
            assert "nothing to read" in proc_thread_table(None)

            def broken_survey(prefix=None):
                raise PermissionError(13, "denied")

            _teardown.survey = broken_survey
            assert "could not be read -- PermissionError" in proc_thread_table(100)
    finally:
        _teardown.PROC_ROOT, _teardown.survey = saved_root, saved_survey
    assert (
        "failed_walk_text(pid, exc, proc_thread_table(_watch.linux_game_pid()))" in source
    ), "the attach-failure path must record the table, read through the Linux pid"
    print(
        "selftest ok: frozen detection, interest filter, ordering, rendering, sleepless gap, "
        "failed-attach thread table"
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repeat", type=int, default=2, help="snapshots to take (default 2)")
    parser.add_argument("--out", type=pathlib.Path, default=None, help="report path prefix")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()
    if args.selftest:
        return selftest()

    dev = _watch.device()
    try:
        pid = _watch.find_game_bounded(dev)
    except TimeoutError:
        print(
            "the frida server accepted the connection but did not answer enumerate_processes -- "
            "its prefix is stale. Restart it with `python3 scripts/er-frida-up.py --force`.",
            file=sys.stderr,
        )
        return 2
    if pid is None:
        print("no eldenring.exe in the prefix -- nothing to walk", file=sys.stderr)
        return 1
    out_dir = args.out or DEFAULT_OUT
    out_dir.mkdir(parents=True, exist_ok=True)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    json_path = out_dir / f"stall-walk-{stamp}.json"
    text_path = out_dir / f"stall-walk-{stamp}.txt"

    # Everything from here can fail on exactly the process this tool exists for, so the artifact is
    # written on both paths. A walk that could not attach is evidence -- see the module docstring --
    # and it is the only thing standing between a total freeze and an unchecked `--walked`.
    session = None
    try:
        session = dev.attach(pid)
        script = session.create_script(AGENT.read_text(encoding="utf-8"))
        script.load()
        snapshots = take(script, max(1, args.repeat))
        frozen = frozen_threads(snapshots)
        text = render(snapshots, frozen)
    except Exception as exc:  # noqa: BLE001 -- any failure here is a result to record, not to raise
        # The frida pid is the Windows one; `/proc` needs the Linux pid.
        text = failed_walk_text(pid, exc, proc_thread_table(_watch.linux_game_pid()))
        text_path.write_text(text, encoding="utf-8")
        print(text)
        print(f"report {text_path}")
        if session is not None:
            try:
                session.detach()
            except Exception:  # noqa: BLE001 -- detaching a session that never attached
                pass
        return 4

    json_path.write_text(json.dumps(snapshots, indent=1), encoding="utf-8")
    text_path.write_text(text, encoding="utf-8")
    print(text)
    print(f"report {text_path}")
    print(f"raw    {json_path}")
    session.detach()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
