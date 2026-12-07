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
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_one_question stop_signal 2>/dev/null || true
