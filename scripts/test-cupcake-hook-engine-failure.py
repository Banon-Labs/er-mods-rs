#!/usr/bin/env python3
"""The cupcake hook when a policy file does not compile: the reply carries the unlock command.

    python3 scripts/test-cupcake-hook-engine-failure.py            # scripts/cupcake-hook.sh (check.sh)
    python3 scripts/test-cupcake-hook-engine-failure.py --global   # ~/.claude/hooks/cupcake-hook.sh

Builds a throwaway git checkout holding a copy of this repo's `.cupcake`, breaks one tracked
policy and adds one untracked broken policy, and feeds the hook real events. The live `.cupcake`
is never touched. Asserts:

  * PreToolUse is refused and the reason carries the exact unlock command;
  * Stop is blocked when the closing message wraps the command in prose -- with and without
    `stop_hook_active`, since the agent can always satisfy this block;
  * Stop is allowed when the closing message is the bare command, a single code span or a lone
    fenced block, read from the transcript or from `last_assistant_message`;
  * running the unlock command restores a compiling engine (PreToolUse is no longer refused);
  * an engine failure that is not a policy file keeps the old reply (no unlock command, and the
    Stop re-entry is let through).

Without `--global` the repo hook is copied into the checkout with its helpers and run there, with
an empty global tree; HOOK_UNDER_TEST overrides the hook file copied in, so a candidate can be
tested before it replaces the live one.

With `--global` the installed wrapper, which runs on every tool call of every session against
whatever project `.cupcake` the session has and the global tree at
${XDG_CONFIG_HOME:-$HOME/.config}/cupcake, runs in place against the checkout as "some other
project" and a git copy of the real global config as XDG_CONFIG_HOME, so neither live tree is
touched. It also asserts, with the project tree found through CLAUDE_PROJECT_DIR and again through
the cwd lookup, that a broken global policy is named by its own `git -C <global root> checkout HEAD -- <file>`,
and that the wrapper's lib/ copies of the helper, the transcript reader and the
non-verdict library are byte-identical to this repo's, so the two wrappers cannot drift apart
silently. GLOBAL_HOOK_UNDER_TEST overrides the wrapper path, so a candidate can be tested before it
is installed.
"""
from __future__ import annotations

import argparse
import filecmp
import json
import os
import shutil
import sys
import tempfile

# Every child here is local work (git on a temp repo, the hook shim, its unlock command). Its
# bound is windows of scripts/starved_or_hung.py, not one wall-clock cut: a child starved under
# the suite's SCHED_IDLE gets more windows, and a hung or spinning one raises NoAnswer.
import starved_or_hung  # sits beside this script in scripts/

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPO_HOOK = os.environ.get("HOOK_UNDER_TEST") or os.path.join(REPO, "scripts", "cupcake-hook.sh")
GLOBAL_HOOK = os.environ.get("GLOBAL_HOOK_UNDER_TEST") or os.path.expanduser("~/.claude/hooks/cupcake-hook.sh")
GLOBAL_SRC = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "cupcake")
# The helpers the hook runs, which the repo fixture copies in and the global wrapper vendors in lib/.
HELPERS = (
    ("cupcake_engine_unlock.py", "scripts/cupcake_engine_unlock.py"),
    ("cupcake_turn_scan.py", "scripts/cupcake_turn_scan.py"),
    ("cupcake-non-verdict.sh", "scripts/lib/cupcake-non-verdict.sh"),
)
FAILURES: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else "  -- " + detail[:600]))
    if not ok:
        FAILURES.append(name)


