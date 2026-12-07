#!/usr/bin/env python3
"""Classifier for the one_question_per_message Stop guard: a closing message that asks the user
more than one question, or that puts a statement around the one question it asks.

The turn it was written from, 2026-12-02: a closing message put eight decision questions to the
user in one table, one question a row. The user: "Give me one question at a time", then, refined
the same day, "Give me one question at a time without a statement proceeding it". A closing
message that asks the user something is the question and nothing else: the question the user has
to answer first, whole, with any answer options under it as a list or table.

What is counted, and what is not:

- a question is a sentence ending in `?` (emphasis and closing brackets ignored), or a table row
  holding one, counted once per row;
- not a question: text in fenced code or an inline code span, a double-quoted or curly-quoted
  span, a blockquote line, a sentence opening "You asked" (the convention of quoting the user's
  earlier question before its answer), and a rhetorical "Why? Because ..." whose next sentence
  starts with "Because";
- a statement is any other prose sentence, heading, blockquote or fenced block;
- list items and table rows without a question are answer options: allowed after the one
  question, a statement before it.

The same day the user added, of an evaluation that asked "rebuild buff-merge or drop it?" without
saying who uses that code: "I'm asking a lot of questions I would have hoped would have already been
answered by the initial investigation." So the one question carries its answer options, each saying
what it changes for whoever consumes the code (the pages, data files and scripts that read it), and
one of them marked recommended: the user only decides. Whether the consequences were traced is a
judgement this module cannot make; it checks the shape, at least two option items under the
question and one holding "recommend". A question about what the user perceives ("Does the font
look right to you?") is an observation, not a decision, and needs no options.

Verdicts (`verdict`): ("many", questions) when more than one question is asked; ("preamble", ...)
when a statement or structure comes before the one question; ("trailing", ...) when a prose
statement comes after it; ("bare", ...) when the question has fewer than two answer options under
it or none of them is recommended. A closer with no question is not judged at all.

`question_only(text)` is shared with the idle-hold and running-task signals: a closing message
that is one question alone is a turn blocked on the user, so it need not name running tasks.
"""
from __future__ import annotations

import re
import sys

FENCE_RE = re.compile(r"```.*?(?:```|\Z)", re.DOTALL)
INLINE_CODE_RE = re.compile(r"`[^`\n]*`")
QUOTED_RE = re.compile(r'"[^"\n]*"|“[^”\n]*”')
TABLE_SEP_RE = re.compile(r"^\|[\s:|-]*\|?\s*$")
LIST_RE = re.compile(r"^(?:[-*+]|\d+[.)])\s+")
HEADING_RE = re.compile(r"^#{1,6}\s+")
SENTENCE_SPLIT_RE = re.compile(r"(?<=[.!?])\s+")
YOU_ASKED_RE = re.compile(r"^\W*you\s+asked\b", re.IGNORECASE)
BECAUSE_RE = re.compile(r"^\W*because\b", re.IGNORECASE)
RECOMMEND_RE = re.compile(r"\brecommend", re.IGNORECASE)
# A question about what the user perceives is an observation, not a decision: their eyes are the
# instrument, and a recommended answer would be a guess at what they see. It needs no options.
# Both shapes are existing fixtures: "Does the font look right to you?" and "can you tell it apart
# from a Comet ...?" (2026-11-10).
PERCEPTION_RE = re.compile(
    r"\b(?:to\s+you|can\s+you\s+(?:tell|see|hear|notice|feel|spot|read)"
    r"|did\s+you\s+(?:see|hear|notice|feel|spot)|what\s+do\s+you\s+(?:see|hear|notice)"
    r"|(?:look|looks|sound|sounds|feel|feels)\s+(?:right|wrong|off|correct|ok(?:ay)?|the\s+same))\b",
    re.IGNORECASE,
)
CODE_MARK = "CODEBLOCK."

QUESTION, STATEMENT, OPTION = "question", "statement", "option"


def _ends_question(s: str) -> bool:
    return s.rstrip(" \t*_)]>").endswith("?")


