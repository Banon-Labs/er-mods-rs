# OPA unit tests for one_question_per_message (the Stop-event halt on a closing message that asks
# the user more than one question, or puts a statement around the one it asks).
# Run with:
#   opa test .cupcake/system/commands.rego \
#     .cupcake/policies/claude/one_question_per_message.rego \
#     .cupcake/tests/one_question_per_message_test.rego
package cupcake.policies.claude.one_question_per_message_test

import rego.v1

import data.cupcake.policies.claude.one_question_per_message as guard

many := "ONEQ|kind=many|count=8|first=1 / Should the ranking include DLC ashes? / yes / no|statement="

preamble := "ONEQ|kind=preamble|count=1|first=Should the board include DLC ashes?|statement=The board is built."

trailing := "ONEQ|kind=trailing|count=1|first=Should the board include DLC ashes?|statement=It changes the top three."

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_one_question": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_many_string_signal if {
	halts := guard.halt with input as stop_event(many)
	"ER-EFFECTS-ONE-QUESTION" in rule_ids(halts)
}

test_halt_on_many_object_signal if {
	halts := guard.halt with input as stop_event({"output": many, "exit_code": 0})
	"ER-EFFECTS-ONE-QUESTION" in rule_ids(halts)
}

test_many_reason_counts_and_quotes_first if {
	halts := guard.halt with input as stop_event(many)
	some d in halts
	contains(d.reason, "asks the user 8 questions")
	contains(d.reason, "Should the ranking include DLC ashes?")
	contains(d.reason, "Give me one question at a time")
}

test_halt_on_preamble_names_statement_before if {
	halts := guard.halt with input as stop_event(preamble)
	some d in halts
	d.rule_id == "ER-EFFECTS-ONE-QUESTION"
	contains(d.reason, "with a statement before it: 'The board is built.'")
}

test_halt_on_trailing_names_statement_after if {
	halts := guard.halt with input as stop_event(trailing)
	some d in halts
	contains(d.reason, "with a statement after it: 'It changes the top three.'")
}

test_halt_on_bare_question_asks_for_investigation if {
	halts := guard.halt with input as stop_event("ONEQ|kind=bare|count=1|first=Rebuild buff-merge or drop it?|statement=")
	some d in halts
	d.rule_id == "ER-EFFECTS-ONE-QUESTION"
	contains(d.reason, "'Rebuild buff-merge or drop it?' with no recommended answer")
	contains(d.reason, "already been answered by the initial investigation")
	contains(d.reason, "mark one 'recommended'")
	contains(d.reason, "If the evidence settles the question, do not ask it")
}

test_one_decision_per_signal if {
	halts := guard.halt with input as stop_event(preamble)
	count(halts) == 1
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_unknown_kind if {
	halts := guard.halt with input as stop_event("ONEQ|kind=other|count=1|first=x?|statement=")
	count(halts) == 0
}

test_no_halt_on_other_event if {
	halts := guard.halt with input as {"hook_event_name": "PreToolUse", "signals": {"last_assistant_one_question": many}}
	count(halts) == 0
}
