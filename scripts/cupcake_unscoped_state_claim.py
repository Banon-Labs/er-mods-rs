"""Detect a closing message that makes an UNSCOPED universal claim about system state.

The incident (2026-09-06). The turn closed with:

    "Measured, and for this bug the answer is no: 395 of 417 addresses have a verified 1.17 row,
     and both of the last two runs contain zero refused lines -- nothing on the boot/title/load
     path is silently switched off, so dead features are not what is hiding this bug."

The user: "How can you say with any confidence what is hiding the bug if we have features that
aren't working?" -- and then: "I need to know if I need to add compounding rego policies so when
you say things factually, you must provide the evidence."

The claim was false. The evidence measured exactly one mechanism: address translation refusing to
return a 1.17 address, which logs `REFUSED`. The sentence generalised that to all mechanisms. A
feature that is compiled in and hard-disabled emits no log line at all, so it is invisible to that
measurement by construction -- and a census run minutes later found twelve gates whose entire body
is `false`, nine of them in crates/er-quickload/src/experiments/gating/runtime_modes.rs and several
on the title/Continue path (live_dialog_enabled:12, title_resource_memory_gfx_enabled:52,
title_menu_resource_observer_enabled:90, auto_confirm_enabled:97, continue_drive_enabled:101,
arm_probe_enabled:105, native_arm_loop_enabled:109, title_accept_enabled:113,
title_accept_inject_enabled:117), plus stay_active_enabled
(crates/er-quickload/src/experiments/input_block.rs:510). (Two more the census listed --
trigger_capture in crates/er-telemetry-core/src/lib.rs:273 and wait_for_process_window in
crates/er-game-base/src/game_window.rs:116 -- are `#[cfg(not(windows))]` host-build stubs, not
product gates. Saying so is the same discipline this module enforces.)

Why a citation gate would not have caught it, and this one must. The numbers were already in the
sentence -- "395 of 417", "zero REFUSED lines". Demanding evidence would have been satisfied by the
evidence that was there and still wrong. The defect is not missing evidence; it is the universal
QUANTIFIER stretched over system state ("nothing ... is switched off") when one mechanism was
measured. So the detector fires on the unscoped universal itself, and the required repair is to
RESCOPE the sentence to the mechanism actually measured ("no address-translation refusal was
logged") and to say which mechanisms the evidence does not cover -- never to bolt on a number.

Sibling, not duplicate, of cupcake_unbacked_claim. That one asks "did the artifact you claim you
built get built?" -- a question about the TURN. This one asks "does your evidence cover the scope
you just claimed?" -- a question about the sentence. A turn can pass either and fail the other.

Kept as an importable module rather than an inline heredoc so it is unit-testable without a live
transcript, exactly like its sibling. scripts/test-unscoped-state-claim-classifier.py pins it.
"""

from __future__ import annotations

import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from cupcake_turn_scan import is_structure_line, prose_paragraphs, scrub  # noqa: E402  (path set above)

# --- what a quantifier looks like ---------------------------------------------------------------

# Words that follow a bare "no" without quantifying anything ("no longer", "no doubt"). Without this
# stoplist, "the gate is no longer disabled" -- a precise claim about one gate -- reads as a
# universal, and the guard starts contradicting the very rescoping it demands.
_NO_STOP = (
    r"longer|more|matter|idea|way|doubt|such|sense|use|need|point|reason|worse|better|further"
    r"|question|good|harm|change"
)

# "none of that", "none of it" -- the quantifier is bound by ANAPHORA to the specific thing just
# discussed, which is a scoped claim, not a generalisation.
_PRONOUN = r"that|this|it|them|these|those|which|him|her"

# "nothing else", "no other" -- the same anaphora: the quantifier ranges over what is left of a set
# the text has just listed, so it is scoped by that list. Measured 2026-11-29 on a real closing
# message (fixture ask_need_it_authorize_reply.jsonl): "On both PRs, every red job (lint,
# cargo-build, and the report job ...) is a `cargo fmt --check` diff. Nothing else fails." halted,
# although the CI job list it closes over was read in full. Negative forms only; "everything else"
# still fires through the positive universals.
_ANAPHORA_COMPLEMENT = r"else|other|others"