def git(root: str, *args: str) -> None:
    starved_or_hung.run(
        ["git", "-C", root, "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *args],
        check=True,
    )


def project_checkout(root: str) -> None:
    """A git checkout at `root` whose one commit is a copy of this repo's `.cupcake`."""
    shutil.copytree(os.path.join(REPO, ".cupcake"), os.path.join(root, ".cupcake"), ignore=shutil.ignore_patterns("state"))
    git(root, "init", "-q")
    git(root, "add", ".cupcake")
    git(root, "commit", "-q", "--no-verify", "-m", "fixture")


class RepoHook:
    """scripts/cupcake-hook.sh copied into the checkout with its helpers, an empty global tree."""

    modes = ("repo",)

    def __init__(self, base: str):
        self.root = os.path.realpath(os.path.join(base, "repo"))
        os.makedirs(os.path.join(self.root, "scripts", "lib"))
        project_checkout(self.root)
        shutil.copy(REPO_HOOK, os.path.join(self.root, "scripts", "cupcake-hook.sh"))
        for _, rel in HELPERS:
            shutil.copy(os.path.join(REPO, rel), os.path.join(self.root, rel))
        self.glob_root = os.path.join(base, "global")
        os.makedirs(os.path.join(self.glob_root, "policies", "claude"))

    def run(self, event: dict, mode: str = "repo", env_extra: dict | None = None) -> dict:
        env = dict(os.environ, CUPCAKE_GLOBAL_CONFIG=self.glob_root, **(env_extra or {}))
        return run_bash(os.path.join(self.root, "scripts", "cupcake-hook.sh"), event, env, None)


class GlobalHook:
    """The installed wrapper in place, a git copy of the real global tree as XDG_CONFIG_HOME."""

    modes = ("project-dir", "cwd")

    def __init__(self, base: str):
        self.root = os.path.realpath(os.path.join(base, "project"))
        os.makedirs(os.path.join(self.root, "sub"))
        project_checkout(self.root)
        self.config = os.path.realpath(os.path.join(base, "config"))
        self.glob_root = os.path.join(self.config, "cupcake")
        shutil.copytree(GLOBAL_SRC, self.glob_root, ignore=shutil.ignore_patterns(".git", "state", "debug"))
        git(self.glob_root, "init", "-q")
        git(self.glob_root, "add", ".")
        git(self.glob_root, "commit", "-q", "--no-verify", "-m", "fixture")

    def run(self, event: dict, mode: str = "project-dir", env_extra: dict | None = None) -> dict:
        env = dict(os.environ, XDG_CONFIG_HOME=self.config, **(env_extra or {}))
        env.pop("CUPCAKE_GLOBAL_CONFIG", None)
        if mode == "project-dir":
            env["CLAUDE_PROJECT_DIR"] = self.root
            cwd = os.path.dirname(self.root)
        else:
            env.pop("CLAUDE_PROJECT_DIR", None)
            cwd = self.root
        return run_bash(GLOBAL_HOOK, event, env, cwd)


def run_bash(hook: str, event: dict, env: dict, cwd: str | None) -> dict:
    proc = starved_or_hung.run(["bash", hook], input=json.dumps(event), text=True, env=env, cwd=cwd)
    try:
        return json.loads(proc.stdout) if proc.stdout.strip() else {}
    except ValueError:
        return {"_raw": proc.stdout, "_rc": proc.returncode}


def transcript(base: str, name: str, closing: str) -> str:
    path = os.path.join(base, name + ".jsonl")
    events = [
        {"type": "user", "message": {"content": "go"}},
        {"type": "assistant", "message": {"content": [{"type": "text", "text": "Reverting."}, {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "true"}}]}},
        {"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "refused"}]}},
        {"type": "assistant", "message": {"content": [{"type": "text", "text": closing}]}},
    ]
    with open(path, "w", encoding="utf-8") as fh:
        fh.write("\n".join(json.dumps(e) for e in events) + "\n")
    return path


def stop_event(base: str, name: str, closing: str, active: bool = False) -> dict:
    return {
        "hook_event_name": "Stop",
        "session_id": "s",
        "cwd": base,
        "permission_mode": "default",
        "stop_hook_active": active,
        "transcript_path": transcript(base, name, closing),
    }


def pre_tool(base: str) -> dict:
    return {
        "hook_event_name": "PreToolUse",
        "session_id": "s",
        "cwd": base,
        "permission_mode": "default",
        "transcript_path": "/dev/null",
        "tool_name": "Bash",
        "tool_input": {"command": "ls"},
    }


def blocked(reply: dict) -> bool:
    return reply.get("decision") == "block"


def reason_of(reply: dict) -> str:
    return reply.get("hookSpecificOutput", {}).get("permissionDecisionReason", "")


def engine_runs(reply: dict) -> bool:
    return "could not evaluate" not in json.dumps(reply)


def unlock_cases(base: str, hook, mode: str, unlock: str) -> None:
    tag = "" if mode == "repo" else "[" + mode + "] "
    reply = hook.run(pre_tool(base), mode)
    check(tag + "PreToolUse refused", reply.get("hookSpecificOutput", {}).get("permissionDecision") == "deny", json.dumps(reply))
    reason = reason_of(reply)
    check(
        tag + "PreToolUse reason carries the exact unlock command",
        unlock in reason,
        "want " + unlock + " got " + reason.partition("unlock command is: ")[2],
    )
    check(tag + "PreToolUse reason says the closing message is only the command", "nothing else" in reason, reason)
    wrapped = "The engine is broken. Run this to unlock it:\n\n" + unlock + "\n\nThen I can continue."
    check(tag + "Stop blocked: prose around the command", blocked(hook.run(stop_event(base, "p", wrapped), mode)))
    check(tag + "Stop blocked: prose, stop_hook_active", blocked(hook.run(stop_event(base, "pa", wrapped, True), mode)))
    check(tag + "Stop blocked: command plus one trailing word", blocked(hook.run(stop_event(base, "w", unlock + " please"), mode)))
    for label, closing in (
        ("bare", unlock),
        ("bare with surrounding whitespace", "\n  " + unlock + "\n"),
        ("code span", "`" + unlock + "`"),
        ("fenced block", "```bash\n" + unlock + "\n```"),
    ):
        reply = hook.run(stop_event(base, "ok", closing), mode)
        check(tag + "Stop allowed: " + label, not blocked(reply) and "_raw" not in reply, json.dumps(reply))
    event = stop_event(base, "field", "stale prose")
    event["last_assistant_message"] = unlock
    check(tag + "Stop allowed: last_assistant_message field", not blocked(hook.run(event, mode)))


def global_policy_cases(base: str, hook: GlobalHook) -> None:
    """A broken policy in the global tree, with the project tree clean."""
    glob_claude = os.path.join(hook.glob_root, "policies", "claude")
    target = next(
        (os.path.join(glob_claude, f) for f in sorted(os.listdir(glob_claude)) if f.endswith(".rego")),
        None,
    )
    if target is None:
        print("SKIP global tree has no top-level claude policy to break")
        return
    with open(target, "a", encoding="utf-8") as fh:
        fh.write("\nbroken := {\n")
    g_unlock = f"git -C {hook.glob_root} checkout HEAD -- {target}"
    reason = reason_of(hook.run(pre_tool(base)))
    check("global policy: reason carries its unlock command", g_unlock in reason, "want " + g_unlock + " got " + reason)
    check(
        "global policy: Stop allowed on the bare command",
        not blocked(hook.run(stop_event(base, "g", g_unlock))),
    )
    starved_or_hung.run(["bash", "-c", g_unlock], window=10)
    reply = hook.run(pre_tool(base))
    check("global policy: after unlock engine runs", engine_runs(reply), json.dumps(reply))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--global", dest="global_hook", action="store_true",
                    help="test the installed ~/.claude/hooks/cupcake-hook.sh against the global tree")
    args = ap.parse_args()

    # Cap the cores and Go threads the hook runs below take (scripts/check-cupcake-courtesy.py).
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import cpu_courtesy

    cpu_courtesy.apply("test-global-cupcake-hook-engine-failure" if args.global_hook else "test-cupcake-hook-engine-failure")
    if args.global_hook:
        if not os.path.isfile(GLOBAL_HOOK):
            print("FAIL no wrapper at " + GLOBAL_HOOK)
            return 1
        lib = os.path.join(os.path.dirname(GLOBAL_HOOK), "lib")
        for name, repo_rel in HELPERS:
            copy = os.path.join(lib, name)
            check(
                "lib/" + name + " is a verbatim copy of " + repo_rel,
                os.path.isfile(copy) and filecmp.cmp(copy, os.path.join(REPO, repo_rel), shallow=False),
                copy,
            )
    if shutil.which("cupcake") is None or shutil.which("git") is None:
        print("SKIP cupcake or git not on PATH")
        return 1 if FAILURES else 0
    if args.global_hook and not os.path.isdir(os.path.join(GLOBAL_SRC, "policies", "claude")):
        print("SKIP no global cupcake config at " + GLOBAL_SRC)
        return 1 if FAILURES else 0
    base = tempfile.mkdtemp(prefix="global-cupcake-hook-engine-failure-" if args.global_hook else "cupcake-hook-engine-failure-")
    try:
        hook = GlobalHook(base) if args.global_hook else RepoHook(base)
        if args.global_hook:
            reply = hook.run(pre_tool(base))
            check("clean trees: engine runs", engine_runs(reply), json.dumps(reply))

        root = hook.root
        tracked = os.path.join(root, ".cupcake", "policies", "claude", "no_whole_check_sh.rego")
        untracked = os.path.join(root, ".cupcake", "policies", "claude", "zz_untracked_broken.rego")
        with open(tracked, "a", encoding="utf-8") as fh:
            fh.write("\nbroken := {\n")
        with open(untracked, "w", encoding="utf-8") as fh:
            fh.write("package cupcake.policies.zz_untracked_broken\n\nbad := {\n")
        unlock = f"git -C {root} checkout HEAD -- {tracked} && rm -f {untracked}"
        for mode in hook.modes:
            unlock_cases(base, hook, mode, unlock)

        # Not a policy file: the old reply, which lets the Stop re-entry through.
        fake = os.path.join(base, "fake-cupcake")
        with open(fake, "w", encoding="utf-8") as fh:
            fh.write("#!/bin/sh\ncat >/dev/null\necho 'ERROR Fatal: No space left on device' >&2\nexit 1\n")
        os.chmod(fake, 0o755)
        env = {"CUPCAKE_BIN": fake}
        reason = reason_of(hook.run(pre_tool(base), hook.modes[0], env))
        check("non-policy failure: refused without an unlock command", "No space left" in reason and "unlock" not in reason, reason)
        wrapped = "The engine is broken. Run this to unlock it:\n\n" + unlock + "\n\nThen I can continue."
        check(
            "non-policy failure: Stop re-entry let through",
            not blocked(hook.run(stop_event(base, "np", wrapped, active=True), hook.modes[0], env)),
        )

        # The command really unlocks: run it, and the engine compiles again.
        proc = starved_or_hung.run(["bash", "-c", unlock], text=True, window=10)
        check("unlock command exits 0", proc.returncode == 0, proc.stderr)
        reply = hook.run(pre_tool(base))
        check("after unlock: engine runs (no engine-failure notice)", engine_runs(reply), json.dumps(reply))

        if args.global_hook:
            global_policy_cases(base, hook)
    finally:
        shutil.rmtree(base, ignore_errors=True)
    print(f"{len(FAILURES)} failure(s)")
    return 1 if FAILURES else 0


if __name__ == "__main__":
    sys.exit(main())
