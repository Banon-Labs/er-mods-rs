# METADATA
# scope: package
# title: A closer that calls the work finished names the plan units still pending
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-DONE-WITH-PENDING-PLAN
#   description: >-
#     A session ran an 11-wave cleanup plan. Its compaction summary still listed "Later: waves 10
#     and 11" under Pending Tasks when it closed on "... is merged, which finishes the job". The
#     user asked "does that mean we have completed all cleanup phases?" and then "So what are we
#     doing here then?". Halts a closing message that claims the work finished ("finishes the
#     job", "the cleanup is done", "nothing is left to do") while numbered plan units (wave, phase,
#     milestone, batch, step, stage) are still pending in the session: from the latest compaction
#     summary's Pending Tasks section, or from earlier prose that named a unit as next, left or
#     later and no later prose reported done. Passes a closer that names a pending unit or an
#     external blocker (scripts/cupcake_done_with_pending_plan.py, --selftest, --replay).
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_done_with_pending_plan"]
package cupcake.policies.claude.no_done_with_pending_plan

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	raw != ""
	object.get(fact, "items", "") != ""
	decision := {
		"rule_id": "ER-EFFECTS-NO-DONE-WITH-PENDING-PLAN",
		"reason": concat("", [
			"Your closing message says the work is finished ('",
			object.get(fact, "claim", ""),
			"'), but this session's plan still has pending units: ",
			object.get(fact, "items", ""),
			" (from: ",
			object.get(fact, "source", ""),
			"). Either start them now, or say in the closing message that they are still to do and what blocks them. If they were done or dropped, say which, by name.",
		]),
		"severity": "HIGH",
	}
}

# --- signal parsing ------------------------------------------------------------------------------
# PENDINGPLAN|items=<wave 10, wave 11>|source=<line>|claim=<clause>
fact[k] := v if {
	some kv in split(raw, "|")
	n := indexof(kv, "=")
	n > 0
	k := trim(substring(kv, 0, n), " \t\r\n")
	v := trim(substring(kv, n + 1, -1), " \t\r\n")
}

raw := trim(matched_facts, " \t\r\n")

# Signal value tolerates both the bare-string and {output: ...} shapes cupcake may hand back.
matched_facts := p if {
	p := input.signals.last_assistant_done_with_pending_plan
	is_string(p)
} else := p if {
	p := input.signals.last_assistant_done_with_pending_plan.output
	is_string(p)
} else := ""
