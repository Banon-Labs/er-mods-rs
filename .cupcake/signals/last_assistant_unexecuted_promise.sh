#!/usr/bin/env bash
# Cupcake signal: last_assistant_unexecuted_promise
#
# Consumed by:
#   * no_unexecuted_promise (Stop): halts turn-end when the turn ended on a first-person promise to do
#     something, and nothing in the world is going to do it.
#
# User directive 2026-08-22: a turn must not end on "I'll <action>" with nothing running and no
# handoff to the user.
#
# The violation is four facts together:
#   1. the final prose block holds a first-person commitment to a concrete action ("I'll re-run
#      the gate", "let me check the offsets", the bare present continuous "I'm closing it");
#   2. no tool_use follows that prose;
#   3. nothing carries it: no watcher (detached shell, Monitor, SendMessage) started this turn, and
#      no live job the promise waits on ("once it lands"); an unrelated game session is not cover;
#   4. no handoff to the user (a question, a blocker, "once you've X", "next session").
# Emitted as  PROMISE:<before>:<after>:<the offending sentence>  ; empty when the turn is clean.
#
# BURIED:<before>:<after>:<sentence> is a handoff the reader never reaches: fact 4 holds, but the
# promising sentence is not the first. <before>/<after> are the characters of prose around it.
#
# Biased toward not firing: only the final prose block is scanned; the verb must be on a
# concrete-action allowlist (no stance verbs, verbs the message fulfils itself, hedges or
# negations); quoted, backticked and fenced spans are stripped. The shared classification comes
# from scripts/cupcake_turn_scan.py. Fail-open (empty output) on any error.
set -uo pipefail
# The program is scripts/cupcake_unexecuted_promise.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_unexecuted_promise 2>/dev/null || true
