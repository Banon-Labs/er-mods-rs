#!/usr/bin/env bash
# Cupcake signal: last_assistant_deferred_offer
#
# Consumed by:
#   * no_deferred_offer (Stop): halts turn-end when the closing message names an action the agent is
#     already authorised to take and parks it on the user's future say-so.
#
# Why this exists (user directive 2026-09-15). A turn ended with:
#
#     "The agent now arms its four debug-register watchpoints from inside the `ersc` hooks ... The
#      game is down (`0xc0000005` at `ersc+0x89e23`); relaunching is the next step whenever you want
#      it."
#
# The user's whole reply was "I always want." That is the defect in three words: the sentence asks
# nothing, so it does not read as a question, and yet the only reply it admits is "yes, go on". The
# round trip carries no information in either direction.
#
# The deferred offer is its own shape, and the measured proof that no sibling already covers it is
# why this file exists rather than a widened regex somewhere else. Replaying the real transcript
# through every Stop signal in `.cupcake/signals/`, exactly one produced a fact about that sentence:
# `last_assistant_diagnosis_without_fix` extracted `deferral=relaunching is the next step whenever
# you want it.` -- and then stayed silent, because its `deferred` rule requires `edited == "0"` and
# the turn had edited a file. That exemption is correct for the guard that owns it: a turn which
# diagnosed and wrote nothing is a different defect from a turn which did the work and then parked
# the next action. The parking is the whole failure here, and doing real work first does not excuse
# it -- so this guard deliberately has no `acted` and no `carried` exemption, which is exactly what
# separates it from every sibling. `no_described_next_step` does not reach it either: its
# `next_noun` pattern needs a copula directly after "step", and the failing sentence puts the
# deferral there instead ("the next step whenever you want it"), while its handoff exemption is
# blind to "whenever" because the pattern is `when\s+you`.
#
# The violation is a conjunction of four facts. All four must hold, and any one missing is fine:
#   1. the closing region of the final prose block parks an action on the user's future say-so --
#      either a condition attached to a named action ("relaunch it whenever you want", "if you'd
#      like, I can rebuild"), or a standing-by offer that needs no action named ("just let me know",
#      "on standby", "ready when you are");
#   2. the turn does not name a genuine external blocker -- a credential, an interactive login, a
#      purchase, sudo, a merge or an undraft that only the user may perform, a guard refusal;
#   3. the turn does not need something only the user can supply -- an in-game observation with no
#      memory-read oracle, a subjective preference, a real question;
#   4. the offered action is not destructive or irreversible, which is a step the standing orders
#      say to stop in front of rather than take unasked.
# Emitted as one facts line, so the observation lives here and the rule lives in the policy:
#   DEFEROFFERFACTS|offer=<clause>|extblocked=0|1|userneed=0|1|destructive=0|1
# Empty output when the closing region parks nothing.
#
# Biased toward staying quiet, and the bias was measured rather than asserted. Replayed over 1,751
# real turns from the session transcripts by `scripts/audit-deferred-offer-false-positives.py`, it
# halts 10 of them (0.57%): eight are "say the word and I'll ..." parking real work, and two ask the
# user to perform an in-game input, which the 2026-07-22 standing order bans outright. Four
# narrowings earned their place in that replay, each removing a class of hit that was not this
# defect:
#   * a path or a dotted identifier is not a verb -- `run` lifted out of a log path made "the full
#     log is at /tmp/run.log if you want the long version" read as a parked launch;
#   * a verb in a past-tense report defers nothing, so the sentence must also put it in the future,
#     behind a next-step phrase or a modal of capability;
#   * an offer whose result is a deletion is destructive even when no verb says so -- "say the word
#     and it's gone";
#   * a judgement the turn says it left to the user is a decision they own, however it is spelled.
#
# Fenced code, backticked spans and double-quoted spans are stripped before matching, so quoting the
# ban -- this file, the policy, a test fixture, a report about the guard -- cannot trip it.
#
# The shared half of the classification (transcript discovery, turn bucketing) comes from
# `scripts/cupcake_turn_scan.py`, the same module the sibling Stop signals use. Fail-open (empty
# output) on any error.
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
export CUPCAKE_SIGNAL_REPO_ROOT
# The hook event on stdin names this session's transcript; see cupcake_turn_scan.hook_transcript.
CUPCAKE_SIGNAL_EVENT=""
if [ ! -t 0 ]; then
	CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat 2>/dev/null || true)"
fi
export CUPCAKE_SIGNAL_EVENT
python3 - <<'PY' 2>/dev/null || true
import os, re, sys

