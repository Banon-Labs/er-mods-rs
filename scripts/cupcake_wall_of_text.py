#!/usr/bin/env python3
"""The `last_assistant_wall_of_text` signal, run by scripts/cupcake_stop_signal.py.

    .cupcake/signals/last_assistant_wall_of_text.sh

That file's header says why the signal exists and what it prints. `stop_signal` reads the last turn
that said something, from the end of the transcript, and prints `WALLOFTEXT:<n>:<opening>` when one
prose run holds more than one paragraph and `PROSEWORDS:<n>:<opening>` when one holds more words
than CUPCAKE_PROSE_WORD_BUDGET (default 60), or nothing. Tested through the signal by
scripts/test-wall-of-text-signal.py.
"""
from __future__ import annotations

import os


def stop_signal(hook) -> None:
    scan = hook.scan
    # last_text_turn, not turns[-1]: at UserPromptSubmit the new prompt may already be on disk,
    # which leaves an empty trailing turn. The turn being judged is the last one that actually said
    # something. Read from the end: that turn is all this needs, and the whole file is tens of MB.
    turn = scan.last_text_turn_from_end(hook.path)
    if turn is None:
        return

    worst, count = "", 0
    wordiest, words = "", 0
    for run in turn.text_runs:
        paragraphs = scan.prose_paragraphs(run)
        if len(paragraphs) > count:
            worst, count = paragraphs[0], len(paragraphs)
        if not paragraphs:
            continue
        run_words = sum(len(p.split()) for p in paragraphs)
        if run_words > words:
            wordiest, words = paragraphs[0], run_words

    if count > 1:
        print("WALLOFTEXT:%d:%s" % (count, " ".join(worst.split())[:60]))

    # A malformed budget drops only the word line, never the paragraph line above it.
    try:
        budget = int(os.environ.get("CUPCAKE_PROSE_WORD_BUDGET", "60"))
    except ValueError:
        return
    if words > budget:
        print("PROSEWORDS:%d:%s" % (words, " ".join(wordiest.split())[:60]))
