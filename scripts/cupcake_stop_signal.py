#!/usr/bin/env python3
"""The shared runner of the transcript-reading cupcake signals.

    python3 scripts/cupcake_stop_signal.py <module> <function>   # stdin: the hook event
    python3 scripts/cupcake_stop_signal.py <module>              # run the module as a program
    python3 scripts/cupcake_stop_signal.py --selftest

Every `.cupcake/signals/last_assistant_*.sh` used to open with the same twenty lines: find the repo
root from its own path, capture the hook event from stdin with a two-second cap, put `scripts/` on
`sys.path`, import `cupcake_turn_scan` and its classifier inside a try that exits 0 when either is
missing, then ask `hook_transcript` whose turn this is and stop when it cannot say. Those lines now
live here once, and a signal file is its header comment plus one call of this runner:

    python3 "$root/scripts/cupcake_stop_signal.py" cupcake_markdown_rule stop_signal 2>/dev/null || true

Every `last_assistant_*.sh` signal now runs through here. Two keep shell work around the call:
`last_assistant_mergeable_claim.sh` computes its CI verdict in a bash prelude and exports it before
the call, and `last_assistant_merged_worktree.sh` runs the call under `timeout 13`. A prelude must
not read stdin (the hook event is still on it), and `cupcake_replay.RUNNER_RE` accepts the
`timeout <seconds>` prefix.

The `.sh` file stays because cupcake discovers a signal by its file name.

With a function, the module is imported and `function(HOOK)` called; `HOOK` (a `Hook`) carries the
transcript path and reads the events, turns, closing turn and last user prompt on first use.
Without one, the module
file is run as a program, the way its heredoc used to run: from top to bottom with `__name__` set to
`"__main__"`. A program takes the hook with `from cupcake_stop_signal import HOOK`. That form is for
the signals whose bodies were large heredocs: they moved here verbatim, because wrapping them in a
function would have re-indented the multi-line string literals they build their patterns from.

Failure is the old wrapper's, for the guard it feeds: a missing runner, a module that cannot be
imported, or an event naming no transcript prints nothing; an exception after output has started
ends the run there. The wrapper discards stderr and its exit status (`2>/dev/null || true`), so the
guard sees only what was printed. `--selftest` builds a throwaway repo root with real signal
wrappers and checks each of those cases, and exits 1 on any mismatch.
"""
from __future__ import annotations

import functools
import importlib
import importlib.util
import os
import runpy
import select
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
#: The old wrappers read stdin through `timeout 2 cat`.
EVENT_SECONDS = 2.0

#: The hook of the signal being run, for a program module (`from cupcake_stop_signal import HOOK`).
HOOK = None


class Hook:
    """The session transcript a signal judges, and what it reads from it, each read once."""

    def __init__(self, scan, path: str) -> None:
        self.scan = scan
        self.path = path

    @functools.cached_property
    def events(self) -> list[dict]:
        return self.scan.load_events(self.path)

    @functools.cached_property
    def turns(self) -> list:
        return self.scan.split_turns(self.events)

    @functools.cached_property
    def turn(self):
        """The last turn that said something, or None."""
        return self.scan.last_text_turn(self.turns)

    def closing_turn(self):
        """That turn when it ended on its prose; None when there is none or a tool call followed
        its last text block (a turn that kept going past its last prose did not end on it)."""
        turn = self.turn
        if turn is None or turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
            return None
        return turn

    def last_prompt_text(self) -> str:
        """The text of the last real user prompt in the transcript, or "" when there is none or
        reading one raises. `split_turns` keeps blocks, not the prompt that opened a turn, so this
        is how a signal recovers the prompt its closing turn answers."""
        prompt = ""
        try:
            for ev in self.events:
                if self.scan.is_real_user_prompt(ev):
                    prompt = self.scan.prompt_text(ev)
        except Exception:  # noqa: BLE001 -- an unreadable prompt reads as none
            prompt = ""
        return prompt


def read_event(fd: int = 0, seconds: float = EVENT_SECONDS) -> str:
    """The hook event on `fd`, as `CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat)"` captured it: nothing
    from a terminal, what arrived within `seconds`, NUL bytes dropped (bash drops them) and trailing
    newlines stripped (command substitution strips them)."""
    try:
        if os.isatty(fd):
            return ""
    except OSError:
        return ""
    chunks: list[bytes] = []
    deadline = os.times().elapsed + seconds
    while True:
        left = deadline - os.times().elapsed
        if left <= 0:
            break
        try:
            ready, _, _ = select.select([fd], [], [], left)
            if not ready:
                break
            data = os.read(fd, 1 << 16)
        except OSError:
            break
        if not data:
            break
        chunks.append(data)
    return os.fsdecode(b"".join(chunks).replace(b"\0", b"").rstrip(b"\n"))


