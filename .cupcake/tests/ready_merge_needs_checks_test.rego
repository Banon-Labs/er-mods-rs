# OPA unit tests for ready_merge_needs_checks (the Stop-event halt on a promise that a PR merges once
# the user marks it ready, made without stating what its CI checks still have to do).
# Run with:
#   opa test .cupcake/policies/claude/ready_merge_needs_checks.rego \
#     .cupcake/tests/ready_merge_needs_checks_test.rego
package cupcake.policies.claude.ready_merge_needs_checks_test

import rego.v1

import data.cupcake.policies.claude.ready_merge_needs_checks as guard

facts := concat("", [
	"READYMERGE|prs=Banon-Labs/er-mods-rs #803",
	"|checks=Banon-Labs/er-mods-rs #803: checks still pending (stage / policy=in_progress)",
	"|sentence=bs0vqormt merges https://github.com/Banon-Labs/er-mods-rs/pull/803 once you mark it ready.",
])

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_ready_merge_checks": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_facts_string_signal if {
	halts := guard.halt with input as stop_event(facts)
	"ER-EFFECTS-READY-MERGE-NEEDS-CHECKS" in rule_ids(halts)
}

test_halt_on_facts_object_signal if {
	halts := guard.halt with input as stop_event({"output": facts, "exit_code": 0})
	"ER-EFFECTS-READY-MERGE-NEEDS-CHECKS" in rule_ids(halts)
}

test_reason_names_pr_sentence_checks_and_remedy if {
	halts := guard.halt with input as stop_event(facts)
	some d in halts
	contains(d.reason, "You promised Banon-Labs/er-mods-rs #803 merges")
	contains(d.reason, "once you mark it ready.')")
	contains(d.reason, "stage / policy=in_progress")
	contains(d.reason, "merges once its CI passes")
	contains(d.reason, "You lied because CI checks didn't run yet")
}

test_reason_defaults_without_fields if {
	halts := guard.halt with input as stop_event("READYMERGE")
	some d in halts
	contains(d.reason, "You promised the PR merges")
	contains(d.reason, "(checks not measured)")
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_unrelated_output if {
	halts := guard.halt with input as stop_event("READYASK|prs=#9")
	count(halts) == 0
}

test_no_halt_on_other_event if {
	halts := guard.halt with input as {"hook_event_name": "PreToolUse", "signals": {"last_assistant_ready_merge_checks": facts}}
	count(halts) == 0
}
