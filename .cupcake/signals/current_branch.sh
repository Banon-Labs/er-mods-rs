#!/usr/bin/env bash
# Cupcake signal: current_branch
#
# Consumed by `.cupcake/policies/claude/git_block_main_commit.rego` and `git_block_main_push.rego`,
# which deny on `main` and on an empty answer. Prints the branch of the checkout cupcake runs in.
#
# While that checkout is in the middle of a rebase, HEAD is detached and `git branch
# --show-current` prints nothing, so a commit there was refused even when the branch being rebased
# was not main. Git keeps that branch in `<git dir>/rebase-merge/head-name` (`rebase -i`, the
# default merge backend) or `<git dir>/rebase-apply/head-name` (the apply backend), as
# `refs/heads/<branch>`; it is printed then, `main` included, so the guards still deny a rebase of
# main. A detached HEAD with no rebase, or a rebase of a detached HEAD (head-name `detached HEAD`),
# still prints nothing (2026-12-03, session 9853a628).
#
# `CUPCAKE_CURRENT_BRANCH_OVERRIDE`, when non-empty, is printed instead, for the regression tests.
set -uo pipefail

# Drain stdin: cupcake writes the whole event before it reads stdout (see worktree_branches.sh).
# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
[ -t 0 ] || cat >/dev/null

if [ -n "${CUPCAKE_CURRENT_BRANCH_OVERRIDE:-}" ]; then
    printf '%s' "$CUPCAKE_CURRENT_BRANCH_OVERRIDE"
    exit 0
fi

branch="$(git branch --show-current 2>/dev/null)" || branch=""
if [ -z "$branch" ]; then
    for state in rebase-merge rebase-apply; do
        file="$(git rev-parse --path-format=absolute --git-path "$state/head-name" 2>/dev/null)" || continue
        [ -n "$file" ] && [ -f "$file" ] || continue
        name=""
        IFS= read -r name <"$file" || true
        case "$name" in
        *[[:space:]]*) ;;
        refs/heads/?*) branch="${name#refs/heads/}" ;;
        esac
        break
    done
fi
printf '%s' "$branch"
exit 0
