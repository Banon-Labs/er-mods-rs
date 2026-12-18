# OPA unit tests for no_done_with_pending_plan (the Stop-event halt on a closer that calls the work
# finished while the session's plan still has pending units). Run with:
#   opa test .cupcake/policies/claude/no_done_with_pending_plan.rego \
#     .cupcake/tests/no_done_with_pending_plan_test.rego
package cupcake.policies.claude.no_done_with_pending_plan_test

import rego.v1

import data.cupcake.policies.claude.no_done_with_pending_plan as guard

facts := "PENDINGPLAN|items=wave 10, wave 11|source=Pending Tasks: Later: waves 10 and 11.|claim=which finishes the job"

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_done_with_pending_plan": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_facts_string_signal if {
	halts := guard.halt with input as stop_event(facts)
	"ER-EFFECTS-NO-DONE-WITH-PENDING-PLAN" in rule_ids(halts)
}

test_halt_on_facts_object_signal if {
	halts := guard.halt with input as stop_event({"output": facts, "exit_code": 0})
	"ER-EFFECTS-NO-DONE-WITH-PENDING-PLAN" in rule_ids(halts)
}

test_reason_names_items_source_and_claim if {
	halts := guard.halt with input as stop_event(facts)
	some d in halts
	contains(d.reason, "wave 10, wave 11")
	contains(d.reason, "Later: waves 10 and 11.")
	contains(d.reason, "which finishes the job")
}

test_no_halt_without_items if {
	halts := guard.halt with input as stop_event("PENDINGPLAN|items=|claim=done")
	count(halts) == 0
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_other_event if {
	halts := guard.halt with input as {"hook_event_name": "PreToolUse", "signals": {"last_assistant_done_with_pending_plan": facts}}
	count(halts) == 0
}
