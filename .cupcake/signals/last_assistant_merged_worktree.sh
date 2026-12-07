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
# PR's state and head branch. Every other turn answers from the transcript alone.
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
export CUPCAKE_SIGNAL_REPO_ROOT
CUPCAKE_SIGNAL_EVENT=""
if [ ! -t 0 ]; then
	CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat 2>/dev/null || true)"
fi
export CUPCAKE_SIGNAL_EVENT
timeout 13 python3 - <<'PY' 2>/dev/null || true
import os, sys

root = os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", ".")
sys.path.insert(0, os.path.join(root, "scripts"))
try:
    import cupcake_turn_scan as scan
    import cupcake_merged_worktree as merged
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
events = scan.load_events(path)
turn = scan.last_text_turn(scan.split_turns(events))
if turn is None or not turn.text_runs:
    sys.exit(0)
verdict = merged.judge(turn, events, root)
if verdict is None:
    sys.exit(0)
print(merged.facts_line(verdict))
PY
