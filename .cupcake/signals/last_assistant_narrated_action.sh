#!/usr/bin/env bash
# Cupcake signal: last_assistant_narrated_action
#
# Scans the most recently completed assistant turn and emits one facts line when that turn ended by
# narrating the action it was taking instead of by having taken it:
#
#   NARRATIONFACTS|narration=..|actionclass=..|shape=..|reported=..|banner=..|blocked=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# Narrations such as "Re-running it now without the cap.", "Bringing it up to read the pointer
# chain live:", or ", and I'm starting on that now." after a comma (`TRAILING_FIRST_PERSON_RE` in
# scripts/cupcake_narrated_action.py). A bare participle names no future, so the future-commitment
# signal misses it, and its verbs are outside the promissory closer's code-change family.
#
# Exemptions:
#   reported -- the narration carries or is followed by something measured (a number with a unit,
#               an exit code, a hash, an address, a path, a file name, a fenced output block).
#   banner   -- the launch or teardown banner AGENTS.md describes before a game launch.
#   blocked  -- a dependency the agent cannot dissolve (the user's observation or decision, a
#               credential, sudo, a login, a purchase, a guard refusal, an instruction to stop).
#
# A turn that kept going past its last prose emits nothing, and the narration must be the final
# sentence of the closing prose. Fenced code is folded to one placeholder; backticked and
# double-quoted spans are stripped. Turn scan from `scripts/cupcake_turn_scan.py`, classification
# from `scripts/cupcake_narrated_action.py`.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_narrated_action.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_narrated_action stop_signal 2>/dev/null || true
