#!/usr/bin/env bash
# Cupcake signal: last_assistant_unmeasured_estimate
#
# Emits one facts line when the most recently completed assistant turn closed on a message that
# forecasts how long or how costly work or a run will be with no measured number behind it:
#
#   UNMEASURED|kind=effort|forecast=..     development effort, or a size word where a number goes
#   UNMEASURED|kind=runtime|forecast=..    a run's duration, and no measured timing in the message
#
# A clean turn emits nothing (fail-open, like every neighbouring signal). Written from 2026-11-09:
# "it's nearly free ... a few seconds on top of a kit run ... roughly 20 to 30 minutes", with nothing
# timed, for runs that then took 6,863 to 12,716 s. The classification and its history live in
# `scripts/cupcake_unmeasured_estimate.py` (`--selftest`, `--replay`); the reasoning is in
# docs/agents/runtime-evidence.md, "Forecasts of time and effort are claims, cited or not made";
# transcript discovery and turn bucketing come from `scripts/cupcake_turn_scan.py`.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_unmeasured_estimate stop_signal 2>/dev/null || true
