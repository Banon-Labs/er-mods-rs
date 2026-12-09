#!/usr/bin/env python3
"""Print the `git worktree list --porcelain` blocks the main-commit/main-push guards resolve against.

Read by `.cupcake/signals/worktree_branches.sh`, consumed by
`.cupcake/policies/claude/git_block_main_commit.rego` and `git_block_main_push.rego`, whose
`worktree_branch(path)` looks a `git -C <path>` target up by its `worktree <path>` line.

Input: the PreToolUse event on stdin. Output: the porcelain of the checkout this runs in (the
session's), followed by the porcelain of the repository behind every `git -C <path>` target the
pending command names, one block per worktree, each worktree path printed once.

Before 2026-12-01 the signal printed only the session checkout's porcelain, so a commit into a
registered non-main worktree of another repository was denied: from an er-mods-rs session on main,
`git -C /home/banon/.cache/claude-work/<session>/cupcake-stuck-progress commit -F ...` targeted a
worktree of `/home/banon/.config/cupcake` on a feature branch, which er-mods-rs's own
`git worktree list` can never name. Asking the target's own git resolves it.

This only ever adds blocks git itself printed, so it cannot make a target pass that git does not
list as a worktree on a branch: a target on main, detached, outside any repository, or one git does
not answer for in time, still resolves to main or to nothing, and the guards deny. A target is
looked up only when it is an absolute path to an existing directory with no shell expansion in it;
the guards compare the literal token, so a relative or `$var` target could never match anyway.

One line is added to what git printed: a `detached` block whose worktree is in the middle of a
rebase gets `rebasing refs/heads/<branch>`, the branch git keeps in that worktree's
`rebase-merge/head-name` or `rebase-apply/head-name`. Porcelain says only `detached` then, so a
commit into a worktree mid-rebase was denied from a session on main (2026-12-03, session 9853a628,
`git -C .../.worktrees/pr-dllmain-steam-deadlock commit -F ...`). Only `git_block_main_commit`
reads the line, and it still denies `rebasing refs/heads/main`; the push guard reads `branch`
lines alone. A rebase of a detached head (head-name `detached HEAD`) adds nothing.

`worktree_records` is the shared parser of the same listing for every other script that reads it
(`worktree_entries` gives its (path, branch ref) pairs): the Stop signals that resolve a branch or
a sha to its checkout, the merged-worktree and dirty-worktree-removal signals, and
`worktree-ledger.py`. `--selftest` pins it, `worktree_entries` and `blocks`.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
import sys
import time
from collections.abc import Iterator
from dataclasses import dataclass

# The rulebook gives the signal 3 s; python's start and the session checkout's own listing come out
# of the same budget, so every target lookup stops by this deadline from start.
DEADLINE_SECONDS = 1.5
PER_CALL_SECONDS = 0.5
MAX_TARGETS = 16
MAX_PAYLOAD_DEPTH = 3

# `git -C <token>`, the only shape the guards' strict extract pattern accepts. The token is a
# double-quoted span (backslash escapes allowed), a single-quoted span, or a bare word.
GIT_C = re.compile(
    r"""(?<![\w./-])git[ \t]+-C[ \t]+("(?:[^"\\\n]|\\.)*"|'[^'\n]*'|[^ \t;&|()<>\n]+)"""
)

# A target's git must not inherit a repository the hook's environment points at.
_GIT_ENV_DROP = ("GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE",
                 "GIT_OBJECT_DIRECTORY", "GIT_NAMESPACE", "GIT_CEILING_DIRECTORIES")


def command_texts(command: str, depth: int = 0) -> Iterator[str]:
    """The command, then every shell word in it that is itself a program (a `bash -c` payload)."""
    yield command
    if depth >= MAX_PAYLOAD_DEPTH:
        return
    try:
        words = shlex.split(command, comments=False, posix=True)
    except ValueError:
        return
    for word in words:
        if word != command and re.search(r"\bgit[ \t]+-C\b", word):
            yield from command_texts(word, depth + 1)


def normalize(token: str) -> str | None:
    if len(token) >= 2 and token[0] == token[-1] == "'":
        path = token[1:-1]
    elif len(token) >= 2 and token[0] == token[-1] == '"':
        path = re.sub(r"\\(.)", r"\1", token[1:-1])
    else:
        path = token
    if not path.startswith("/") or "$" in path or "`" in path:
        return None
    path = path.rstrip("/") or "/"
    return path if os.path.isdir(path) else None


