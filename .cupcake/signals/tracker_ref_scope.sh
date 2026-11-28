#!/usr/bin/env bash
# Cupcake signal: tracker_ref_scope
#
# Consumed by `.cupcake/policies/claude/edit_no_tracker_refs_guard.rego`. For a Write, Edit or
# MultiEdit, prints `SCANNED<TAB><path>` when `scripts/check-no-tracker-refs.py` would read the file
# (inside a checkout of this repository, tracked or not ignored) and `UNSCANNED<TAB><why>` when it
# never would (a scratchpad commit message, /tmp, an ignored file). The judgement and the
# 2026-11-26 refusal behind it live in `scripts/cupcake_tracker_ref_scope.py`.
#
# Fails open: a missing reader, a crash or a timeout prints nothing, and the policy allows.
set -uo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || exit 0
reader="$repo_root/scripts/cupcake_tracker_ref_scope.py"
[ -f "$reader" ] || exit 0

# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
[ -t 0 ] && exit 0
event="$(cat)"

# Only an event that names a file can be judged; skip the python start for the rest.
case "$event" in
*'"file_path"'* | *'"path"'*) ;;
*) exit 0 ;;
esac

printf '%s' "$event" | timeout 4 python3 "$reader" 2>/dev/null || true
exit 0
