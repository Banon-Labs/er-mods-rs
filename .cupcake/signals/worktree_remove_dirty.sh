#!/usr/bin/env bash
# Cupcake signal: worktree_remove_dirty
#
# Consumed by `.cupcake/policies/claude/no_force_remove_dirty_worktree.rego`. For a Bash command
# that runs `git ... worktree remove` with `-f`/`--force`, prints `WTDIRTY<TAB><path><TAB><count>`
# and the first 20 untracked, modified or target/ output files under it when the worktree holds
# any, `WTUNCHECKED<TAB><path><TAB><reason>` when the check could not run, and nothing otherwise.
# The parsing, the check and the 2026-12-03 incident behind it (`git worktree remove --force
# .worktrees/roar-build` after a check of tracked changes only) live in
# `scripts/cupcake_worktree_remove_dirty.py`.
#
# Fails open: a missing reader, a crash or a timeout prints nothing, and the policy allows.
set -uo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || exit 0
reader="$repo_root/scripts/cupcake_worktree_remove_dirty.py"
[ -f "$reader" ] || exit 0

# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
[ -t 0 ] && exit 0
event="$(cat)"

# Only a command naming both words can remove a worktree; skip the python start for the rest.
case "$event" in
*worktree*remove*) ;;
*) exit 0 ;;
esac

# The reader keeps its own work under 14 s (`git status` capped at 12 s); the rulebook entry
# gives this script 17 s.
printf '%s' "$event" | timeout 15 python3 "$reader" --signal 2>/dev/null || true
exit 0
