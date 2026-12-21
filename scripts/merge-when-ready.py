#!/usr/bin/env python3
"""Merge pull requests once they are ready, and stop at the first one that cannot be.

    python3 scripts/merge-when-ready.py <N> [<N> ...] [--repo `OWNER/NAME` [--checkout `PATH`]]
        [--interval `SECONDS`]
    python3 scripts/merge-when-ready.py --selftest

Run it with run_in_background. Each round it reads every PR still open (`gh pr view`, `gh pr
checks`) and merges one that is open, not a draft, not in conflict with its base and whose checks
all passed or were skipped (or that reports no checks in a repository with no GitHub Actions
workflows, which will never report any), with `gh pr merge <N> --merge`, then runs `scripts/after-merge-cleanup.py
<N>` to remove the worktree that held its branch. A PR merged by someone else gets the same cleanup;
a PR closed without merging is dropped.

The cleanup reads PR numbers in the repository of a local checkout: this one, or `--checkout`.
When `--repo` names a repository this checkout's origin is not, and no `--checkout` of it is given,
no cleanup runs and the exit is 6: a merged cupcake-config pull request was once cleaned up as the
pull request of the same number here, a different branch, whose worktree would have been removed
had one held it.

It exits as soon as something needs the agent, so the task notification fires then and not hours
later:

    0  every PR is merged or closed, and every cleanup succeeded
    2  bad arguments, or `gh` could not read a PR five rounds in a row
    3  a PR conflicts with its base (`mergeable` `CONFLICTING` or `mergeStateStatus` `DIRTY`)
    4  a check failed or was cancelled
    5  `gh pr merge` refused (a "Base branch was modified" refusal only after its bounded retries)
    6  every PR is merged or closed, but a cleanup kept a worktree (its output says why)
    7  every PR is merged or closed and no worktree was kept, but the cleanup could not
       fast-forward the local `main` to origin/main (dirty or diverged; its output says why)

The last line it prints names the PR and the reason. A hand-written `while`/`until` loop around
`gh pr merge` printed "merge refused, retrying" for hours on a PR in conflict with main and never
exited, so nothing woke the agent; the PreToolUse guard
`.cupcake/policies/claude/no_gh_pr_merge_loop.rego` (`ER-EFFECTS-NO-GH-PR-MERGE-LOOP`) now refuses
such a loop and names this script.

One refusal is retried: GitHub's "Base branch was modified", which it returns when main moved
between the PR's mergeability check and the merge (another merge landed seconds earlier, and a PR
with no conflict stopped this way). That PR waits for the next round, where it is read again and
must still be open, mergeable and green before the merge is tried again. The retry is bounded by
`MAX_BASE_MODIFIED_RETRIES` per PR, after which it stops with exit 5 like any other refusal, so it
cannot become the endless loop above. Every other refusal stops at once.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable

HERE = Path(__file__).resolve().parent
CLEANUP = HERE / "after-merge-cleanup.py"

EXIT_OK = 0
EXIT_UNREADABLE = 2
EXIT_CONFLICT = 3
EXIT_RED = 4
EXIT_REFUSED = 5
EXIT_CLEANUP_KEPT = 6
EXIT_MAIN_STALE = 7
#: after-merge-cleanup.py's exit when it removed what it should but left local main behind.
CLEANUP_MAIN_STALE = 3

MAX_READ_FAILURES = 5
#: Retries of a merge GitHub refused only because the base branch moved under it.
MAX_BASE_MODIFIED_RETRIES = 3
BASE_MODIFIED = "base branch was modified"
GREEN_BUCKETS = {"pass", "skipping"}
RED_BUCKETS = {"fail", "cancel"}

Runner = Callable[[list[str]], "tuple[int, str, str]"]


def run_process(argv: list[str]) -> tuple[int, str, str]:
    try:
        p = subprocess.run(argv, capture_output=True, text=True, timeout=30)
    except subprocess.TimeoutExpired:
        return 124, "", f"timed out: {' '.join(argv)}"
    except OSError as e:
        return 127, "", str(e)
    return p.returncode, p.stdout, p.stderr


@dataclass
class Merger:
    prs: list[int]
    repo: str | None = None
    checkout: str | None = None
    interval: float = 30.0
    run: Runner = run_process
    sleep: Callable[[float], None] = time.sleep
    out: Callable[[str], None] = field(default=lambda line: print(line, flush=True))
    open_prs: list[int] = field(init=False)
    failures: dict[int, int] = field(init=False, default_factory=dict)
    base_retries: dict[int, int] = field(init=False, default_factory=dict)
    last_note: dict[int, str] = field(init=False, default_factory=dict)
    cleanup_kept: list[int] = field(init=False, default_factory=list)
    main_stale: list[int] = field(init=False, default_factory=list)
    repo_has_ci: bool | None = field(init=False, default=None)

    def __post_init__(self) -> None:
        self.open_prs = list(dict.fromkeys(self.prs))

    def gh(self, *args: str) -> list[str]:
        argv = ["gh", *args]
        if self.repo:
            argv += ["--repo", self.repo]
        return argv

    def note(self, pr: int, text: str) -> None:
        """Print a PR's waiting state once per change, not once per poll."""
        if self.last_note.get(pr) != text:
            self.last_note[pr] = text
            self.out(f"PR #{pr}: {text}")

    def origin_is_repo(self) -> bool:
        """Whether this checkout's origin is `--repo`, so a PR number means the same PR here."""
        rc, so, _ = self.run(["git", "-C", str(HERE), "remote", "get-url", "origin"])
        url = so.strip().removesuffix(".git").replace(":", "/")
        return rc == 0 and "/".join(url.split("/")[-2:]).lower() == (self.repo or "").lower()

    def cleanup(self, pr: int) -> None:
        argv = [sys.executable, str(CLEANUP), str(pr)]
        if self.checkout:
            argv += ["--repo", self.checkout]
        elif self.repo and not self.origin_is_repo():
            self.cleanup_kept.append(pr)
            self.out(f"PR #{pr}: merged in {self.repo}, which this checkout's origin is not; "
                     "no cleanup ran (pass --checkout with a local checkout of it)")
            return
        rc, so, se = self.run(argv)
        for line in (so + se).splitlines():
            self.out(f"  {line}")
        if rc == CLEANUP_MAIN_STALE:
            self.main_stale.append(pr)
            self.out(f"PR #{pr}: after-merge-cleanup could not fast-forward local main (exit {rc})")
        elif rc != 0:
            self.cleanup_kept.append(pr)
            self.out(f"PR #{pr}: after-merge-cleanup exited {rc}")

    def read(self, pr: int) -> dict | None:
        rc, so, se = self.run(self.gh("pr", "view", str(pr), "--json",
                                      "state,isDraft,mergeable,mergeStateStatus,headRefName"))
        if rc != 0:
            self.out(f"PR #{pr}: gh pr view exited {rc}: {se.strip() or so.strip()}")
            return None
        try:
            return json.loads(so)
        except json.JSONDecodeError:
            self.out(f"PR #{pr}: gh pr view printed no JSON: {so.strip()[:200]}")
            return None

    def checks(self, pr: int) -> list[dict] | None:
        """The PR's checks, [] when none are reported yet, None when gh failed."""
        rc, so, se = self.run(self.gh("pr", "checks", str(pr), "--json", "name,bucket,state"))
        try:
            data = json.loads(so)
            if isinstance(data, list):
                return data
        except json.JSONDecodeError:
            pass
        if "no checks reported" in (se + so).lower():
            return []
        self.out(f"PR #{pr}: gh pr checks exited {rc}: {se.strip() or so.strip()}")
        return None

    def has_ci(self) -> bool | None:
        """Whether the repository has any GitHub Actions workflow; None when gh could not say.

        Read once per run and kept: the answer does not change while PRs wait. A failed read is
        not kept, so the next round asks again; until then the PR waits as if CI were coming.
        `actions/workflows` lists every workflow GitHub has registered for the repository, on any
        branch, so a repository whose CI lives only on another branch still counts as having CI."""
        if self.repo_has_ci is not None:
            return self.repo_has_ci
        # `gh api` takes no --repo; its `{owner}/{repo}` placeholders resolve from the cwd.
        slug = self.repo or "{owner}/{repo}"
        rc, so, se = self.run(["gh", "api", f"repos/{slug}/actions/workflows", "--jq", ".total_count"])
        try:
            count = int(so.strip()) if rc == 0 else None
        except ValueError:
            count = None
        if count is None:
            self.out(f"gh api actions/workflows exited {rc}: {se.strip() or so.strip()}")
            return None
        self.repo_has_ci = count > 0
        if not self.repo_has_ci:
            self.out(f"{self.repo or 'this repository'} has no GitHub Actions workflows; "
                     "a PR with no checks counts as green")
        return self.repo_has_ci

    def step(self, pr: int) -> int | None:
        """One look at one PR. An exit code ends the run; "done" removes it; None waits."""
        view = self.read(pr)
        if view is None:
            self.failures[pr] = self.failures.get(pr, 0) + 1
            if self.failures[pr] >= MAX_READ_FAILURES:
                self.out(f"STOP PR #{pr}: gh could not read it {MAX_READ_FAILURES} rounds in a row")
                return EXIT_UNREADABLE
            return None
        self.failures[pr] = 0
        state = view.get("state")
        if state == "MERGED":
            self.out(f"PR #{pr}: merged")
            self.cleanup(pr)
            return -1
        if state == "CLOSED":
            self.out(f"PR #{pr}: closed without merging; dropped")
            return -1
        mergeable = view.get("mergeable")
        status = view.get("mergeStateStatus")
        if mergeable == "CONFLICTING" or status == "DIRTY":
            self.out(f"STOP PR #{pr}: conflicts with its base (mergeable={mergeable} "
                     f"mergeStateStatus={status}); resolve it on {view.get('headRefName')}")
            return EXIT_CONFLICT
        checks = self.checks(pr)
        if checks is None:
            return None
        red = sorted(c.get("name", "?") for c in checks if c.get("bucket") in RED_BUCKETS)
        if red:
            self.out(f"STOP PR #{pr}: check failed: {', '.join(red)}")
            return EXIT_RED
        if view.get("isDraft"):
            self.note(pr, "draft; waiting for it to be marked ready")
            return None
        if not checks and self.has_ci() is not False:
            self.note(pr, "no checks reported yet")
            return None
        pending = sorted(c.get("name", "?") for c in checks if c.get("bucket") not in GREEN_BUCKETS)
        if pending:
            self.note(pr, f"waiting on {len(pending)} check(s): {', '.join(pending[:5])}")
            return None
        if mergeable != "MERGEABLE":
            self.note(pr, f"checks green; GitHub has not computed mergeability (mergeable={mergeable})")
            return None
        rc, so, se = self.run(self.gh("pr", "merge", str(pr), "--merge"))
        if rc != 0:
            why = (se.strip() or so.strip() or f"exit {rc}").splitlines()[-1]
            if BASE_MODIFIED in (se + so).lower():
                tries = self.base_retries.get(pr, 0) + 1
                self.base_retries[pr] = tries
                if tries <= MAX_BASE_MODIFIED_RETRIES:
                    # Not note(): each refusal is its own event and must be printed.
                    self.out(f"PR #{pr}: gh pr merge refused because the base branch moved "
                             f"({tries}/{MAX_BASE_MODIFIED_RETRIES}); re-checking next round: {why}")
                    return None
                self.out(f"STOP PR #{pr}: gh pr merge refused {tries} times because the base "
                         f"branch moved: {why}")
                return EXIT_REFUSED
            self.out(f"STOP PR #{pr}: gh pr merge refused: {why}")
            return EXIT_REFUSED
        self.out(f"PR #{pr}: merged by this script")
        self.cleanup(pr)
        return -1

    def run_until_done(self) -> int:
        self.out(f"watching PR(s) {', '.join(f'#{p}' for p in self.open_prs)}"
                 f"{f' in {self.repo}' if self.repo else ''}, every {self.interval:g}s")
        while self.open_prs:
            for pr in list(self.open_prs):
                verdict = self.step(pr)
                if verdict == -1:
                    self.open_prs.remove(pr)
                elif verdict is not None:
                    return verdict
            if self.open_prs:
                self.sleep(self.interval)
        if self.cleanup_kept:
            self.out("DONE every PR is merged or closed; after-merge-cleanup kept a worktree for "
                     + ", ".join(f"#{p}" for p in self.cleanup_kept))
            return EXIT_CLEANUP_KEPT
        if self.main_stale:
            self.out("DONE every PR is merged or closed; local main was not fast-forwarded after "
                     + ", ".join(f"#{p}" for p in self.main_stale) + " (the cleanup output above says why)")
            return EXIT_MAIN_STALE
        self.out("DONE every PR is merged or closed")
        return EXIT_OK


