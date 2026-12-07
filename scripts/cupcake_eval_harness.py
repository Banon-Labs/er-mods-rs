#!/usr/bin/env python3
"""The `cupcake eval` command line and the PreToolUse Bash event the policy tests feed it.

Six scripts built the same `cupcake eval --harness claude --strict --log-level error` argv by hand,
three of them also the same PreToolUse Bash event: scripts/cupcake-check-command.py (the one-shot
CLI), scripts/test-cupcake-delivered-shape.py, scripts/test-cupcake-policies.py, and the
end-to-end halves of scripts/test-commit-authorization-signal.py,
scripts/test-push-authorization-signal.py and scripts/test-tool-miss-report-signal.py. They differ
only in the options they pass, which these helpers take as parameters, in the same order on the
command line as every copy had them:

    cupcake eval [--opa-path P] --harness claude [--strict] --log-level L [--policy-dir D] [extra...]

`run_engine` pipes an event to that command and returns the CompletedProcess, exit code unchecked:
an exit code of 0 is an allow, anything else is the deny the caller asserts on. `runner` lets a
caller keep its own retry wrapper around subprocess.run (test-cupcake-delivered-shape.py retries
once under load).

`--selftest` checks the argv and event shapes, that `run_engine` hands its runner exactly what the
copies passed, and, where `cupcake` is on `PATH`, that the real engine answers an event built here
with a verdict.
"""
from __future__ import annotations

import json
import shutil
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
# The Bash tool's own timeout in the events these tests send, as Claude Code sends it.
BASH_TIMEOUT_MS = 30000
# scripts/check-no-timeouts.py holds subprocess timeouts at or under 30 s.
ENGINE_TIMEOUT_SECONDS = 25


def engine_argv(*, log_level: str = "error", strict: bool = True, policy_dir: str | Path | None = None,
                opa_path: str | Path | None = None, extra: tuple[str, ...] | list[str] = ()) -> list[str]:
    """The `cupcake eval` argv, options in the order every caller had them."""
    argv = ["cupcake", "eval"]
    if opa_path is not None:
        argv += ["--opa-path", str(opa_path)]
    argv += ["--harness", "claude"]
    if strict:
        argv.append("--strict")
    argv += ["--log-level", log_level]
    if policy_dir is not None:
        argv += ["--policy-dir", str(policy_dir)]
    return argv + [str(a) for a in extra]


def bash_event(command: str, *, session: str, branch: str, cwd: str | Path = REPO_ROOT,
               tool_name: str = "Bash", tool_input: dict | None = None, **extra) -> dict:
    """A PreToolUse event for `tool_name` running `command`, with a current_branch signal.

    The transcript path is `/tmp/<session>.jsonl`, which none of these events has on disk.
    `tool_input` replaces the default `{"command": command, "timeout": 30000}`; `extra` keys are
    set on the event last, overriding any of the above."""
    event = {
        "session_id": session,
        "transcript_path": f"/tmp/{session}.jsonl",
        "cwd": str(cwd),
        "hook_event_name": "PreToolUse",
        "tool_name": tool_name,
        "tool_input": tool_input if tool_input is not None else {"command": command, "timeout": BASH_TIMEOUT_MS},
        "signals": {"current_branch": branch + "\n"},
    }
    event.update(extra)
    return event


def run_engine(event: dict, *, cwd: str | Path = REPO_ROOT, env: dict | None = None,
               timeout: float | None = ENGINE_TIMEOUT_SECONDS, runner=subprocess.run,
               **argv_options) -> subprocess.CompletedProcess:
    """`cupcake eval` (see `engine_argv` for `argv_options`) on `event`, output captured as text.

    `timeout=None` passes no timeout, for a `runner` that applies its own."""
    kwargs: dict = {"cwd": cwd, "input": json.dumps(event), "text": True, "capture_output": True,
                    "check": False, "env": env}
    if timeout is not None:
        kwargs["timeout"] = timeout
    return runner(engine_argv(**argv_options), **kwargs)


