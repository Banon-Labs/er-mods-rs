#!/usr/bin/env bash
# Cupcake signal: last_assistant_ready_merge_checks
#
# Emits one facts line when the closing message of the last assistant turn promises that a pull
# request merges (or merge-when-ready acts) once the user marks it ready, and does not say what the
# PR's CI checks still have to do, judged against the checks `gh pr checks` measures:
#
#   READYMERGE|prs=..|checks=..|sentence=..
#
# A PR whose checks all passed needs no such words. When gh cannot answer, the text alone decides.
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# User correction, verbatim: "I marked as ready and nothing happened. You lied because CI checks
# didn't run yet". The classification lives in `scripts/cupcake_ready_merge_checks.py`
# (`--selftest`, `--replay`, `--judge`). Registered in `.cupcake/rulebook.yml` for its timeout: it
# asks gh once per PR, in parallel, capped at 6 s in all.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_ready_merge_checks stop_signal 2>/dev/null || true
