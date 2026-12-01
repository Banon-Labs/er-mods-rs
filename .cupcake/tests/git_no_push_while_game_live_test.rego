# OPA unit tests for git_no_push_while_game_live.
#
# Run with:
#   opa test .cupcake/
package cupcake.policies.claude.git_no_push_while_game_live_test

import rego.v1

import data.cupcake.policies.claude.git_no_push_while_game_live as guard

live := "LIVE [er-teardown] game health: pid=2014928 threads=125 cpu_ticks_in_3000ms=651 -> running"

agent := "AGENT br-20261027-210646-679a [er-teardown] game health: pid=2014928 threads=125 cpu_ticks_in_3000ms=651 -> running"

event(command, signal) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": command, "timeout": 30000},
	"signals": {"elden_ring_game_live": signal},
}

no_signal_event(command) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": command, "timeout": 30000},
}

denials(e) := {d | some d in guard.deny with input as e}

test_push_while_an_unowned_game_is_live_is_denied if {
	count(denials(event("git push -u origin fix/x", live))) == 1
}

test_push_through_dash_c_while_an_unowned_game_is_live_is_denied if {
	count(denials(event("git -C /home/banon/projects/er-mods-rs/.worktrees/x push origin fix/x", live))) == 1
}

test_the_reason_names_the_detector_line if {
	some d in denials(event("git push origin fix/x", live))
	contains(d.reason, "pid=2014928")
}

# The pre-push hook closes a live agent launch itself on an authorized push
# (scripts/er-pre-push-clear.py clear-game), so that push is left to the hook.
test_push_while_an_agent_launch_is_live_is_left_to_the_hook if {
	count(denials(event("git push origin fix/x", agent))) == 0
}

test_push_with_no_game_is_not_denied_here if {
	count(denials(event("git push origin fix/x", ""))) == 0
}

test_push_with_no_signal_is_not_denied_here if {
	count(denials(no_signal_event("git push origin fix/x"))) == 0
}

# A signal that failed is a failure record, not a string, and is not read as a live game.
test_push_with_a_failed_signal_is_not_denied_here if {
	count(denials(event("git push origin fix/x", {"error": "x", "exit_code": 1, "output": live, "success": false}))) == 0
}

test_other_git_commands_while_game_live_are_allowed if {
	count(denials(event("git status", live))) == 0
	count(denials(event("git log --oneline -3", live))) == 0
}

test_a_status_line_that_only_mentions_the_exe_is_not_live if {
	count(denials(event("git push origin fix/x", "[er-teardown] game health: no eldenring.exe"))) == 0
}