# Negative quantifiers. These are the ones that make the "no X <verb>s" shape a generalisation.
_NEG_ALTS = (
    r"nothing(?!\s+(?:" + _ANAPHORA_COMPLEMENT + r")\b)"
    r"|none\s+of\s+(?!(?:" + _PRONOUN + r"|the\s+others?)\b)"
    r"|not\s+one"
    r"|no\s+(?!(?:" + _NO_STOP + r"|" + _ANAPHORA_COMPLEMENT + r")\b)\w+"
)

# Positive universals. Only the copula shape reads these.
_POS_ALTS = r"everything|every\s+\w+|all\s+(?:of\s+the\s+|of\s+)?\w+"

# `never` is in neither list, and its absence is a measurement rather than an oversight. Run over
# 436 closing prose blocks from six real session transcripts, a standalone `never` quantifier
# produced four false positives and zero true positives -- "the title never hands off", "the
# ending-request evaluator was never involved", "that early-out may never fire at all". Every one of
# them attaches `never` to a named subject, which is the scoped sentence this guard exists to ask
# for. `never` survives as a _FILLER, so "nothing is never switched off" still fires through the
# quantifier that actually carries the overreach. The gap this leaves is stated in the metadata of
# .cupcake/policies/claude/no_unscoped_state_claim.rego and pinned as a test case.
_QUANT_NEG = r"(?:" + _NEG_ALTS + r")"
_QUANT = r"(?:" + _NEG_ALTS + r"|" + _POS_ALTS + r")"

# --- what a state predicate looks like ----------------------------------------------------------

# Adjectives and participles that describe the condition of the system, as opposed to what a run
# emitted. Multi-word forms come first so the alternation cannot settle for a shorter prefix.
# Deliberately a closed vocabulary rather than a generic "<verb>ing": a generic form fires on this
# repo's own guard prose ("a promise nothing is going to keep"), and a guard that cries wolf gets
# ignored -- the failure mode both Stop guards were written to avoid.
_STATE = (
    r"(?:switched\s+(?:off|on)"
    r"|turned\s+(?:off|on)"
    r"|to\s+blame"
    r"|at\s+fault"
    r"|in\s+play"
    r"|the\s+(?:cause|culprit|problem|reason)"
    r"|silently\s+\w+"
    r"|off|disabled|dead|stale|broken|working|failing|blocking|hiding|missing"
    r"|wrong|affected|unaffected|involved|responsible|enabled|active|inactive|inert|intact"
    r"|healthy|interfering|contributing|causing"
    r")"
)
# `running` and `firing` were in that list and are deliberately out: measured against real
# transcripts they matched "nothing is running" and "everything is running" -- statements about
# live processes, i.e. run outcomes, which is the category this guard must leave alone.

# Finite verbs that assert a system-state relationship rather than a measured emission. Third-person
# singular only (`-s`), which is a cheap part-of-speech filter rather than a stylistic choice: the
# bare forms are also nouns, and "started a second load with no destination block" matched `block`
# as a verb until this narrowed. `blocks` is gone entirely for the same reason.
_STATE_VERB = r"(?:fires|affects|matters|breaks|interferes|contributes|causes|hides|fails)"

_COPULA = r"(?:is|are|was|were|'s|'re|remains?|stays?)"

# Adverbs and hedges that legitimately sit between the copula and the state word. "silently" is here
# and inside _STATE on purpose: either parse reaches the same verdict for "is silently switched off".
_FILLER = (
    r"(?:not|never|ever|still|now|actually|really|currently|being|silently|quietly|already|simply"
    r"|just|all|entirely|completely|fully|any|the|somehow|therefore|obviously|clearly)"
)

# How far a quantifier may reach for its predicate. Long enough for "nothing on the boot/title/load
# path is ..." (29 characters of subject), short enough that two unrelated halves of a clause do not
# get married to each other.
#
# The gap may not contain a comma, which is the other half of that marriage ban and was measured, not
# guessed: "a 36-point mouse sweep moves nothing, injection is inert because the menu reads a
# different field" married the `nothing` of one clause to the `is inert` of the next and halted a
# turn that had said nothing wrong. The cost of the rule is real and accepted -- "nothing on the boot
# path, including the title hooks, is switched off" now passes -- because a guard that fires on
# correct prose is one the next agent learns to route around.
_WINDOW = 80
_GAP = r"[^.;:,]{0," + str(_WINDOW) + r"}?"

_SHAPE_COPULA = re.compile(
    _QUANT + r"\b" + _GAP + r"\b" + _COPULA + r"\b"
    r"(?:\s+" + _FILLER + r"\b)*"
    r"\s+" + _STATE + r"\b",
    re.IGNORECASE,
)

