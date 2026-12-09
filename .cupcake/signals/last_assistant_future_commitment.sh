#!/usr/bin/env bash
# Cupcake signal: last_assistant_future_commitment
#
# Scans the most recently completed assistant turn and emits one facts line when that turn ended on
# work that had not happened:
#
#   FUTUREFACTS|commit=..|actionclass=..|timemarker=..|acted=..|blocked=..|planasked=..|deferred=..
#            |conditional=..|delegation=..|reported=..|instructed=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# Two shapes, one transcript walk:
#   commit     -- a first-person future promise closing the turn ("Next run I'll build this in and
#                 re-attach Frida ..."), which the promise signal exempts as a handoff to "next
#                 run" or as carried by an unrelated running job. Convicted by whether the turn made
#                 a tool call of the class the promise names.
#   delegation -- a just-dispatched agent's contents described as delivered; the caller knows
#                 nothing of its results until the completion notification.
#
# Exemptions:
#   acted       -- the turn already did work of the promised class (an Edit keeps no promise to
#                  rebuild); every branch is generous.
#   blocked     -- a dependency outside the agent's reach (the user's observation or decision, a
#                  credential, a login, a purchase, an instruction to stop); not "blocked on the user".
#   planasked   -- the user asked what the plan is; a bare question mark does not count.
#   deferred    -- the work waits on something this turn started.
#   conditional -- a decision the user has not made (that is ER-EFFECTS-NO-ZERO-INFORMATION-STOP's)
#                  or a contingency not yet due.
#   reported    -- the delegate's completion notification is in the transcript.
#   instructed  -- the sentence describes what was asked of the delegate.
#
# Fenced, backticked and double-quoted spans are stripped; only the last two sentences of the
# closing prose are read. Turn scan from `scripts/cupcake_turn_scan.py`, classification from
# `scripts/cupcake_future_commitment.py`.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_future_commitment.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_future_commitment stop_signal 2>/dev/null || true
