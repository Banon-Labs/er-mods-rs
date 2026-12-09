#!/usr/bin/env bash
# Cupcake signal: last_assistant_mergeable_claim
#
# Consumed by:
#   * no_mergeable_without_green_ci (Stop): halts a turn that closed by calling the pull request
#     mergeable while CI is not passing.
#
# Why this exists
#
# 2026-09-11. A turn closed calling a pull request "**MERGEABLE** now -- the conflicts are gone."
# while the `check` job was `in_progress` and had never passed on that branch. `gh pr view` had
# also printed `mergeStateStatus = BLOCKED` in the same command's output -- GitHub saying the
# merge button is disabled -- and that was read past. The user's words: "gh cli says its mergable.
# That doesn't mean it is."
#
# `mergeable` is GitHub's three-way merge result: does the branch apply to the base without a
# textual conflict. It is computed from trees and knows nothing about builds, tests, or whether a
# required check has started.
#
# What it emits
#
#   MERGEABLECLAIM:<claimed>:<verdict>
#
# claimed is 1 when the turn's closing prose called the pull request mergeable, 0 otherwise.
# verdict is the measured CI state for the current branch -- `PASS` / `PENDING` / `FAIL` / `NOPR` /
# `UNKNOWN`
# -- computed by `cupcake_ci_running_claim.ci_verdict`, which ci_state_for_branch uses too. Nothing
# is emitted when the transcript
# cannot be read, so an absent signal asserts nothing.
set -uo pipefail
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"

# The CI half first, so the python only has to read the transcript. `gh pr checks` exits non-zero
# whenever anything is failing or pending, so the exit code is ignored and the verdict comes from
# the rows. Every error path leaves `UNKNOWN`, which the policy treats as not-green. git and gh read
# no stdin: the hook event is still on it, for the runner.
verdict="UNKNOWN"
if command -v gh >/dev/null 2>&1 && command -v git >/dev/null 2>&1; then
	branch="$(git branch --show-current 2>/dev/null </dev/null || true)"
	if [ -n "$branch" ]; then
		rows="$(gh pr checks "$branch" --json name,state 2>/dev/null </dev/null || true)"
		if [ -n "$rows" ]; then
			verdict="$(printf '%s' "$rows" | python3 "$root/scripts/cupcake_ci_running_claim.py" --ci-verdict 2>/dev/null || true)"
		fi
	fi
fi
[ -n "$verdict" ] || verdict="UNKNOWN"
export CUPCAKE_SIGNAL_CI_VERDICT="$verdict"

# The program is `stop_signal` in scripts/cupcake_mergeable_claim.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_mergeable_claim stop_signal 2>/dev/null || true
