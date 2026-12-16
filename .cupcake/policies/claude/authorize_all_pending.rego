# METADATA
# scope: package
# title: Ban handing the user `authorize <sha>` lines that leave out other unpushed session branches
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-AUTHORIZE-ALL-PENDING
#   description: >-
#     A session committed 11 branches (10 in this repository, 1 in the global cupcake config) and
#     pushed none. Its closer handed over a single `authorize 363c997a...` line, for the newest
#     branch only, and the user had to ask "only one authorize push?". A reply made only of
#     `authorize <sha>` lines pays for one push per line, so every pending phrase belongs in the
#     same closer.
#
#     The signal (scripts/cupcake_authorize_all_pending.py, --selftest) runs only when the closing
#     prose hands over at least one `authorize <7..40 hex>`. It collects every branch a successful
#     Bash `git [-C dir] commit` of the session reported (`[<branch> <sha>] subject`), with the
#     repository it was made in, and asks git whether each is still pending: its local tip exists,
#     is not an ancestor of origin/main, and differs from origin/<branch>. A pending branch passes
#     when an `authorize` sha is a prefix of its tip, or when the closer names the branch (to say
#     why it is withheld). The rest are reported with `authorize <full tip>` from git. When git or
#     the transcript cannot be read it allows. The matching lives in the signal: a regex in a rego
#     rule can trap cupcake's WASM runtime and silence every policy.
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_authorize_all_pending"]
package cupcake.policies.claude.authorize_all_pending

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	startswith(raw, "AUTHALLPENDING:")
	count(entries) > 0
	decision := {
		"rule_id": "ER-EFFECTS-AUTHORIZE-ALL-PENDING",
		"reason": reason,
		"severity": "HIGH",
	}
}

reason := concat("", [
	"Your closing message hands the user `authorize <sha>` lines but leaves out other branches this session committed that are still unpushed (local tip not on origin/main and not equal to origin/<branch>), and does not name them: ",
	concat("; ", entries), ". ",
	"Each line of a reply made only of `authorize <sha>` lines pays for one push, so hand over every pending branch's phrase in the same message, each on its own line, copied from the list above (taken from `git rev-parse refs/heads/<branch>`). ",
	"A branch you mean to withhold (its run stamp is missing, it is not ready) is named in the message with the reason, and then it passes. ",
	"The incident: a session had committed 11 branches across two repositories, the closer handed over one `authorize` line for the newest, and the user had to ask \"only one authorize push?\".",
])

# `AUTHALLPENDING:<label>: authorize <tip>[\t<label>: authorize <tip>...]`, split with string
# operations only.
entries := [e |
	some part in split(trim_prefix(raw, "AUTHALLPENDING:"), "\t")
	e := trim(part, " \t\r\n")
	e != ""
]

raw := trim(signal_value, " \t\r\n")

signal_value := v if {
	v := input.signals.last_assistant_authorize_all_pending
	is_string(v)
} else := v if {
	v := input.signals.last_assistant_authorize_all_pending.output
	is_string(v)
} else := ""
