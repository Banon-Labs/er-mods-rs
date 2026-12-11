#!/usr/bin/env python3
"""A followed workflow view (`scripts/watch-workflow.py <run> --follow`) exits when its run ends.

The kitty window `scripts/watch-workflow.sh` opens runs that view, so a view that never exits is a
window the user has to close. On 2026-11-28 window 436 had followed run wf_015a442b-193 for ten
days: two of its four agents ended `failed`, and the view counted only `result` events. Each case
builds a run dir and the main transcript beside it, runs the real view and checks whether it exits.

    python3 scripts/test-watch-workflow-end.py
"""
import json
import os
import select
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import starved_or_hung  # sits beside this script in scripts/

HERE = Path(__file__).resolve().parent
VIEW = HERE / "watch-workflow.py"
RUN_ID = "wf_0000test-end"
TASK_ID = "wtestend1"


def jl(path, events):
    with open(path, "a", encoding="utf-8") as f:
        for e in events:
            f.write(json.dumps(e) + "\n")


def journal(*events):
    return [{"type": t, "agentId": a} for t, a in events]


def launched():
    """The main transcript's record of the Workflow call, as the harness writes it."""
    return {"type": "user", "message": {"role": "user", "content": [{
        "type": "tool_result", "tool_use_id": "toolu_wf",
        "content": f"Workflow launched in background. Task ID: {TASK_ID}"}]},
        "toolUseResult": {"status": "async_launched", "taskId": TASK_ID, "runId": RUN_ID}}


def notification(task_id, status):
    text = (f"<task-notification>\n<task-id>{task_id}</task-id>\n<tool-use-id>toolu_wf</tool-use-id>\n"
            f"<status>{status}</status>\n<summary>Dynamic workflow \"t\" {status}</summary>\n"
            "</task-notification>")
    return {"type": "user", "message": {"role": "user", "content": text}}


def task_stop(task_id):
    return {"type": "assistant", "message": {"role": "assistant", "content": [{
        "type": "tool_use", "id": "toolu_stop", "name": "TaskStop", "input": {"task_id": task_id}}]}}


def make(root, main_events, journal_events):
    run = root / "proj" / "sess" / "subagents" / "workflows" / RUN_ID
    run.mkdir(parents=True)
    jl(run / "journal.jsonl", [{"type": "launched"}, *journal_events])
    if main_events is not None:
        jl(root / "proj" / "sess.jsonl", main_events)
    return run


def view_exits(run, within, should_exit):
    """True when the followed view exits by itself within `within` seconds; its output.

    A view that should exit runs under windows of scripts/starved_or_hung.py, so one starved of CPU
    under the suite's SCHED_IDLE gets more time, while one that keeps following (asleep, waiting on
    the transcript) is judged hung after one window. A view that should keep following is cut at
    `within` wall-clock seconds: there the timeout firing is the expected outcome."""
    argv = [sys.executable, str(VIEW), str(run), "--follow", "--linger", "0"]
    if should_exit:
        try:
            proc = starved_or_hung.run(argv, text=True, stderr=subprocess.STDOUT, window=within)
        except starved_or_hung.NoAnswer as exc:
            return False, (exc.output or "") + f"\n[{exc}]"
        return proc.returncode == 0, proc.stdout
    p = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        out, _ = p.communicate(timeout=within)
        return p.returncode == 0, out
    except subprocess.TimeoutExpired:
        p.kill()
        out, _ = p.communicate(timeout=5)
        return False, out


CASES = [
    # (name, main transcript events or None, journal events, should exit)
    ("no main transcript: a failed agent counts as ended", None,
     journal(("started", "a1"), ("started", "a2"), ("result", "a1"), ("failed", "a2")), True),
    ("no main transcript: an agent with no end keeps it open", None,
     journal(("started", "a1"), ("started", "a2"), ("result", "a1")), False),
    ("every agent resulted but the task has not ended (between phases)", [launched()],
     journal(("started", "a1"), ("result", "a1")), False),
    ("the task's completed notification ends it", [launched(), notification(TASK_ID, "completed")],
     journal(("started", "a1"), ("started", "a2"), ("result", "a1"), ("failed", "a2")), True),
    ("a killed run with agents never ended", [launched(), notification(TASK_ID, "killed")],
     journal(("started", "a1"), ("started", "a2")), True),
    ("a TaskStop naming the task ends it", [launched(), task_stop(TASK_ID)],
     journal(("started", "a1")), True),
    ("another task's notification does not", [launched(), notification("wother0001", "completed")],
     journal(("started", "a1"), ("result", "a1")), False),
]


def main():
    failures = 0
    for name, main_events, journal_events, want in CASES:
        with tempfile.TemporaryDirectory() as tmp:
            run = make(Path(tmp), main_events, journal_events)
            t0 = time.monotonic()
            exited, out = view_exits(run, 10 if want else 3, want)
            ok = exited == want
            if ok and want:
                ok = "═══ RUN " in out
            failures += not ok
            print(f"{'ok  ' if ok else 'FAIL'}  {name}: exited={exited} in {time.monotonic() - t0:.1f} s")
            if not ok:
                print(out[-800:])
    # A view that started before the run ended exits when the notification is appended.
    with tempfile.TemporaryDirectory() as tmp:
        run = make(Path(tmp), [launched()], journal(("started", "a1"), ("result", "a1")))
        p = subprocess.Popen([sys.executable, str(VIEW), str(run), "--follow", "--linger", "0"],
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0)
        # The view flushes once it has read the journal; its `RESULT` line means it is now following.
        seen, deadline = b"", time.monotonic() + 10
        while b"RESULT" not in seen and time.monotonic() < deadline:
            ready, _, _ = select.select([p.stdout], [], [], deadline - time.monotonic())
            chunk = os.read(p.stdout.fileno(), 65536) if ready else b""
            if not chunk:
                break
            seen += chunk
        running = p.poll() is None
        jl(Path(tmp) / "proj" / "sess.jsonl", [notification(TASK_ID, "completed")])
        try:
            out, _ = p.communicate(timeout=10)
            ok = running and p.returncode == 0 and b"RUN COMPLETED" in seen + out
        except subprocess.TimeoutExpired:
            p.kill()
            ok = False
        failures += not ok
        print(f"{'ok  ' if ok else 'FAIL'}  a live view exits when the completion is appended "
              f"(running before it: {running})")
    print(f"{len(CASES) + 1 - failures}/{len(CASES) + 1} passed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
