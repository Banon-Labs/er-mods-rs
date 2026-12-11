#!/usr/bin/env python3
"""Reader for the `tracker_ref_scope` cupcake signal: would the tracker-ref gate ever read this file?

`.cupcake/policies/claude/edit_no_tracker_refs_guard.rego` refuses a Write or Edit that adds a beads
id, pull request number or branch name to a comment, because `scripts/check-no-tracker-refs.py`
holds every file `git ls-files` lists at zero. A file that gate never reads is outside what the
guard enforces. Measured 2026-11-26: the guard refused a Write of a commit message to
`<scratchpad>/commit-632-claims.txt`, prose citing two pull requests, which sits in no checkout and
which the gate can never scan; commit messages and PR bodies cite pull requests by right.

For a Write, Edit or MultiEdit this prints one line:

    `SCANNED`    <repo-relative path>   in a checkout of this repository (the main one or any of
                                        its worktrees), and tracked or not ignored, so the gate
                                        reads it once it is committed
    `UNSCANNED`  <why>                  outside every checkout of this repository, or ignored there

and nothing when the event names no file, or when git cannot answer. The policy judges only on
`SCANNED`, so an empty answer is an allow: a miss here costs a red gate at check.sh time, a false
positive costs an edit nobody can make.

"This repository" is the one whose `.cupcake` runs this reader: a file counts when its checkout
shares that repository's git common directory. `git check-ignore` reports a tracked file as not
ignored even when a pattern matches it, which is the gate's view: it scans what is tracked.

`--selftest` builds a throwaway repository with a worktree and checks each answer.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

# The hook's bound: a git that has not answered by then is an allow (`signal` fails open).
GIT_TIMEOUT_SECONDS = 2
# The selftest's bound. It judges the answers, not their speed, and it runs in the policy stage
# under SCHED_IDLE (scripts/lib/cpu-courtesy.sh), where a `git rev-parse` at load 60 took more
# than 2 s and failed the stage (pre-push of a7f5eba1). Under the 30 s cap of
# scripts/check-no-timeouts.py.
SELFTEST_GIT_TIMEOUT_SECONDS = 25
in_selftest = False


def git(cwd: Path, *args: str) -> subprocess.CompletedProcess[str]:
    argv = ["git", "-C", str(cwd), *args]
    if in_selftest:
        return subprocess.run(argv, capture_output=True, text=True, timeout=SELFTEST_GIT_TIMEOUT_SECONDS)
    return subprocess.run(argv, capture_output=True, text=True, timeout=GIT_TIMEOUT_SECONDS)


def common_dir(cwd: Path) -> tuple[Path, Path] | None:
    """(git common directory, top of the checkout) for the checkout holding `cwd`, or None."""
    out = git(cwd, "rev-parse", "--path-format=absolute", "--git-common-dir", "--show-toplevel")
    lines = out.stdout.splitlines()
    if out.returncode != 0 or len(lines) != 2:
        return None
    return Path(lines[0]).resolve(), Path(lines[1]).resolve()


def nearest_existing_dir(path: Path) -> Path:
    for candidate in [path.parent, *path.parent.parents]:
        if candidate.is_dir():
            return candidate
    return Path("/")


def classify(file_path: str, cwd: str, repo_root: Path) -> str:
    if not file_path:
        return ""
    path = Path(file_path)
    if not path.is_absolute():
        path = Path(cwd or repo_root) / path
    path = Path(os.path.abspath(path))
    own = common_dir(repo_root)
    if own is None:
        return ""
    target = common_dir(nearest_existing_dir(path))
    if target is None or target[0] != own[0]:
        return "UNSCANNED\toutside every checkout of this repository"
    top = target[1]
    try:
        rel = path.resolve().relative_to(top) if path.exists() else path.relative_to(top)
    except ValueError:
        rel = Path(os.path.relpath(path, top))
    if str(rel).startswith(".."):
        return "UNSCANNED\toutside every checkout of this repository"
    if rel.parts and rel.parts[0] == ".git":
        return "UNSCANNED\tinside the git directory"
    ignored = git(top, "check-ignore", "-q", "--", str(rel))
    if ignored.returncode == 0:
        return f"UNSCANNED\tignored in {top}"
    if ignored.returncode == 1:
        return f"SCANNED\t{rel}"
    return ""


def signal() -> int:
    try:
        event = json.loads(sys.stdin.read() or "{}")
    except json.JSONDecodeError:
        return 0
    tool_input = event.get("tool_input") or {}
    if not isinstance(tool_input, dict):
        return 0
    file_path = str(tool_input.get("file_path") or tool_input.get("path") or "")
    repo_root = Path(__file__).resolve().parent.parent
    try:
        answer = classify(file_path, str(event.get("cwd") or ""), repo_root)
    except (OSError, subprocess.SubprocessError):
        return 0
    if answer:
        print(answer)
    return 0


def selftest() -> int:
    global in_selftest
    in_selftest = True
    failures: list[str] = []

    def check(name: str, got: str, want_prefix: str) -> None:
        if not got.startswith(want_prefix):
            failures.append(f"{name}: got {got!r}, want {want_prefix!r}...")

    with tempfile.TemporaryDirectory(prefix="tracker-ref-scope-") as raw:
        base = Path(raw).resolve()
        repo, other, wt = base / "repo", base / "other", base / "wt"
        for r in (repo, other):
            r.mkdir()
            subprocess.run(["git", "init", "-q", str(r)], check=True, timeout=SELFTEST_GIT_TIMEOUT_SECONDS)
        (repo / ".gitignore").write_text("target/\n", encoding="utf-8")
        (repo / "scripts").mkdir()
        (repo / "scripts" / "a.py").write_text("x = 1\n", encoding="utf-8")
        (repo / "target").mkdir()
        (repo / "target" / "forced.py").write_text("x = 1\n", encoding="utf-8")
        ident = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]
        for args in (["add", ".gitignore", "scripts/a.py"], ["add", "-f", "target/forced.py"],
                     [*ident, "commit", "-qm", "init", "--no-verify"], ["worktree", "add", "-q", str(wt)]):
            subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True,
                           timeout=SELFTEST_GIT_TIMEOUT_SECONDS)

        check("a tracked file", classify(str(repo / "scripts" / "a.py"), "", repo), "SCANNED\tscripts/a.py")
        check("a new file in a tracked dir", classify(str(repo / "scripts" / "new.py"), "", repo), "SCANNED")
        check("a new file in a new dir", classify(str(repo / "crates" / "x" / "src" / "lib.rs"), "", repo),
              "SCANNED")
        check("a relative path against cwd", classify("scripts/new.py", str(repo), repo), "SCANNED")
        check("a file in a worktree of the repo", classify(str(wt / "scripts" / "a.py"), "", repo), "SCANNED")
        check("an ignored file", classify(str(repo / "target" / "x.py"), "", repo), "UNSCANNED\tignored")
        check("a tracked file under an ignored dir", classify(str(repo / "target" / "forced.py"), "", repo),
              "SCANNED")
        check("a file in another repository", classify(str(other / "a.py"), "", repo), "UNSCANNED\toutside")
        check("a scratchpad file", classify(str(base / "scratchpad" / "commit-632-claims.txt"), "", repo),
              "UNSCANNED\toutside")
        check("the git directory", classify(str(repo / ".git" / "COMMIT_EDITMSG"), "", repo), "UNSCANNED")
        check("no file", classify("", "", repo), "")

    for f in failures:
        print(f"selftest FAILURE {f}", file=sys.stderr)
    print(f"cupcake_tracker_ref_scope selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    sys.exit(signal())
