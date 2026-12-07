#!/usr/bin/env python3
"""A cupcake signal's program, run by scripts/cupcake_stop_signal.py with no function argument.

    .cupcake/signals/last_assistant_described_next_step.sh

That file's header says why the signal exists, what it reads and what it prints. This body moved
here verbatim from its heredoc on 2026-12-05. The runner does what the heredoc opened with (the repo
root, the hook event, the imports and the transcript lookup, each failing open) and hands the
result over as `HOOK`.
"""
import os, re, sys

from cupcake_stop_signal import HOOK

scan, path = HOOK.scan, HOOK.path
events = scan.load_events(path)
turn = scan.last_text_turn(scan.split_turns(events))
if turn is None:
    sys.exit(0)

# A turn that kept going past its last prose did not end on that prose. At Stop the last block is
# text by construction; an interrupted turn can end on a tool call, and that turn acted.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)


# Fenced code, backticked spans and double-quoted spans are dropped before prose matching: quoting
# the ban is not committing it. Single quotes are left alone, since the phrases carry apostrophes.
# This is also what lets a report about this guard describe its own triggers without halting the
# turn that describes them, provided the triggers are written as quotations.
scrub = scan.scrub


def prose_only(text):
    """`scrub`, and then drop markdown table rows.

    A table cell is a status column, not a sentence, and the pipes between cells make one row read
    as a run-on clause. Measured on the replay: the row `| the rebind | vanilla | just changed,
    builds clean, not yet run |` was quoted back as a next step described and abandoned, and the
    clause the agent would have been shown was three unrelated cells joined by slashes.
    `cupcake_turn_scan.prose_paragraphs` already draws this line for the wall-of-text rule; this is
    the same line drawn for one row at a time. Applied only where a match is hunted, not to the
    message the exemptions read, so a blocker stated inside a table still exempts.
    """
    return "\n".join(
        line for line in scrub(text).splitlines() if not line.lstrip().startswith("|")
    )


# --- (1) a forward-looking prescription of a next action ---------------------------------------
# Each alternative is future-facing on its own. "the fix is to add a null check" is absent: it is
# how a fix just made is reported.
#
# The nouns a next action is named with, shared by both copula orders. Not `commit`: "X is the next
# commit on the branch" reports history.
NEXT_NOUNS = (r"(?:approach|step|steps|move|thing|test|experiment|run|probe|attempt|action|check"
              r"|pass|iteration|lead|angle|task|fix|edit|edits|change|changes|piece|job|patch"
              r"|measurement)")

# The participles undone work is named with: construction (`built`, `wired`, `written`) and
# measurement (`run`, `proven`, `watched`), since a log line the agent's own code prints is an
# oracle it has ("the unperformed measurement" in the policy).
DONE_WORDS = """
built rebuilt wired written rewritten implemented added created made done hooked patched fixed
applied plumbed generated staged packaged compiled extended ported integrated finished started
begun run rerun tested retested measured proved proven verified validated checked captured
recorded read exercised instrumented traced driven observed watched covered confirmed reproduced
landed
""".split()
DONE_PART = "(?:%s)" % "|".join(DONE_WORDS)
DONE_SET = set(DONE_WORDS)

