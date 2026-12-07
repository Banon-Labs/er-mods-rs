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
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_ready_ask_link stop_signal 2>/dev/null || true
