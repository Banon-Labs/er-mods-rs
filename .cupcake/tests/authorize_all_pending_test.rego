# OPA unit tests for authorize_all_pending. Run with:
#   opa test .cupcake/policies/claude/authorize_all_pending.rego \
#     .cupcake/tests/authorize_all_pending_test.rego
package cupcake.policies.claude.authorize_all_pending_test

import rego.v1

import data.cupcake.policies.claude.authorize_all_pending as guard

old := "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

cfg := "cccccccccccccccccccccccccccccccccccccccc"

tagged := concat("", [
	"AUTHALLPENDING:feat/old: authorize ", old,
	"\tfix/cfg (in /home/u/.config/cupcake): authorize ", cfg,
])

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_authorize_all_pending": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_tagged_signal if {
	halts := guard.halt with input as stop_event(tagged)
	"ER-EFFECTS-AUTHORIZE-ALL-PENDING" in rule_ids(halts)
}

test_reason_lists_every_missing_branch_with_its_phrase if {
	halts := guard.halt with input as stop_event(tagged)
	some d in halts
	contains(d.reason, concat("", ["and does not name them: feat/old: authorize ", old, "; "]))
	contains(d.reason, concat("", ["fix/cfg (in /home/u/.config/cupcake): authorize ", cfg, ". "]))
	contains(d.reason, "is named in the message with the reason")
}

test_halt_on_object_signal if {
	halts := guard.halt with input as {
		"hook_event_name": "Stop",
		"signals": {"last_assistant_authorize_all_pending": {"output": tagged, "exit_code": 0}},
	}
	"ER-EFFECTS-AUTHORIZE-ALL-PENDING" in rule_ids(halts)
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_tag_without_entries if {
	halts := guard.halt with input as stop_event("AUTHALLPENDING:\t ")
	count(halts) == 0
}

test_no_halt_on_untagged_output if {
	halts := guard.halt with input as stop_event("feat/old: authorize abc")
	count(halts) == 0
}

test_no_halt_on_absent_signal if {
	halts := guard.halt with input as {"hook_event_name": "Stop", "signals": {}}
	count(halts) == 0
}

test_no_halt_on_non_stop_event if {
	halts := guard.halt with input as {
		"hook_event_name": "PreToolUse",
		"signals": {"last_assistant_authorize_all_pending": tagged},
	}
	count(halts) == 0
}
