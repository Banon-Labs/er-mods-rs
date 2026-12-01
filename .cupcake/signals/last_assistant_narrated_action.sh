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
# A turn that kept going past its last prose exits below, and the narration must be the final
# sentence of the closing prose. Fenced code is folded to one placeholder; backticked and
# double-quoted spans are stripped. Turn scan from `scripts/cupcake_turn_scan.py`, classification
# from `scripts/cupcake_narrated_action.py`.
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
export CUPCAKE_SIGNAL_REPO_ROOT
# The hook event on stdin names this session's transcript; see cupcake_turn_scan.hook_transcript.
CUPCAKE_SIGNAL_EVENT=""
if [ ! -t 0 ]; then
	CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat 2>/dev/null || true)"
fi
export CUPCAKE_SIGNAL_EVENT
python3 - <<'PY' 2>/dev/null || true
import os, sys

sys.path.insert(0, os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."), "scripts"))
try:
    import cupcake_turn_scan as scan
    import cupcake_narrated_action as na
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
events = scan.load_events(path)
turns = scan.split_turns(events)
turn = scan.last_text_turn(turns)
if turn is None:
    sys.exit(0)

# A turn that kept going past its last prose did not end on that prose, so its narration sat between
# two tool calls and is exactly the shape this rule must never touch.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)

runs = turn.text_runs
if not runs:
    sys.exit(0)
closing = runs[-1]

found = na.narrated_action(closing)
if not found:
    sys.exit(0)
narration, action_class, shape = found

print(
    "NARRATIONFACTS|narration={}|actionclass={}|shape={}|reported={}|banner={}|blocked={}".format(
        narration,
        action_class,
        shape,
        int(na.reported_outcome(closing)),
        int(na.launch_banner(closing)),
        int(na.externally_blocked(closing)),
    )
)
PY
