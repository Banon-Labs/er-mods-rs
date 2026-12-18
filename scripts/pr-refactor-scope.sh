#!/usr/bin/env bash
# Decide whether a PR is in scope for the DLL byte-identity gate
# (.github/workflows/refactor-byte-identical.yml).
#
# In scope when the branch name contains "refactor", or the PR title has the
# word "move" or "refactor" -- matched case-insensitively.
#
# The title is matched by word, not by substring: it is split on every
# character that is not a letter or digit, and a PR is in scope when one of the
# pieces is move, moves, moved, moving, refactor, refactors, refactored or
# refactoring. The split also covers the Conventional Commits type
# (`refactor(scope): ...`, `refactor: ...`, `refactor!: ...`). Substring matching
# put "remove", "removal" and "movement" titles in scope as moves, so a PR
# titled "...: remove the dead seam" ran the gate. The branch name keeps its
# substring match: no English word other than refactor's own forms contains
# "refactor", so it has no such false hit.
#
# Lives here rather than inline in the workflow for two reasons: the matching is
# then unit-testable (scripts/test-pr-refactor-scope.sh), and the PR title --
# attacker-controlled text on a `pull_request` event -- is read from the
# environment instead of being interpolated into a script body by Actions.
#
# Input  (environment): EVENT_NAME, PR_TITLE, HEAD_BRANCH
# Output (stdout, and appended to $GITHUB_OUTPUT when set):
#     run=true|false
#     reason=<human-readable>
set -euo pipefail

event="${EVENT_NAME:-}"
title=$(printf '%s' "${PR_TITLE:-}" | tr '[:upper:]' '[:lower:]')
branch=$(printf '%s' "${HEAD_BRANCH:-}" | tr '[:upper:]' '[:lower:]')

run=false
reason="not a refactor/move PR"

if [ "$event" = "workflow_dispatch" ]; then
	run=true
	reason="manual dispatch"
else
	case "$branch" in
	*refactor*)
		run=true
		reason="branch name contains 'refactor'"
		;;
	esac
	if [ "$run" = false ]; then
		# set -f: the title is attacker-controlled, so its words must not glob.
		set -f
		for word in $(printf '%s' "$title" | tr -c 'a-z0-9' ' '); do
			case "$word" in
			refactor | refactors | refactored | refactoring | move | moves | moved | moving)
				run=true
				reason="PR title has the word '$word'"
				break
				;;
			esac
		done
		set +f
	fi
fi

printf 'run=%s\n' "$run"
printf 'reason=%s\n' "$reason"
if [ -n "${GITHUB_OUTPUT:-}" ]; then
	printf 'run=%s\n' "$run" >>"$GITHUB_OUTPUT"
	printf 'reason=%s\n' "$reason" >>"$GITHUB_OUTPUT"
fi