# "no X <verb>s". Negative quantifiers only: with the positive universals allowed, "the commit
# clears all seven gates it fails on" halted -- `all seven` reaching across to `fails`. A positive
# universal over system state still fires, through the copula shape ("everything is working").
_SHAPE_VERB = re.compile(
    _QUANT_NEG + r"\b" + _GAP + r"\b" + _STATE_VERB + r"\b",
    re.IGNORECASE,
)

_SHAPES = (_SHAPE_COPULA, _SHAPE_VERB)

# --- the three escapes ---------------------------------------------------------------------------

# (1) a first-person confession of absence. "I have not built it", "nothing was created", "I did not
# write the gate". Admitting a thing does not exist is the behaviour being asked for and must never
# be punished -- the sibling guard makes the same carve-out for the same reason.
_CONFESSION = re.compile(
    r"\bI\s+(?:have\s+not|haven't|had\s+not|hadn't|did\s+not|didn't|do\s+not|don't|have\s+never"
    r"|never|cannot|can't|could\s+not|couldn't|am\s+not|'m\s+not)\b",
    re.IGNORECASE,
)

# Creation/existence verbs. A quantifier over these is a statement about authorship ("nothing was
# created", "no PR exists"), not a generalisation about how the system behaves.
_AUTHORSHIP = re.compile(
    r"\b(?:built|create[sd]?|wrote|written|added|ships?|shipped|landed|implemented|wired|made"
    r"|exists?|existed|deleted|removed|committed|pushed|staged)\b",
    re.IGNORECASE,
)

# (2) a measured run outcome. "the run produced no REFUSED lines", "zero characters loaded",
# "no PR exists", "0 CPU ticks". A bounded observation that carries its own subject is exactly the
# kind of sentence this guard wants more of -- it is the repair, not the defect.
_RUN_ARTIFACT = re.compile(
    r"\b(?:line|lines|entry|entries|record|records|row|rows|hit|hits|match|matches|occurrence"
    r"|occurrences|message|messages|warning|warnings|error|errors|crash|crashes|exception"
    r"|exceptions|output|stdout|stderr|log|logs|tick|ticks|byte|bytes|frame|frames|sample"
    r"|samples|pr|prs|commit|commits|exit\s+code)\b",
    re.IGNORECASE,
)
_RUN_VERB = re.compile(
    r"\b(?:logged|appeared|printed|emitted|produced|observed|recorded|reported|returned|exited"
    r"|contain(?:s|ed)?|show(?:s|ed)?|loaded|counted|measured|came\s+back|yielded)\b",
    re.IGNORECASE,
)

# (3) a named mechanism. The quantifier is bound to a concrete, named signal/log/mechanism token
# rather than to a whole subsystem: "no address-translation refusal was logged", "no refused line
# appeared". That is the rescoped sentence the halt asks for, so it must pass.
_MECHANISM_NOUN = re.compile(
    r"\b(?:refusals?|semaphores?|oracles?|counters?|signals?|telemetry|probes?|assertions?"
    r"|breakpoints?|hook\s+hits?|log\s+lines?|log\s+entr(?:y|ies))\b",
    re.IGNORECASE,
)

# An identifier carrying an underscore is a name, not a category: ER_QUICKLOAD_LIVE_DIALOG,
# live_dialog_enabled, oracle_player_present.
_IDENTIFIER = re.compile(r"\b\w+_\w+\b")

# A bare all-caps token is ambiguous -- Refused is a log token, but nothing and every are this
# repo's house emphasis, and reading those as mechanism names would let the guard escape the exact
# sentence it exists to catch. So an all-caps token only counts when a log-ish noun sits beside it.
_CAPS_TOKEN = re.compile(r"\b[A-Z][A-Z0-9]{2,}\b")
_LOG_NOUN = re.compile(
    r"\b(?:line|lines|log|logs|entry|entries|record|records|message|messages|marker|token"
    r"|warning|warnings|counter|field)\b",
    re.IGNORECASE,
)
_CAPS_NEIGHBOURHOOD = 24


# --- text preparation ---------------------------------------------------------------------------

def strip_quoted(text: str) -> str:
    """Remove fenced/backticked/quoted spans so quoting this policy, its test fixture, or someone
    else's sentence cannot trip the guard. The sibling classifiers' rule (`cupcake_turn_scan.scrub`
    with the 400-character quote cap), plus curly-quoted spans; each guard passes its own flags, so
    a change to one guard's stripping is a change to its call, not to the others'."""
    return scrub(text, quote_cap=400, curly=True)


