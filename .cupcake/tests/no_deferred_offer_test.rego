# OPA unit tests for no_deferred_offer (the Stop-event halt on a turn that parked an action it was
# already authorised to take on the user's future say-so).
# Run with:
#   opa test .cupcake/system/commands.rego \
#     .cupcake/policies/claude/no_deferred_offer.rego \
#     .cupcake/tests/no_deferred_offer_test.rego
#
# The split of duty, same as the sibling guards. This file pins the RULE: which combination of facts
# halts a turn and what the correction says. The prose classification that produces those facts --
# which sentences count as parking an action, and which endings are exempt -- lives in the SIGNAL and
# is pinned by scripts/test-deferred-offer-signal.py against the verbatim failure. Between the two
# suites the corpus is covered end to end: text in, facts out, halt or no halt.
#
# The two cases the user asked for are asserted in BOTH layers on purpose, because they are the
# intent of the whole guard and a reader should be able to find them in either file:
#   * the verbatim closing message of 2026-09-15 -> HALT;
#   * a genuine external blocker ending          -> allow.
package cupcake.policies.claude.no_deferred_offer_test

import rego.v1

import data.cupcake.policies.claude.no_deferred_offer as guard

# The clause the signal lifts out of the verbatim turn that prompted this guard (2026-09-15). The
# whole message was a real report of real work; this half of its last sentence is the defect.
verbatim := "relaunching is the next step whenever you want it."

facts(offer, extblocked, userneed, destructive) := concat("", [
	"DEFEROFFERFACTS|offer=", offer,
	"|extblocked=", extblocked,
	"|userneed=", userneed,
	"|destructive=", destructive,
])

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_deferred_offer": sig},
}

stop_event_object_signal(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_deferred_offer": {"output": sig, "exit_code": 0}},
}

rule_ids(halts) := {d.rule_id | some d in halts}

halted(sig) if {
	halts := guard.halt with input as stop_event(sig)
	"ER-EFFECTS-NO-DEFERRED-OFFER" in rule_ids(halts)
}

# --- the two cases the user asked for -----------------------------------------------------------

# 1. The verbatim failure of 2026-09-15. An action the agent was already authorised to take, parked
# behind the user's future say-so, with no blocker, nothing only the user can supply, and nothing
# destructive about it. This is the turn the guard exists to refuse, and the user's whole reply to
# it was "I always want".
test_halt_on_the_verbatim_failure if {
	halted(facts(verbatim, "0", "0", "0"))
}

# 2. A genuine external blocker. "Blocked on an interactive Steam login you have to do yourself."
# names something the agent cannot do, so the turn is allowed to end on the user -- and a guard that
# punished it would push the agent toward silence, which is worse than the defect.
test_allow_when_a_genuine_blocker_is_stated if {
	not halted(facts("I'll relaunch whenever you're ready.", "1", "0", "0"))
}

# --- the remaining exemptions, each one a legitimate ending AGENTS.md enumerates ------------------

# Something only the user can supply: an in-game observation with no memory-read oracle, a
# subjective preference, a real question.
test_allow_when_only_the_user_can_supply_it if {
	not halted(facts("Let me know what you see on screen.", "0", "1", "0"))
}

# A destructive or irreversible step. The standing orders say to stop in front of one rather than
# take it unasked, so offering it and waiting is the correct shape and not the defect.
test_allow_when_the_parked_action_is_destructive if {
	not halted(facts("I can tear it down and relaunch whenever you want.", "0", "0", "1"))
}

# Nothing parked -> no halt. This is the overwhelmingly common case and the one that must stay cheap
# and silent: an empty signal means the closing region offered nothing.
test_allow_when_nothing_was_parked if {
	not halted("")
}

test_allow_on_a_facts_line_with_an_empty_offer if {
	not halted(facts("", "0", "0", "0"))
}

# The turn shape that distinguishes this guard from every sibling: the turn DID the work and parked
# only the next action. There is no `acted` fact and no `carried` fact to exempt it, deliberately --
# the real 2026-09-15 turn had edited a file, which is exactly why the diagnosis guard's `edited`
# exemption let it through.
test_halt_even_though_the_turn_did_real_work if {
	halted(facts(verbatim, "0", "0", "0"))
}

# --- the shape of the halt ------------------------------------------------------------------------

# Object-shaped signal ({output: ...}) is handled, since cupcake may hand back either shape.
test_halt_on_object_signal if {
	halts := guard.halt with input as stop_event_object_signal(facts(verbatim, "0", "0", "0"))
	"ER-EFFECTS-NO-DEFERRED-OFFER" in rule_ids(halts)
}

# The correction quotes the parked clause back, so the agent knows which action to go and take.
test_reason_quotes_the_parked_offer if {
	halts := guard.halt with input as stop_event(facts(verbatim, "0", "0", "0"))
	some d in halts
	contains(d.reason, verbatim)
}

# The correction says to take the action now, says to name the blocker in one line if there is one,
# and forbids rewriting the sentence to slip past -- which AGENTS.md already bans in prose.
test_reason_directs_the_action_to_be_taken if {
	halts := guard.halt with input as stop_event(facts(verbatim, "0", "0", "0"))
	some d in halts
	contains(d.reason, "TAKE THE ACTION NOW")
	contains(d.reason, "ONE line")
	contains(d.reason, "slip past")
}

# Severity matches the sibling Stop guards, so the halt is reported at the same weight.
test_halt_is_high_severity if {
	halts := guard.halt with input as stop_event(facts(verbatim, "0", "0", "0"))
	some d in halts
	d.severity == "HIGH"
}

# --- degraded signals -----------------------------------------------------------------------------

# A facts line that carries a clause but lost its flags halts rather than buys silence. A guard that
# went quiet on a malformed signal would be disarmed by any future change to the emitter.
test_degraded_line_with_a_clause_still_halts if {
	halted(concat("", ["DEFEROFFERFACTS|offer=", verbatim]))
}

# Garbage that carries no clause is not a violation.
test_garbage_signal_does_not_halt if {
	not halted("DEFEROFFERFACTS")
}

test_unrelated_text_does_not_halt if {
	not halted("no facts here")
}

# Only Stop. The same signal appearing on another event must not halt anything.
test_no_halt_on_other_events if {
	halts := guard.halt with input as {
		"hook_event_name": "PreToolUse",
		"signals": {"last_assistant_deferred_offer": facts(verbatim, "0", "0", "0")},
	}
	count(halts) == 0
}
