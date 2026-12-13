#!/usr/bin/env bash
# Cupcake signal: pr_title_check
#
# Consumed by `.cupcake/policies/claude/gh_pr_title_conventional.rego`. For a Bash command that
# names `gh pr create` or `gh pr edit`, prints `PRTITLE<TAB>ok<TAB><title>` or
# `PRTITLE<TAB>refused<TAB><title>` and the checker's message under it, for every value a
# `--title`/`-t` flag in the command could set. The verdict is scripts/conventional-commit-subject.py,
# the script CI's `pr-title` job runs; the collection lives in `scripts/cupcake_pr_title_check.py`.
#
# Fails open: a missing reader, a crash or a timeout prints nothing, and the policy allows.
set -uo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || exit 0
reader="$repo_root/scripts/cupcake_pr_title_check.py"
[ -f "$reader" ] || exit 0

# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
[ -t 0 ] && exit 0
event="$(cat)"

# Only a command naming `pr` and one of the two verbs can set a PR title; skip the python start
# for everything else.
case "$event" in
*pr*create* | *pr*edit*) ;;
*) exit 0 ;;
esac

# The rulebook entry gives this script 5 s, and a dropped signal is an allow.
printf '%s' "$event" | timeout 4.5 python3 "$reader" --signal 2>/dev/null || true
exit 0
