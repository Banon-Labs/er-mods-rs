#!/usr/bin/env bash
# Cupcake signal: ci_state_for_branch
#
# Consumed by:
#   * no_false_ci_green (UserPromptSubmit): puts the measured CI state of the current branch's PR
#     into context before the next answer is composed, so "green" / "passing" / "CI is clean" can
#     only be written when it is true.
#
# Why this exists
#
# 2026-09-03: an answer described a pull request as "pushed, green, and now carries the retraction"
# while `gh pr checks` reported `check  pending`. The word came from a local `scripts/check.sh` run
# that had exited 0 minutes earlier, and it silently became a claim about CI. The user reads "green"
# as "safe to merge", which is exactly the decision it is not safe to make from a local gate: local
# check.sh and GitHub CI are different job sets, and a push can be seconds old with nothing having
# run yet. Their words: "saying it is 'green' while CI is not passing on the latest push is
# objectively false."
#
# What it emits
#
#   CISTATE:<branch>:<pr number>:<verdict>:<summary>
#
# where verdict is one of pass / pending / fail / NOPR / unknown, and summary is a compact
# `name=state` list. Nothing is emitted when there is no repo, no gh, or no PR -- an absent signal
# must never be read as an assertion about CI.
#
# The verdict is `cupcake_ci_running_claim.ci_verdict`, the same reduction the mergeable Stop guard
# (`last_assistant_mergeable_claim.sh`) uses: `PASS` only when every row that ran is `SUCCESS`. A
# skipped or neutral job is reported in the summary but never decides the verdict, or a PR whose
# only relevant job skipped would read as pass on the strength of a job that never ran.
#
# Why it is safe to run every PROMPT: one `gh pr checks` against the current branch, bounded to a
# few seconds, and it fails open on every error path. It does not push, edit, merge or comment.
set -uo pipefail

command -v gh >/dev/null 2>&1 || exit 0
command -v git >/dev/null 2>&1 || exit 0

branch="$(git branch --show-current 2>/dev/null)" || exit 0
[ -n "$branch" ] || exit 0

# --json keeps this parseable; `gh pr checks` exits non-zero when anything is failing or pending,
# so the exit code is deliberately ignored and the verdict comes from the rows themselves.
rows="$(gh pr checks "$branch" --json name,state 2>/dev/null)" || rows=""
if [ -z "$rows" ]; then
  number="$(gh pr view "$branch" --json number -q .number 2>/dev/null)" || number=""
  if [ -z "$number" ]; then
    printf 'CISTATE:%s:0:NOPR:no pull request for this branch' "$branch"
  else
    printf 'CISTATE:%s:%s:UNKNOWN:gh returned no check rows' "$branch" "$number"
  fi
  exit 0
fi

number="$(gh pr view "$branch" --json number -q .number 2>/dev/null)" || number="0"

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
verdict="$(printf '%s' "$rows" | python3 "$repo_root/scripts/cupcake_ci_running_claim.py" --ci-verdict --summary 2>/dev/null)" || verdict=""
[ -n "$verdict" ] || verdict="UNKNOWN:the verdict helper did not answer"
printf 'CISTATE:%s:%s:%s\n' "$branch" "${number:-0}" "$verdict"