def selftest() -> int:
    failures: list[str] = []

    def check(name: str, cond: object, detail: object = "") -> None:
        print(("ok   " if cond else "FAIL ") + name + ("" if cond else f": {detail}"))
        if not cond:
            failures.append(name)

    base = ["cupcake", "eval", "--harness", "claude"]
    check("default argv", engine_argv() == base + ["--strict", "--log-level", "error"], engine_argv())
    check("--opa-path goes right after eval",
          engine_argv(opa_path="/x/shim") == ["cupcake", "eval", "--opa-path", "/x/shim", "--harness", "claude",
                                              "--strict", "--log-level", "error"])
    check("not strict, info, a policy dir",
          engine_argv(strict=False, log_level="info", policy_dir=Path("/p"))
          == base + ["--log-level", "info", "--policy-dir", "/p"])
    check("extra args go last",
          engine_argv(extra=("--debug-files", "--debug-dir", Path("/d")))
          == base + ["--strict", "--log-level", "error", "--debug-files", "--debug-dir", "/d"])

    ev = bash_event("echo hi", session="s1", branch="feature/x")
    check("bash_event shape", ev == {
        "session_id": "s1", "transcript_path": "/tmp/s1.jsonl", "cwd": str(REPO_ROOT),
        "hook_event_name": "PreToolUse", "tool_name": "Bash",
        "tool_input": {"command": "echo hi", "timeout": 30000},
        "signals": {"current_branch": "feature/x\n"}}, ev)
    check("bash_event key order", list(ev) == ["session_id", "transcript_path", "cwd", "hook_event_name",
                                                "tool_name", "tool_input", "signals"])
    ev = bash_event("x", session="s", branch="b", cwd="/c", tool_name="Write", tool_input={"file_path": "f"},
                    signals={}, tool_use_id="t")
    check("bash_event overrides", ev["cwd"] == "/c" and ev["tool_name"] == "Write"
          and ev["tool_input"] == {"file_path": "f"} and ev["signals"] == {} and ev["tool_use_id"] == "t", ev)

    seen: dict = {}

    def fake(argv, **kwargs):
        seen.update(argv=argv, **kwargs)
        return subprocess.CompletedProcess(argv, 0, "out", "")

    run_engine({"a": 1}, cwd="/w", env={"E": "1"}, runner=fake, policy_dir="/p")
    check("run_engine passes argv, stdin, cwd, env and the 25 s timeout",
          seen == {"argv": base + ["--strict", "--log-level", "error", "--policy-dir", "/p"], "cwd": "/w",
                   "input": '{"a": 1}', "text": True, "capture_output": True, "check": False,
                   "env": {"E": "1"}, "timeout": 25}, seen)
    seen.clear()
    run_engine({}, runner=fake, timeout=None)
    check("run_engine with timeout=None passes none", "timeout" not in seen and seen["cwd"] == REPO_ROOT, seen)

    if shutil.which("cupcake") is None:
        print("SKIP the real engine: cupcake is not on PATH")
    else:
        proc = run_engine(bash_event("echo hi", session="cupcake-eval-harness-selftest", branch="feature/selftest"))
        try:
            body = json.loads(proc.stdout or "null")
        except json.JSONDecodeError:
            body = None
        check("the real engine allows `echo hi` and answers with a JSON verdict",
              proc.returncode == 0 and isinstance(body, dict), f"rc={proc.returncode} {proc.stdout[:200]!r} "
                                                               f"{proc.stderr[-300:]!r}")
        # The other direction, so an engine that allows everything (or a harness that never reaches
        # the policies) cannot pass: the block-main-push guard refuses this on any branch.
        proc = run_engine(bash_event("git push origin HEAD:main", session="cupcake-eval-harness-selftest",
                                     branch="feature/selftest"))
        out = proc.stdout + proc.stderr
        check("the real engine denies a push to main",
              proc.returncode != 0 and "deny" in out, f"rc={proc.returncode} {out[-300:]!r}")

    if failures:
        print(f"cupcake_eval_harness selftest: {len(failures)} failure(s)", file=sys.stderr)
        return 1
    print("cupcake_eval_harness selftest: OK")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        # The selftest runs the real engine. Callers that import this module apply their own.
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import cpu_courtesy

        cpu_courtesy.apply("cupcake_eval_harness")
        raise SystemExit(selftest())
    print(__doc__)
    raise SystemExit(2)