def _sentence_units(text: str, other: str) -> list[tuple[str, str]]:
    """Units for one line of prose: each sentence is a question or `other`."""
    sents = [s.strip() for s in SENTENCE_SPLIT_RE.split(text.strip()) if s.strip()]
    out = []
    for i, s in enumerate(sents):
        rhetorical = i + 1 < len(sents) and BECAUSE_RE.match(sents[i + 1])
        if _ends_question(s) and not YOU_ASKED_RE.match(s) and not rhetorical:
            out.append((QUESTION, s))
        elif s.strip("*_ ") and s != CODE_MARK:
            out.append((other, s))
        elif s == CODE_MARK:
            out.append((STATEMENT, "a code block"))
    return out


def units(closing: str) -> list[tuple[str, str]]:
    """The closing message as ordered (kind, text) units: question, statement or option."""
    text = FENCE_RE.sub("\n" + CODE_MARK + "\n", closing or "")
    text = INLINE_CODE_RE.sub("CODE", text)
    text = QUOTED_RE.sub("QUOTE", text)
    out: list[tuple[str, str]] = []
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        if line.startswith(">"):
            if line.lstrip("> ").strip():
                out.append((STATEMENT, line))
            continue
        if line.startswith("|"):
            if TABLE_SEP_RE.match(line):
                continue
            cells = [c.strip() for c in line.strip("|").split("|")]
            if any(_ends_question(c) for c in cells if not YOU_ASKED_RE.match(c)):
                out.append((QUESTION, " | ".join(c for c in cells if c)))
            else:
                out.append((OPTION, line))
            continue
        if LIST_RE.match(line):
            out += _sentence_units(LIST_RE.sub("", line, count=1), OPTION)
            continue
        if HEADING_RE.match(line):
            out += _sentence_units(HEADING_RE.sub("", line, count=1), STATEMENT)
            continue
        out += _sentence_units(line, STATEMENT)
    return out


def questions(closing: str) -> list[str]:
    return [t for k, t in units(closing) if k == QUESTION]


def verdict(closing: str) -> tuple[str, list[str], str] | None:
    """(kind, questions, statement) for a closer that breaks the guard, else None. `kind` is many,
    preamble or trailing; `statement` is the first statement around the question ("" for many)."""
    us = units(closing)
    qs = [t for k, t in us if k == QUESTION]
    if not qs:
        return None
    if len(qs) > 1:
        return "many", qs, ""
    at = next(i for i, (k, _) in enumerate(us) if k == QUESTION)
    before = [t for k, t in us[:at]]
    if before:
        return "preamble", qs, before[0]
    after = [t for k, t in us[at + 1:] if k == STATEMENT]
    if after:
        return "trailing", qs, after[0]
    options = [t for k, t in us[at + 1:] if k == OPTION]
    if PERCEPTION_RE.search(qs[0]):
        return None
    if len(options) < 2 or not any(RECOMMEND_RE.search(t) for t in options):
        return "bare", qs, ""
    return None


def question_only(closing: str) -> bool:
    """The closing message asks exactly one question and holds nothing else but answer options.
    A bare question (no options, or none recommended) still counts: it ends the turn on the user,
    and the one-question guard halts it on its own account."""
    if len(questions(closing)) != 1:
        return False
    found = verdict(closing)
    return found is None or found[0] == "bare"


EIGHT_ROW_TABLE = """Eight decisions are open:

| # | Question | Options |
|---|---|---|
| 1 | Should the ranking include DLC ashes? | yes / no |
| 2 | Keep Golden Slam on the blacklist? | yes / no |
| 3 | Which roll tier is the floor? | light / medium |
| 4 | Do summons count as damage? | yes / no |
| 5 | Should poise break points be priced? | yes / no |
| 6 | Use the corpus pool or the regulation pool? | corpus / regulation |
| 7 | Rank by damage per second or per FP? | dps / fp |
| 8 | Publish the board to port 3000? | yes / no |
"""