def run(module: str, function: str | None = None) -> None:
    """Run one signal against the transcript the hook event in `CUPCAKE_SIGNAL_EVENT` names.

    Prints nothing when `cupcake_turn_scan`, the module or the function cannot be loaded, or when
    the event names no transcript. A SystemExit or an exception raised by the signal itself is not
    caught here, so a replay in this process sees what the signal did."""
    global HOOK
    scripts = os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT") or str(REPO_ROOT), "scripts")
    if not sys.path or sys.path[0] != scripts:
        sys.path.insert(0, scripts)
    try:
        import cupcake_turn_scan as scan

        if function:
            target = getattr(importlib.import_module(module), function)
        else:
            spec = importlib.util.find_spec(module)
            target = spec.origin if spec is not None else None
            if not target or not os.path.isfile(target):
                return
    except Exception:  # noqa: BLE001 -- fail open: a missing helper must never wedge a session
        return
    path = scan.hook_transcript()
    if not path:
        return
    HOOK = Hook(scan, path)
    if function:
        target(HOOK)
    else:
        runpy.run_path(target, run_name="__main__")


def main(argv: list[str]) -> int:
    if argv == ["--selftest"]:
        return selftest()
    if not 1 <= len(argv) <= 2:
        print(__doc__.strip().splitlines()[2], file=sys.stderr)
        return 2
    os.environ["CUPCAKE_SIGNAL_REPO_ROOT"] = str(REPO_ROOT)
    os.environ["CUPCAKE_SIGNAL_EVENT"] = read_event()
    try:
        run(*argv)
    except SystemExit:
        pass  # a signal exits early on every turn it has nothing to say about
    return 0


# --- selftest -----------------------------------------------------------------------------------

WRAPPER = """#!/usr/bin/env bash
set -uo pipefail
root="$(cd -- "$(dirname -- "${{BASH_SOURCE[0]:-$0}}")/../.." && pwd)"
{prelude}{prefix}python3 "$root/scripts/cupcake_stop_signal.py" {args} 2>/dev/null || true
"""

MODULE = '''
import os


def stop_signal(hook):
    turn = hook.closing_turn()
    if turn is None:
        return
    print("CLOSING|" + turn.text_runs[-1] + "|" + os.environ["CUPCAKE_SIGNAL_REPO_ROOT"][-4:])


def raises(hook):
    print("BEFORE")
    raise RuntimeError("boom")


def prompt(hook):
    print("PROMPT|" + hook.last_prompt_text() + "|" + os.environ.get("FIXTURE_VERDICT", "-"))


def slow(hook):
    import signal
    signal.pause()  # blocks until the wrapper's `timeout` kills it
    print("LATE")
'''

PROGRAM = '''
import sys

from cupcake_stop_signal import HOOK

scan, path = HOOK.scan, HOOK.path
turn = scan.last_text_turn(scan.split_turns(scan.load_events(path)))
if turn is None:
    sys.exit(0)
print("PROGRAM|" + turn.text_runs[-1] + "|" + __name__)
sys.exit(0)
print("never")
'''


