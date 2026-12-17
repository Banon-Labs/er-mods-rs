# OPA unit tests for authorize_all_pending. Run with:
#   opa test .cupcake/policies/claude/authorize_all_pending.rego \
#     .cupcake/tests/authorize_all_pending_test.rego
package cupcake.policies.claude.authorize_all_pending_test

import rego.v1

import data.cupcake.policies.claude.authorize_all_pending as guard

old := "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

cfg := "cccccccccccccccccccccccccccccccccccccccc"

base := "dddddddddddddddddddddddddddddddddddddddd"

tagged := concat("", [
	"AUTHALLPENDING:feat/old: authorize ", old,
	"\tfix/cfg (in /home/u/.config/cupcake): authorize ", cfg,
])

# The stacking incident's shape, as the signal prints it.
stacked_tagged := concat("", [
	"AUTHALLPENDING:fix/tail-helper-through-variable (in /home/u/.config/cupcake): authorize ", cfg,
	" (withheld only for sitting on other unpushed work, which blocks no push; ",
	"base feat/live-state-fresh-check: authorize ", base, ")",
])

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_authorize_all_pending": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_tagged_signal if {
	halts := guard.halt with input as stop_event(tagged)
	"ER-EFFECTS-AUTHORIZE-ALL-PENDING" in rule_ids(halts)
}

test_reason_lists_every_missing_branch_with_its_phrase if {
	halts := guard.halt with input as stop_event(tagged)
	some d in halts
	contains(d.reason, concat("", ["held back: feat/old: authorize ", old, "; "]))
	contains(d.reason, concat("", ["fix/cfg (in /home/u/.config/cupcake): authorize ", cfg, ". "]))
	contains(d.reason, "is named in the message with the reason")
}

test_plain_entries_carry_no_stacking_advice if {
	halts := guard.halt with input as stop_event(tagged)
	some d in halts
	not contains(d.reason, "never blocks a push")
}

test_halt_on_stacked_only_entry if {
	halts := guard.halt with input as stop_event(stacked_tagged)
	"ER-EFFECTS-AUTHORIZE-ALL-PENDING" in rule_ids(halts)
}

test_stacked_reason_hands_over_the_base_and_says_why if {
	halts := guard.halt with input as stop_event(stacked_tagged)
	some d in halts
	contains(d.reason, concat("", ["base feat/live-state-fresh-check: authorize ", base]))
	contains(d.reason, "never blocks a push")
	contains(d.reason, "or name what is actually unready about it")
	contains(d.reason, "How is that a valid reason?")
}

test_stacked_entry_among_plain_ones if {
	mixed := concat("\t", [tagged, trim_prefix(stacked_tagged, "AUTHALLPENDING:")])
	halts := guard.halt with input as stop_event(mixed)
	some d in halts
	contains(d.reason, concat("", ["feat/old: authorize ", old]))
	contains(d.reason, "never blocks a push")
}

test_halt_on_object_signal if {
	halts := guard.halt with input as {
		"hook_event_name": "Stop",
		"signals": {"last_assistant_authorize_all_pending": {"output": tagged, "exit_code": 0}},
	}
	"ER-EFFECTS-AUTHORIZE-ALL-PENDING" in rule_ids(halts)
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_tag_without_entries if {
	halts := guard.halt with input as stop_event("AUTHALLPENDING:\t ")
	count(halts) == 0
}

test_no_halt_on_untagged_output if {
	halts := guard.halt with input as stop_event("feat/old: authorize abc")
	count(halts) == 0
}

test_no_halt_on_absent_signal if {
	halts := guard.halt with input as {"hook_event_name": "Stop", "signals": {}}
	count(halts) == 0
}

test_no_halt_on_non_stop_event if {
	halts := guard.halt with input as {
		"hook_event_name": "PreToolUse",
		"signals": {"last_assistant_authorize_all_pending": tagged},
	}
	count(halts) == 0
}
