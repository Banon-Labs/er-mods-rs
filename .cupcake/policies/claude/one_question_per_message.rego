# METADATA
# scope: package
# title: A closing message that asks the user something asks one question and says nothing else
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-ONE-QUESTION
#   description: >-
#     User correction 2026-12-02. A closing message put eight decision questions to the user in
#     one table, one question a row. The user: "Give me one question at a time", refined the same
#     day to "Give me one question at a time without a statement proceeding it". This halts a turn
#     whose closing message asks more than one question, or puts a statement before or after the
#     one question it asks; answer options under the question, as a list or table, are allowed.
#     The same day: "I'm asking a LOT of questions I would have hoped would have already been
#     answered by the initial investigation." So the question also needs at least two options
#     under it, one marked recommended, each saying what it changes for the code's consumer.
#     Quoted earlier questions ("You asked ..."), quoted spans, blockquotes and code are not
#     counted (scripts/cupcake_one_question.py, --selftest).
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_one_question"]
package cupcake.policies.claude.one_question_per_message

import rego.v1

user_words := "The user, 2026-12-02: \"Give me one question at a time without a statement proceeding it\". "

halt contains decision if {
	input.hook_event_name == "Stop"
	kind == "many"
	decision := {
		"rule_id": "ER-EFFECTS-ONE-QUESTION",
		"reason": concat("", [
			"Your closing message asks the user ",
			count_text,
			" questions. ",
			user_words,
			"Send the first, most consequential one alone as the whole message (it may be '",
			first,
			"' if that is the one whose answer the others depend on), and keep the rest for later turns, one a turn.",
		]),
		"severity": "HIGH",
	}
}

halt contains decision if {
	input.hook_event_name == "Stop"
	kind in {"preamble", "trailing"}
	decision := {
		"rule_id": "ER-EFFECTS-ONE-QUESTION",
		"reason": concat("", [
			"Your closing message asks '",
			first,
			"' with a statement ",
			position,
			" it: '",
			statement,
			"'. ",
			user_words,
			"Send the question alone as the whole message; answer options may sit under it as a list or table. A fact a future agent needs goes into the repo or a bd memory, not around the question.",
		]),
		"severity": "HIGH",
	}
}

halt contains decision if {
	input.hook_event_name == "Stop"
	kind == "bare"
	decision := {
		"rule_id": "ER-EFFECTS-ONE-QUESTION",
		"reason": concat("", [
			"Your closing message asks '",
			first,
			"' with no recommended answer under it. ",
			bare_words,
			"Investigate first. If the evidence settles the question, do not ask it: decide, act and report the decision (the user, the same day: \"any question you can answer yourself and act on yourself is preferred\"). Otherwise trace who consumes the code each answer touches (its callers, the pages, data files and scripts that read its output). Then send the question with at least two options under it as a list or table, each saying what it changes for that consumer, and mark one 'recommended'. The user only decides.",
		]),
		"severity": "HIGH",
	}
}

bare_words := "The user, 2026-12-02, after a question that left them to find out who uses the code: \"I'm asking a LOT of questions I would have hoped would have already been answered by the initial investigation.\" "

position := "before" if kind == "preamble"

position := "after" if kind == "trailing"

# --- signal parsing ------------------------------------------------------------------------------
# ONEQ|kind=..|count=..|first=..|statement=..
# The leading tag carries no "=" so it drops out of the fact map on its own.
fact[k] := v if {
	some kv in split(raw, "|")
	n := indexof(kv, "=")
	n > 0
	k := trim(substring(kv, 0, n), " \t\r\n")
	v := trim(substring(kv, n + 1, -1), " \t\r\n")
}

kind := object.get(fact, "kind", "")

count_text := object.get(fact, "count", "")

first := object.get(fact, "first", "")

statement := object.get(fact, "statement", "")

raw := trim(matched_facts, " \t\r\n")

# Signal value tolerates both the bare-string and {output: ...} shapes cupcake may hand back.
matched_facts := p if {
	p := input.signals.last_assistant_one_question
	is_string(p)
} else := p if {
	p := input.signals.last_assistant_one_question.output
	is_string(p)
} else := ""
