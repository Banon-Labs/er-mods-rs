#!/usr/bin/env bash
# Cupcake signal: last_assistant_one_question
#
# Emits one facts line when the most recently completed assistant turn closed on a message that asks
# the user more than one question, or puts a statement before or after the one question it asks:
#
#   ONEQ|kind=many|count=..|first=..|statement=
#   ONEQ|kind=preamble|count=1|first=..|statement=..
#   ONEQ|kind=trailing|count=1|first=..|statement=..
#   ONEQ|kind=bare|count=1|first=..|statement=
#
# `bare` is one question with fewer than two answer options under it, or none marked recommended
# (the same day: "I'm asking a lot of questions I would have hoped would have already been answered
# by the initial investigation").
#
# A clean turn emits nothing (fail-open, like every neighbouring signal). The turn it was written
# from (2026-12-02): a closing message put eight decision questions to the user in one table. The
# user: "Give me one question at a time", refined to "Give me one question at a time without a
# statement proceeding it". The classification lives in `scripts/cupcake_one_question.py`
# (`--selftest`); transcript discovery and turn bucketing come from `scripts/cupcake_turn_scan.py`,
# as for the other Stop signals.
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
    import cupcake_one_question as oneq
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

# A turn that kept going past its last prose did not end on that prose.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)

runs = turn.text_runs
if not runs:
    sys.exit(0)

found = oneq.verdict(runs[-1])
if not found:
    sys.exit(0)
kind, qs, statement = found


def field(s):
    return " ".join(s.replace("|", "/").split())[:200]


print("ONEQ|kind={}|count={}|first={}|statement={}".format(
    kind, len(qs), field(qs[0]), field(statement)))
PY
