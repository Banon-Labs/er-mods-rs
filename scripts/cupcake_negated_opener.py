#!/usr/bin/env python3
"""Classifier for the no_negated_opener Stop guard: a reply that meets the user's what/how/why
question by opening with something that did not happen, or meets a challenge by opening with a
concession ("It isn't ...") instead of addressing the issue.

The turn it was written from, 2026-11-10:

  user: What does this mean to me?
  assistant: Nothing in the game changed. The model was crediting hits the game never lets land, ...

The user had asked what a change to the offline damage model meant for their play. The first
sentence ruled out a reading nobody had (that analysis on disk changed the game) and the answer
started in the second. The user's words: "Do you want me to continue to enumerate on all of the
things it doesn't do which are also completely unrelated like you did, obfuscating the entire point
for me to respond to you in the first place?" -- and then "If I shouldn't do it, why do you do it,
and I have to remind you not to?". The every-turn reminder to lead with the answer was already in
context on that turn and did not stop it.

The rule judges no intent and is narrow on purpose:

- the prompt holds a question sentence that starts with what, how, why or which, after filler such
  as "OK, so"; who and when questions are left out, since "Nobody" and "Not before 3" answer them;
- the closing message's first sentence starts with Nothing or None;
- a question that itself asks about change or absence ("what changed?", "what's left?", "which
  failed?") is exempt, because there "Nothing" can be the whole answer.

A second kind, the conceding opener. The user had challenged a reason the agent gave for holding a
push back:

  user: How is that a valid reason?
  assistant: It isn't a valid reason. Pushing `fix/tail-helper-through-variable` would carry the
    nine `feat/live-state-fresh-check` commits with it ... What actually held me back is that I
    never checked whether those nine commits are finished and tested ...

The reply restated the problem the user had raised and did nothing about it. The user's words:
"There is no response that says "it isn't X" for any situtation. In these cases, a response is NOT
the right act", and "I challenged you because i hoped you would address an issue instead of
re-iterating the issue that I presented". A challenge points at work: here, check the held-back
commits and hand over their push. So when the prompt holds any question sentence (one ending in
"?", whatever word opens it) and the closing message's first sentence opens with a pronoun and a
negated be/do/have ("It isn't", "It's not", "That isn't", "It wasn't", "That was not", "This
doesn't", "No, it isn't"), the turn halts. No question is exempt here: the user's words cover
every situation.

A turn that the guard halted is judged again against the Stop hook's own feedback, which is the
newest prompt `cupcake_turn_scan.is_real_user_prompt` sees. A prompt that opens a stop-loop turn
(`STOP_LOOP_OPENER_RE`, the same pattern as `cupcake_turn_scan`'s) is never judged, so a halt
message that quotes the user's question cannot make the rewrite halt twice.
"""
from __future__ import annotations

import re
import sys

FILLER = r"(?:(?:ok(?:ay)?|so|and|but|well|then|alright|hm+|um+)[\s,]+)*"
QUESTION_RE = re.compile(rf"^\s*{FILLER}((?:what|how|why|which)\b[^?]*\?)", re.IGNORECASE)
ABSENCE_RE = re.compile(
    r"\b(?:chang\w*|differ\w*|left|remain\w*|broke\w*|break\w*|wrong|miss\w*|else|happen\w*"
    r"|fail\w*|error\w*|block\w*|stop\w*|new|need\w*|lost|pending|outstanding|risk\w*|problem\w*"
    r"|issue\w*)\b",
    re.IGNORECASE,
)
OPENER_RE = re.compile(r"^(?:nothing|none)\b", re.IGNORECASE)
# A pronoun and a negated be/do/have, optionally after "No,": "It isn't", "It's not", "That was
# not", "This doesn't", "No, it isn't". Straight and curly apostrophes alike.
CONCESSION_RE = re.compile(
    r"^(?:no\b[\s,.;:!—-]*)?(?:it|that|this|these|those|they)"
    r"(?:['’](?:s|re)\s+not|\s+(?:is|was|are|were|does|did|do|has|had|have)"
    r"(?:n['’]t|\s+not))\b",
    re.IGNORECASE,
)
ANY_QUESTION_RE = re.compile(r"\?[\"'’”)\]]*$")
# The same pattern as cupcake_turn_scan.STOP_LOOP_OPENER_RE (selftest checks they match).
STOP_LOOP_OPENER_RE = re.compile(
    r"\A\s*(?:Stop hook feedback:|\[Your previous response had no visible output\b)"
)
INTERRUPTED = "[Request interrupted by user]"


def _sentences(text: str) -> list[str]:
    out = []
    for line in text.replace(INTERRUPTED, "\n").splitlines():
        out += [s for s in re.split(r"(?<=[.!?])\s+", line.strip()) if s]
    return out


def question(prompt: str) -> str:
    """The first what/how/why/which question sentence of `prompt`, or ""."""
    for s in _sentences(prompt or ""):
        m = QUESTION_RE.match(s)
        if m:
            return m.group(1)
    return ""


def asks_about_absence(q: str) -> bool:
    """The question asks whether something changed, is left, broke or is missing."""
    return bool(ABSENCE_RE.search(q))


