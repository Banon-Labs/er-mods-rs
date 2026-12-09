#!/usr/bin/env bash
# Cupcake signal: last_assistant_admission_with_defence
#
# Scans the most recently completed assistant turn and emits one facts line when that turn admitted
# not following an instruction and then, in the same closing message, diluted the admission:
#
#   ADMISSIONFACTS|admission=..|dilution=..|kind=..|table=..|solicited=..|blocked=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# An admitted omission ("I never drove an invasion myself all session") followed by dilution: a
# `because` clause excusing it, or a table and closing line arguing the user's premise was wrong.
# The stall signal's admissions are contrition about being wrong, not an omission.
#
# Exemptions:
#   solicited -- the user asked for the facts, so the correction is the deliverable; a bare
#                question mark does not count.
#   blocked   -- a dependency the agent cannot dissolve (a credential, sudo, a live game, a guard
#                refusal, a missing tool), not a consequence the agent invented.
#
# A turn that kept going past its last prose emits nothing, and the dilution must follow the
# admission in the same closing message. Fenced, backticked and double-quoted spans are stripped.
# Turn scan from `scripts/cupcake_turn_scan.py`, classification from
# `scripts/cupcake_admission_with_defence.py`.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_admission_with_defence.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_admission_with_defence stop_signal 2>/dev/null || true