PATTERNS = {
    # "the next step is reading X", "the honest next test is the user path", "the next probe goes at
    # the binding layer". An adjective or two may sit before "next".
    "next_noun": r"\b(?:the|a|an|my|our)\s+(?:\w+\s+){0,2}next\s+" + NEXT_NOUNS + r"\s+"
                 r"\b(?:is|are|would|will|should|follows|comes|goes|has\s+to|needs\s+to)\b",
    # The copula in front of the noun: "which is the next edit", "that would be the next change".
    # The pronoun is consumed, since `PRECEDING_DEMOTERS` holds `which` and `that`.
    "is_the_next": r"(?:\b(?:which|that|this|it)\b\s+)?"
                   r"(?:is|are|'s|would\s+be|will\s+be|becomes)\s+the\s+next\s+" + NEXT_NOUNS + r"\b",
    # "the right approach would be", "a better test will be".
    "would_be": r"\b(?:the|a|an|my|our)\s+(?:\w+\s+){0,2}"
                r"(?:fix|answer|solution|approach|move|play|tool|way|path|route|test|check|proof"
                r"|experiment|probe|lead|plan)\s+(?:here\s+|now\s+|then\s+)?(?:would|will|should)\s+be\b",
    "what_comes_next": r"\bwhat\s+(?:comes\s+next|needs\s+to\s+happen|has\s+to\s+happen)\s+is\b",
    "way_forward": r"\bthe\s+(?:way|path|route)\s+forward\s+is\b",
    # "would be to walk the address space".
    "would_be_to": r"\bwould\s+be\s+to\s+(?:go\s+|then\s+|just\s+|actually\s+|first\s+)?[a-z]+\b",
    # Undone work as a noun: "the remaining work is to wire it in", "the missing piece is the poll".
    # The `what remains`/`what is left` spellings need the infinitive, as `UNREAD_DEFER_RE` in
    # scripts/cupcake_diagnosis_without_fix.py does. Not `half`: "the remaining half is not a code
    # problem" is about scope.
    "remaining_work": r"\bthe\s+(?:remaining|outstanding|rest\s+of\s+the)\s+"
                      r"(?:work|piece|pieces|step|steps|change|changes|edit|edits|task|tasks|bit"
                      r"|bits)\s+(?:is|are|will\s+be|would\s+be)\b"
                      r"|\bthe\s+(?:work|piece|part|change|edit|step)\s+that\s+remains\s+(?:is|are)\b"
                      r"|\bwhat\s+remains\s+(?:to\s+be\s+done\s+)?is\s+to\b"
                      r"|\bwhat(?:'s|\s+is)\s+left\s+(?:to\s+do\s+)?is\s+to\b"
                      r"|\bthe\s+(?:only|one)\s+thing\s+(?:left|missing|still\s+missing)\s+is\b"
                      r"|\bthe\s+missing\s+(?:piece|half|part|bit)\s+is\b",
    # The work named as still owing: "that remains to be wired", "it still needs doing".
    "still_undone": r"\bremains?\s+to\s+be\s+" + DONE_PART + r"\b"
                    r"|\bstill\s+needs?\s+(?:doing|building|writing|wiring|implementing|hooking"
                    r"|testing|running|measuring)\b"
                    r"|\bstill\s+needs?\s+to\s+be\s+" + DONE_PART + r"\b"
                    r"|\b(?:still|yet)\s+to\s+be\s+" + DONE_PART + r"\b",
    # The absence as a state: "the poll is not implemented yet". `yet` is required: without it,
    # "it is not proven at runtime" is a caveat ending a delivered report.
    "not_yet_done": r"\bnot\s+yet\s+(?:been\s+)?" + DONE_PART + r"\b"
                    r"|\bnot\s+(?:been\s+)?" + DONE_PART + r"\s+yet\b"
                    r"|\b(?:isn'?t|aren'?t|hasn'?t|haven'?t)\s+(?:yet\s+(?:been\s+)?" + DONE_PART
                    + r"\b|(?:been\s+)?" + DONE_PART + r"\s+yet\b)",
}
COMPILED = {name: re.compile(rx, re.IGNORECASE) for name, rx in PATTERNS.items()}

# The word directly ahead of the phrase can make it an object or a subordinate clause instead of a
# prescription, and then it prescribes nothing. Measured cases: "on the next run:", "the part that
# decides the next step:", "a live suspect that the next run will confirm or clear".
PRECEDING_DEMOTERS = set("""
on in for at by during before after with to from of about within against under over
that which whether while unless because since though although if when
decides decided decide names named name mentions mentioned describes described
""".split())

