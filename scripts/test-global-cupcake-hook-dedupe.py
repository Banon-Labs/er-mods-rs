#!/usr/bin/env python3
"""~/.claude/hooks/cupcake-hook.sh steps aside only when the project shim already judges the event.

In this repo the global wrapper and scripts/cupcake-hook.sh both ran on every UserPromptSubmit,
PreToolUse, PostToolUse and SessionStart, and both evaluated the project tree and the global tree:
two `opa build`s of each and two runs of every signal per event (measured 2026-12-02 on a
UserPromptSubmit replayed from session 9853a628: 8.5 s for the wrapper, 5.1 to 8.1 s for the shim).
The wrapper now exits without a verdict when the project shim covers the event. A skip that is wrong
turns a guard off, so this checks each condition that keeps the evaluation, against throwaway
project trees and a stub engine (CUPCAKE_BIN) that records whether it was called:

  * the shim wired on the same event with no matcher, "" or "*" -> skipped, no output;
  * a tool event whose project matcher fullmatches the tool -> skipped;
  * a project matcher that does not cover the tool (Edit|Write for Bash, Edit for NotebookEdit) ->
    evaluated;
  * no project hook on the event, or only a non-cupcake one -> evaluated;
  * the project wires the global wrapper itself, or the --global-stop entry -> evaluated;
  * a shim that does not pass --global-config, or a global root with no policies/claude -> evaluated;
  * no CLAUDE_PROJECT_DIR, or CUPCAKE_HOOK_NO_DEDUPE=1 -> evaluated;
  * an unparseable event or settings file -> evaluated.

GLOBAL_HOOK_UNDER_TEST overrides the wrapper path, so a candidate can be tested before it is installed.
"""
from __future__ import annotations

import json
import os
import sys
import tempfile

import starved_or_hung  # sits beside this script in scripts/

HOOK = os.environ.get("GLOBAL_HOOK_UNDER_TEST") or os.path.expanduser("~/.claude/hooks/cupcake-hook.sh")
FAILURES: list[str] = []

SHIM = """#!/usr/bin/env bash
# Stand-in for scripts/cupcake-hook.sh: echoes the event for --normalize-only.
if [ "${1:-}" = "--normalize-only" ]; then cat; exit 0; fi
cupcake_global_root=x
run_cupcake --global-config "$cupcake_global_root"
"""
SHIM_NO_GLOBAL = SHIM.replace('--global-config "$cupcake_global_root"', "")

STUB = """#!/usr/bin/env bash
# Stand-in engine: records the call and answers with an empty verdict.
cat >/dev/null
printf 'called\\n' >> "$STUB_LOG"
printf '{}'
"""

SHIM_CMD = "bash $CLAUDE_PROJECT_DIR/scripts/cupcake-hook.sh"


def check(name: str, ok: bool, detail: str = "") -> None:
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else "  -- " + detail[:600]))
    if not ok:
        FAILURES.append(name)


def write(path: str, text: str, mode: int | None = None) -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(text)
    if mode is not None:
        os.chmod(path, mode)


def project(base: str, name: str, hooks: dict | None, shim: str | None = SHIM, raw_settings: str | None = None) -> str:
    root = os.path.join(base, name)
    os.makedirs(os.path.join(root, ".cupcake"), exist_ok=True)
    if shim is not None:
        write(os.path.join(root, "scripts", "cupcake-hook.sh"), shim)
    if raw_settings is not None:
        write(os.path.join(root, ".claude", "settings.json"), raw_settings)
    elif hooks is not None:
        write(os.path.join(root, ".claude", "settings.json"), json.dumps({"hooks": hooks}))
    return root


def group(cmd: str, matcher: str | None = None) -> dict:
    g: dict = {"hooks": [{"type": "command", "command": cmd}]}
    if matcher is not None:
        g["matcher"] = matcher
    return g


def run(base: str, root: str | None, event: dict | str, config: str, extra: dict | None = None) -> tuple[bool, str, int]:
    """Runs the wrapper; returns (engine was called, stdout, exit code)."""
    log = os.path.join(base, "stub.log")
    if os.path.exists(log):
        os.remove(log)
    env = dict(os.environ, CUPCAKE_BIN=os.path.join(base, "stub-cupcake"), STUB_LOG=log, XDG_CONFIG_HOME=config)
    env.pop("CUPCAKE_GLOBAL_CONFIG", None)
    env.pop("CUPCAKE_HOOK_NO_DEDUPE", None)
    if root is None:
        env.pop("CLAUDE_PROJECT_DIR", None)
    else:
        env["CLAUDE_PROJECT_DIR"] = root
    env.update(extra or {})
    raw = event if isinstance(event, str) else json.dumps(event)
    # Windows of scripts/starved_or_hung.py, not one wall-clock cut: a wrapper starved under the
    # suite's SCHED_IDLE gets more; a hung or spinning one raises NoAnswer.
    proc = starved_or_hung.run(["bash", HOOK], input=raw, text=True, env=env, cwd=base)
    return os.path.exists(log), proc.stdout, proc.returncode


