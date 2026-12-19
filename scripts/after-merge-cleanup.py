#!/usr/bin/env python3
"""Remove a merged pull request's worktree, the moment it merges.

    gh pr merge <N> --merge --repo Banon-Labs/er-mods-rs && python3 scripts/after-merge-cleanup.py <N>
    python3 scripts/after-merge-cleanup.py <N> [--dry-run] [--no-fetch]

User directive 2026-12-02, verbatim: "90 older worktrees. Damn. We really really really really
really need to get in a better habit of tracking these and deleting them when we are done".

It reads the PR (`gh pr view <N>`), refuses unless it is `MERGED`, fetches origin/main so the merge
commit is there, and removes every worktree other than the main checkout that has the PR's head
branch checked out, then deletes the local branch when it is fully merged. The refusals are
scripts/worktree-ledger.py's, minus its 24 h rule (the PR merged minutes ago, so the tree was
touched minutes ago): a worktree with uncommitted files, with commits that neither origin/main nor
the merged PR holds, with a live process inside, with a live lock or with a worktree inside it that
cannot go is kept, and the reason is printed. The lock the Agent tool puts on an `isolation:
worktree` agent's tree names the main session's pid and lasts as long as that session; it does not
count as live once the agent has finished (worktree-ledger.py's `agent_lock_finished`).

It also brings the local `main` up to origin/main, by fast-forward only (worktree-ledger.py's
`fast_forward_main`; user words: "you have told me to review a lot of work but your agent isn't
using it because you never pull main"). Not checked out anywhere, only the ref moves (`git fetch .
refs/remotes/origin/main:refs/heads/main`, which git refuses unless it fast-forwards); checked out
in a worktree, that tree moves with `git merge --ff-only` only when `git status --porcelain` is
empty. A dirty tree or a diverged `main` is left as it is, and the output says why. It never forces
and never resets.

Exit 0: removed, or no worktree held the branch, and local main is current. Exit 1: a worktree was
kept; finish, push or delete what it holds. Exit 2: the PR is not merged or could not be read.
Exit 3: nothing was kept, but local main could not be fast-forwarded (dirty or diverged).

The Stop guard `.cupcake/policies/claude/merged_pr_worktree.rego` (`ER-EFFECTS-MERGED-PR-WORKTREE`)
halts a turn that merged a PR, or says one merged, while that PR's worktree still exists and this
script has not been run for it in the session.
"""
from __future__ import annotations

import argparse
import importlib.util
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load_ledger():
    spec = importlib.util.spec_from_file_location("worktree_ledger", HERE / "worktree-ledger.py")
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    sys.modules["worktree_ledger"] = mod  # dataclasses resolve their module through sys.modules
    spec.loader.exec_module(mod)
    return mod


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("pr", help="pull request number (#N accepted)")
    ap.add_argument("--repo", default=None, help="any checkout of the repository (default: this one)")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--no-fetch", action="store_true")
    a = ap.parse_args(argv)
    num = a.pr.lstrip("#")
    if not num.isdigit():
        print(f"after-merge-cleanup: {a.pr!r} is not a PR number", file=sys.stderr)
        return 2
    ledger = load_ledger()
    repo = a.repo or ledger.default_repo()
    code, lines = ledger.after_merge(repo, int(num), dry_run=a.dry_run, fetch=not a.no_fetch)
    for line in lines:
        print(line)
    return code


if __name__ == "__main__":
    sys.exit(main())
