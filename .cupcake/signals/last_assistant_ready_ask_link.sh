#!/usr/bin/env bash
# Cupcake signal: last_assistant_ready_ask_link
#
# Emits one facts line when the closing message of the last assistant turn asks the user to mark a
# pull request ready, or says it is waiting on them to, and leaves a PR it names without either its
# https://github.com/<owner>/<repo>/pull/<N> link in that message or an open kitty split
# (scripts/kitty-user-command.py) holding `gh pr ready <N>`:
#
#   READYASK|prs=..|links=..|sentence=..
#
# `links` carries each missing PR's link when one appears anywhere in the session, so the halt can
# hand it back. A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# User correction 2026-12-01, verbatim: "waiting for you to provide me links to PRs you want made
# ready or a kitty tab/split that has the command prefilled and for me to not have to remind you of
# this ever again". The classification and its history live in `scripts/cupcake_ready_ask_link.py`
# (`--selftest`, `--replay`); transcript discovery and turn bucketing come from
# `scripts/cupcake_turn_scan.py`, as for the other Stop signals.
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
    import cupcake_ready_ask_link as ready
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
events = scan.load_events(path)
turn = scan.last_text_turn(scan.split_turns(events))
if turn is None or not turn.text_runs:
    sys.exit(0)
# A turn that kept going past its last prose did not end on that prose.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)

verdict = ready.judge(turn.text_runs[-1], events)
if verdict is None:
    sys.exit(0)
print(ready.facts_line(verdict, events))
PY
