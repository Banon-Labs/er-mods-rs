#!/usr/bin/env python3
"""Shared harness for the cupcake signal tests: write a fixture transcript, run a signal on it.

Every `scripts/test-*-signal.py` used to carry its own copy of the same two things: a `run_signal`
that writes the events to a temporary `session.jsonl` and pipes `{"transcript_path": ...}` to the
signal under `bash`, and a handful of event builders (`user`, `assistant_text`/`say`, `use`,
`tool_result`, `result`). Twenty-five copies of `run_signal` came in two shapes, and both live here
unchanged:

  * `run_signal` -- the transcript in a bare temp directory, the hook event carrying
    `hook_event_name` (Stop by default), the repo root as cwd, the caller's environment.
  * `run_signal_home` -- the transcript where Claude Code keeps it, under a temporary `HOME` at
    `~/.claude/projects/<key>/session.jsonl` with `HOME` and `CLAUDE_PROJECT_DIR` set for the
    signal, and the hook event carrying only `transcript_path`. The signals these tests feed read
    the project directory from that layout, so the layout is part of what they test.
    `fixture_home` and `invoke` are its two halves, for a test that needs more around the call
    (test-idle-hold-signal.py starts processes under the temp `HOME` for the call's duration).

The event builders return the exact dicts the copies returned. Two test files keep a local
`result` or `tool_result` with a different default; they wrap the ones here.

`--selftest` runs a stub signal through both shapes and checks the stdin, cwd, environment and
transcript bytes it receives, and checks every builder's shape.
"""
from __future__ import annotations

import contextlib
import json
import os
import subprocess
import sys
import tempfile
from collections.abc import Iterator
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import starved_or_hung  # noqa: E402  (a starved signal gets more windows; a hung one is still raised)

REPO_ROOT = Path(__file__).resolve().parents[1]
# The bound every copy used but one. scripts/check-no-timeouts.py holds subprocess timeouts at or
# under 30 s, as a literal or a module constant, so the two bounds callers use are both named here.
SIGNAL_TIMEOUT_SECONDS = 25
# test-tool-miss-report-signal.py's bound, which retries an empty answer up to three times.
SHORT_SIGNAL_TIMEOUT_SECONDS = 20


# ---------------------------------------------------------------------------------------------
# Event builders
# ---------------------------------------------------------------------------------------------


def user(text: str) -> dict:
    """A user event whose content is a plain string: a typed prompt, or a notification body."""
    return {"type": "user", "message": {"content": text}}


