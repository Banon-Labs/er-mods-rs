#!/usr/bin/env python3
"""The `last_assistant_authority_agreement` signal, run by scripts/cupcake_stop_signal.py.

    .cupcake/signals/last_assistant_authority_agreement.sh

That file's header says why the signal exists and what it prints. `stop_signal` reads the last
turn that said anything, from the end of the transcript, and prints `AUTH:<phrase>` for
authority-coded agreement or `ACK:<phrase>` for a feedback-receipt announcement, or nothing.
Tested through the signal by scripts/test-authority-agreement-signal.py.
"""
from __future__ import annotations

import re
import sys

# Category A: authority-coded agreement, not incidental words ("the correct offset").
AUTH_RE = re.compile(
    r"\b(you'?re\s+right|you\s+are\s+right|that'?s\s+right|you'?re\s+correct|you\s+are\s+correct)\b"
    r"|(?:^|[.!?]\s+|\n)\s*(correct|exactly|absolutely|precisely)[,.! ]",
    re.IGNORECASE | re.MULTILINE,
)

# Category B: feedback-acknowledgement / receipt-announcement prose.
# Distinctive multi-word receipts occur anywhere (word-boundaried); they do not appear incidentally in
# technical prose.
ACK_ANYWHERE_RE = re.compile(
    r"\b(point taken|good point|fair point|fair enough|duly noted|message received"
    r"|lesson learned|i hear you|will do|take that on board|i'?ll internalize"
    r"|(?:that|this|it)\s+makes sense)\b",
    re.IGNORECASE,
)
# Ambiguous words/short phrases: only when they open a sentence as a standalone receipt, so
# "as noted above" / "I understood the code" / "get everyone on board" do not false-trip.
ACK_SENTENCE_INITIAL_RE = re.compile(
    r"(?:^|[.!?]\s+|\n)\s*"
    r"(got it|understood|noted|makes sense|on board)"
    r"[.!,: ]",
    re.IGNORECASE | re.MULTILINE,
)


def phrase(m):
    for g in m.groups():
        if g:
            return g.strip()
    return m.group(0).strip()


def stop_signal(hook) -> None:
    scan = hook.scan
    # Bucket assistant text into turns delimited by real user prompts and keep the last bucket that
    # has any text, read from the end of the transcript one turn at a time (scan.turn_events_from_end
    # buckets turns the way the whole-file loop it replaced did).
    last_turn = ""
    for events in scan.turn_events_from_end(hook.path):
        bucket = [t for t in (scan.assistant_text(ev) for ev in events if ev.get("type") == "assistant") if t]
        if bucket:
            last_turn = "\n".join(bucket)
            break

    # Strip double-quoted spans so quoting the ban does not count as using it (single quotes are left
    # alone because the phrases themselves contain apostrophes, e.g. you're).
    scrubbed = re.sub(r'"[^"]*"', " ", last_turn)

    m_a = AUTH_RE.search(scrubbed)
    if m_a:
        sys.stdout.write("AUTH:" + phrase(m_a))
        return

    m_b = ACK_ANYWHERE_RE.search(scrubbed) or ACK_SENTENCE_INITIAL_RE.search(scrubbed)
    if m_b:
        sys.stdout.write("ACK:" + phrase(m_b))