# --- selftest ---------------------------------------------------------------------------------


class FakeGh:
    """Answers `gh pr view/checks/merge` and the cleanup call from scripted per-PR timelines.

    `views[pr]` is a list of `gh pr view` JSON objects, one per read (the last repeats); `checks`
    likewise; `merge[pr]` is the (rc, stderr) `gh pr merge` returns, or a list of them, one per
    call (the last repeats). A merge that succeeds makes later reads say `MERGED`."""

    def __init__(self, views, checks=None, merge=None, cleanup_rc=0, workflows=(0, "3"),
                 origin=(0, "git@github.com:Banon-Labs/er-mods-rs.git\n")):
        self.origin = origin  # (rc, stdout) of `git remote get-url origin`
        self.views = {k: list(v) for k, v in views.items()}
        self.checks = {k: list(v) for k, v in (checks or {}).items()}
        self.merge = {k: list(v) if isinstance(v, list) else [v] for k, v in (merge or {}).items()}
        self.cleanup_rc = cleanup_rc
        self.workflows = workflows  # (rc, stdout) of `gh api .../actions/workflows --jq .total_count`
        self.calls: list[list[str]] = []
        self.merged: set[int] = set()

    @staticmethod
    def _next(seq):
        return seq.pop(0) if len(seq) > 1 else seq[0]

    def __call__(self, argv: list[str]) -> tuple[int, str, str]:
        self.calls.append(argv)
        if argv[1] == str(CLEANUP):
            return self.cleanup_rc, f"cleanup {argv[2]}\n", ""
        if argv[0] == "git":
            assert argv[3:] == ["remote", "get-url", "origin"], argv
            rc, so = self.origin
            return rc, so, "" if rc == 0 else "fatal: not a git repository"
        assert argv[0] == "gh", argv
        if argv[1] == "api":
            assert argv[2].endswith("/actions/workflows") and argv[3:] == ["--jq", ".total_count"], argv
            rc, so = self.workflows
            return rc, so, "" if rc == 0 else "HTTP 502"
        verb, pr = argv[2], int(argv[3])
        if verb == "view":
            if pr in self.merged:
                return 0, json.dumps({"state": "MERGED"}), ""
            return 0, json.dumps(self._next(self.views[pr])), ""
        if verb == "checks":
            seq = self.checks.get(pr)
            if not seq:
                return 1, "", "no checks reported on the 'x' branch"
            return 0, json.dumps(self._next(seq)), ""
        if verb == "merge":
            rc, err = self._next(self.merge[pr]) if pr in self.merge else (0, "")
            if rc == 0:
                self.merged.add(pr)
            return rc, "", err
        raise AssertionError(argv)