# A sentence framed as a qualification ("One caveat ...: that branch is not written yet, so ...")
# is one. Only for `not_yet_done`, the family whose grammar a caveat shares.
CAVEAT_FRAME_RE = re.compile(
    r"\bcaveat\b|\bto\s+be\s+clear\b|\bfor\s+the\s+record\b"
    r"|\bworth\s+(?:noting|saying)\b|\bnote\s+that\b|\bin\s+fairness\b",
    re.IGNORECASE,
)

# Work words. A prescription with none of these names no action a tool call could begin, so it is
# left alone: "the next step is obvious", "the way forward is clear".
ACTION_WORDS = set("""
run rerun rerunning running launch relaunch build rebuild compile check recheck reread recapture
verify validate test retest fix patch repair correct add remove delete write rewrite record save
update edit create commit push pull rebase merge open file implement apply revert restore capture
read inspect investigate search hunt trace disassemble disassembly decompile hook probe measure
measurement diff compare stage package install generate regenerate wire refactor rename move copy
kill restart retry send post reply document extend migrate port bump pin split tag publish deploy
sync fetch download upload convert parse dump scan sweep grep find count render screenshot audit
lint format benchmark profile instrument emit register enable disable toggle configure tune adjust
resolve ship harden delegate dispatch spawn walk crawl breakpoint xref xrefs disasm harness script
gate query lookup snapshot experiment repro reproduce bisect isolate narrow enumerate map mapping
press drive navigate inject searching walking tracing probing reading building running hooking
change changes wiring
""".split())

WORD_RE = re.compile(r"[A-Za-z][A-Za-z'\-]*")


sentence_span = scan.sentence_span


def sentence_around(text, pos):
    start, end = sentence_span(text, pos)
    return text[start:end]


def demoted(text, m):
    words = WORD_RE.findall(text[max(0, m.start() - 40):m.start()])
    return bool(words) and words[-1].lower() in PRECEDING_DEMOTERS


def concrete(text, m):
    """True when the prescription names work a tool call could begin.

    `DONE_WORDS` counts as well as `ACTION_WORDS`, because the participle in "the poll is not
    implemented yet" is the work word of that sentence and `implement` is only in the list in its
    bare form. Keeping two lists rather than stemming is deliberate: stemming would also fold
    `reading` into `read` and `running` into `run` for every sentence in this repo.
    """
    window = sentence_around(text, m.start()) + " " + text[m.end():m.end() + 140]
    words = [w.lower().strip("-'") for w in WORD_RE.findall(window)]
    return any(w in ACTION_WORDS or w in DONE_SET for w in words)


# The offending sentence, collapsed and clipped around the match, for quoting back at the agent.
clause = scan.clause


# The last qualifying match and its block index, which decides fact 2.
hit = None
hit_index = -1
for index, (kind, value) in enumerate(turn.blocks):
    if kind != "text":
        continue
    scrubbed = prose_only(value)
    for name, rx in COMPILED.items():
        for m in rx.finditer(scrubbed):
            if demoted(scrubbed, m) or not concrete(scrubbed, m):
                continue
            if name == "not_yet_done" and CAVEAT_FRAME_RE.search(sentence_around(scrubbed, m.start())):
                continue
            hit, hit_index = clause(scrubbed, m), index
if not hit:
    sys.exit(0)

# --- (2) something began it ---------------------------------------------------------------------
acted = any(
    kind == "tool" and scan.block_is_substantive(block)
    for kind, block in turn.blocks[hit_index + 1:]
)

message = scrub(turn.text)

