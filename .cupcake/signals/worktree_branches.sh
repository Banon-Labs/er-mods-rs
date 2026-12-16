#!/usr/bin/env bash
# Cupcake signal: worktree_branches
#
# Consumed by `.cupcake/policies/claude/git_block_main_commit.rego` and `git_block_main_push.rego`.
# Prints `git worktree list --porcelain` for the checkout cupcake runs in, followed by the same
# listing from the repository behind every `git -C <path>` target in the pending command, so a
# commit into a non-main worktree of another repository resolves from that repository's own git
# (2026-12-01: a worktree of /home/banon/.config/cupcake was denied from an er-mods-rs session).
# The reader is `scripts/cupcake_worktree_branches.py`; its docstring says what it looks up.
#
# `CUPCAKE_WORKTREE_BRANCHES_OVERRIDE`, when non-empty, is printed instead of everything, for the
# regression tests.
#
# Fails closed: the guards admit a `git -C` target only when a printed block names it on a non-main
# branch, so a missing reader, a crash or a timeout leaves those commits and pushes denied. When the
# reader cannot run, the session checkout's own listing is still printed, as before 2026-12-01.
set -uo pipefail

# Drain stdin first, into a variable: cupcake writes the whole event before it reads stdout, and a
# 288 KB event with 32 KB of porcelain filled both pipes and deadlocked (measured 2026-10-05).
# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
event=""
[ -t 0 ] || event="$(cat)"

if [ -n "${CUPCAKE_WORKTREE_BRANCHES_OVERRIDE:-}" ]; then
    printf '%s' "$CUPCAKE_WORKTREE_BRANCHES_OVERRIDE"
    exit 0
fi

own() { git worktree list --porcelain 2>/dev/null || true; }

# Nearly every Bash call names no `git -C`; skip the python start for those.
case "$event" in
*-C*) ;;
*) own; exit 0 ;;
esac

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || repo_root=""
reader="$repo_root/scripts/cupcake_worktree_branches.py"
if [ -n "$repo_root" ] && [ -f "$reader" ]; then
    # `CUPCAKE_WORKTREE_BRANCHES_TIMEOUT` (seconds, default 2.5) is raised by the regression tests:
    # under a loaded pre-push the reader outran 2.5 s and the fallback listing failed the test.
    if out="$(printf '%s' "$event" | timeout "${CUPCAKE_WORKTREE_BRANCHES_TIMEOUT:-2.5}" python3 "$reader" 2>/dev/null)"; then
        printf '%s' "$out"
        exit 0
    fi
fi
own
exit 0
