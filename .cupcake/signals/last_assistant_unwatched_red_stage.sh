#!/usr/bin/env bash
# Cupcake signal: last_assistant_unwatched_red_stage
#
# Emits `UNWATCHEDRED:<task id> (<suite>: <command>) => Monitor with timeout_ms 1800000: <monitor
# command>; ...` when the turn is ending while a background `git push` (whose pre-push hook runs
# the check suite), a hand-run pre-push hook or a full check.sh is still running and no
# still-running Monitor follows its output through a filter that passes `RED`. Empty otherwise
# (fail-open).
#
# User words 2026-11-25: "It would be wise, and prudent, to not wait until all checks pass before
# addressing any one of the failing reds in each future case
# `>>> stage policy RED (exit 1) 1702s /run/user/1000/er-mods-rs-pre-push/6abca54e80d19a080c8579b188175fa73d210e01/policy.log`". The push
# had a kitty split tailing it and nothing that woke the agent, so the red waited for the push's
# completion notification, after every other stage.
#
# The judgement is `scripts/cupcake_red_stage_watch.py` (`--selftest`), over
# `cupcake_turn_scan.running_background_tasks`, which reads the Stop hook's own transcript.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_red_stage_watch stop_signal 2>/dev/null || true
