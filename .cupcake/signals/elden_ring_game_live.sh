#!/usr/bin/env bash
# Is eldenring.exe running right now, and does an agent launch own it?
#
# Read by `.cupcake/policies/claude/git_no_push_while_game_live.rego`, which refuses a `git push`
# while a game the pre-push hook will not close is up. The pre-push hook runs scripts/check.sh, and
# check.sh refuses outright while Elden Ring runs. On 2026-10-19 the user had to close a game the
# agent left open so the agent's push could get through. Since 2026-10-27 the hook closes a live
# `er-run-branch.py` launch itself on an authorized push (`scripts/er-pre-push-clear.py`), so only a
# game no live launch owns is one the push cannot get past.
#
# The detector is `er-teardown.py --status`, the one check.sh itself consults, so "running" means
# the same thing to the guard and to the hook it protects. Its live line carries `game health:
# pid=`; the idle one reads `game health: no eldenring.exe`. Who owns it is `agent_run_up_real` in
# `scripts/er-pre-push-clear.py`, the same reading the hook makes.
#
# Prints one line:
#
#   `LIVE <status line>`            the game runs and no live agent launch owns it
#   `AGENT <run id> <status line>`  the game runs as that live agent launch
#
# and nothing when no game runs or the command is not a push. Never fails: an erroring signal would
# take the policy with it, and the fail-open direction is "no game", which leaves pushing exactly as
# permissive as it was before this file.
set -uo pipefail

# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
event=""
[ -t 0 ] || event="$(cat)"

# The detector samples the game's cpu ticks for 3 s, so it runs only for an event that mentions a
# push. The policy's own test needs the literal word too, so an event without it cannot be a push.
case "$event" in
*push*) ;;
*) exit 0 ;;
esac

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)" || exit 0

# ELDEN_RING_GAME_LIVE_OVERRIDE stands in for the detector and ELDEN_RING_AGENT_RUN_OVERRIDE for
# the launch record in tests: set (even empty), each is read instead of the real one. Cupcake hands
# signals its own environment, so an agent's shell cannot set them for the real hook.
if [ -n "${ELDEN_RING_GAME_LIVE_OVERRIDE+set}" ]; then
	status="$ELDEN_RING_GAME_LIVE_OVERRIDE"
else
	status="$(timeout 20 python3 "$repo_root/scripts/er-teardown.py" --status 2>/dev/null || true)"
fi

live_line=""
while IFS= read -r line; do
	case "$line" in
	*"game health: pid="*)
		live_line="$line"
		break
		;;
	esac
done <<<"$status"
[ -n "$live_line" ] || exit 0

if [ -n "${ELDEN_RING_AGENT_RUN_OVERRIDE+set}" ]; then
	run_id="$ELDEN_RING_AGENT_RUN_OVERRIDE"
else
	run_id="$(timeout 5 python3 -c '
import importlib.util, sys
path = sys.argv[1]
sys.path.insert(0, path.rsplit("/", 1)[0])
spec = importlib.util.spec_from_file_location("er_pre_push_clear", path)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
print(module.agent_run_up_real() or "")
' "$repo_root/scripts/er-pre-push-clear.py" 2>/dev/null || true)"
fi

if [ -n "$run_id" ]; then
	printf 'AGENT %s %s\n' "$run_id" "$live_line"
else
	printf 'LIVE %s\n' "$live_line"
fi
exit 0
