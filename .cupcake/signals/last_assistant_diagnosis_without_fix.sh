#!/usr/bin/env bash
# Cupcake signal: last_assistant_diagnosis_without_fix
#
# Scans the most recently completed assistant turn and emits one facts line when that turn ended by
# explaining a defect it did not fix.
#
#   DIAGFACTS|diagnosis=..|fixed=..|asked=..|blocked=..|promise=..|edited=..|handback=..
#            |handbackkind=..|userneed=..|didwork=..|extblocked=..|carried=..|unread=..
#            |consulted=..|future=..|deferral=..|committed=..
#
# Emitted when any shape was found; a clean turn emits empty (fail-open).
#
# Shapes that share one transcript walk, scrubber and exemptions:
#   diagnosis -- a defect named in the closing prose; `fixed` is a file write after that sentence
#                in the same turn. Reads and greps build a diagnosis; only a write is the fix.
#   promise   -- the subjectless-gerund closer ("Fixing both: bypass the union ..."), which commits
#                nobody and so passes the first-person promise signal. A closer is last in the turn,
#                so it reads `edited`, a write anywhere in the turn.
#   handback, unread, deferral, unfixed, unchecked -- described at their sections in
#                scripts/cupcake_diagnosis_without_fix.py.
#
# Exemptions where explaining is the deliverable: `asked` (the prompt asked a question; broad on
# purpose) and `blocked` (a real dependency, or waiting on the user).
#
# Fenced code, backtick spans and double-quoted spans are stripped first, so quoting a phrase
# cannot trip it. Transcript discovery and turn bucketing come from `scripts/cupcake_turn_scan.py`,
# shared with the neighbouring signals. Fail-open (empty output) on any error.
set -uo pipefail
# The program is scripts/cupcake_diagnosis_without_fix.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_diagnosis_without_fix 2>/dev/null || true