def main() -> int:
    # Cap the cores and Go threads the evaluations below take (scripts/check-cupcake-courtesy.py).
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import cpu_courtesy

    cpu_courtesy.apply("test-global-cupcake-hook-dedupe")
    if not os.path.isfile(HOOK):
        print("FAIL no wrapper at " + HOOK)
        return 1
    with tempfile.TemporaryDirectory(prefix="global-hook-dedupe-") as base:
        write(os.path.join(base, "stub-cupcake"), STUB, 0o755)
        config = os.path.join(base, "config")
        os.makedirs(os.path.join(config, "cupcake", "policies", "claude"))
        bare_config = os.path.join(base, "bare-config")
        os.makedirs(os.path.join(bare_config, "cupcake"))

        prompt = {"hook_event_name": "UserPromptSubmit", "prompt": "hi", "session_id": "s", "permission_mode": "default"}
        bash = {"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "true"}, "session_id": "s"}
        edit = {"hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_input": {}, "session_id": "s"}
        nb = {"hook_event_name": "PreToolUse", "tool_name": "NotebookEdit", "tool_input": {}, "session_id": "s"}
        start = {"hook_event_name": "SessionStart", "source": "startup", "session_id": "s"}

        full = project(base, "full", {
            "UserPromptSubmit": [group(SHIM_CMD)],
            "PreToolUse": [group(SHIM_CMD, "*")],
            "PostToolUse": [group(SHIM_CMD, "Edit|MultiEdit|Write")],
            "SessionStart": [group("bash $CLAUDE_PROJECT_DIR/scripts/beads-prime.sh", ""), group(SHIM_CMD)],
        })
        called, out, rc = run(base, full, prompt, config)
        check("UserPromptSubmit covered by the shim -> skipped", not called and out == "" and rc == 0, f"called={called} out={out!r} rc={rc}")
        called, out, rc = run(base, full, bash, config)
        check("PreToolUse matcher '*' -> skipped", not called and out == "" and rc == 0, f"called={called} out={out!r}")
        called, _, _ = run(base, full, edit, config)
        check("PostToolUse Edit under 'Edit|MultiEdit|Write' -> skipped", not called)
        called, _, _ = run(base, full, start, config)
        check("SessionStart with a non-cupcake group and the shim group -> skipped", not called)
        called, out, _ = run(base, full, prompt, config, {"CUPCAKE_HOOK_NO_DEDUPE": "1"})
        check("CUPCAKE_HOOK_NO_DEDUPE=1 -> evaluated", called and out == "{}", f"called={called} out={out!r}")
        called, _, _ = run(base, None, prompt, config)
        check("no CLAUDE_PROJECT_DIR -> evaluated", called)
        called, _, _ = run(base, full, prompt, bare_config)
        check("global root without policies/claude -> evaluated", called)
        called, _, _ = run(base, full, "not json", config)
        check("unparseable event -> evaluated", called)
        called, _, _ = run(base, full, {"tool_name": "Bash"}, config)
        check("event with no hook_event_name -> evaluated", called)

        narrow = project(base, "narrow", {"PreToolUse": [group(SHIM_CMD, "Edit|Write"), group(SHIM_CMD, "Edit")]})
        called, _, _ = run(base, narrow, bash, config)
        check("PreToolUse Bash under 'Edit|Write' -> evaluated", called)
        called, _, _ = run(base, narrow, nb, config)
        check("NotebookEdit under 'Edit' (a search would match, a fullmatch does not) -> evaluated", called)
        called, _, _ = run(base, narrow, prompt, config)
        check("no project hook on the event -> evaluated", called)

        other = project(base, "other", {"UserPromptSubmit": [group("bash $CLAUDE_PROJECT_DIR/scripts/beads-prime.sh")]})
        called, _, _ = run(base, other, prompt, config)
        check("only a non-cupcake project hook on the event -> evaluated", called)

        self_wired = project(base, "self", {"UserPromptSubmit": [group("bash /home/x/.claude/hooks/cupcake-hook.sh scripts/cupcake-hook.sh")]})
        called, _, _ = run(base, self_wired, prompt, config)
        check("project wires the global wrapper itself -> evaluated", called)

        stop_entry = project(base, "stopentry", {"UserPromptSubmit": [group(SHIM_CMD + " --global-stop")]})
        called, _, _ = run(base, stop_entry, prompt, config)
        check("project hook carries --global-stop -> evaluated", called)

        no_global = project(base, "noglobal", {"UserPromptSubmit": [group(SHIM_CMD)]}, shim=SHIM_NO_GLOBAL)
        called, _, _ = run(base, no_global, prompt, config)
        check("shim without --global-config -> evaluated", called)

        no_shim = project(base, "noshim", {"UserPromptSubmit": [group(SHIM_CMD)]}, shim=None)
        called, _, _ = run(base, no_shim, prompt, config)
        check("settings name a shim the project does not have -> evaluated", called)

        broken = project(base, "broken", None, raw_settings="{not json")
        called, _, _ = run(base, broken, prompt, config)
        check("unparseable project settings -> evaluated", called)

        local_only = project(base, "local", None)
        write(os.path.join(local_only, ".claude", "settings.local.json"), json.dumps({"hooks": {"UserPromptSubmit": [group(SHIM_CMD)]}}))
        called, _, _ = run(base, local_only, prompt, config)
        check("shim wired in settings.local.json -> skipped", not called)

    if FAILURES:
        print(f"{len(FAILURES)} failed")
        return 1
    print("all passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