def targets(command: str) -> list[str]:
    found: list[str] = []
    for text in command_texts(command):
        for match in GIT_C.finditer(text):
            path = normalize(match.group(1))
            if path is not None and path not in found:
                found.append(path)
                if len(found) >= MAX_TARGETS:
                    return found
    return found


def porcelain(cwd: str | None, env: dict[str, str] | None) -> str:
    """The checkout's own list (cwd None) may take the whole deadline; another repo's, one call's."""
    argv = ["git", "-c", "core.fsmonitor=false"]
    if cwd is not None:
        argv += ["-C", cwd]
    argv += ["worktree", "list", "--porcelain"]
    try:
        if cwd is None:
            result = subprocess.run(argv, capture_output=True, text=True, timeout=DEADLINE_SECONDS,
                                    check=False, env=env, stdin=subprocess.DEVNULL)
        else:
            result = subprocess.run(argv, capture_output=True, text=True, timeout=PER_CALL_SECONDS,
                                    check=False, env=env, stdin=subprocess.DEVNULL)
    except (OSError, subprocess.SubprocessError):
        return ""
    return result.stdout if result.returncode == 0 else ""


HEAD_NAME = re.compile(r"refs/heads/\S+")


def git_dir(worktree: str) -> str | None:
    """The git directory of `worktree`: `.git` itself, or the `gitdir:` a linked worktree's `.git`
    file names (resolved against the worktree when relative)."""
    dot = os.path.join(worktree, ".git")
    if os.path.isdir(dot):
        return dot
    try:
        with open(dot, encoding="utf-8") as fh:
            first = fh.readline().strip()
    except OSError:
        return None
    if not first.startswith("gitdir: "):
        return None
    return os.path.normpath(os.path.join(worktree, first[len("gitdir: "):]))


def rebasing_branch(worktree: str) -> str | None:
    """`refs/heads/<branch>` while `worktree` is in the middle of rebasing that branch, else None."""
    gd = git_dir(worktree)
    if gd is None:
        return None
    for state in ("rebase-merge", "rebase-apply"):
        try:
            with open(os.path.join(gd, state, "head-name"), encoding="utf-8") as fh:
                name = fh.read().strip()
        except OSError:
            continue
        return name if HEAD_NAME.fullmatch(name) else None
    return None


def annotate(path: str, block: str) -> str:
    """`block`, with a `rebasing` line when it is a detached worktree mid-rebase."""
    lines = block.split("\n")
    if "detached" not in lines or any(line.startswith("branch ") for line in lines):
        return block
    name = rebasing_branch(path)
    return block if name is None else f"{block}\nrebasing {name}"


@dataclass
class Worktree:
    """One block of `git worktree list --porcelain`. Values are as git wrote them, unstripped."""
    path: str
    head: str | None = None      # the `HEAD <sha>` value
    branch: str | None = None    # the full ref of the block's first `branch` line
    detached: bool = False
    bare: bool = False
    locked: str | None = None    # the lock reason, "" for a bare `locked` line, None when unlocked
    prunable: bool = False


def worktree_records(text: str) -> list[Worktree]:
    """Every `worktree` block of `git worktree list --porcelain`, in git's order.

    The one parser of that listing. `worktree_entries` gives its (path, branch ref) pairs, which
    `last_assistant_authorize_without_run_stamp.sh`, `cupcake_stamped_run.worktrees`,
    `cupcake_commit_ask` and `cupcake_worktree_remove_dirty.resolve` read;
    `cupcake_merged_worktree.worktrees` reads the prunable flag, and `worktree-ledger.py`'s
    `parse_porcelain` the head, lock and bare flag too. Each used to loop the lines itself.
    Git writes at most one `branch` line per block and every block opens with its `worktree` line;
    a line before the first block is ignored, and a second `branch` line keeps the first.
    """
    records: list[Worktree] = []
    for line in text.splitlines():
        if line.startswith("worktree "):
            records.append(Worktree(line[len("worktree "):]))
            continue
        if not records:
            continue
        cur = records[-1]
        if line.startswith("HEAD "):
            cur.head = line[len("HEAD "):]
        elif line.startswith("branch "):
            if cur.branch is None:
                cur.branch = line[len("branch "):]
        elif line == "detached":
            cur.detached = True
        elif line == "bare":
            cur.bare = True
        elif line == "locked" or line.startswith("locked "):
            cur.locked = line[len("locked "):]
        elif line.startswith("prunable"):
            cur.prunable = True
    return records