def assistant_text(text: str) -> dict:
    """An assistant event holding one text block."""
    return {"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}}


say = assistant_text


def use(uid: str, name: str, inp: dict) -> dict:
    """An assistant event holding one tool_use block."""
    return {
        "type": "assistant",
        "message": {"content": [{"type": "tool_use", "id": uid, "name": name, "input": inp}]},
    }


def tool_result(tool_use_id: str | None = None, content: str = "ok") -> dict:
    """A tool-result carrier user event -- must not split the assistant turn.

    With no `tool_use_id` the block carries no id key at all, which is the shape most of the signal
    tests used."""
    block: dict = {"type": "tool_result"}
    if tool_use_id is not None:
        block["tool_use_id"] = tool_use_id
    block["content"] = content
    return {"type": "user", "message": {"content": [block]}}


def result(uid: str, text: str, is_error: bool = False) -> dict:
    """A tool_result whose content is a plain string."""
    block = {"type": "tool_result", "tool_use_id": uid, "content": text}
    if is_error:
        block["is_error"] = True
    return {"type": "user", "message": {"content": [block]}}


def result_blocks(uid: str, text: str, is_error: bool = False) -> dict:
    """A tool_result whose content is a list holding one text block."""
    block = {"type": "tool_result", "tool_use_id": uid, "content": [{"type": "text", "text": text}]}
    if is_error:
        block["is_error"] = True
    return {"type": "user", "message": {"content": [block]}}


# ---------------------------------------------------------------------------------------------
# Running a signal
# ---------------------------------------------------------------------------------------------


def jsonl(events: list[dict]) -> str:
    """The transcript text: one JSON object per line, each line ended."""
    return "".join(json.dumps(e) + "\n" for e in events)


def invoke(signal: Path, hook_event: dict, *, cwd: Path | None = REPO_ROOT, env: dict | None = None,
           timeout: float = SIGNAL_TIMEOUT_SECONDS) -> subprocess.CompletedProcess:
    """Pipe `hook_event` as JSON to `bash <signal>`; output captured as text, exit code unchecked.

    `cwd=None` runs it in the caller's own directory, `env=None` with the caller's environment.
    `timeout` is SIGNAL_TIMEOUT_SECONDS or SHORT_SIGNAL_TIMEOUT_SECONDS; anything else raises. It is
    one window of scripts/starved_or_hung.py: a signal starved of CPU under the check suite's
    SCHED_IDLE gets more windows, and one that is hung or spinning raises `NoAnswer`, a
    TimeoutExpired."""
    if timeout not in (SIGNAL_TIMEOUT_SECONDS, SHORT_SIGNAL_TIMEOUT_SECONDS):
        raise ValueError(f"signal timeout must be {SIGNAL_TIMEOUT_SECONDS} or {SHORT_SIGNAL_TIMEOUT_SECONDS} s, "
                         f"not {timeout}")
    return starved_or_hung.run(["bash", str(signal)], input=json.dumps(hook_event), cwd=cwd, text=True,
                               env=env, window=timeout)


def run_signal(signal: Path, events: list[dict] | None, *, event_name: str = "Stop",
               cwd: Path = REPO_ROOT, timeout: float = SIGNAL_TIMEOUT_SECONDS) -> str:
    """The signal's stripped stdout for `events` written to a temp `session.jsonl`.

    The hook event is `{"transcript_path": ..., "hook_event_name": event_name}`. `events=None`
    sends no transcript_path at all, the event a hook gets when Claude Code has none to give."""
    with tempfile.TemporaryDirectory() as tmp:
        hook_event: dict = {}
        if events is not None:
            path = Path(tmp) / "session.jsonl"
            path.write_text(jsonl(events), encoding="utf-8")
            hook_event["transcript_path"] = str(path)
        hook_event["hook_event_name"] = event_name
        return invoke(signal, hook_event, cwd=cwd, timeout=timeout).stdout.strip()


def project_key(project_dir: str) -> str:
    """The directory name Claude Code keeps a project's transcripts under."""
    return project_dir.replace("/", "-")


@contextlib.contextmanager
def fixture_home(events: list[dict], project_dir: str) -> Iterator[tuple[Path, Path]]:
    """A temp `HOME` holding `events` at `.claude/projects/<key>/session.jsonl`.

    Yields `(home, transcript)`; the directory is removed on exit."""
    with tempfile.TemporaryDirectory() as home:
        tdir = Path(home) / ".claude" / "projects" / project_key(project_dir)
        tdir.mkdir(parents=True, exist_ok=True)
        transcript = tdir / "session.jsonl"
        with transcript.open("w", encoding="utf-8") as fh:
            for ev in events:
                fh.write(json.dumps(ev) + "\n")
        yield Path(home), transcript


def home_env(home: Path, project_dir: str, **extra: str) -> dict[str, str]:
    """The caller's environment with `HOME` and CLAUDE_PROJECT_DIR pointed at the fixture."""
    return {**os.environ, "HOME": str(home), "CLAUDE_PROJECT_DIR": project_dir, **extra}


def run_signal_home(signal: Path, events: list[dict], project_dir: str, *,
                    timeout: float = SIGNAL_TIMEOUT_SECONDS,
                    extra_env: dict[str, str] | None = None) -> str:
    """The signal's stripped stdout for `events` written under a temp `HOME` (see `fixture_home`).

    The hook event is `{"transcript_path": ...}` and nothing else. `extra_env` is added on top."""
    with fixture_home(events, project_dir) as (home, transcript):
        proc = invoke(signal, {"transcript_path": str(transcript)},
                      env=home_env(home, project_dir, **(extra_env or {})), timeout=timeout)
        return proc.stdout.strip()


# ---------------------------------------------------------------------------------------------
# Selftest
# ---------------------------------------------------------------------------------------------

# A stand-in signal that reports what it was given: stdin, cwd, `HOME`, CLAUDE_PROJECT_DIR, and the
# transcript's bytes, hex-encoded so a trailing newline is visible.
_STUB = r"""#!/usr/bin/env bash
input=$(cat)
path=$(printf '%s' "$input" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("transcript_path",""))')
printf '  stdin=%s\n' "$input"
printf 'cwd=%s\n' "$(pwd -P)"
printf 'home=%s\n' "${HOME:-}"
printf 'project=%s\n' "${CLAUDE_PROJECT_DIR:-<unset>}"
if [ -n "$path" ]; then
	printf 'path=%s\n' "$path"
	printf 'bytes=%s\n' "$(od -An -tx1 -v "$path" | tr -d ' \n')"
fi
printf '\n\n'
"""


def selftest() -> int:
    failures: list[str] = []

    def check(name: str, cond: object, detail: str = "") -> None:
        if not cond:
            failures.append(f"{name}: {detail}")

    def fields(out: str) -> dict[str, str]:
        return dict(line.split("=", 1) for line in out.splitlines() if "=" in line)

    events = [user("hi"), say("one")]
    expected_bytes = jsonl(events).encode().hex()
    with tempfile.TemporaryDirectory() as tmp:
        stub = Path(tmp) / "stub.sh"
        stub.write_text(_STUB, encoding="utf-8")

        out = run_signal(stub, events)
        got = fields(out)
        check("run_signal strips its output", out == out.strip() and out.startswith("stdin="), repr(out[:40]))
        stdin = json.loads(got.get("stdin", "{}"))
        check("run_signal sends transcript_path then hook_event_name=Stop",
              list(stdin) == ["transcript_path", "hook_event_name"] and stdin["hook_event_name"] == "Stop",
              repr(stdin))
        check("run_signal names the file session.jsonl", stdin.get("transcript_path", "").endswith("/session.jsonl"))
        check("run_signal writes one JSON line per event, each ended", got.get("bytes") == expected_bytes,
              got.get("bytes", "")[:80])
        check("run_signal runs from the repo root", got.get("cwd") == str(REPO_ROOT.resolve()), got.get("cwd", ""))
        check("run_signal keeps the caller's HOME", got.get("home") == os.environ.get("HOME", ""), got.get("home", ""))
        check("run_signal removes its transcript afterwards", not Path(stdin.get("transcript_path", "/")).exists())

        stdin = json.loads(fields(run_signal(stub, events, event_name="UserPromptSubmit"))["stdin"])
        check("run_signal passes event_name through", stdin.get("hook_event_name") == "UserPromptSubmit", repr(stdin))
        stdin = json.loads(fields(run_signal(stub, None))["stdin"])
        check("run_signal with no events sends only hook_event_name", stdin == {"hook_event_name": "Stop"}, repr(stdin))

        project = "/home/someone/projects/demo"
        got = fields(run_signal_home(stub, events, project))
        stdin = json.loads(got["stdin"])
        check("run_signal_home sends transcript_path and nothing else", list(stdin) == ["transcript_path"], repr(stdin))
        home = got.get("home", "")
        check("run_signal_home lays the transcript out the way Claude Code does",
              stdin["transcript_path"] == f"{home}/.claude/projects/-home-someone-projects-demo/session.jsonl",
              stdin["transcript_path"])
        check("run_signal_home sets CLAUDE_PROJECT_DIR", got.get("project") == project, got.get("project", ""))
        check("run_signal_home points HOME away from the caller's", home and home != os.environ.get("HOME"), home)
        check("run_signal_home writes the same bytes", got.get("bytes") == expected_bytes)
        check("run_signal_home runs from the repo root", got.get("cwd") == str(REPO_ROOT.resolve()), got.get("cwd", ""))
        check("run_signal_home removes its HOME afterwards", not Path(home).exists(), home)

        short = invoke(stub, {"hook_event_name": "Stop"}, timeout=SHORT_SIGNAL_TIMEOUT_SECONDS)
        check("invoke accepts the short bound", short.returncode == 0 and "stdin=" in short.stdout)
        try:
            invoke(stub, {}, timeout=7)
            check("invoke refuses an unnamed timeout", False, "no ValueError")
        except ValueError:
            pass

        with fixture_home(events, project) as (fh_home, transcript):
            check("fixture_home yields the transcript under the home",
                  transcript == fh_home / ".claude" / "projects" / project_key(project) / "session.jsonl")
            env = home_env(fh_home, project, EXTRA="1")
            check("home_env adds extra variables", env["EXTRA"] == "1" and env["HOME"] == str(fh_home))

    check("user", user("x") == {"type": "user", "message": {"content": "x"}})
    check("assistant_text/say", say("x") == assistant_text("x")
          == {"type": "assistant", "message": {"content": [{"type": "text", "text": "x"}]}})
    check("use", use("u1", "Bash", {"a": 1}) == {
        "type": "assistant",
        "message": {"content": [{"type": "tool_use", "id": "u1", "name": "Bash", "input": {"a": 1}}]}})
    check("tool_result with no id carries no id key",
          tool_result() == {"type": "user", "message": {"content": [{"type": "tool_result", "content": "ok"}]}})
    check("tool_result with an id", tool_result("t", "c") == {
        "type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "content": "c"}]}})
    check("result", result("u", "x") == {
        "type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "u", "content": "x"}]}})
    check("result is_error", result("u", "x", True)["message"]["content"][0]["is_error"] is True)
    check("result_blocks", result_blocks("u", "x") == {"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "u", "content": [{"type": "text", "text": "x"}]}]}})
    check("result_blocks is_error", result_blocks("u", "x", True)["message"]["content"][0]["is_error"] is True)
    check("tool_result key order", list(tool_result("t")["message"]["content"][0]) == ["type", "tool_use_id", "content"])

    for line in failures:
        print(f"FAIL {line}")
    if failures:
        print(f"signal_test_kit selftest: {len(failures)} failure(s)", file=sys.stderr)
        return 1
    print("signal_test_kit selftest: OK")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        raise SystemExit(selftest())
    print(__doc__)
    raise SystemExit(2)
