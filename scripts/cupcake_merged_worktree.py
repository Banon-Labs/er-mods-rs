#!/usr/bin/env python3
"""Classifier for the merged_pr_worktree Stop guard: a turn that merges a pull request, or says
one merged, leaves no worktree of that PR's branch behind.

User directive 2026-12-02, verbatim: "90 older worktrees. Damn. We really really really really
really need to get in a better habit of tracking these and deleting them when we are done". The
inventory that day (scripts/worktree-ledger.py) found 275 registered worktrees; dozens held the
branch of a PR merged days or weeks before, because nothing in the merge flow removed them.

What counts as a merge, in the last turn that said something:

- a Bash call whose command runs `gh pr merge <N>` (or a pull URL) and whose result is not an
  error, unless its `--repo`/`-R` names a repository other than er-mods-rs;
- the closing message saying a PR merged: "#<N> merged", "PR <N> is merged", "#<N> (title) has
  been merged", "merged #<N>". Fenced code, backticked and double-quoted spans are blanked first,
  and a number led by another repository's name ("cupcake-config #<N> merged") is left alone.

A PR is excused when the session ran `scripts/after-merge-cleanup.py <N>` at any point: that
script either removed the worktree or printed why it kept it, and the guard asks for nothing more.

What is left is checked against the state now: `gh pr view <N> --json state,headRefName` must say
`MERGED` (CUPCAKE_MERGED_PR_HEADS_OVERRIDE, a JSON object {"<N>": {"state", "headRefName"}}, stands in
for it in the tests), and a worktree other than the main checkout must have that branch checked out
(`git worktree list --porcelain`, or CUPCAKE_WORKTREE_BRANCHES_OVERRIDE). Each such PR goes into one
facts line:

    MERGEDWT|prs=#<N>|commands=python3 scripts/after-merge-cleanup.py <N>|worktrees=#<N>: <path> (<branch>)

Fail open: anything that cannot be read emits nothing.

    python3 scripts/cupcake_merged_worktree.py --selftest
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)
from cupcake_worktree_branches import worktree_records  # noqa: E402 -- the one porcelain parser

USER_WORDS = (
    "90 older worktrees. Damn. We really really really really really need to get in a better habit "
    "of tracking these and deleting them when we are done"
)
THIS_REPO = "er-mods-rs"
DEADLINE_S = 10.0

MERGE_CMD_RE = re.compile(r"\bgh\s+pr\s+merge\b(?P<args>[^;&|\n]*)")
CLEANUP_RE = re.compile(r"after-merge-cleanup\.py\b(?P<args>[^;&|\n]*)")
NUM_ARG_RE = re.compile(r"(?:^|\s)(?:#?(\d+)|https?://github\.com/[^/\s]+/([^/\s]+)/pull/(\d+))(?=\s|$)")
REPO_FLAG_RE = re.compile(r"(?:--repo|-R)[=\s]+(\S+)")

_REF = r"(?:PR\s*#?|pull\s+request\s*#?|#)(?P<num>\d+)"
MERGED_PROSE_RES = (
    re.compile(
        r"(?i)(?<![\w/-])" + _REF
        + r"(?:\s*\([^)\n]{0,80}\))?\s+(?:is\s+|was\s+|has\s+been\s+|got\s+|now\s+)*(?:now\s+)?merged\b"
    ),
    re.compile(r"(?i)\bmerged\s+" + _REF + r"\b"),
)
OTHER_REPO_BEFORE_RE = re.compile(r"([A-Za-z0-9_.]+(?:-[A-Za-z0-9_.]+)+|[\w.-]+/[\w.-]+)\s*$")


def scrub(text: str) -> str:
    import cupcake_turn_scan as scan

    return scan.scrub(text, curly=True, newline=True)


def _repo_is_ours(repo: str | None) -> bool:
    return not repo or repo.rstrip("/").split("/")[-1].lower() == THIS_REPO


def numbers_in_args(args: str) -> list[str]:
    m = REPO_FLAG_RE.search(args)
    if m and not _repo_is_ours(m.group(1)):
        return []
    out = []
    for n in NUM_ARG_RE.finditer(args):
        if n.group(1):
            out.append(n.group(1))
        elif _repo_is_ours(n.group(2)):
            out.append(n.group(3))
    return out


def prose_merges(text: str) -> list[str]:
    clean = scrub(text)
    out: list[str] = []
    for rx in MERGED_PROSE_RES:
        for m in rx.finditer(clean):
            before = clean[max(0, m.start() - 60):m.start()]
            lead = OTHER_REPO_BEFORE_RE.search(before)
            if lead and not _repo_is_ours(lead.group(1)):
                continue
            if m.group("num") not in out:
                out.append(m.group("num"))
    return out


def _result_for(events: list[dict], tool_id: str) -> dict | None:
    for ev in events:
        if ev.get("type") != "user":
            continue
        content = ev.get("message", {}).get("content")
        if not isinstance(content, list):
            continue
        for block in content:
            if isinstance(block, dict) and block.get("type") == "tool_result" and block.get("tool_use_id") == tool_id:
                return block
    return None


def merged_in_turn(turn, events: list[dict]) -> list[str]:
    """PR numbers the turn merged by command (successfully) or reported merged in its prose."""
    out: list[str] = []
    for block in turn.tools("Bash"):
        cmd = (block.get("input") or {}).get("command") or ""
        for m in MERGE_CMD_RE.finditer(cmd):
            res = _result_for(events, block.get("id") or "")
            if res is not None and res.get("is_error"):
                continue
            for n in numbers_in_args(m.group("args")):
                if n not in out:
                    out.append(n)
    if turn.text_runs:
        for n in prose_merges(turn.text_runs[-1]):
            if n not in out:
                out.append(n)
    return out


def cleaned_in_session(events: list[dict]) -> set[str]:
    out: set[str] = set()
    for ev in events:
        if ev.get("type") != "assistant":
            continue
        for block in ev.get("message", {}).get("content", []) or []:
            if not (isinstance(block, dict) and block.get("type") == "tool_use" and block.get("name") == "Bash"):
                continue
            cmd = (block.get("input") or {}).get("command") or ""
            for m in CLEANUP_RE.finditer(cmd):
                out.update(re.findall(r"(?:^|\s)#?(\d+)(?=\s|$)", m.group("args")))
    return out


def pr_heads(numbers: list[str], deadline: float, cwd: str) -> dict[str, dict]:
    override = os.environ.get("CUPCAKE_MERGED_PR_HEADS_OVERRIDE")
    if override is not None:
        try:
            data = json.loads(override)
            return {k: v for k, v in data.items() if k in numbers} if isinstance(data, dict) else {}
        except ValueError:
            return {}
    out: dict[str, dict] = {}
    for n in numbers:
        left = deadline - time.monotonic()
        if left < 0.5:
            break
        try:
            r = subprocess.run(
                ["gh", "pr", "view", n, "--json", "state,headRefName"], cwd=cwd,
                capture_output=True, text=True, timeout=DEADLINE_S,
            )
        except (OSError, subprocess.TimeoutExpired):
            break
        if r.returncode == 0:
            try:
                out[n] = json.loads(r.stdout)
            except ValueError:
                pass
    return out


def worktrees(cwd: str) -> list[tuple[str, str | None, bool]]:
    """(path, branch, prunable) per registered worktree, main checkout first."""
    text = os.environ.get("CUPCAKE_WORKTREE_BRANCHES_OVERRIDE")
    if text is None:
        try:
            text = subprocess.run(
                ["git", "-C", cwd, "worktree", "list", "--porcelain"],
                capture_output=True, text=True, timeout=3,
            ).stdout
        except (OSError, subprocess.TimeoutExpired):
            return []
    out: list[tuple[str, str | None, bool]] = []
    for w in worktree_records(text):
        short = w.branch[len("refs/heads/"):] if w.branch and w.branch.startswith("refs/heads/") else None
        out.append((w.path, short, w.prunable))
    return out


def judge(turn, events: list[dict], cwd: str, deadline: float | None = None) -> dict | None:
    deadline = deadline if deadline is not None else time.monotonic() + DEADLINE_S
    merged = [n for n in merged_in_turn(turn, events) if n not in cleaned_in_session(events)]
    if not merged:
        return None
    heads = pr_heads(merged, deadline, cwd)
    wts = worktrees(cwd)
    linked = wts[1:]
    found: list[tuple[str, str, str]] = []
    for n in merged:
        info = heads.get(n) or {}
        if info.get("state") != "MERGED" or not info.get("headRefName"):
            continue
        for path, branch, prunable in linked:
            if branch == info["headRefName"] and not prunable:
                found.append((n, path, branch))
    if not found:
        return None
    prs = []
    for n, _p, _b in found:
        if f"#{n}" not in prs:
            prs.append(f"#{n}")
    return {"prs": prs, "worktrees": [f"#{n}: {p} ({b})" for n, p, b in found],
            "numbers": sorted({n for n, _p, _b in found}, key=int)}


def facts_line(verdict: dict) -> str:
    clean = lambda s: s.replace("|", "/")  # noqa: E731
    return (
        "MERGEDWT|prs=" + clean(", ".join(verdict["prs"]))
        + "|commands=" + "; ".join(f"python3 scripts/after-merge-cleanup.py {n}" for n in verdict["numbers"])
        + "|worktrees=" + clean("; ".join(verdict["worktrees"]))
    )


# --- selftest --------------------------------------------------------------------------------------

def selftest() -> int:
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import cupcake_turn_scan as scan

    failures: list[str] = []

    def check(cond: bool, what: str) -> None:
        print(("ok   " if cond else "FAIL ") + what)
        if not cond:
            failures.append(what)

    def user(text):
        return {"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]}}

    def bash(tid, cmd):
        return {"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "name": "Bash", "id": tid, "input": {"command": cmd}}]}}

    def result(tid, text, err=False):
        b = {"type": "tool_result", "tool_use_id": tid, "content": text}
        if err:
            b["is_error"] = True
        return {"type": "user", "message": {"role": "user", "content": [b]}}

    def say(text):
        return {"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}

    porcelain = (
        "worktree /r\nHEAD a\nbranch refs/heads/main\n\n"
        "worktree /r/.worktrees/x\nHEAD b\nbranch refs/heads/data/x\n\n"
        "worktree /r/.worktrees/gone\nHEAD c\nbranch refs/heads/data/gone\nprunable gitdir points nowhere\n"
    )
    heads = {"673": {"state": "MERGED", "headRefName": "data/x"},
             "674": {"state": "OPEN", "headRefName": "data/x"},
             "675": {"state": "MERGED", "headRefName": "data/none"},
             "676": {"state": "MERGED", "headRefName": "data/gone"}}
    os.environ["CUPCAKE_WORKTREE_BRANCHES_OVERRIDE"] = porcelain
    os.environ["CUPCAKE_MERGED_PR_HEADS_OVERRIDE"] = json.dumps(heads)

    def run(events):
        turn = scan.last_text_turn(scan.split_turns(events))
        return judge(turn, events, "/r")

    v = run([user("merge it"), bash("t1", "gh pr merge 673 --merge --repo Banon-Labs/er-mods-rs"),
             result("t1", "Merged pull request Banon-Labs/er-mods-rs#673"), say("Done.")])
    check(v is not None and v["prs"] == ["#673"] and "/r/.worktrees/x (data/x)" in v["worktrees"][0],
          f"a merge command leaves its worktree -> facts ({v})")
    check(v is not None and facts_line(v) == (
        "MERGEDWT|prs=#673|commands=python3 scripts/after-merge-cleanup.py 673"
        "|worktrees=#673: /r/.worktrees/x (data/x)"), "facts line shape")
    v = run([user("merge it"), bash("t1", "gh pr merge 673 --merge"), result("t1", "failed", err=True), say("It failed.")])
    check(v is None, "a merge command that errored -> nothing")
    v = run([user("merge it"), bash("t1", "gh pr merge 673 --merge && python3 scripts/after-merge-cleanup.py 673"),
             result("t1", "ok"), say("Done.")])
    check(v is None, "cleanup chained after the merge -> nothing")
    v = run([user("x"), bash("t0", "python3 /home/banon/projects/er-mods-rs/scripts/after-merge-cleanup.py #673"),
             result("t0", "kept"), user("status?"), say("#673 is merged.")])
    check(v is None, "cleanup run earlier in the session -> nothing")
    v = run([user("status?"), say("PR #673 (true combos) has been merged, and #674 is open.")])
    check(v is not None and v["numbers"] == ["673"], f"prose report of a merge -> facts ({v})")
    v = run([user("status?"), say("Merged #673 at 10:02.")])
    check(v is not None, "'Merged #673' -> facts")
    v = run([user("status?"), say("#673 is not merged yet; #673 is unmerged.")])
    check(v is None, "'not merged' and 'unmerged' -> nothing")
    v = run([user("status?"), say("cupcake-config #673 merged.")])
    check(v is None, "another repository's PR -> nothing")
    v = run([user("status?"), say("Run `gh pr merge 673` when ready; \"#673 merged\" is what it prints.")])
    check(v is None, "quoted text -> nothing")
    v = run([user("merge"), bash("t1", "gh pr merge 9 --repo Banon-Labs/cupcake-config --merge"),
             result("t1", "ok"), say("Done.")])
    check(v is None, "a merge in another repository -> nothing")
    v = run([user("status?"), say("#674 merged.")])
    check(v is None, "a PR that is not MERGED on GitHub -> nothing")
    v = run([user("status?"), say("#675 merged.")])
    check(v is None, "no worktree holds the branch -> nothing")
    v = run([user("status?"), say("#676 merged.")])
    check(v is None, "a prunable (already deleted) worktree -> nothing")
    check(numbers_in_args(" https://github.com/Banon-Labs/er-mods-rs/pull/12 --merge") == ["12"],
          "pull URL argument")
    print(f"{'FAIL' if failures else 'PASS'}: cupcake_merged_worktree selftest, {len(failures)} failure(s)")
    return 1 if failures else 0


def stop_signal(hook) -> None:
    """The `last_assistant_merged_worktree` signal, run by scripts/cupcake_stop_signal.py under the
    13 s cap its wrapper sets: the MERGEDWT facts line for the last turn that said something, or
    nothing. git runs in the checkout the runner set as CUPCAKE_SIGNAL_REPO_ROOT."""
    turn = hook.turn
    if turn is None or not turn.text_runs:
        return
    verdict = judge(turn, hook.events, os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."))
    if verdict is None:
        return
    print(facts_line(verdict))


if __name__ == "__main__":
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    print(__doc__)
