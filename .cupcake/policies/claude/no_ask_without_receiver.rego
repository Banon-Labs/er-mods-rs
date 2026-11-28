# METADATA
# scope: package
# title: Ban asking the user for an action with nothing armed to receive it
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-ASK-WITHOUT-RECEIVER
#   description: >-
#     User directive 2026-10-02: "When telling me you 'need' something, that you're already
#     prepared to receive the information. In this case, you set no monitors, so you needed
#     nothing from me. You only needed yourself to set a monitor."
#
#     The signal fires when the closing prose asks the user for an action or event ("I need you
#     to", "please <verb>", "let me know when", "once you <verb>", "waiting on you") and the
#     transcript shows no live receiver: no Monitor that started and has not ended, and no
#     backgrounded Bash whose own exit is the awaited event (an until-loop on a log, inotifywait,
#     grep -m). A background job that only runs -- a Frida watcher, a build -- does not count,
#     because its exit is not what the user is being asked to cause. Asks answered by the user's
#     typed reply (judgement, preference, approval, credential, sudo, paste) are exempt in the
#     signal. The halt quotes the offending sentence back.
#
#     User correction 2026-11-28: "Once i mark them as ready, you're completely reliant on me to
#     tell you that they are marked as ready." An ask for a change on GitHub (mark a PR ready,
#     approve, merge, close, re-run CI, change a setting) is tagged EXTERNAL by the signal, and only
#     a live wait that polls that state on GitHub, for a PR the ask names, receives it.
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_ask_without_receiver"]
package cupcake.policies.claude.no_ask_without_receiver

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	some s in [sentence]
	decision := {
		"rule_id": "ER-EFFECTS-NO-ASK-WITHOUT-RECEIVER",
		"reason": reason_for(s),
		"severity": "HIGH",
	}
}

reason_for(s) := msg if {
	not external
	msg := concat("", [
		"You asked the user for something you have no receiver for: '", s,
		"'. Nothing armed in this session will wake you when they do it -- no live Monitor, no background wait whose exit is the event -- so the result would sit in a log until they come back and say 'done'. ",
		"Arm the receiver first: a Monitor on the instrument that captures the result (throttled, see monitor_rate_limit), or a run_in_background until-loop that exits when the event lands. Then ask. ",
		"If the answer is only their typed reply (a judgement, a decision), ask it as that question instead; if you need nothing from them, drop the ask.",
	])
}

reason_for(s) := msg if {
	external
	msg := concat("", [
		"You asked the user for something you have no receiver for: '", s,
		"'. That is a change on GitHub you can read yourself, and nothing armed in this session polls it, so you would learn of it only when they type that it is done. ",
		"Arm the receiver first: a run_in_background until-loop on that state for the PR you named, for example until [ \"$(gh pr view <N> --json isDraft -q .isDraft)\" = false ]; do sleep 20; done, ",
		"or gh pr view <N> --json state, reviewDecision or mergeStateStatus, or gh run view <id> --json status. Then ask, and act on its exit without waiting for their reply. ",
		"A log tail or a wait on something else is no receiver for it.",
	])
}

external if startswith(body, "EXTERNAL:")

sentence := s if {
	startswith(raw, "ASKNORECEIVER:")
	s := trim(trim_prefix(body, "EXTERNAL:"), " \t\r\n")
} else := s if {
	raw != ""
	s := raw
}

body := trim_prefix(raw, "ASKNORECEIVER:")

raw := trim(signal_value, " \t\r\n")

signal_value := v if {
	v := input.signals.last_assistant_ask_without_receiver
	is_string(v)
} else := v if {
	v := input.signals.last_assistant_ask_without_receiver.output
	is_string(v)
} else := ""