def _open(**kw):
    base = {"state": "OPEN", "isDraft": False, "mergeable": "MERGEABLE",
            "mergeStateStatus": "CLEAN", "headRefName": "feat/x"}
    base.update(kw)
    return base


GREEN = [{"name": "stage / lint", "bucket": "pass"}, {"name": "report", "bucket": "skipping"}]
PENDING = [{"name": "stage / lint", "bucket": "pending"}, {"name": "report", "bucket": "pass"}]
RED = [{"name": "stage / lint", "bucket": "fail"}, {"name": "report", "bucket": "pass"}]


def _run(fake: FakeGh, prs, repo=None, checkout=None) -> tuple[int, list[str], int]:
    lines: list[str] = []
    sleeps: list[float] = []
    m = Merger(prs, repo=repo, checkout=checkout, interval=1, run=fake, sleep=sleeps.append, out=lines.append)
    return m.run_until_done(), lines, len(sleeps)


def selftest() -> int:
    failures: list[str] = []

    def check(name: str, cond: bool, detail: object = "") -> None:
        print(f"{'ok  ' if cond else 'FAIL'} {name}" + ("" if cond else f": {detail}"))
        if not cond:
            failures.append(name)

    def merges(fake):
        return [c for c in fake.calls if c[:3] == ["gh", "pr", "merge"]]

    def cleanups(fake):
        return [c[2] for c in fake.calls if c[1] == str(CLEANUP)]

    # The incident: a PR in conflict with main. It stops at once, before any merge attempt.
    fake = FakeGh({7: [_open(mergeable="CONFLICTING", mergeStateStatus="DIRTY")]}, {7: [GREEN]})
    rc, lines, sleeps = _run(fake, [7])
    check("conflict exits 3", rc == EXIT_CONFLICT, (rc, lines))
    check("conflict names the PR", "STOP PR #7: conflicts with its base" in lines[-1], lines)
    check("conflict tries no merge", not merges(fake), fake.calls)
    check("conflict does not sleep", sleeps == 0, sleeps)

    # `DIRTY` alone, on a draft, still stops.
    fake = FakeGh({8: [_open(isDraft=True, mergeable="UNKNOWN", mergeStateStatus="DIRTY")]})
    rc, lines, _ = _run(fake, [8])
    check("DIRTY on a draft exits 3", rc == EXIT_CONFLICT, (rc, lines))

    # A conflict appearing on a later round, after pending checks.
    fake = FakeGh({9: [_open(), _open(mergeable="CONFLICTING", mergeStateStatus="DIRTY")]},
                  {9: [PENDING]})
    rc, lines, sleeps = _run(fake, [9])
    check("later conflict exits 3 after one wait", rc == EXIT_CONFLICT and sleeps == 1, (rc, sleeps, lines))

    # A red check.
    fake = FakeGh({10: [_open()]}, {10: [PENDING, RED]})
    rc, lines, sleeps = _run(fake, [10])
    check("red check exits 4", rc == EXIT_RED, (rc, lines))
    check("red names the check", "STOP PR #10: check failed: stage / lint" in lines[-1], lines)
    check("red tries no merge", not merges(fake), fake.calls)

    # A cancelled check is red too, even on a draft.
    fake = FakeGh({11: [_open(isDraft=True)]}, {11: [[{"name": "ci", "bucket": "cancel"}]]})
    rc, _, _ = _run(fake, [11])
    check("cancelled check on a draft exits 4", rc == EXIT_RED, rc)

    # A refused merge: the exact gh message from the incident.
    refusal = ("X Pull request Banon-Labs/er-mods-rs#12 is not mergeable: the merge commit "
               "cannot be cleanly created.")
    fake = FakeGh({12: [_open()]}, {12: [GREEN]}, merge={12: (1, refusal)})
    rc, lines, sleeps = _run(fake, [12], repo="Banon-Labs/er-mods-rs")
    check("refused merge exits 5", rc == EXIT_REFUSED, (rc, lines))
    check("refusal quotes gh", "STOP PR #12: gh pr merge refused" in lines[-1]
          and "cannot be cleanly created" in lines[-1], lines)
    check("refused merge is tried once", len(merges(fake)) == 1, merges(fake))
    check("refused merge gets no cleanup", not cleanups(fake), fake.calls)
    check("--repo reaches gh", all(c[-2:] == ["--repo", "Banon-Labs/er-mods-rs"]
                                   for c in fake.calls if c[0] == "gh"), fake.calls)

    # Main moved between the mergeability check and the merge (another merge landed seconds
    # earlier); the exact gh message. It waits a round, is read again, and merges.
    moved = "GraphQL: Base branch was modified. Review and try the merge again. (mergePullRequest)"
    fake = FakeGh({30: [_open()]}, {30: [GREEN]}, merge={30: [(1, moved), (0, "")]})
    rc, lines, sleeps = _run(fake, [30])
    check("base-modified then success merges", rc == EXIT_OK and len(merges(fake)) == 2
          and sleeps == 1 and cleanups(fake) == ["30"], (rc, sleeps, lines, merges(fake)))
    check("base-modified retry is said", any("base branch moved (1/" in line for line in lines), lines)
    second_merge = [i for i, c in enumerate(fake.calls) if c[:3] == ["gh", "pr", "merge"]][1]
    between = fake.calls[[i for i, c in enumerate(fake.calls) if c[:3] == ["gh", "pr", "merge"]][0]:second_merge]
    check("base-modified retry re-reads the PR and its checks before merging again",
          any(c[:3] == ["gh", "pr", "view"] for c in between)
          and any(c[:3] == ["gh", "pr", "checks"] for c in between), fake.calls)

    # Base-modified every time: it stops with exit 5 after the bound.
    fake = FakeGh({31: [_open()]}, {31: [GREEN]}, merge={31: (1, moved)})
    rc, lines, sleeps = _run(fake, [31])
    check("base-modified past the bound exits 5", rc == EXIT_REFUSED
          and "STOP PR #31" in lines[-1] and "base branch moved" in lines[-1], (rc, lines))
    check("base-modified is tried bound+1 times",
          len(merges(fake)) == MAX_BASE_MODIFIED_RETRIES + 1 and sleeps == MAX_BASE_MODIFIED_RETRIES,
          (len(merges(fake)), sleeps))

    # Base-modified, and the moved main now conflicts: the re-check stops it with no second merge.
    fake = FakeGh({32: [_open(), _open(mergeable="CONFLICTING", mergeStateStatus="DIRTY")]},
                  {32: [GREEN]}, merge={32: (1, moved)})
    rc, lines, _ = _run(fake, [32])
    check("base-modified then conflict exits 3 without a second merge",
          rc == EXIT_CONFLICT and len(merges(fake)) == 1, (rc, lines, merges(fake)))

    # Base-modified, and a check goes red on the new base: exit 4, no second merge.
    fake = FakeGh({33: [_open()]}, {33: [GREEN, RED]}, merge={33: (1, moved)})
    rc, lines, _ = _run(fake, [33])
    check("base-modified then red check exits 4 without a second merge",
          rc == EXIT_RED and len(merges(fake)) == 1, (rc, lines, merges(fake)))

    # A conflict refusal from gh still stops on the first try, even if a retry would succeed.
    conflict = ("X Pull request Banon-Labs/er-mods-rs#34 is not mergeable: the merge commit "
                "cannot be cleanly created.")
    fake = FakeGh({34: [_open()]}, {34: [GREEN]}, merge={34: [(1, conflict), (0, "")]})
    rc, lines, sleeps = _run(fake, [34])
    check("conflict refusal stops on the first try", rc == EXIT_REFUSED and len(merges(fake)) == 1
          and sleeps == 0, (rc, sleeps, lines))

    # Merged: draft, then pending, then green; it merges once and runs the cleanup.
    fake = FakeGh({13: [_open(isDraft=True), _open(), _open()]}, {13: [PENDING, PENDING, GREEN]})
    rc, lines, sleeps = _run(fake, [13])
    check("merged exits 0", rc == EXIT_OK, (rc, lines))
    check("merged after two waits", sleeps == 2, sleeps)
    check("merge is `gh pr merge 13 --merge`", merges(fake) == [["gh", "pr", "merge", "13", "--merge"]],
          merges(fake))
    check("merged PR is cleaned up", cleanups(fake) == ["13"], fake.calls)
    check("merged ends with DONE", lines[-1] == "DONE every PR is merged or closed", lines)

    # Green checks but mergeability not computed yet: wait, then merge.
    fake = FakeGh({14: [_open(mergeable="UNKNOWN", mergeStateStatus="UNKNOWN"), _open()]}, {14: [GREEN]})
    rc, _, sleeps = _run(fake, [14])
    check("UNKNOWN mergeability waits then merges", rc == EXIT_OK and sleeps == 1, (rc, sleeps))

    # Merged by someone else: no merge call, cleanup still runs.
    fake = FakeGh({15: [{"state": "MERGED"}]})
    rc, _, _ = _run(fake, [15])
    check("merged elsewhere exits 0", rc == EXIT_OK, rc)
    check("merged elsewhere is cleaned up, not merged", cleanups(fake) == ["15"] and not merges(fake),
          fake.calls)

    # Closed without merging: dropped, nothing else.
    fake = FakeGh({16: [{"state": "CLOSED"}]})
    rc, lines, _ = _run(fake, [16])
    check("closed exits 0", rc == EXIT_OK, (rc, lines))
    check("closed gets no merge and no cleanup", not merges(fake) and not cleanups(fake), fake.calls)

    # Several PRs: one merges, one is closed, one conflicts later. The conflict ends the run.
    fake = FakeGh({17: [_open()], 18: [{"state": "CLOSED"}],
                   19: [_open(isDraft=True), _open(mergeable="CONFLICTING", mergeStateStatus="DIRTY")]},
                  {17: [GREEN], 19: [PENDING]})
    rc, lines, _ = _run(fake, [17, 18, 19])
    check("mixed set stops on the conflict", rc == EXIT_CONFLICT and "#19" in lines[-1], (rc, lines))
    check("mixed set merged the green one first", cleanups(fake) == ["17"], fake.calls)

    # A cleanup that keeps a worktree: the run finishes, then says so with exit 6.
    fake = FakeGh({20: [_open()]}, {20: [GREEN]}, cleanup_rc=1)
    rc, lines, _ = _run(fake, [20])
    check("kept worktree exits 6", rc == EXIT_CLEANUP_KEPT and "#20" in lines[-1], (rc, lines))

    # A cleanup that removed its worktree but could not fast-forward local main: exit 7, not 6.
    fake = FakeGh({28: [_open()]}, {28: [GREEN]}, cleanup_rc=CLEANUP_MAIN_STALE)
    rc, lines, _ = _run(fake, [28])
    check("stale local main exits 7", rc == EXIT_MAIN_STALE and "#28" in lines[-1]
          and "local main was not fast-forwarded" in lines[-1], (rc, lines))

    # gh failing every read stops after MAX_READ_FAILURES rounds instead of looping.
    def broken(argv):
        return 1, "", "error connecting to api.github.com"
    lines: list[str] = []
    m = Merger([21], interval=1, run=broken, sleep=lambda _s: None, out=lines.append)
    rc = m.run_until_done()
    check("unreadable PR exits 2", rc == EXIT_UNREADABLE and "#21" in lines[-1], (rc, lines))

    # A waiting state is printed once, not every poll.
    fake = FakeGh({22: [_open(isDraft=True)] * 4 + [_open()]}, {22: [GREEN]})
    rc, lines, _ = _run(fake, [22])
    check("waiting note printed once", sum("draft" in line for line in lines) == 1, lines)

    def api_calls(fake):
        return [c for c in fake.calls if c[:2] == ["gh", "api"]]

    # No checks reported in a repository that has workflows: it keeps waiting, merges nothing,
    # and asks about the workflows once, not every round.
    fake = FakeGh({23: [_open()] * 3 + [_open(isDraft=True, mergeable="CONFLICTING")]},
                  workflows=(0, "5\n"))
    rc, lines, sleeps = _run(fake, [23], repo="Banon-Labs/er-mods-rs")
    check("no checks with workflows keeps waiting",
          rc == EXIT_CONFLICT and sleeps == 3 and not merges(fake), (rc, sleeps, lines))
    check("no checks with workflows notes the wait once",
          sum("no checks reported yet" in line for line in lines) == 1, lines)
    check("workflows are read once and cached", len(api_calls(fake)) == 1, api_calls(fake))
    check("workflows query names the repo",
          api_calls(fake) == [["gh", "api", "repos/Banon-Labs/er-mods-rs/actions/workflows",
                               "--jq", ".total_count"]], api_calls(fake))

    # No checks in a repository with no workflows (Banon-Labs/cupcake-config): it merges.
    fake = FakeGh({24: [_open()]}, workflows=(0, "0\n"))
    rc, lines, sleeps = _run(fake, [24], repo="Banon-Labs/cupcake-config",
                             checkout="/home/u/.config/cupcake")
    check("no checks without workflows merges", rc == EXIT_OK and sleeps == 0
          and merges(fake) == [["gh", "pr", "merge", "24", "--merge", "--repo", "Banon-Labs/cupcake-config"]],
          (rc, sleeps, lines, merges(fake)))
    check("--checkout reaches the cleanup as its --repo",
          [c[2:] for c in fake.calls if c[1] == str(CLEANUP)] == [["24", "--repo", "/home/u/.config/cupcake"]],
          fake.calls)
    check("--checkout skips the origin comparison", not [c for c in fake.calls if c[0] == "git"],
          fake.calls)
    check("no-workflows repo is said once",
          sum("no GitHub Actions workflows" in line for line in lines) == 1, lines)

    # Without workflows it still waits on a draft and on GitHub's mergeability.
    fake = FakeGh({25: [_open(isDraft=True), _open(mergeable="UNKNOWN"), _open()]}, workflows=(0, "0"))
    rc, _, sleeps = _run(fake, [25])
    check("no workflows still waits on draft and mergeability",
          rc == EXIT_OK and sleeps == 2 and len(merges(fake)) == 1, (rc, sleeps))
    check("no --repo uses gh's {owner}/{repo} placeholders",
          bool(api_calls(fake)) and api_calls(fake)[0][2] == "repos/{owner}/{repo}/actions/workflows",
          api_calls(fake))

    # A failed workflows read is not cached as "no CI": it waits and asks again next round.
    fake = FakeGh({26: [_open()] * 2 + [_open(mergeable="CONFLICTING")]}, workflows=(1, ""))
    rc, lines, sleeps = _run(fake, [26])
    check("unreadable workflows waits, merges nothing", rc == EXIT_CONFLICT and not merges(fake),
          (rc, lines))
    check("unreadable workflows is asked again each round", len(api_calls(fake)) == 2, api_calls(fake))

    # PR numbers parse with a leading '#'.
    check("parse '#5'", parse_pr("#5") == 5, parse_pr("#5"))

    # The incident: a cupcake-config pull request merged, and the cleanup read its number as a
    # pull request of this repository, a different branch. With --repo naming another repository
    # and no --checkout, no cleanup runs and the exit says a worktree may be left.
    fake = FakeGh({25: [_open()]}, {25: [GREEN]})
    rc, lines, _ = _run(fake, [25], repo="Banon-Labs/cupcake-config")
    check("foreign repo without --checkout runs no cleanup", not cleanups(fake), fake.calls)
    check("foreign repo without --checkout exits 6", rc == EXIT_CLEANUP_KEPT, (rc, lines))
    check("foreign repo without --checkout says why",
          any("which this checkout's origin is not" in line for line in lines), lines)

    # --repo naming this checkout's own origin (any URL form, any case) still cleans up.
    for url in ("git@github.com:Banon-Labs/er-mods-rs.git\n", "https://github.com/banon-labs/ER-MODS-RS\n"):
        fake = FakeGh({26: [_open()]}, {26: [GREEN]}, origin=(0, url))
        rc, lines, _ = _run(fake, [26], repo="Banon-Labs/er-mods-rs")
        check(f"own origin {url.strip()} cleans up", rc == EXIT_OK and cleanups(fake) == ["26"],
              (rc, lines))

    # An unreadable origin is not taken as a match.
    fake = FakeGh({27: [_open()]}, {27: [GREEN]}, origin=(128, ""))
    rc, _, _ = _run(fake, [27], repo="Banon-Labs/er-mods-rs")
    check("unreadable origin runs no cleanup", rc == EXIT_CLEANUP_KEPT and not cleanups(fake),
          (rc, fake.calls))

    print(f"\n{'PASS' if not failures else 'FAIL'}: {len(failures)} failure(s)")
    return 0 if not failures else 1


def parse_pr(text: str) -> int:
    num = text.lstrip("#")
    if not num.isdigit():
        raise argparse.ArgumentTypeError(f"{text!r} is not a PR number")
    return int(num)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("prs", nargs="*", type=parse_pr, help="pull request numbers (#N accepted)")
    ap.add_argument("--repo", default=None, help="OWNER/NAME, passed to gh as --repo")
    ap.add_argument("--checkout", default=None,
                    help="a local checkout of --repo, where after-merge-cleanup looks for worktrees")
    ap.add_argument("--interval", type=float, default=30.0, help="seconds between rounds (default 30)")
    ap.add_argument("--selftest", action="store_true", help="run the offline tests with a fake gh")
    a = ap.parse_args(argv)
    if a.selftest:
        return selftest()
    if not a.prs:
        ap.print_usage(sys.stderr)
        return EXIT_UNREADABLE
    return Merger(a.prs, repo=a.repo, checkout=a.checkout, interval=a.interval).run_until_done()


if __name__ == "__main__":
    sys.exit(main())
