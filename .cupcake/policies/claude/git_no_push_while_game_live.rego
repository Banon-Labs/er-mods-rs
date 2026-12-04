# METADATA
# scope: package
# title: No Push While A Game The Hook Will Not Close Is Running
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-PUSH-WHILE-GAME-LIVE
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash"]
#     required_signals: ["elden_ring_game_live"]
package cupcake.policies.claude.git_no_push_while_game_live

import rego.v1

import data.cupcake.policies.claude.git_block_any_push as push
import data.cupcake.system.commands

# The pre-push hook runs scripts/check.sh, and check.sh refuses while Elden Ring runs, so a push
# started with the game up cannot get through. On 2026-10-19 the agent pushed with its own test
# launch still open and the user closed the game to let the push through: "I know, even though you
# can't seem to remember, that pushes will fail if the game is up". Remembering is not a mechanism;
# this refusal is.
#
# Since 2026-10-27 the hook closes one kind of game itself: an `er-run-branch.py` launch that is
# still up, when the push is the one the user's `authorize <sha>` paid for
# (`scripts/er-pre-push-clear.py clear-game`). So this refuses only the game the hook will not
# close -- up, and no live agent launch owns it, which is a game the user started -- and lets the
# agent-launch case through to the hook. The signal reads the same detector check.sh does
# (`er-teardown.py --status`) and the same launch record the hook does (`agent_run_up_real`).
#
# The verdict is the `elden_ring_game_live` signal's. An absent or empty signal allows, the same
# direction check.sh fails in when its detector breaks.
#
# Its `deny` reaches the engine through the line naming it in `.cupcake/system/evaluate.rego`. The
# rescued version of this file had no such line, so it passed `opa test` and never denied in
# `cupcake eval` (measured 2026-11-29: the signal read `LIVE ...`, the engine synthesised one
# denial, the push guard's).
raw_signal := object.get(object.get(input, "signals", {}), "elden_ring_game_live", "")

signal := raw_signal if {
	is_string(raw_signal)
} else := ""

game_live_unowned if {
	startswith(signal, "LIVE ")
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	push.any_executed_push
	game_live_unowned

	decision := {
		"rule_id": "ER-EFFECTS-NO-PUSH-WHILE-GAME-LIVE",
		"reason": concat("", [
			"Elden Ring is running, no live er-run-branch.py launch owns it, and the pre-push hook's check.sh refuses while it runs, so this push would fail. ",
			"The hook closes only an agent launch (scripts/er-pre-push-clear.py), and a game the user started is theirs to close. ",
			"Ask the user to close it, or, when their last message is the `authorize <sha>` for this push, stop it with `python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py --reason=push-<one-token-why>` as the whole command. ",
			"Detector said: ",
			trim_space(signal),
		]),
		"severity": "HIGH",
	}
}
