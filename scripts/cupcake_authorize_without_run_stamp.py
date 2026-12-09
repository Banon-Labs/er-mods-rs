#!/usr/bin/env python3
"""The `last_assistant_authorize_without_run_stamp` signal, run by scripts/cupcake_stop_signal.py.

    .cupcake/signals/last_assistant_authorize_without_run_stamp.sh

That file's header says why the signal exists and what it prints. `stop_signal` finds each
`authorize <sha>` in the closing prose run, resolves the sha in the event's checkout and in the
worktrees of it and of this repository, and prints `AUTHNORUNSTAMP:<sha>\\t<checkout>\\t<note>` for
the first one `scripts/check-runtime-evidence.sh` (or CUPCAKE_AUTHORIZE_EVIDENCE_CHECK) answers with
exit 1. Tested through the signal by scripts/test-authorize-run-stamp-signal.py.
"""
from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
import sys

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)
from cupcake_worktree_branches import worktree_entries  # noqa: E402 -- the one porcelain parser

# `authorize`, then spaces or the punctuation a code span or emphasis puts between the word and
# the sha, then 7..40 hex digits ending on a word boundary.
AUTH_RE = re.compile(r"\bauthorize[\s`'\"*:]+([0-9a-fA-F]{7,40})(?![0-9A-Za-z])", re.IGNORECASE)

# The Stop hook may run inside a git hook's environment (a pre-push test run, for one), where
# GIT_DIR wins over `-C`. These are dropped so every `git -C` below reads the directory it names.
GIT_PINNING_VARS = ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY",
                    "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_COMMON_DIR", "GIT_PREFIX",
                    "GIT_NAMESPACE", "GIT_CEILING_DIRECTORIES")

# Kept under the rulebook timeout for this signal, so a slow answer is dropped here (an allow)
# rather than by cupcake.
EVIDENCE_TIMEOUT_SECONDS = 25


def stop_signal(hook) -> None:
    repo_root = os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", ".")
    event = {}
    try:
        parsed = json.loads(os.environ.get("CUPCAKE_SIGNAL_EVENT") or "{}")
        if isinstance(parsed, dict):
            event = parsed
    except ValueError:
        pass

    turn = hook.turn
    if turn is None or not turn.text_runs:
        return
    closing = turn.text_runs[-1]

    # Cheap gate first: no token, no git, no evidence run.
    if "authorize" not in closing.lower():
        return

    shas = []
    for m in AUTH_RE.finditer(closing):
        sha = m.group(1).lower()
        if sha not in shas:
            shas.append(sha)
    if not shas:
        return

    env = dict(os.environ)
    for name in GIT_PINNING_VARS:
        env.pop(name, None)

    def git(directory, *args):
        try:
            proc = subprocess.run(["git", "-C", directory, *args], capture_output=True, text=True,
                                  timeout=3, env=env)
        except (OSError, subprocess.SubprocessError):
            return None
        return proc.stdout.strip() if proc.returncode == 0 else None

    def worktrees(directory):
        listing = git(directory, "worktree", "list", "--porcelain")
        if not listing:
            return []
        return [path for path, _ref in worktree_entries(listing)]

    def checkouts():
        seen = []

        def add(directory):
            if directory and os.path.isdir(directory) and directory not in seen:
                seen.append(directory)

        cwd = event.get("cwd") if isinstance(event.get("cwd"), str) else ""
        if cwd and os.path.isdir(cwd):
            add(git(cwd, "rev-parse", "--show-toplevel"))
        for root in (cwd, repo_root):
            if root and os.path.isdir(root):
                for directory in worktrees(root):
                    add(directory)
        return seen

    def resolve(sha, dirs):
        for directory in dirs:
            full = git(directory, "rev-parse", "--verify", "--quiet", sha + "^{commit}")
            if full:
                return directory, full
        return None, None

    override = os.environ.get("CUPCAKE_AUTHORIZE_EVIDENCE_CHECK", "").strip()

    dirs = None
    for sha in shas[:4]:
        if dirs is None:
            dirs = checkouts()
        checkout, full = resolve(sha, dirs)
        if not full:
            continue
        if override:
            argv = shlex.split(override) + [full]
        else:
            script = os.path.join(checkout, "scripts", "check-runtime-evidence.sh")
            if not os.path.isfile(script):
                script = os.path.join(repo_root, "scripts", "check-runtime-evidence.sh")
            argv = ["bash", script, full]
        # Its own process group, so a timeout ends the python and git children the script spawned
        # rather than only the bash that started them.
        try:
            proc = subprocess.Popen(argv, cwd=checkout, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                    stdin=subprocess.DEVNULL, text=True, env=env, start_new_session=True)
        except OSError:
            continue
        try:
            _out, err = proc.communicate(timeout=EVIDENCE_TIMEOUT_SECONDS)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, 9)
            except OSError:
                pass
            proc.communicate()
            continue
        if proc.returncode != 1:
            continue
        note = ""
        for line in (err or "").splitlines():
            stripped = line.strip()
            if stripped.startswith("evidence "):
                note = stripped[len("evidence "):].strip()
                break
        fields = [full[:12], checkout, note or "no DLL log names this commit"]
        sys.stdout.write("AUTHNORUNSTAMP:" + "\t".join(f.replace("\t", " ").replace("\n", " ") for f in fields))
        break