# --- (3) the ball was handed to the user --------------------------------------------------------
# A question mark anywhere in the closing message exempts the turn. That is broad on purpose: a
# genuine fork is exactly what the agent is allowed to stop for, and this rule must never gag one.
HANDOFF_RE = re.compile(
    r"\?"
    r"|\bonce\s+(?:you|your|the\s+user)\b"
    r"|\bwhen\s+(?:you|your|the\s+user)\b"
    r"|\bafter\s+(?:you|your|the\s+user)\b"
    r"|\bif\s+(?:you|your|the\s+user)\b"
    r"|\byou'?(?:ll|d)\s+(?:need|have)\s+to\b|\byou\s+(?:need|have)\s+to\b"
    r"|\bneed\s+you\s+to\b|\bneed\s+the\s+user\s+to\b"
    r"|\blet\s+me\s+know\b|\btell\s+me\b|\bping\s+me\b"
    r"|\byour\s+call\b|\bsay\s+the\s+word\b|\bup\s+to\s+you\b"
    r"|\bwant\s+me\s+to\b|\bshall\s+i\b|\bshould\s+i\b"
    r"|\bwould\s+you\s+(?:like|prefer|rather)\b"
    r"|\bmy\s+recommendation\b|\bi\s+recommend\b"
    r"|\bnext\s+(?:session|turn)\b|\bre-?initiate\b|\bre-?ask\b"
    # "invade now and I'll read the log", as `BLOCKED_RES` in scripts/cupcake_stall_on_friction.py.
    r"|\b(?:and|then|once|after|when)\b[^.\n]{0,60}\bi'?ll\b"
    r"|\bonly\s+you\s+can\b"
    # An outcome only the user's eyes can settle ("not yet confirmed by you"). `by any oracle` alone
    # does not exempt: a missing instrument is the agent's to build.
    r"|\b(?:confirmed|verified|seen|observed|judged|decided)\s+(?:only\s+)?by\s+(?:you|the\s+user)\b"
    r"|\bby\s+(?:you|the\s+user)\s+or\s+by\b",
    re.IGNORECASE,
)
handoff = bool(HANDOFF_RE.search(message)) or scan.blocked_on_user(message)

# --- (4) a genuine blocker was stated -----------------------------------------------------------
# Reporting a blocker is required behaviour, and a step waiting on approval or on something landing
# is not a step that could have been begun. Both exempt.
BLOCKER_RE = re.compile(
    r"\bblocked\b|\bblocker\b|\bcannot\s+proceed\b"
    r"|\bcan(?:no|')?t\s+(?:proceed|run|test|verify|build|launch|start)\b"
    r"|\brequires?\s+(?:sudo|root|approval|a\s+game|a\s+live|the\s+game|physical|credentials|network)\b"
    r"|\bneeds?\s+(?:sudo|root|approval|a\s+game|a\s+live|the\s+game\s+running)\b"
    r"|\bnot\s+(?:available|installed|possible|permitted|allowed|reachable)\b"
    r"|\b(?:guard|policy|cupcake|opa)\s+(?:denied|blocked|refused|refuses)\b"
    r"|\bdestructive\b|\birreversible\b"
    r"|\b(?:when|once|after)\s+(?:they|it|those|these|the\s+\w+)\s+"
    r"(?:land|lands|merge|merges|complete|completes|finish|finishes|is\s+merged|are\s+merged)\b",
    re.IGNORECASE,
)
blocked = bool(BLOCKER_RE.search(message))

# --- (5) live background work is carrying it ----------------------------------------------------
# Something running covers the step only when the step waits on its result or it is a watcher this
# turn started; an hour-long game session does not carry an unrelated step.
WAITS_ON_RESULT_RE = re.compile(
    r"\b(?:when|once|after|as\s+soon\s+as|the\s+moment|while|until)\b[^.\n]{0,60}?"
    r"\b(?:it|that|they|its|their|the\s+\w+)\b"
    r"|\b(?:its|their)\s+(?:output|log|logs|result|results|findings?|verdict)\b"
    r"|\bwhatever\s+(?:it|they)\s+\w+"
    r"|\bif\s+(?:it|that|they)\s+\w+",
    re.IGNORECASE,
)
live = scan.live_background_work(events)
carried = bool(live) and (live.watcher or bool(WAITS_ON_RESULT_RE.search(message)))

sys.stdout.write(
    "NEXTSTEPFACTS|nextstep=%s|acted=%d|blocked=%d|handoff=%d|carried=%d"
    % (hit, int(acted), int(blocked), int(handoff), int(carried))
)
