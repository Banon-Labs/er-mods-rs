# METADATA
# scope: package
# title: Ban ending a turn on an unscoped universal claim about system state
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-UNSCOPED-STATE-CLAIM
#   description: >-
#     THE INCIDENT (2026-09-06). The turn closed with:
#
#       "Measured, and for this bug the answer is no: 395 of 417 addresses have a verified 1.17 row,
#        and both of the last two runs contain zero REFUSED lines -- nothing on the boot/title/load
#        path is silently switched off, so dead features are not what is hiding this bug."
#
#     The user: "How can you say with any confidence what is hiding the bug if we have features that
#     aren't working?" -- and then: "I need to know if I need to add compounding rego policies so
#     when you say things factually, you must provide the evidence."
#
#     The claim was FALSE. The evidence measured exactly ONE mechanism: address translation refusing
#     to return a 1.17 address, which logs `REFUSED`. The sentence generalised that to ALL
#     mechanisms. A feature compiled in and hard-disabled emits no log line at all, so it is
#     invisible to that measurement BY CONSTRUCTION -- and a census run minutes later found twelve
#     gates whose entire body is `false`, nine in
#     crates/er-quickload/src/experiments/gating/runtime_modes.rs and several on the title/Continue
#     path: live_dialog_enabled:12, title_resource_memory_gfx_enabled:52,
#     title_menu_resource_observer_enabled:90, auto_confirm_enabled:97, continue_drive_enabled:101,
#     arm_probe_enabled:105, native_arm_loop_enabled:109, title_accept_enabled:113,
#     title_accept_inject_enabled:117, plus stay_active_enabled
#     (crates/er-quickload/src/experiments/input_block.rs:510). (Two more the census listed,
#     trigger_capture and wait_for_process_window, are cfg(not(windows)) host-build stubs rather than
#     product gates -- saying so is the same discipline this rule enforces.)
#
#     WHY THIS IS NOT A CITATION GATE, which is the design point and the easiest thing to get wrong.
#     ATTACHING NUMBERS WOULD NOT HAVE CAUGHT IT: "395 of 417" and "zero REFUSED lines" were already
#     in that very sentence. The defect is not absent evidence, it is the UNIVERSAL QUANTIFIER
#     stretched over system state ("nothing ... is switched off") when one mechanism was measured. So
#     the rule fires on the unscoped universal itself, and the repair it demands is to RESCOPE the
#     sentence to the mechanism actually measured -- "no address-translation refusal was logged" --
#     and to name what the evidence does NOT cover. Never a number bolted onto the same overreach.
#
#     SIBLING of ER-EFFECTS-NO-UNBACKED-CLAIM, asking a different question. That rule asks "did the
#     artifact you say you built get built?", answered from the turn's tool calls. This one asks
#     "does your evidence cover the scope you just claimed?", answered from the sentence's grammar. A
#     turn can pass either and fail the other.
#
#     THE VIOLATION IS ONE FACT WITH THREE ESCAPES, all computed in the signal. The FINAL prose block
#     carries a clause where a universal/negative quantifier (nothing / no <noun> / none of / not one
#     / everything / every <noun> / all <noun>) governs a STATE predicate (is|are|was|were + off,
#     disabled, dead, broken, working, failing, hiding, missing, wrong, affected, involved,
#     responsible, the cause, silently ...; or "no X affects|causes|fails"), and none of these
#     applies:
#       1. a FIRST-PERSON CONFESSION OF ABSENCE ("I have not built it", "nothing was created") -- the
#          honest admission is the behaviour being asked for and must never be punished;
#       2. a MEASURED RUN OUTCOME ("zero characters loaded", "no PR exists", "the run produced no
#          REFUSED lines", "0 CPU ticks") -- a bounded observation carrying its own subject is the
#          REPAIR this rule wants more of;
#       3. a NAMED MECHANISM ("no address-translation refusal was logged", "no REFUSED line
#          appeared") -- the quantifier bound to a concrete named signal/log token instead of a whole
#          subsystem IS the rescoped sentence, so it has to pass.
#
#     BIASED HARD TOWARD NOT FIRING, and the rate was MEASURED, not asserted. Against 438 closing
#     prose blocks from six real session transcripts the first draft halted 5.7% of turns, mostly
#     wrongly ("the title never hands off", "nothing is running"); the shipped detector halts 0.7%,
#     and all three of those are genuine unscoped universals including the incident itself. Only the
#     closing block is scanned; quoted/backticked/fenced spans are stripped; tables, list items and
#     headings are structure rather than prose.
#
#     KNOWN GAP, stated so its silence is never mistaken for proof. A bare `never` attached to a
#     NAMED subject -- "the ending-request evaluator was never involved" -- does not fire, and
#     neither does the unscoped version of that shape, "the boot path is never disabled". `never` was
#     removed from the quantifier set because in 436 measured closing blocks it produced four false
#     positives and zero true positives, every one of them a correctly-scoped sentence. It survives
#     only as an adverb inside another quantifier's clause ("nothing is never switched off"). A
#     second gap: the comma rule that stops "moves nothing, injection is inert" from marrying two
#     clauses also lets "nothing on the boot path, including the title hooks, is switched off"
#     through. Both are deliberate; neither is closed here.
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_unscoped_state_claim"]
package cupcake.policies.claude.no_unscoped_state_claim

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	some p in [phrase]
	decision := {
		"rule_id": "ER-EFFECTS-NO-UNSCOPED-STATE-CLAIM",
		"reason": reason_for(p),
		"severity": "HIGH",
	}
}

reason_for(p) := msg if {
	msg := concat("", ["You are ending the turn on an UNSCOPED UNIVERSAL claim about system state: '", p, "'. A quantifier that covers EVERYTHING ('nothing is ...', 'no X is ...', 'everything is ...') asserts something about every mechanism in the system, and one measurement covers one mechanism. ADDING A NUMBER DOES NOT FIX THIS -- the sentence that forced this rule already carried '395 of 417' and 'zero REFUSED lines' and was still false, because a feature that is compiled in and hard-disabled emits no log line at all and is invisible to a log-based measurement by construction; twelve such gates were sitting on the boot/title/Continue path at the time. Do exactly one of these: (a) RESCOPE the sentence to the single mechanism you actually measured -- 'no address-translation refusal was logged' rather than 'nothing is switched off' -- AND state explicitly which mechanisms that evidence does NOT cover; or (b) DELETE the claim. A bounded observation with its own subject ('the run produced no REFUSED lines', 'no PR exists') passes this guard by design, and so does an honest 'I have not measured that'."])
}

phrase := p if {
	startswith(raw, "UNSCOPED:")
	p := trim(trim_prefix(raw, "UNSCOPED:"), " \t\r\n")
} else := p if {
	raw != ""
	p := raw
}

raw := trim(matched_phrase, " \t\r\n")

matched_phrase := p if {
	p := input.signals.last_assistant_unscoped_state_claim
	is_string(p)
} else := p if {
	p := input.signals.last_assistant_unscoped_state_claim.output
} else := ""
