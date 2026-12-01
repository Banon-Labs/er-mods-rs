# METADATA
# scope: package
# title: Ban ending a turn on an action parked behind the user's future say-so
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-DEFERRED-OFFER
#   description: >-
#     User directive 2026-09-15. A turn ended with "The game is down (`0xc0000005` at
#     `ersc+0x89e23`); relaunching is the next step whenever you want it." The user's entire reply
#     was "I always want."
#
#     THE SHAPE. A DEFERRED OFFER names an action the agent is already authorised to take, then
#     attaches a condition that hands the timing to the user: "whenever you want", "when you're
#     ready", "if you'd like", "just let me know", "on standby". It is not a question -- nothing is
#     asked -- so it slips past every guard that keys on asking, and it is not an idle hold, because
#     the turn may have done a great deal of real work first. It costs a round trip whose only
#     possible content is "yes, go on".
#
#     WHY NO SIBLING ALREADY COVERS IT, MEASURED RATHER THAN ASSERTED. The real transcript was
#     replayed through every Stop signal in .cupcake/signals/. Exactly one produced a fact about the
#     sentence: last_assistant_diagnosis_without_fix extracted
#     `deferral=relaunching is the next step whenever you want it.` and then stayed silent, because
#     its `deferred` rule requires `edited == "0"` and that turn had edited a file. That exemption is
#     right for the guard that owns it -- a turn which diagnosed and wrote nothing is a different
#     defect -- and it is precisely the hole here, because the parking is the failure and doing real
#     work first does not excuse it. So this guard has no `acted` and no `carried` exemption, which
#     is what distinguishes it from every sibling rather than duplicating one.
#     no_described_next_step misses it twice over: its `next_noun` pattern needs a copula directly
#     after "step" and the failing sentence puts the deferral there instead, and its handoff
#     exemption matches `when\s+you`, which "whenever" is not.
#
#     THE VIOLATION IS A CONJUNCTION OF FOUR FACTS, computed in the signal:
#       1. the closing region parks an action on the user's future say-so;
#       2. the turn names no genuine external blocker -- a credential, an interactive login, a
#          purchase, sudo, a merge or an undraft only the user may perform, a guard refusal;
#       3. the turn needs nothing only the user can supply -- an in-game observation with no
#          memory-read oracle, a subjective preference, a real question;
#       4. the parked action is not destructive or irreversible, which the standing orders say to
#          stop in front of rather than take unasked.
#     Facts 2-4 mirror the legitimate turn-endings AGENTS.md already enumerates; any one of them
#     means the turn is fine and the signal stays silent.
#
#     The signal emits ONE facts line --
#     DEFEROFFERFACTS|offer=<clause>|extblocked=0|1|userneed=0|1|destructive=0|1 -- so the
#     OBSERVATION lives in the shell and the RULE lives here, where it is unit-testable. Empty
#     signal -> no halt.
#
#     NO REGEX IN THIS FILE, ON PURPOSE. cupcake runs policies as WASM, and its compiled-regex cache
#     faults under load (see the note in teardown_must_relaunch.rego); a crashed evaluation returns
#     an empty decision set, which reads as a clean allow and silences every other guard at once.
#     All pattern matching lives in the signal shell script.
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_deferred_offer"]
package cupcake.policies.claude.no_deferred_offer

import rego.v1

# Enforcement: block turn-end when the closing message parked an action the agent could have taken.
halt contains decision if {
	input.hook_event_name == "Stop"
	parked
	decision := {
		"rule_id": "ER-EFFECTS-NO-DEFERRED-OFFER",
		"reason": reason,
		"severity": "HIGH",
	}
}

# The conjunction. `extblocked`, `userneed` and `destructive` are the three ways out, and each is one
# of the turn shapes AGENTS.md says may legitimately end on the user.
parked if {
	offer != ""
	extblocked == "0"
	userneed == "0"
	destructive == "0"
}

reason := msg if {
	msg := concat("", ["You ended the turn parking an action you are already authorised to take on the user's future say-so: '", offer, "'. That sentence asks nothing, so it does not read as a question, and the only reply it admits is 'yes, go on' -- which is why the answer to it on 2026-09-15 was 'I always want'. It costs the user a round trip that carries no information in either direction, and the work still does not exist. TAKE THE ACTION NOW, in THIS turn: make the tool call that does it; if something genuinely blocks it, say what blocks it in ONE line. A blocker is a credential or login only they have, a decision only they own, an in-game observation you have no memory-read oracle for, or a destructive step that must not be taken unasked -- it is not 'the user has not said go yet'. Do NOT rewrite the sentence to slip past this check: dropping the condition while still not acting is the same defect with better grammar."])
}

# --- signal parsing ------------------------------------------------------------------------------
# DEFEROFFERFACTS|offer=<clause>|extblocked=0|userneed=0|destructive=0
# The leading tag carries no "=" so it drops out of the fact map on its own. A field the signal omits
# falls back to a default that does NOT exempt: a degraded or crafted signal halts rather than buys
# silence, matching how the sibling guards treat a broken facts line.
fact[k] := v if {
	some kv in split(raw, "|")
	n := indexof(kv, "=")
	n > 0
	k := trim(substring(kv, 0, n), " \t\r\n")
	v := trim(substring(kv, n + 1, -1), " \t\r\n")
}

offer := object.get(fact, "offer", "")

extblocked := object.get(fact, "extblocked", "0")

userneed := object.get(fact, "userneed", "0")

destructive := object.get(fact, "destructive", "0")

raw := trim(matched_facts, " \t\r\n")

# Signal value tolerates both the bare-string and {output: ...} shapes cupcake may hand back.
matched_facts := p if {
	p := input.signals.last_assistant_deferred_offer
	is_string(p)
} else := p if {
	p := input.signals.last_assistant_deferred_offer.output
} else := ""