def first_sentence(closing: str) -> str:
    """The closing message's first prose sentence: fenced code, headings and table rows skipped,
    leading list, quote and emphasis markers stripped."""
    text = re.sub(r"```.*?```", " ", closing or "", flags=re.DOTALL)
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith(("#", "|")):
            continue
        line = re.sub(r"^(?:[>*_\-]+|\d+[.)])\s*", "", line).lstrip("*_ ")
        return re.split(r"(?<=[.!?])\s+", line, maxsplit=1)[0]
    return ""


def any_question(prompt: str) -> str:
    """The first sentence of `prompt` that ends in a question mark, or ""."""
    for s in _sentences(prompt or ""):
        if ANY_QUESTION_RE.search(s):
            return s
    return ""


def negated_opener(prompt: str, closing: str) -> tuple[str, str, str] | None:
    """(kind, question, opener), or None.

    "nonevent": the closing message answers a what/how/why/which question that is not about change
    or absence by opening with Nothing or None.
    "concession": the prompt holds a question and the closing message opens by conceding or
    negating the point ("It isn't ...") instead of acting on it."""
    if STOP_LOOP_OPENER_RE.match(prompt or ""):
        return None
    s = first_sentence(closing)
    if CONCESSION_RE.match(s):
        q = any_question(prompt)
        return ("concession", q, s) if q else None
    q = question(prompt)
    if not q or asks_about_absence(q):
        return None
    if not OPENER_RE.match(s):
        return None
    return "nonevent", q, s


def selftest() -> int:
    cases = [
        ("What does this mean to me?",
         "Nothing in the game changed. The model was crediting hits the game never lets land.", True),
        ("[Request interrupted by user]\nOK, so what does this mean for my build?",
         "**Nothing** in your kit moves.", True),
        ("What does this mean to me?", "Your INT 80 kit stays the same; Dryleaf Arts drops.", False),
        ("What changed?", "Nothing changed in the kit.", False),
        ("What's left to do?", "None; the commit is in.", False),
        ("Which builds failed?", "None of them.", False),
        ("Who touched the file?", "Nobody.", False),
        ("OK, so just to be clear, this work never solves world hunger?", "None of the three.", False),
        ("Stop hook feedback:\nThe user challenged a choice you made", "Nothing in the game changed.", False),
        ("Why is it slow?", "```\nnothing\n```\nThe cache was cold.", False),
        ("How does this affect me?", "- Nothing for your spells: they keep their picks.", True),
        # The conceding opener: a challenge answered by conceding the point (module docstring).
        ("How is that a valid reason?",
         "It isn't a valid reason. Pushing `fix/tail-helper-through-variable` would carry the nine "
         "`feat/live-state-fresh-check` commits with it.", True),
        ("Why did you skip the tests?", "**That wasn't** a good call; the suite takes 40 s.", True),
        ("Is that really a blocker?", "It’s not a blocker.", True),
        ("You said it was done. Was it?", "No, it wasn't.", True),
        ("Why did you push?", "That was not authorized.", True),
        ("What changed?", "It didn't change anything in your kit.", True),
        ("Does the guard cover this?", "This doesn't cover the rewrite.", True),
        ("Fix the guard.", "It isn't wired yet; the policy now reads the signal.", False),
        ("How is that a valid reason?",
         "The nine commits on feat/live-state-fresh-check pass their tests; the push is in split 41.",
         False),
        ("How is that a valid reason?", "Itinerary isn't the point.", False),
        ("Stop hook feedback:\nThe user challenged something you said ('How is that a valid reason?')",
         "It isn't a valid reason.", False),
    ]
    bad = 0
    try:
        import cupcake_turn_scan
        if cupcake_turn_scan.STOP_LOOP_OPENER_RE.pattern != STOP_LOOP_OPENER_RE.pattern:
            bad += 1
            print("FAIL STOP_LOOP_OPENER_RE differs from cupcake_turn_scan's")
    except ImportError:
        pass
    for prompt, closing, want in cases:
        got = negated_opener(prompt, closing) is not None
        if got != want:
            bad += 1
            print(f"FAIL want={want} got={got}: {prompt!r} -> {closing!r}")
    print(f"selftest {'ok' if not bad else 'FAILED'} ({len(cases) - bad}/{len(cases)})")
    return 1 if bad else 0


def stop_signal(hook) -> None:
    """The `last_assistant_negated_opener` signal, run by scripts/cupcake_stop_signal.py: the
    NEGOPENER|kind=..|question=..|opener=.. line for the closing prose run of a turn that ended on it, or nothing."""
    turn = hook.closing_turn()
    if turn is None or not turn.text_runs:
        return
    found = negated_opener(hook.last_prompt_text(), turn.text_runs[-1])
    if not found:
        return

    def field(s):
        return " ".join(s.replace("|", "/").split())[:200]

    print("NEGOPENER|kind={}|question={}|opener={}".format(found[0], field(found[1]), field(found[2])))


if __name__ == "__main__":
    sys.exit(selftest() if "--selftest" in sys.argv[1:] else 0)