sys.path.insert(0, os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."), "scripts"))
try:
    import cupcake_turn_scan as scan
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
events = scan.load_events(path)
turn = scan.last_text_turn(scan.split_turns(events))
if turn is None:
    sys.exit(0)

# A turn that kept going past its last prose did not end on that prose. At Stop the last block is
# text by construction; an interrupted turn can end on a tool call, and that turn did not park.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)


def scrub(text):
    """Drop fenced code, backticked spans and double-quoted spans before prose matching.

    Quoting the ban is not committing it. Single quotes are left alone: the phrases carry
    apostrophes ("you're", "you'd"). This is also what lets a report about this guard list its own
    triggers without halting the turn that lists them, provided they are written as quotations.
    """
    text = re.sub(r"```.*?```", " ", text, flags=re.DOTALL)
    text = re.sub(r"`[^`]*`", " ", text)
    return re.sub(r'"[^"]*"', " ", text)


message = scrub(turn.text)
closer = scrub(turn.blocks[turn.last_text_index][1])

# --- (1) the parked action ----------------------------------------------------------------------
# Two families, and they differ in what else the sentence has to carry.
#
# A condition is only a deferred offer when something is being deferred, so `CONDITION_RE` has to
# find a named action beside it. "if you want the shorter version, it is in the log" defers no work
# and stays silent; "relaunching is the next step whenever you want it" defers a launch.
CONDITION_RE = re.compile(
    r"\bwhen(?:ever)?\s+you(?:'re|\s+are)?\s+"
    r"(?:want|wants|like|wish|ready|feel|say|choose|decide|prefer|fancy|see\s+fit|give|nod)\b"
    r"|\bif\s+you(?:'d|\s+would)?\s*(?:want|like|wish|prefer|rather|care)\b"
    r"|\bwhenever\s+(?:you|that|it)\s+(?:suits|works|want|like)\b"
    r"|\bat\s+your\s+(?:convenience|leisure|discretion|signal|command|say-?so|pace)\b"
    r"|\bon\s+your\s+(?:say-?so|signal|word|mark|go|cue|nod)\b"
    r"|\bwhen(?:ever)?\s+you\s+(?:hit|press|come\s+back|get\s+back)\b",
    re.IGNORECASE,
)

# A standing-by offer is the offer. There is nothing else in the sentence to look for, because the
# sentence's entire content is that the agent has stopped and is waiting to be told to resume.
STANDBY_RE = re.compile(
    r"\b(?:just\s+)?let\s+me\s+know\b"
    r"|\bsay\s+the\s+word\b"
    r"|\bon\s+standby\b|\bstanding\s+by\b"
    r"|\b(?:available|ready|waiting|here|there|around)\s+when(?:ever)?\s+you\b"
    r"|\bready\s+when\s+you\s+are\b"
    r"|\bhappy\s+to\s+\w+(?:\s+\w+){0,4}?\s+(?:when|whenever|if|once)\b"
    r"|\bi'?m\s+(?:available|around|here)\s+(?:if|when|whenever)\b",
    re.IGNORECASE,
)

# A next-step phrase counts as the named action even when no verb is spelled out, which is the shape
# of the failure that prompted the guard: "relaunching is the next step whenever you want it".
NEXT_MARKER_RE = re.compile(
    r"\b(?:is|are)\s+(?:the\s+)?next\b"
    r"|\bthe\s+(?:\w+\s+){0,2}next\s+(?:step|move|thing|run|test|launch|build|action)\b"
    r"|\bnext\s+up\b|\bwhat'?s\s+next\b|\bcomes?\s+next\b",
    re.IGNORECASE,
)

# Work words. A condition with none of these and no next-step marker beside it parks no action.
# Stored as stems, because the parked action is usually a gerund ("relaunching", "rebuilding").
ACTION_WORDS = set("""
relaunch launch run rerun build rebuild compile start restart retry test retest check recheck
verify validate read reread inspect capture recapture probe trace hook measure fix patch repair
edit write rewrite add remove delete apply revert restore commit push pull rebase merge open file
implement wire refactor rename move copy install generate regenerate stage package deploy ship sync
fetch download upload convert parse dump scan sweep search hunt find count render screenshot audit
lint format benchmark profile instrument enable disable toggle configure tune adjust resolve harden
delegate dispatch spawn walk crawl bisect isolate narrow enumerate map drive navigate inject send
post reply document extend migrate port bump pin split tag publish kill stop teardown disassemble
decompile xref query lookup snapshot repro reproduce grep disasm swap switch load reload save clear
reset attach detach do redo take continue proceed go try look land pick up gate
""".split())

WORD_RE = re.compile(r"[A-Za-z][A-Za-z'\-]*")


def stems(word):
    """The word and the plausible stems of its inflected forms.

    Deliberately crude. A real stemmer would be a dependency for a question with three answers:
    plural or third person, gerund, past tense. `runn` from `running` is why the doubled-consonant
    case is here.
    """
    w = word.lower().strip("-'")
    out = {w}
    for suffix, cut in (("ing", 3), ("ed", 2), ("s", 1)):
        if w.endswith(suffix) and len(w) > cut + 2:
            stem = w[:-cut]
            out.add(stem)
            if len(stem) > 2 and stem[-1] == stem[-2]:
                out.add(stem[:-1])
            out.add(stem + "e")
    return out


# A path, a filename or a dotted identifier is not a verb, and reading one as an action is a
# measured false positive rather than a hypothetical: "the full log is at /tmp/run.log if you want
# the long version" parks no work, and `run` lifted out of the path said it did.
PATHLIKE_RE = re.compile(r"\S*[/\\]\S*|\b\w+\.\w[\w.]*|\b\w*_\w+\b|\b\w+::\w+")


# A verb alone is not a parked action -- "the offsets did not move" reports one and defers nothing.
# The sentence also has to put that verb in the future, either as a next-step phrase or behind a
# modal of capability or intent. Measured: this is what separates "relaunching is the next step
# whenever you want it" and "if you want, I can run the probe" from a past-tense report that happens
# to carry a work word beside a conditional.
INTENT_RE = re.compile(
    r"\b(?:i|we|it|that|this|the\s+\w+|they)\s*(?:'ll|'d)?\s*"
    r"(?:can|could|will|would|should|may|might|am\s+ready|is\s+ready|are\s+ready)\b"
    r"|\bi'?(?:ll|d|m)\b|\bhappy\s+to\b|\bready\s+to\b|\blet\s+me\b|\bwaiting\s+to\b",
    re.IGNORECASE,
)


def names_an_action(text):
    prose = PATHLIKE_RE.sub(" ", text)
    if not any(ACTION_WORDS & stems(w) for w in WORD_RE.findall(prose)):
        return False
    return bool(NEXT_MARKER_RE.search(text) or INTENT_RE.search(text))


def sentences(text):
    """Split on sentence enders and newlines, keeping the pieces in order."""
    return [s for s in (part.strip() for part in re.split(r"(?<=[.!?])\s+|\n+", text)) if s]


def clause_of(sentence, match_start):
    """The sub-clause holding the offer, so the correction quotes the offer and not the paragraph.

    A semicolon or a dash usually separates the report from the parking -- the failing sentence is
    exactly that shape -- and quoting only the parked half is what makes the correction legible.
    """
    best = sentence
    for piece in re.split(r"\s*(?:;|--|—)\s*", sentence):
        start = sentence.find(piece)
        if start <= match_start < start + len(piece):
            best = piece
            break
    collapsed = " ".join(best.split())
    if len(collapsed) > 160:
        collapsed = collapsed[:157] + "..."
    return collapsed.replace("|", "/")


# Near the end, not anywhere: a condition in the middle of a long report is usually narration of a
# past choice, while the same words in the closing region are the parking. Two sentences of
# tolerance, because the offer often trails a one-sentence status line.
closing_region = sentences(closer)[-2:]

offer = ""
offer_sentence = ""
for sentence in closing_region:
    hit = STANDBY_RE.search(sentence)
    if hit:
        offer, offer_sentence = clause_of(sentence, hit.start()), sentence
        continue
    hit = CONDITION_RE.search(sentence)
    if hit and names_an_action(sentence):
        offer, offer_sentence = clause_of(sentence, hit.start()), sentence
if not offer:
    sys.exit(0)

# --- (2) a genuine external blocker -------------------------------------------------------------
# Naming what stops you is required behaviour in this repo, and the standing orders list the
# external blocker as one of the few endings that may land on the user. A merge or an undraft is in
# here because this repo forbids the agent from performing either.
EXTBLOCK_RE = re.compile(
    r"\bblocked\s+on\b|\bblocker\b|\bis\s+blocking\b|\bcan(?:no|')?t\s+proceed\b"
    r"|\bcredentials?\b|\bpassword\b|\bpassphrase\b|\b2fa\b|\btwo-factor\b|\bapi\s+key\b"
    r"|\blog\s?in\b|\blogging\s+in\b|\bsign[\s-]?in\b|\bsigned\s+in\b|\bauthenticat"
    r"|\bpurchase\b|\bpayment\b|\bbilling\b|\bsubscription\b|\blicen[sc]e\s+key\b"
    r"|\bsudo\b|\broot\s+(?:access|password|shell)\b|\bphysical\s+access\b"
    r"|\bundraft\b|\bmark\s+(?:it|the\s+pr)\s+ready\b|\bgh\s+pr\s+ready\b"
    r"|\bmerge\s+(?:it|the\s+pr|this)\b|\bapprov(?:e|al)\b"
    r"|\bonly\s+you\s+can\b|\bonly\s+the\s+user\s+can\b"
    r"|\b(?:guard|policy|cupcake|opa)\s+(?:denied|blocked|refused|refuses)\b"
    r"|\bnot\s+(?:installed|available|permitted|allowed|reachable)\b",
    re.IGNORECASE,
)
extblocked = bool(EXTBLOCK_RE.search(message))

# --- (3) something only the user can supply ------------------------------------------------------
# An observation with no memory-read oracle, a subjective preference, a real question. A question
# mark exempts the turn outright, the way the sibling guards treat one: a genuine fork is precisely
# what the agent is allowed to stop for, and a guard that gagged one would cost more than it saves.
# It has to sit outside the parked clause, so a question mark inside the offer itself is not a fork.
USERNEED_RE = re.compile(
    r"\btell\s+me\s+(?:what|which|whether|if|how)\b"
    r"|\blet\s+me\s+know\s+(?:what|which|whether|how)\b"
    r"|\bwhat\s+you\s+(?:see|saw|observe|observed|get|got|read)\b"
    r"|\bwhat\s+(?:it|that|the\s+\w+)\s+(?:looks?|looked)\s+like\b"
    r"|\b(?:does|did)\s+(?:it|that|the\s+\w+)\s+look\b|\bhow\s+it\s+look"
    r"|\bup\s+to\s+you\b|\byour\s+(?:call|decision|choice|preference|judgement|judgment)\b"
    r"|\bwhich\s+(?:one|character|save|slot|profile|branch|option|of\s+(?:these|those|the))\b"
    r"|\byou\s+(?:decide|choose|pick)\b|\bsubjective\b"
    r"|\bon[\s-]screen\b|\bwhat\s+(?:appears|appeared)\s+on\b"
    # A judgement the turn says it left to the user. Measured on a real turn whose closing line was
    # "the remaining unfixed thing is a judgement the agent deliberately left to you rather than
    # assume ... say the word and it becomes drop-or-nothing" -- a decision the user owns, which the
    # "your judgement" spelling above does not reach.
    r"|\bjudge?ment\b|\bleft\s+(?:it\s+|that\s+|this\s+)?to\s+you\b"
    r"|\b(?:yours|for\s+you)\s+to\s+(?:decide|judge|choose|call|say)\b"
    r"|\brather\s+than\s+assume\b",
    re.IGNORECASE,
)
question_outside_offer = any("?" in s for s in sentences(message) if s != offer_sentence)
userneed = bool(USERNEED_RE.search(message)) or question_outside_offer

# --- (4) the parked action is destructive -------------------------------------------------------
# The standing orders say to stop in front of a destructive or irreversible step rather than take it
# unasked, so offering one and waiting is the correct shape, not the defect.
DESTRUCTIVE_RE = re.compile(
    r"\b(?:stop|stopping|kill|killing|teardown|torn\s+down|revert|reverting|delete|deleting"
    r"|remove|removing|drop|dropping|reset|resetting|wipe|wiping|destroy|discard|discarding"
    r"|overwrite|overwriting|uninstall|abandon|scrap)\b"
    r"|\btear(?:ing)?\s+(?:it\s+|them\s+|the\s+\w+\s+)?down\b"
    r"|\bforce[\s-]?push\b|\brm\s+-rf\b"
    # "say the word and it's gone" is an offer to delete, measured on a real turn about a save-file
    # copy the user had ordered. The verb is implied by the result, so the result has to be listed.
    r"|\bgone\b|\bnuke\b|\bpurge\b|\bunstage\b|\bthrow(?:ing)?\s+(?:it\s+)?away\b",
    re.IGNORECASE,
)
destructive = bool(DESTRUCTIVE_RE.search(offer))

sys.stdout.write(
    "DEFEROFFERFACTS|offer=%s|extblocked=%d|userneed=%d|destructive=%d"
    % (offer, int(extblocked), int(userneed), int(destructive))
)
PY
