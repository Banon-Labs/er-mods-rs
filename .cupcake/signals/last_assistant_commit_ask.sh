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
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_commit_ask stop_signal 2>/dev/null || true
