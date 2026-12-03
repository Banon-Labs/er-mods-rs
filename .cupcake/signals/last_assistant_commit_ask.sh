#!/usr/bin/env bash
# Cupcake signal: last_assistant_commit_ask
#
# Emits one facts line when the closing message of the last assistant turn reports finished work as
# uncommitted, the trees it names really hold uncommitted changes (or it names none), and it does
# not hand the user `authorize commit` on a line of its own:
#
#   COMMITASK|pending=1. <worktree, path or branch> (<state>); 2. ...|sentence=..
#
# `pending` lists what is waiting in the order the message names it, so the halt can state the
# order the commits go in. A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# User correction 2026-12-02, verbatim: "NOW I know why work is getting lost: \"the fix is
# uncommitted\" and you don't ask me to authorize commits on ANYTHING pending". The classification,
# the tree measurement and their history live in `scripts/cupcake_commit_ask.py` (`--selftest`,
# `--replay`); transcript discovery and turn bucketing come from `scripts/cupcake_turn_scan.py`, as
# for the other Stop signals. `CUPCAKE_COMMIT_ASK_TREE_STATE` pins the measurement for fixtures.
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
    import cupcake_commit_ask as ask
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
verdict = ask.judge_events(scan.load_events(path))
if verdict is None:
    sys.exit(0)
print(ask.facts_line(verdict))
PY
