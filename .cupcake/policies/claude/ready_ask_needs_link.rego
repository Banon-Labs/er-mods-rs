# METADATA
# scope: package
# title: An ask to mark a PR ready hands the user its link or a split with the command typed in
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-READY-ASK-NEEDS-LINK
#   description: >-
#     User correction 2026-12-01, verbatim: "waiting for you to provide me links to PRs you want
#     made ready or a kitty tab/split that has the command prefilled and for me to not have to
#     remind you of this ever again". That day's closers said a task "is waiting for you to mark"
#     a cupcake-config PR ready, and that a split "watches for you to mark" an er-mods-rs PR ready,
#     with no link, after one earlier closer had carried it. The signal fires when the closing
#     message asks the user to mark a PR ready, or says it waits on them to, and a PR it names has
#     neither its https://github.com/<owner>/<repo>/pull/<N> link in that message nor an open kitty
#     split from scripts/kitty-user-command.py holding gh pr ready <N>
#     (scripts/cupcake_ready_ask_link.py, --selftest).
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_ready_ask_link"]
package cupcake.policies.claude.ready_ask_needs_link

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	startswith(raw, "READYASK")
	decision := {
		"rule_id": "ER-EFFECTS-READY-ASK-NEEDS-LINK",
		"reason": concat("", [
			"You asked the user to mark ", prs, " ready ('", sentence,
			"') without a way to do it from this message, so they have to go and find the PR. ",
			"For each PR, either put its full https://github.com/<owner>/<repo>/pull/<N> link in this same message (",
			links,
			"), or open a kitty split with python3 scripts/kitty-user-command.py whose command is gh pr ready <N> --repo <owner>/<repo>, typed in and left open until they run it. ",
			"The user, 2026-12-01: \"waiting for you to provide me links to PRs you want made ready or a kitty tab/split that has the command prefilled and for me to not have to remind you of this ever again\".",
		]),
		"severity": "HIGH",
	}
}

# --- signal parsing ------------------------------------------------------------------------------
# READYASK|prs=..|links=..|sentence=..
# The leading tag carries no "=" so it drops out of the fact map on its own.
fact[k] := v if {
	some kv in split(raw, "|")
	n := indexof(kv, "=")
	n > 0
	k := trim(substring(kv, 0, n), " \t\r\n")
	v := trim(substring(kv, n + 1, -1), " \t\r\n")
}

prs := object.get(fact, "prs", "the PR")

links := object.get(fact, "links", "no link seen in this session")

sentence := object.get(fact, "sentence", "")

raw := trim(matched_facts, " \t\r\n")

# Signal value tolerates both the bare-string and {output: ...} shapes cupcake may hand back.
matched_facts := p if {
	p := input.signals.last_assistant_ready_ask_link
	is_string(p)
} else := p if {
	p := input.signals.last_assistant_ready_ask_link.output
	is_string(p)
} else := ""
