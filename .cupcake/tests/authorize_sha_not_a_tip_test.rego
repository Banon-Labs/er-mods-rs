# OPA unit tests for authorize_sha_not_a_tip. Run with:
#   opa test .cupcake/policies/claude/authorize_sha_not_a_tip.rego \
#     .cupcake/tests/authorize_sha_not_a_tip_test.rego
package cupcake.policies.claude.authorize_sha_not_a_tip_test

import rego.v1

import data.cupcake.policies.claude.authorize_sha_not_a_tip as guard

fake := "e4c790bf1ac9ab5b5b0f47b0b0b3e3baa7e7c0c4"

real := "e4c790bfda34632b5d83c8395f6e5c505f4a6a99"

tagged := concat("", ["AUTHSHANOTIP:", fake, "\tchore/cleanup-wave2\t", real])

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_authorize_sha_tip": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_tagged_signal if {
	halts := guard.halt with input as stop_event(tagged)
	"ER-EFFECTS-AUTHORIZE-SHA-NOT-A-TIP" in rule_ids(halts)
}

test_reason_names_the_sha_and_the_remedy if {
	halts := guard.halt with input as stop_event(tagged)
	some d in halts
	contains(d.reason, concat("", ["(`git for-each-ref refs/heads`): ", fake, ". "]))
	contains(d.reason, "Take the phrase from `git rev-parse refs/heads/<branch>`")
}

test_reason_names_the_nearest_branch if {
	halts := guard.halt with input as stop_event(tagged)
	some d in halts
	contains(d.reason, concat("", ["The nearest tip is branch chore/cleanup-wave2 at ", real]))
	contains(d.reason, concat("", ["the phrase is `authorize ", real, "`"]))
}

test_hint_names_a_branch_of_another_repository if {
	sig := concat("", [
		"AUTHSHANOTIP:", fake,
		"\tfix/x (in /home/u/.config/cupcake)\t", real,
	])
	halts := guard.halt with input as stop_event(sig)
	some d in halts
	contains(d.reason, concat("", ["The nearest tip is branch fix/x (in /home/u/.config/cupcake) at ", real]))
	contains(d.reason, "or another repository this session ran git in or your message names by path")
}

test_no_hint_without_a_nearest_branch if {
	halts := guard.halt with input as stop_event("AUTHSHANOTIP:1234567abc\t\t")
	some d in halts
	contains(d.reason, ": 1234567abc. ")
	not contains(d.reason, "The nearest tip")
}

test_several_shas_are_all_named if {
	halts := guard.halt with input as stop_event("AUTHSHANOTIP:1234567 abcdef0")
	some d in halts
	contains(d.reason, ": 1234567 abcdef0. ")
}

test_halt_on_object_signal if {
	halts := guard.halt with input as {
		"hook_event_name": "Stop",
		"signals": {"last_assistant_authorize_sha_tip": {"output": tagged, "exit_code": 0}},
	}
	"ER-EFFECTS-AUTHORIZE-SHA-NOT-A-TIP" in rule_ids(halts)
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_tag_without_sha if {
	halts := guard.halt with input as stop_event("AUTHSHANOTIP:\tmain\tabc")
	count(halts) == 0
}

test_no_halt_on_untagged_output if {
	halts := guard.halt with input as stop_event("something else")
	count(halts) == 0
}

test_no_halt_on_absent_signal if {
	halts := guard.halt with input as {"hook_event_name": "Stop", "signals": {}}
	count(halts) == 0
}

test_no_halt_on_non_stop_event if {
	halts := guard.halt with input as {
		"hook_event_name": "PreToolUse",
		"signals": {"last_assistant_authorize_sha_tip": tagged},
	}
	count(halts) == 0
}
