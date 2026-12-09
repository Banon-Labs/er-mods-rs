#!/usr/bin/env python3
"""The `last_assistant_unexplained_running_tasks` signal, run by scripts/cupcake_stop_signal.py.

    .cupcake/signals/last_assistant_unexplained_running_tasks.sh

That file's header says why the signal exists and what it prints. `stop_signal` lists the
background tasks still running and prints `UNEXPLAINEDTASKS:<id> (<kind>: <command>); ...` for each
one the closing message does not name in a sentence giving a reason, or nothing. Tested through the
signal by scripts/test-unexplained-running-tasks-signal.py.
"""
from __future__ import annotations

import re
import sys

MIN_REASON_WORDS = 4
WORD_RE = re.compile(r"[A-Za-z][A-Za-z'-]*")


def describe(t) -> str:
    cmd = " ".join((t.command or "").split())
    if len(cmd) > 80:
        cmd = cmd[:77] + "..."
    return "%s (%s: %s)" % (t.task_id, t.kind, cmd)


def stop_signal(hook) -> None:
    scan = hook.scan
    events = hook.events
    running = scan.running_background_tasks(events)
    if not running:
        return

    turns = hook.turns
    turn = turns[-1] if turns else None
    closing = turn.text_runs[-1] if turn is not None and turn.text_runs else ""

    # A blank reply answering a Stop hook's halt (~/AGENTS.md: one U+00A0 when nothing new can be
    # done) is judged by the stop loop's latest closing message that said something: a task it named
    # with a reason stays accounted for. A task started after that message is never accounted for by
    # it.
    blank = scan.stop_loop_blank_reply(events)
    if blank is not None:
        closing = blank.earlier

    # A closing message that is one question to the user and nothing else ends the turn on the user,
    # and `ER-EFFECTS-ONE-QUESTION` forbids the sentence that would name the tasks (user correction:
    # "Give me one question at a time without a statement proceeding it"). Such a closer accounts
    # for every task already running when it was written.
    try:
        import cupcake_one_question as oneq

        asks_only = oneq.question_only(closing)
    except Exception:  # noqa: BLE001 -- without the classifier no closer is question-only
        asks_only = False
    # A closing message that is only a reply phrase line (`authorize commit`, which
    # `ER-EFFECTS-UNCOMMITTED-NEEDS-COMMIT-ASK` asks for) ends the turn on the user's typed reply the
    # same way, and a closer that is only the phrase is what that guard's halt can be answered with.
    asks_only = asks_only or scan.reply_phrase_only(closing)

    def justified(task_id: str) -> bool:
        if asks_only:
            return True
        token = re.compile(r"(?<![A-Za-z0-9_-])" + re.escape(task_id) + r"(?![A-Za-z0-9_-])")
        for sentence in re.split(r"(?<=[.!?])\s+|\n+", closing):
            if not token.search(sentence):
                continue
            rest = token.sub(" ", sentence)
            for other in running:
                rest = rest.replace(other.task_id, " ")
            if len(WORD_RE.findall(rest)) >= MIN_REASON_WORDS:
                return True
        return False

    unexplained = [
        t for t in running
        if not justified(t.task_id) or (blank is not None and t.launched_at > blank.earlier_at)
    ]
    if not unexplained:
        return

    sys.stdout.write("UNEXPLAINEDTASKS:" + "; ".join(describe(t) for t in unexplained)[:900])