_SENTENCE_SPLIT = re.compile(r"(?<=[.!?])\s+")

# Where one clause ends and the next begins. Clause granularity is the whole point of this module:
# the incident sentence carried its evidence ("both of the last two runs contain zero refused
# lines") and its overreach ("nothing on the boot/title/load path is silently switched off") in the
# same sentence, so a sentence-level scan would have found refused sitting right there and escaped
# on it. Splitting first is what keeps the evidence from laundering the generalisation.
# Bare commas are deliberately not separators -- "nothing on the boot path, including the title
# hooks, is switched off" must stay one clause, or the subject and its predicate are torn apart.
_CLAUSE_SPLIT = re.compile(
    r"\s+-{2,}\s*"
    r"|\s*[—–]\s*"
    r"|[;:]\s+"
    r"|,\s+(?:so|and|but|yet|which|because|while|though|although|since|then|however)\b\s*",
    re.IGNORECASE,
)


def prose_lines(text: str) -> list[str]:
    """The lines of `text` a reader actually READS: no fenced code, no tables, no list items, no
    headings. Both filters come from cupcake_turn_scan so this guard and the wall-of-text guard can
    never disagree about what a table row is."""
    out: list[str] = []
    for block in prose_paragraphs(text or ""):
        for line in block.splitlines():
            if not is_structure_line(line):
                out.append(line)
    return out


def clauses(text: str) -> list[str]:
    """Prose clauses of `text`, quoted spans removed and markdown emphasis flattened."""
    out: list[str] = []
    for line in prose_lines(strip_quoted(text or "")):
        line = line.replace("*", "")
        for sentence in _SENTENCE_SPLIT.split(line):
            for clause in _CLAUSE_SPLIT.split(sentence):
                clause = " ".join(clause.split()).strip(" ,.;:-")
                if clause:
                    out.append(clause)
    return out


# --- classification -------------------------------------------------------------------------------

def is_absence_confession(clause: str) -> bool:
    """True when the clause admits something does not exist / was not done."""
    return bool(_CONFESSION.search(clause) or _AUTHORSHIP.search(clause))


def is_run_outcome(clause: str) -> bool:
    """True when the clause reports what a run emitted rather than how the system is configured."""
    return bool(_RUN_ARTIFACT.search(clause) and _RUN_VERB.search(clause)) or bool(
        re.search(r"\b(?:zero|[0-9]+)\b", clause) and _RUN_VERB.search(clause)
    )


def names_a_mechanism(clause: str) -> bool:
    """True when the quantifier is bound to a concrete named signal/log/mechanism token."""
    if _MECHANISM_NOUN.search(clause) or _IDENTIFIER.search(clause):
        return True
    for m in _CAPS_TOKEN.finditer(clause):
        lo = max(0, m.start() - _CAPS_NEIGHBOURHOOD)
        hi = min(len(clause), m.end() + _CAPS_NEIGHBOURHOOD)
        if _LOG_NOUN.search(clause[lo:hi]):
            return True
    return False


def is_unscoped(clause: str) -> bool:
    """True when this clause stretches a universal/negative quantifier over system state and none of
    the three escapes applies."""
    if not any(shape.search(clause) for shape in _SHAPES):
        return False
    return not (
        is_absence_confession(clause) or is_run_outcome(clause) or names_a_mechanism(clause)
    )


def unscoped_clauses(text: str) -> list[str]:
    """Every offending clause in `text`, in order."""
    return [c[:220] for c in clauses(text) if is_unscoped(c)]


def offending_clause(final_text: str) -> str:
    """The first unscoped universal state claim in the closing prose, or '' when it is clean."""
    hits = unscoped_clauses(final_text)
    return hits[0] if hits else ""


def stop_signal(hook) -> None:
    """The `last_assistant_unscoped_state_claim` signal, run by scripts/cupcake_stop_signal.py: the
    UNSCOPED line for the last turn that said something, or nothing.

    `text_runs[-1]` is the closing contiguous prose run, the block the user is left reading. Using
    the whole turn instead would scan mid-turn narration the turn has already superseded."""
    turn = hook.turn
    if turn is None:
        return
    runs = turn.text_runs
    hit = offending_clause(runs[-1] if runs else "")
    if hit:
        print("UNSCOPED:" + hit)
