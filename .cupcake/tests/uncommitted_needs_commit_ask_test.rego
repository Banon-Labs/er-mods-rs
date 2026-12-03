# OPA unit tests for uncommitted_needs_commit_ask (the Stop-event halt on a closing message that
# reports finished work as uncommitted without handing the user authorize commit on its own line).
# Run with:
#   opa test .cupcake/policies/claude/uncommitted_needs_commit_ask.rego \
#     .cupcake/tests/uncommitted_needs_commit_ask_test.rego
package cupcake.policies.claude.uncommitted_needs_commit_ask_test

import rego.v1

import data.cupcake.policies.claude.uncommitted_needs_commit_ask as guard

facts := concat("", [
	"COMMITASK|pending=1. /home/banon/projects/er-mods-rs/.worktrees/split-watch (dirty); ",
	"2. /home/banon/projects/er-mods-rs/.worktrees/hit-skill-buff (dirty)",
	"|sentence=The fix is uncommitted in `/home/banon/projects/er-mods-rs/.worktrees/split-watch`, and its tests pass:",
])

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_commit_ask": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_facts_string_signal if {
	halts := guard.halt with input as stop_event(facts)
	"ER-EFFECTS-UNCOMMITTED-NEEDS-COMMIT-ASK" in rule_ids(halts)
}

test_halt_on_facts_object_signal if {
	halts := guard.halt with input as stop_event({"output": facts, "exit_code": 0})
	"ER-EFFECTS-UNCOMMITTED-NEEDS-COMMIT-ASK" in rule_ids(halts)
}

test_reason_names_worktrees_in_order_and_the_phrase if {
	halts := guard.halt with input as stop_event(facts)
	some d in halts
	contains(d.reason, "1. /home/banon/projects/er-mods-rs/.worktrees/split-watch (dirty); 2. /home/banon/projects/er-mods-rs/.worktrees/hit-skill-buff (dirty)")
	contains(d.reason, "a line holding only `authorize commit`")
	contains(d.reason, "State the order you will commit them in")
	contains(d.reason, "The fix is uncommitted in")
	contains(d.reason, "NOW I know why work is getting lost")
}

test_reason_for_unnamed_work if {
	sig := "COMMITASK|pending=1. (no worktree or branch named) (as reported)|sentence=Nothing is committed yet."
	halts := guard.halt with input as stop_event(sig)
	some d in halts
	contains(d.reason, "(no worktree or branch named)")
	contains(d.reason, "('Nothing is committed yet.')")
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_unrelated_output if {
	halts := guard.halt with input as stop_event("READYASK|prs=#9|links=x|sentence=y")
	count(halts) == 0
}

test_no_halt_on_other_event if {
	halts := guard.halt with input as {"hook_event_name": "PreToolUse", "signals": {"last_assistant_commit_ask": facts}}
	count(halts) == 0
}