def worktree_entries(text: str) -> list[tuple[str, str | None]]:
    """(worktree path, branch ref or None) for every `worktree` block of `git worktree list
    --porcelain`, in git's order, from `worktree_records`. A detached or bare worktree has no
    `branch` line, so None."""
    return [(w.path, w.branch) for w in worktree_records(text)]


def selftest() -> int:
    failures: list[str] = []

    def case(label: str, got: object, want: object) -> None:
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    listing = (
        "worktree /r\nHEAD 1111\nbranch refs/heads/main\n\n"
        "worktree /r/.worktrees/a b\nHEAD 2222\ndetached\n\n"
        "worktree /r/.worktrees/c\nHEAD 3333\nbranch refs/heads/feat/c\n"
    )
    case("entries", worktree_entries(listing),
         [("/r", "refs/heads/main"), ("/r/.worktrees/a b", None), ("/r/.worktrees/c", "refs/heads/feat/c")])
    case("empty listing", worktree_entries(""), [])
    case("branch before any worktree is ignored", worktree_entries("branch refs/heads/x\nworktree /p\n"),
         [("/p", None)])
    case("a second branch line keeps the first", worktree_entries("worktree /p\nbranch refs/heads/a\nbranch refs/heads/b\n"),
         [("/p", "refs/heads/a")])
    case("bare repository", worktree_entries("worktree /r.git\nbare\n"), [("/r.git", None)])
    case("records", worktree_records(
        "worktree /r.git\nbare\n\n"
        "worktree /x\nHEAD ab\nbranch refs/heads/f/g\nlocked\n\n"
        "worktree /y\nHEAD cd\ndetached\nlocked by hand\nprunable gitdir file points to non-existent location\n"),
        [Worktree("/r.git", bare=True),
         Worktree("/x", head="ab", branch="refs/heads/f/g", locked=""),
         Worktree("/y", head="cd", detached=True, locked="by hand", prunable=True)])
    case("records: a second branch line keeps the first",
         worktree_records("worktree /p\nbranch refs/heads/a\nbranch refs/heads/b\n")[0].branch, "refs/heads/a")
    case("records: a line before any worktree is ignored", worktree_records("prunable x\nworktree /p\n"),
         [Worktree("/p")])
    case("blocks", [p for p, _ in blocks(listing)], ["/r", "/r/.worktrees/a b", "/r/.worktrees/c"])
    for failure in failures:
        print(f"FAIL {failure}")
    print("selftest: " + ("ok" if not failures else f"{len(failures)} failure(s)"))
    return 1 if failures else 0


def blocks(text: str) -> Iterator[tuple[str, str]]:
    """(worktree path, block text) for every porcelain block."""
    for raw in re.split(r"\n\s*\n", text):
        block = raw.strip("\n")
        first = block.split("\n", 1)[0]
        if first.startswith("worktree "):
            yield first[len("worktree "):], block


def main() -> int:
    start = time.monotonic()
    raw = sys.stdin.read()
    override = os.environ.get("CUPCAKE_WORKTREE_BRANCHES_OVERRIDE", "")
    if override:
        sys.stdout.write(override)
        return 0

    parts = [porcelain(None, None)]
    command = ""
    try:
        event = json.loads(raw)
        tool_input = event.get("tool_input") if isinstance(event, dict) else None
        if isinstance(tool_input, dict) and isinstance(tool_input.get("command"), str):
            command = tool_input["command"]
    except ValueError:
        pass
    env = {k: v for k, v in os.environ.items() if k not in _GIT_ENV_DROP}
    for path in targets(command):
        left = DEADLINE_SECONDS - (time.monotonic() - start)
        if left < PER_CALL_SECONDS:
            break
        parts.append(porcelain(path, env))

    seen: set[str] = set()
    out: list[str] = []
    for part in parts:
        for path, block in blocks(part):
            if path not in seen:
                seen.add(path)
                out.append(annotate(path, block))
    if out:
        sys.stdout.write("\n\n".join(out) + "\n")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    try:
        sys.exit(main())
    except Exception:  # noqa: BLE001 -- a signal that exits non-zero takes both guards' exceptions with it
        sys.exit(0)
