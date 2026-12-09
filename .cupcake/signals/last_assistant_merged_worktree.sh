#!/usr/bin/env bash
# Cupcake signal: last_assistant_merged_worktree
#
# Emits one facts line when the last assistant turn merged a pull request (`gh pr merge <N>` that
# did not error) or its closing message says one merged, the PR is `MERGED` on GitHub, a worktree
# other than the main checkout still has its head branch checked out, and the session never ran
# `scripts/after-merge-cleanup.py <N>`:
#
#   MERGEDWT|prs=#<N>|commands=python3 scripts/after-merge-cleanup.py <N>|worktrees=#<N>: <path> (<branch>)
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# User directive 2026-12-02, verbatim: "90 older worktrees. Damn. We really really really really
# really need to get in a better habit of tracking these and deleting them when we are done". The
# classification lives in `scripts/cupcake_merged_worktree.py` (`--selftest`); transcript discovery
# and turn bucketing come from `scripts/cupcake_turn_scan.py`, as for the other Stop signals.
#
# Registered in .cupcake/rulebook.yml for the timeout: a turn that merged asks `gh pr view` for the
# PR's state and head branch. Every other turn answers from the transcript alone. The whole run,
# reading the hook event included, is capped at 13 s, inside the rulebook's 15.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_merged_worktree.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
timeout 13 python3 "$root/scripts/cupcake_stop_signal.py" cupcake_merged_worktree stop_signal 2>/dev/null || true
