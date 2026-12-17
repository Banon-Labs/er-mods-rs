#!/usr/bin/env bash
# Cupcake signal: last_assistant_negated_opener
#
# Emits one facts line when the most recently completed assistant turn answered the user's
# what/how/why/which question by opening its closing message with Nothing or None, and the question
# was not about change or absence:
#
#   NEGOPENER|kind=nonevent|question=..|opener=..
#
# or, when the prompt holds any question and the closing message opens by conceding or negating
# the point ("It isn't ...", "That was not ..."):
#
#   NEGOPENER|kind=concession|question=..|opener=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal). The turn it was written
# from (2026-11-10): "What does this mean to me?" answered by "Nothing in the game changed." -- a
# non-event nobody had asked about, ahead of the answer. The classification and its history live in
# `scripts/cupcake_negated_opener.py` (`--selftest`); transcript discovery and turn bucketing come
# from `scripts/cupcake_turn_scan.py`, as for the other Stop signals.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_negated_opener.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_negated_opener stop_signal 2>/dev/null || true