# The shape asked for: one question, its options under it, each saying what it changes for the
# code's consumer, and one recommended.
ASKED = """Rebuild buff-merge or drop it?

- Rebuild it (recommended): the ash-table page keeps its merged buff rows, which \
er-mechanics-ash-stats reads for every weapon with a self-buff skill.
- Drop it: the ash-table page loses the merged buff column; nothing else reads it."""


def selftest() -> int:
    cases = [
        # (closing, want verdict kind or None, want question_only)
        (EIGHT_ROW_TABLE, "many", False),
        (ASKED, None, True),
        ("Which pool should the board rank against?\n\n| pool | effect |\n|---|---|\n"
         "| corpus | the ash-table page ranks against 111 player builds |\n"
         "| regulation (recommended) | the page ranks against every row the game ships |",
         None, True),
        # Bare: no options, one option, or none recommended. Still a question-only closer.
        ("Should the ranking include DLC ashes?", "bare", True),
        ("**Should the ranking include DLC ashes?**", "bare", True),
        ("Which pool should the board rank against?\n\n- corpus\n- regulation", "bare", True),
        ("Rebuild buff-merge?\n\n- Rebuild it (recommended)", "bare", True),
        # A question about what the user perceives needs no options; alone it passes.
        ("Does the font look right to you?", None, True),
        ("Before the bolt leaves the staff, can you tell it apart from a Comet?", None, True),
        ("The font is staged. Does it look right to you?", "preamble", False),
        ("The board is built. Should it include DLC ashes?", "preamble", False),
        ("The run finished.\n\nShould the board include DLC ashes?", "preamble", False),
        ("Should the board include DLC ashes? It changes the top three.", "trailing", False),
        ("Should the board include DLC ashes? Should Golden Slam stay blacklisted?", "many", False),
        ("- Include DLC ashes?\n- Keep the blacklist?", "many", False),
        # A quoted earlier question is not one asked now.
        ('You asked "Does Rosus\'s Summons hit three times?": yes, each burst lands on its own.',
         None, False),
        ("You asked: does it hit three times? Yes, three bursts land.", None, False),
        ("> Does it hit three times?\n\nYes, three bursts land.", None, False),
        # Code is not a question.
        ("Run `kill -0 $pid || echo gone?` to check.", None, False),
        ("```\nwhy?\nhow?\n```\nThe cache was cold.", None, False),
        ("```\nwhy?\n```\nShould the cache be warmed first?", "preamble", False),
        # A rhetorical question answered at once is a statement.
        ("Why is it slow? Because the cache was cold.", None, False),
        ("The board is built and served on port 3000.", None, False),
        ("See https://example.com/?b=12 for the build.", None, False),
        ("Mark https://github.com/Banon-Labs/cupcake-config/pull/9 ready?", "bare", True),
        ("", None, False),
    ]
    bad = 0
    for closing, want, want_only in cases:
        got = verdict(closing)
        kind = got[0] if got else None
        only = question_only(closing)
        if kind != want or only != want_only:
            bad += 1
            print(f"FAIL want={want}/{want_only} got={kind}/{only}: {closing!r}")
    print(f"selftest {'ok' if not bad else 'FAILED'} ({len(cases) - bad}/{len(cases)})")
    return 1 if bad else 0


def stop_signal(hook) -> None:
    """The `last_assistant_one_question` signal, run by scripts/cupcake_stop_signal.py: the ONEQ
    line for the closing prose run of a turn that ended on it, or nothing."""
    turn = hook.closing_turn()
    if turn is None or not turn.text_runs:
        return
    found = verdict(turn.text_runs[-1])
    if not found:
        return
    kind, qs, statement = found

    def field(s):
        return " ".join(s.replace("|", "/").split())[:200]

    print("ONEQ|kind={}|count={}|first={}|statement={}".format(
        kind, len(qs), field(qs[0]), field(statement)))


if __name__ == "__main__":
    sys.exit(selftest() if "--selftest" in sys.argv[1:] else 0)
