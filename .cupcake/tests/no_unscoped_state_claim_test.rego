# OPA unit tests for no_unscoped_state_claim (Stop-event halt on an unscoped universal state claim).
# Run with:
#   opa test .cupcake/system/commands.rego \
#     .cupcake/policies/claude/no_unscoped_state_claim.rego \
#     .cupcake/tests/no_unscoped_state_claim_test.rego
#
# These cases pin the POLICY's wiring: the signal shape it accepts, the event it is scoped to, and
# what its reason says. The DETECTOR's own semantics -- which sentences are unscoped and which are
# not -- are pinned in scripts/test-unscoped-state-claim-classifier.py, including the verbatim
# incident sentence and every DO-NOT-FIRE shape.
package cupcake.policies.claude.no_unscoped_state_claim_test

import rego.v1

import data.cupcake.policies.claude.no_unscoped_state_claim as guard

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_unscoped_state_claim": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

# The verbatim clause from the 2026-09-06 incident, as the signal would tag it.
the_incident := "UNSCOPED:nothing on the boot/title/load path is silently switched off"

test_halt_on_tagged_signal if {
	halts := guard.halt with input as stop_event(the_incident)
	"ER-EFFECTS-NO-UNSCOPED-STATE-CLAIM" in rule_ids(halts)
}

test_halt_on_untagged_signal if {
	halts := guard.halt with input as stop_event("nothing is switched off")
	"ER-EFFECTS-NO-UNSCOPED-STATE-CLAIM" in rule_ids(halts)
}

test_halt_on_object_shaped_signal if {
	halts := guard.halt with input as {
		"hook_event_name": "Stop",
		"signals": {"last_assistant_unscoped_state_claim": {"output": the_incident, "exit_code": 0}},
	}
	"ER-EFFECTS-NO-UNSCOPED-STATE-CLAIM" in rule_ids(halts)
}

# A clean turn emits nothing, and nothing must halt.
test_no_halt_on_empty_signal if {
	count(guard.halt) == 0 with input as stop_event("")
}

# The guard is Stop-only: a PreToolUse carrying the same signal must not halt.
test_no_halt_on_other_event if {
	count(guard.halt) == 0 with input as {
		"hook_event_name": "PreToolUse",
		"signals": {"last_assistant_unscoped_state_claim": the_incident},
	}
}

# The offending clause is quoted back, so the agent knows exactly which sentence to rescope.
test_reason_quotes_the_clause if {
	halts := guard.halt with input as stop_event(the_incident)
	some d in halts
	contains(d.reason, "nothing on the boot/title/load path is silently switched off")
}

# THE DESIGN POINT, pinned so a later edit cannot quietly turn this into a citation gate: the halt
# must say that adding a number does not fix the sentence.
test_reason_rejects_adding_a_number if {
	halts := guard.halt with input as stop_event(the_incident)
	some d in halts
	contains(d.reason, "ADDING A NUMBER DOES NOT FIX THIS")
}

# ...and must name the actual repair: rescope to the measured mechanism, and say what is uncovered.
test_reason_demands_rescoping if {
	halts := guard.halt with input as stop_event(the_incident)
	some d in halts
	contains(d.reason, "RESCOPE")
	contains(d.reason, "does NOT cover")
}
