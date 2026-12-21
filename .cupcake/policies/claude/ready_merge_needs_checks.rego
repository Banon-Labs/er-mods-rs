# METADATA
# scope: package
# title: A promise that a PR merges once the user marks it ready also states what its CI checks still need
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-READY-MERGE-NEEDS-CHECKS
#   description: >-
#     User correction, verbatim: "I marked as ready and nothing happened. You lied because CI checks
#     didn't run yet". The closer had said a background scripts/merge-when-ready.py task merges the
#     PR once the user marks it ready, while its stage / policy check was still pending;
#     merge-when-ready waits for ready AND green checks, so the ready flip did nothing visible. The
#     signal fires when the closing message promises a merge upon the user's readiness act and does
#     not state the PR's checks condition (pending checks named, or that it waits for CI to pass),
#     judged against the checks gh pr checks measures: a PR whose checks all passed is not halted,
#     and when gh cannot answer the text alone decides (scripts/cupcake_ready_merge_checks.py,
#     --selftest).
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_ready_merge_checks"]
package cupcake.policies.claude.ready_merge_needs_checks

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	startswith(raw, "READYMERGE")
	decision := {
		"rule_id": "ER-EFFECTS-READY-MERGE-NEEDS-CHECKS",
		"reason": concat("", [
			"You promised ", prs, " merges once the user marks it ready ('", sentence,
			"'), but the merge also waits for its CI checks (", check_state,
			"), so marking it ready alone may change nothing they can see. ",
			"Say in this same message what the checks still have to do: name the pending or failed checks, or say it merges once its CI passes. ",
			"The user: \"I marked as ready and nothing happened. You lied because CI checks didn't run yet\".",
		]),
		"severity": "HIGH",
	}
}

# --- signal parsing ------------------------------------------------------------------------------
# READYMERGE|prs=..|checks=..|sentence=..
# The leading tag carries no "=" so it drops out of the fact map on its own.
fact[k] := v if {
	some kv in split(raw, "|")
	n := indexof(kv, "=")
	n > 0
	k := trim(substring(kv, 0, n), " \t\r\n")
	v := trim(substring(kv, n + 1, -1), " \t\r\n")
}

prs := object.get(fact, "prs", "the PR")

check_state := object.get(fact, "checks", "checks not measured")

sentence := object.get(fact, "sentence", "")

raw := trim(matched_facts, " \t\r\n")

# Signal value tolerates both the bare-string and {output: ...} shapes cupcake may hand back.
matched_facts := p if {
	p := input.signals.last_assistant_ready_merge_checks
	is_string(p)
} else := p if {
	p := input.signals.last_assistant_ready_merge_checks.output
	is_string(p)
} else := ""
