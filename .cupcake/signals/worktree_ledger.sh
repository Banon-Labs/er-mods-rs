#!/usr/bin/env bash
# Cupcake signal: worktree_ledger
#
# One line for the start of every session: how many of this repository's worktrees, idle for 7
# days or more, scripts/worktree-ledger.py last judged removable (clean, nothing unmerged, no live
# process) and how many hold uncommitted or unmerged work to review. Read from the ledger's cache
# (<git common dir>/worktree-ledger/inventory.json), never measured here: a full inventory runs
# `git status` in every worktree, 9 s for 275 of them (measured 2026-12-02). A cache older than
# 6 h, or none, starts a detached `worktree-ledger.py --refresh` for the next session. Empty when
# nothing is a week old, and when no inventory has been taken yet.
#
# Read by worktree_ledger_context.rego on SessionStart. User directive 2026-12-02, verbatim: "90
# older worktrees. Damn. We really really really really really need to get in a better habit of
# tracking these and deleting them when we are done".
#
# Discovered, so cupcake gives it 5 s; the read is capped at 4 s and fails open (prints nothing).
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
if [ ! -t 0 ]; then
	timeout 2 cat >/dev/null 2>&1 || true
fi
timeout 4 python3 "$CUPCAKE_SIGNAL_REPO_ROOT/scripts/worktree-ledger.py" --repo "$CUPCAKE_SIGNAL_REPO_ROOT" --context 2>/dev/null || true
