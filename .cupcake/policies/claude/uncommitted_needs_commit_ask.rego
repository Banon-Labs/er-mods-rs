# METADATA
# scope: package
# title: A closer that reports finished work as uncommitted hands the user authorize commit
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-UNCOMMITTED-NEEDS-COMMIT-ASK
#   description: >-
#     User correction 2026-12-02, verbatim: "NOW I know why work is getting lost: \"the fix is
#     uncommitted\" and you don't ask me to authorize commits on ANYTHING pending". For hours that
#     day the closing messages reported finished agent work as "uncommitted in <worktree>" with its
#     tests passing, and none carried the authorize commit line, so about ten worktrees of tested
#     work piled up where only a commit the user pays for could take it. The signal fires when the
#     closing message reports work as uncommitted, the trees it names hold uncommitted changes (git
#     status; a report naming none is taken as written), and no line holds only authorize commit.
#     A question-only closer, and a turn spending the user's authorize commit on the tree it
#     reports, are left alone (scripts/cupcake_commit_ask.py, --selftest).
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_commit_ask"]
package cupcake.policies.claude.uncommitted_needs_commit_ask

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	startswith(raw, "COMMITASK")
	decision := {
		"rule_id": "ER-EFFECTS-UNCOMMITTED-NEEDS-COMMIT-ASK",
		"reason": concat("", [
			"Your closing message reports finished work as uncommitted ('", sentence,
			"') and does not hand the user authorize commit on a line of its own, so the work sits there until someone notices. ",
			"Pending, in the order your message names it: ", pending, ". ",
			"State the order you will commit them in (this one, unless another is better), and end this message with a line holding only `authorize commit`, which pays for the first; each later reply pays for the next, so ask again after each commit. ",
			"A sentence that mentions the phrase does not count, and neither does authorize <sha>, which pushes and commits nothing. ",
			"The user, 2026-12-02: \"NOW I know why work is getting lost: \\\"the fix is uncommitted\\\" and you don't ask me to authorize commits on ANYTHING pending\".",
		]),
		"severity": "HIGH",
	}
}

# --- signal parsing ------------------------------------------------------------------------------
# COMMITASK|pending=1. <target> (<state>); 2. ...|sentence=..
# The leading tag carries no "=" so it drops out of the fact map on its own.
fact[k] := v if {
	some kv in split(raw, "|")
	n := indexof(kv, "=")
	n > 0
	k := trim(substring(kv, 0, n), " \t\r\n")
	v := trim(substring(kv, n + 1, -1), " \t\r\n")
}

pending := object.get(fact, "pending", "the work it reports")

sentence := object.get(fact, "sentence", "")

raw := trim(matched_facts, " \t\r\n")

# Signal value tolerates both the bare-string and {output: ...} shapes cupcake may hand back.
matched_facts := p if {
	p := input.signals.last_assistant_commit_ask
	is_string(p)
} else := p if {
	p := input.signals.last_assistant_commit_ask.output
	is_string(p)
} else := ""
