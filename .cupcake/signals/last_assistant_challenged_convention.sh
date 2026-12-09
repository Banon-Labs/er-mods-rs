#!/usr/bin/env bash
# Cupcake signal: last_assistant_challenged_convention
#
# Scans the most recently completed assistant turn and emits one facts line when that turn answered
# a challenge to one of its own choices with prose instead of a diff:
#
#   CHALLENGEFACTS|challenge=..|defence=..|changed=..|blocked=..|asked=..|pivot=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# A second-person challenge to one of the agent's own choices ("Do you crutch on 1.16.2 addresses
# for a specific reason?") is a correction; a turn that answers with justification owes a diff.
#
# Exemptions:
#   changed -- the turn wrote something or dispatched an agent to; any edit clears it.
#   blocked -- a dependency the agent cannot dissolve (a credential, sudo, a live game, a guard
#              refusal, a missing tool); "I need X before I can do Y" is not one.
#   asked   -- the user explicitly asked for an explanation; a bare question mark does not count.
#
# Fenced, backticked and double-quoted spans are stripped; single-quoted spans stay, since a
# challenge can sit around them. Turn scan from `scripts/cupcake_turn_scan.py`, classification from
# `scripts/cupcake_challenged_convention.py`.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_challenged_convention.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_challenged_convention stop_signal 2>/dev/null || true