def selftest() -> int:
    import shutil
    import tempfile
    import time
    import json

    # The fixture signals run under windows of scripts/starved_or_hung.py: starved under the check
    # suite's SCHED_IDLE they get more; hung or spinning they raise.
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import starved_or_hung

    failures: list[str] = []

    def case(label: str, got: object, want: object) -> None:
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    with tempfile.TemporaryDirectory(prefix="stop-signal-") as tmp:
        root = Path(tmp, "root")
        (root / "scripts").mkdir(parents=True)
        (root / ".cupcake" / "signals").mkdir(parents=True)
        for name in ("cupcake_stop_signal.py", "cupcake_turn_scan.py"):
            shutil.copy(REPO_ROOT / "scripts" / name, root / "scripts" / name)
        (root / "scripts" / "fixture_signal.py").write_text(MODULE, encoding="utf-8")
        (root / "scripts" / "fixture_program.py").write_text(PROGRAM, encoding="utf-8")
        (root / "scripts" / "fixture_broken.py").write_text("raise ImportError('no')\n", encoding="utf-8")
        signals = {
            "closing": "fixture_signal stop_signal",
            "program": "fixture_program",
            "raises": "fixture_signal raises",
            "nofunction": "fixture_signal absent",
            "nomodule": "fixture_absent stop_signal",
            "noprogram": "fixture_absent",
            "broken": "fixture_broken stop_signal",
            "prompt": "fixture_signal prompt",
        }
        for name, args in signals.items():
            (root / ".cupcake" / "signals" / f"{name}.sh").write_text(
                WRAPPER.format(prelude="", prefix="", args=args), encoding="utf-8")
        # The two shapes a wrapper may add around the call: a prelude that exports what it computed
        # (and leaves stdin alone), and a `timeout` cap over the whole run.
        (root / ".cupcake" / "signals" / "prelude.sh").write_text(WRAPPER.format(
            prelude='FIXTURE_VERDICT="$(printf PASS </dev/null)"\nexport FIXTURE_VERDICT\n', prefix="",
            args="fixture_signal prompt"), encoding="utf-8")
        (root / ".cupcake" / "signals" / "capped.sh").write_text(WRAPPER.format(
            prelude="", prefix="timeout 13 ", args="fixture_signal prompt"), encoding="utf-8")
        (root / ".cupcake" / "signals" / "capped_slow.sh").write_text(WRAPPER.format(
            prelude="", prefix="timeout 1 ", args="fixture_signal slow"), encoding="utf-8")
        transcript = Path(tmp, "t.jsonl")
        transcript.write_text(
            json.dumps({"type": "user", "message": {"content": "status?"}}) + "\n"
            + json.dumps({"type": "user", "message": {"content": [{"type": "tool_result", "content": "x"}]}})
            + "\n"
            + json.dumps({"type": "assistant", "message": {"content": [{"type": "text", "text": "Done."}]}})
            + "\n", encoding="utf-8")
        event = json.dumps({"hook_event_name": "Stop", "transcript_path": str(transcript)}) + "\n\n"

        def signal(name: str, stdin: str = event, env: dict | None = None) -> tuple[int, str]:
            proc = starved_or_hung.run(["bash", str(root / ".cupcake" / "signals" / f"{name}.sh")],
                                       input=stdin, text=True, window=20,
                                       env={**os.environ, "CUPCAKE_SIGNAL_REPO_ROOT": "/stale", **(env or {})})
            return proc.returncode, proc.stdout

        case("function mode reads the closing turn, with the root set from the runner's own path",
             signal("closing"), (0, "CLOSING|Done.|root\n"))
        case("program mode runs top to bottom as __main__ and stops at sys.exit",
             signal("program"), (0, "PROGRAM|Done.|__main__\n"))
        case("an exception keeps what was printed and the wrapper still exits 0", signal("raises"), (0, "BEFORE\n"))
        case("last_prompt_text is the last real prompt, a tool-result carrier skipped",
             signal("prompt"), (0, "PROMPT|status?|-\n"))
        case("a prelude's export reaches the signal and the event is still on stdin after it",
             signal("prelude"), (0, "PROMPT|status?|PASS\n"))
        case("a run under a timeout cap behaves as one without", signal("capped"), (0, "PROMPT|status?|-\n"))
        case("a run past its timeout cap prints nothing and the wrapper exits 0", signal("capped_slow"), (0, ""))
        for name in ("nofunction", "nomodule", "noprogram", "broken"):
            case(f"{name}: fails open", signal(name), (0, ""))
        case("an event naming no transcript prints nothing", signal("closing", "{}"), (0, ""))
        case("no event at all prints nothing", signal("closing", ""), (0, ""))
        case("an event that is not JSON prints nothing", signal("closing", "not json"), (0, ""))
        os.remove(root / "scripts" / "cupcake_stop_signal.py")
        case("a missing runner prints nothing and the wrapper exits 0", signal("closing"), (0, ""))
        shutil.copy(REPO_ROOT / "scripts" / "cupcake_stop_signal.py", root / "scripts" / "cupcake_stop_signal.py")
        os.remove(root / "scripts" / "cupcake_turn_scan.py")
        case("a missing cupcake_turn_scan prints nothing", signal("closing"), (0, ""))

    # The event capture, against a real pipe.
    r, w = os.pipe()
    os.write(w, b'{"a":\x001}\n\n')
    os.close(w)
    case("read_event strips trailing newlines and drops NUL bytes", read_event(r), '{"a":1}')
    os.close(r)
    r, w = os.pipe()
    os.write(w, b"partial")
    started = time.monotonic()
    got = read_event(r, seconds=0.3)
    took = time.monotonic() - started
    os.close(w)
    os.close(r)
    case("read_event returns what arrived when stdin never closes", got, "partial")
    case("... within its deadline", took < 2.0, True)

    for failure in failures:
        print(f"FAIL {failure}")
    print("cupcake_stop_signal selftest: " + ("ok" if not failures else f"{len(failures)} failure(s)"))
    return 1 if failures else 0


if __name__ == "__main__":
    # Run as the importable module, so a program's `from cupcake_stop_signal import HOOK` sees the
    # hook this run set rather than a second, empty copy of this file.
    import cupcake_stop_signal

    sys.exit(cupcake_stop_signal.main(sys.argv[1:]))
