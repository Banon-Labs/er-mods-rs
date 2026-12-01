# OPA unit tests for ready_ask_needs_link (the Stop-event halt on an ask to mark a PR ready that
# hands the user neither the PR's link nor a kitty split with gh pr ready typed in).
# Run with:
#   opa test .cupcake/policies/claude/ready_ask_needs_link.rego \
#     .cupcake/tests/ready_ask_needs_link_test.rego
package cupcake.policies.claude.ready_ask_needs_link_test

import rego.v1

import data.cupcake.policies.claude.ready_ask_needs_link as guard

facts := concat("", [
	"READYASK|prs=cupcake-config #9",
	"|links=cupcake-config #9: https://github.com/Banon-Labs/cupcake-config/pull/9",
	"|sentence=b7ml62pxe is waiting for you to mark cupcake-config #9 ready.",
])

facts_no_link := "READYASK|prs=#12|links=#12: no link seen in this session|sentence=Please mark #12 ready."

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_ready_ask_link": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_facts_string_signal if {
	halts := guard.halt with input as stop_event(facts)
	"ER-EFFECTS-READY-ASK-NEEDS-LINK" in rule_ids(halts)
}

test_halt_on_facts_object_signal if {
	halts := guard.halt with input as stop_event({"output": facts, "exit_code": 0})
	"ER-EFFECTS-READY-ASK-NEEDS-LINK" in rule_ids(halts)
}

test_reason_names_pr_sentence_link_and_both_remedies if {
	halts := guard.halt with input as stop_event(facts)
	some d in halts
	contains(d.reason, "mark cupcake-config #9 ready")
	contains(d.reason, "b7ml62pxe is waiting for you to mark cupcake-config #9 ready.")
	contains(d.reason, "https://github.com/Banon-Labs/cupcake-config/pull/9")
	contains(d.reason, "kitty-user-command.py")
	contains(d.reason, "gh pr ready <N>")
	contains(d.reason, "for me to not have to remind you of this ever again")
}

test_reason_without_known_link_says_so if {
	halts := guard.halt with input as stop_event(facts_no_link)
	some d in halts
	contains(d.reason, "mark #12 ready")
	contains(d.reason, "(#12: no link seen in this session)")
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_unrelated_output if {
	halts := guard.halt with input as stop_event("something else")
	count(halts) == 0
}

test_no_halt_on_other_event if {
	halts := guard.halt with input as {"hook_event_name": "PreToolUse", "signals": {"last_assistant_ready_ask_link": facts}}
	count(halts) == 0
}
