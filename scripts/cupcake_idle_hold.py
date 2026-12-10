#!/usr/bin/env python3
"""A cupcake signal's program, run by scripts/cupcake_stop_signal.py with no function argument.

    .cupcake/signals/last_assistant_idle_hold.sh

That file's header says why the signal exists, what it reads and what it prints. This body moved
here verbatim from its heredoc on 2026-12-05. The runner does what the heredoc opened with (the repo
root, the hook event, the imports and the transcript lookup, each failing open) and hands the
result over as `HOOK`.
"""
import json, os, re, sys

from cupcake_stop_signal import HOOK

scan, path = HOOK.scan, HOOK.path

events = scan.load_events(path)
turns = scan.split_turns(events)
turn = scan.last_text_turn(turns)
if turn is None:
    sys.exit(0)


prompts = [ev for ev in events if scan.is_real_user_prompt(ev)]


def prompt_text(ev):
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(
            b.get("text", "") for b in content if isinstance(b, dict) and b.get("type") == "text"
        )
    return ""


# turns[0] precedes any prompt, so turns[k] was opened by prompts[k - 1].
turn_index = next((i for i, t in enumerate(turns) if t is turn), -1)
last_turn = turn.text
turn_has_work = turn.work

# Strip double-quoted spans so quoting the ban does not count as using it (single quotes are left
# alone because the phrases themselves contain apostrophes, e.g. I'm / I'll).
scrubbed = re.sub(r'"[^"]*"', " ", last_turn)

# Idle-announcement phrases. Word-boundaried / anchored to avoid incidental prose.
IDLE_RE = re.compile(
    r"\b(i'?m\s+holding|i\s+am\s+holding|holding\s+for|holding\s+off"
    r"|standing\s+by"
    r"|i'?ll\s+wait\s+for|i\s+will\s+wait\s+for"
    r"|waiting\s+(?:for|on)\b[^.\n]*?\b(?:before|rather\s+than)\b"
    r"|nothing\s+to\s+do\s+(?:but|while)\s+wait"
    r"|i'?ll\s+pause\s+here"
    r"|let\s+it\s+(?:run|complete)\s+and\s+wait)\b",
    re.IGNORECASE,
)

# A wait the phrase's immediate context pins on the user is not idling.
USER_BLOCK_RE = re.compile(r"\b(?:the\s+)?(?:user|users|you|your)\b", re.IGNORECASE)

# Exemption (a): explicit justification prose acknowledging non-overlapping work + a reason.
JUSTIFY_RE = re.compile(
    r"i\s+would\s+normally\b[^.\n]*\b(?:but|however)\b"
    r"|normally\s+i'?d\b[^.\n]*\b(?:but|however)\b"
    r"|normally\s+i\s+would\b[^.\n]*\b(?:but|however)\b",
    re.IGNORECASE,
)


def find_idle_phrase(text):
    for m in IDLE_RE.finditer(text):
        window = text[m.start():m.end() + 48]
        if USER_BLOCK_RE.search(window):
            continue  # blocked on the user -> legitimate, not idling
        return m.group(1).strip()
    return None


# --- VERBOSEPAUSE -------------------------------------------------------------------------------
# The blocked-on-user test is shared: scan.blocked_on_user reads USER_WAIT_RE's phrasings. A reply
# phrase handed on a line of its own (scan.hands_reply_phrase) is read here only, not in the shared
# test, which also excuses a diagnosis with no fix and an unexecuted promise.

# Long / multi-topic heuristic: a blocked-pause note should be one or two short sentences. Flag when the
# message is >450 chars, or has >3 sentences, or contains any heading/bullet/numbered line, or spans
# more than one paragraph (blank-line separated). Returns the char count when long, else None.
HEADING_BULLET_RE = re.compile(r"(?m)^\s*(?:#{1,6}\s|[-*+]\s|\d+[.)]\s)")
PARAGRAPH_BREAK_RE = re.compile(r"\n\s*\n")


# A clause that only accounts for running work -- it names a running task's or a working agent's id
# and says in a few words what that one does -- is not counted toward the length, the sentence count
# or the paragraphs. no_unexplained_running_tasks requires one such clause per running task, so with
# five tasks running a fixed budget halted every closer that satisfied it (session 1c016547: "Blocked
# on b119aaahg, the xwin type-check. b26z99wea and b1p1h3phn run pre-push suites; bby3l7sqv watches
# them. bqhx86usz watches the PR's CI. bnl89call reruns the check-31 selftest." halted at 183 chars
# for its four sentences, and the 363-char form before it the same way). A clause gets
# ACCOUNT_BUDGET_PER_ID characters for each id it names; a longer one is a recap riding on an id and
# is counted. Headings and bullets still count wherever they are, a table is not accounting, and once
# accounting is taken out the rest gets less room than a closer with none: two sentences,
# ACCOUNTED_REST_MAX characters. Replayed over 30 transcripts (scripts/cupcake_replay.py idle-hold --diff), a 450-char,
# three-sentence rest let recaps of a fix and status tables through beside the task clauses.
ACCOUNT_BUDGET_PER_ID = 80
ACCOUNTED_REST_MAX = 200
TABLE_ROW_RE = re.compile(r"(?m)^\s*\|.*\|\s*$")
CLAUSE_SPLIT_RE = re.compile(r"(?<=[.!?])\s+|;\s*|\n+")


def running_ids():
    ids = {t.task_id for t in scan.running_background_tasks(events)}
    try:
        ids |= {a.agent_id for a in scan.subagent_states(events) + scan.workflow_states(events)
                if a.state in ("running", "waiting")}
    except Exception:
        pass
    return {i for i in ids if i}


def accounting_only(clause, ids):
    named = [i for i in ids
             if re.search(r"(?<![A-Za-z0-9_-])" + re.escape(i) + r"(?![A-Za-z0-9_-])", clause)]
    return bool(named) and len(clause.strip()) <= ACCOUNT_BUDGET_PER_ID * len(named)


def verbose_char_count(text):
    t = text.strip()
    n = len(t)
    if n == 0:
        return None
    if HEADING_BULLET_RE.search(t):
        return n
    ids = running_ids()

    def says_more(chunk):
        return any(c.strip() and not accounting_only(c, ids) for c in CLAUSE_SPLIT_RE.split(chunk))

    clauses = [c for c in CLAUSE_SPLIT_RE.split(t) if c.strip()]
    kept = [c for c in clauses if not accounting_only(c, ids)] if ids else clauses
    if len(kept) < len(clauses):
        # Accounting was taken out, so what is left is the blocker and at most one more sentence:
        # the room the clauses used is not handed back to a recap.
        rest = "\n".join(kept)
        sentences = [s for s in re.split(r"[.!?]+(?:\s|$)", rest) if s.strip()]
        paragraphs = [p for p in PARAGRAPH_BREAK_RE.split(t) if says_more(p)]
        if (len(rest) > ACCOUNTED_REST_MAX or len(sentences) > 2 or len(paragraphs) > 1
                or TABLE_ROW_RE.search(t)):
            return n
        return None
    if n > 450 or PARAGRAPH_BREAK_RE.search(t):
        return n
    sentences = [s for s in re.split(r"[.!?]+(?:\s|$)", t) if s.strip()]
    if len(sentences) > 3:
        return n
    return None


phrase = find_idle_phrase(scrubbed)

# Length is measured on the raw text; the user-block test on the scrubbed copy, so a quoted
# "wait for you" does not exempt. A plain prose answer waits on nothing and is not a pause (length
# of an answer is the wall_of_text correction's business). A turn is a pause when it has an idle
# phrase, live background work, or prose saying work is pending, since a turn can narrate work the
# transcript cannot see.
#
# "still running" counts only as a present-tense claim ("<it> is still compiling", a sentence
# opening "Still running"), not "booked as a job still running". The second half of the pattern
# defers work behind it ("once it lands", "in the meantime").
STILL_RUNNING_PATTERN = (
    r"(?:(?:\b(?:is|are)|['’](?:s|re))\s+still|(?:^|[.!?]\s+)still)\s+"
    r"(?:running|compiling|building|going|underway|in flight)\b"
)
DEFERRAL_PATTERN = (
    r"\b(?:while (?:it|that|they|those) (?:run|runs|compile|compiles|build|builds)"
    r"|once (?:it|that|they|the \w+) (?:lands|land|finishes|finish|completes|complete|returns|return|is done|are done)"
    r"|when (?:it|that|they) (?:lands|land|finishes|finish|completes|complete|returns|return)"
    r"|pick (?:this|it) back up"
    r"|in the meantime)\b"
)
PENDING_WORK_RE = re.compile(STILL_RUNNING_PATTERN + "|" + DEFERRAL_PATTERN, re.IGNORECASE)
STILL_RUNNING_RE = re.compile(STILL_RUNNING_PATTERN, re.IGNORECASE)
DEFERRAL_RE = re.compile(DEFERRAL_PATTERN, re.IGNORECASE)

# Live background work alone does not make a reply to a prompt the user typed a pause; the message
# must itself say it is blocked on or waiting for something. The answered prompt is found by walking
# back over Stop-hook feedback, and a sentence that only says some work is still running (which
# no_unexplained_running_tasks requires) is not pending work in such a reply. Replayed over 960 Stop
# boundaries (scripts/cupcake_replay.py idle-hold): 15 of 28 halts were such answers and now pass; no
# boundary halts that did not before.
TASK_NOTIFICATION_PROMPT_RE = re.compile(r"<task-notification>", re.IGNORECASE)
# "Blocked on" or "waiting for" said of the turn: heading a sentence or clause, or after a subject
# and copula ("I'm waiting on both"). A bare "wait for" is left out: in a reply it is usually the
# topic ("it decides whether to wait for a run"). ^ is per line: `pause_text` has one sentence a line.
ANNOUNCES_BLOCK_RE = re.compile(
    r"(?:^\s*|[;:,—–]\s*|--\s*"
    r"|\b(?:and|but|so|still|now|currently|i'?m|i\s+am|we'?re|we\s+are|is|are)\s+|['’](?:s|re)\s+)"
    r"(?:blocked\s+(?:on|by|until)|waiting\s+(?:for|on|until))\b"
    r"|^\s*wait\s+(?:for|on|until)\b"
    r"|\buntil\s+(?:it|that|they|the\s+\w+)\s+(?:finishes|finish|lands|land|completes|complete)\b",
    re.IGNORECASE | re.MULTILINE,
)
# A question about the background work itself ("Anything yet?"), or a prompt naming a running task's
# id, does not exempt the reply. The "?" forms sit outside the closing \b, which needs a word
# character after it.
STATUS_PROMPT_RE = re.compile(
    r"\b(?:anything\s+yet|how(?:'s|\s+is|\s+are)\s+(?:it|that|they|things)\s+going"
    r"|status|progress|still\s+running|eta)\b"
    r"|\b(?:\w+\s+yet|done|finished)\s*\?",
    re.IGNORECASE,
)
# The harness writes a Stop hook's verdict back as a user event (`isMeta`, no `origin`) that opens
# the turn holding the rewrite; the rewrite still answers the prompt before it.
STOP_FEEDBACK_RE = re.compile(r"\A\s*Stop hook feedback:")
# User events no one typed: command and caveat markup (`<command-name>`, `<local-command-stdout>`,
# `<bash-input>`), a task notification, and the interruption marker.
NOT_TYPED_RE = re.compile(r"\A\s*(?:<|\[Request interrupted)")


def answered_prompt(index):
    j = index - 1
    while 0 <= j < len(prompts) and STOP_FEEDBACK_RE.match(prompt_text(prompts[j])):
        j -= 1
    return prompts[j] if 0 <= j < len(prompts) else None


def typed_by_user(ev):
    """A prompt the user wrote. In a live transcript that is `origin.kind == "human"`; an SDK prompt
    and a fixture carry no `origin`, so a missing one is accepted. A /loop wake-up, a skill's text, a
    local-command caveat and a compaction summary are `isMeta` or `isCompactSummary`."""
    if ev is None or ev.get("isMeta") or ev.get("isCompactSummary"):
        return False
    origin = ev.get("origin")
    if isinstance(origin, dict) and origin.get("kind") not in (None, "human"):
        return False
    text = prompt_text(ev)
    return not NOT_TYPED_RE.match(text) and not TASK_NOTIFICATION_PROMPT_RE.search(text)


def names_running_task(text):
    return any(
        re.search(r"(?<![A-Za-z0-9_-])" + re.escape(t.task_id) + r"(?![A-Za-z0-9_-])", text)
        for t in scan.running_background_tasks(events)
    )


answered = answered_prompt(turn_index)
answered_text = prompt_text(answered) if answered is not None else ""
answers_user_prompt = (
    typed_by_user(answered)
    and not STATUS_PROMPT_RE.search(answered_text)
    and not names_running_task(answered_text)
)

# A sentence that says work is still running without deferring or waiting accounts for that work.
# Split the way no_unexplained_running_tasks splits sentences.
SENTENCE_SPLIT_RE = re.compile(r"(?<=[.!?])\s+|\n+")


def accounts_for_running_work(sentence):
    return (
        bool(STILL_RUNNING_RE.search(sentence))
        and not DEFERRAL_RE.search(sentence)
        and not ANNOUNCES_BLOCK_RE.search(sentence)
        and not IDLE_RE.search(sentence)
    )


pause_text = scrubbed
if answers_user_prompt:
    pause_text = "\n".join(
        s for s in SENTENCE_SPLIT_RE.split(scrubbed) if not accounts_for_running_work(s)
    )

live_bg_is_pause = bool(scan.live_background_work(events)) and (
    not answers_user_prompt or bool(ANNOUNCES_BLOCK_RE.search(pause_text))
)

# A reply phrase handed on a line of its own (scan.HANDED_REPLY_LINE_RE) blocks on the user, and the
# exemption is total: the report the user reads to decide may be any length. A phrase inside a
# sentence or a table row is not a line of its own.
verbose_n = None


# A closing message that is one question to the user and nothing else (answer options may sit
# under it) ends the turn on the user, and `ER-EFFECTS-ONE-QUESTION` refuses any statement beside
# it, the one that would name a blocker included (user correction 2026-12-02: "Give me one question
# at a time without a statement proceeding it"). It is neither a verbose pause nor an unnamed one.
def asks_only(text):
    try:
        import cupcake_one_question as oneq

        return oneq.question_only(text)
    except Exception:
        return False


closing_run = turn.text_runs[-1] if turn.text_runs else last_turn
turn_is_pause = (
    bool(phrase)
    or live_bg_is_pause
    or bool(PENDING_WORK_RE.search(pause_text))
)
if (
    turn_is_pause
    and not turn_has_work
    and not scan.blocked_on_user(scrubbed)
    and not scan.hands_reply_phrase(scrubbed)
    and not asks_only(closing_run)
):
    verbose_n = verbose_char_count(last_turn)

# --- a pause names what it is blocked on (user directive 2026-11-11) -----------------------------
# A pause (as for VERBOSEPAUSE) is checked against what scripts/cupcake_session_tasks.py measures
# running from the process table, a subagent's shells included, since those never reach the main
# transcript. When anything runs and the closing message names none of it (a shell's task id, an
# agent's id or description, or a running Monitor, which writes no task output file) the report
# rides along as `UNNAMED:<report>` or alone as `UNNAMEDPAUSE:<report>`.
#
# Only on Stop: at UserPromptSubmit what runs has changed (session_tasks_context.rego shows it). An
# unmeasurable report asks nothing, and neither does a pause that says it waits on the user. A blank
# reply to a Stop hook's halt is judged by the stop loop's latest message that said something.
WAITS_ON_USER_RE = re.compile(
    r"\b(?:blocked|waiting|wait)\s+(?:on|for|until)\s+(?:you|your|the\s+user)\b", re.IGNORECASE)
try:
    hook_event = json.loads(os.environ.get("CUPCAKE_SIGNAL_EVENT") or "{}")
except ValueError:
    hook_event = {}
unnamed = ""
if (
    isinstance(hook_event, dict)
    and hook_event.get("hook_event_name") == "Stop"
    and turn_is_pause
    and not turn_has_work
    and not scan.blocked_on_user(scrubbed)
    and not scan.hands_reply_phrase(scrubbed)
    and not WAITS_ON_USER_RE.search(scrubbed)
):
    try:
        import cupcake_session_tasks as tasks

        report = tasks.hook_report(hook_event, main_events=events)
        if tasks.live(report):
            runs = turn.text_runs
            closing = runs[-1] if runs else last_turn
            running = scan.running_background_tasks(events)
            # A blank reply answering a Stop hook's halt (~/AGENTS.md: one U+00A0 when nothing new
            # can be done) names what the stop loop's latest message that said something named,
            # unless a task or agent started after that message: it cannot have named that one.
            blank = scan.stop_loop_blank_reply(events)
            if blank is not None and not any(
                t.launched_at > blank.earlier_at for t in running
            ) and not any(
                a.state == "running" and a.changed_at > blank.earlier_at
                for a in scan.subagent_states(events)
            ):
                closing = blank.earlier
            monitors = [t.task_id for t in running if t.kind == "monitor"]
            if not asks_only(closing) and not tasks.named_blocker(closing, report, monitors):
                unnamed = tasks.brief(report)
    except Exception:
        unnamed = ""  # fail open: an unmeasurable report never halts a turn
suffix = "\nUNNAMED:" + unnamed if unnamed else ""

# IDLEHOLD is excused by the handed line, not by USER_WAIT_RE: find_idle_phrase already ties the
# user to the phrase within 48 characters.
if verbose_n is not None:
    sys.stdout.write("VERBOSEPAUSE:" + str(verbose_n) + suffix)
elif (
    phrase
    and not turn_has_work
    and not JUSTIFY_RE.search(scrubbed)
    and not scan.hands_reply_phrase(scrubbed)
):
    sys.stdout.write("IDLEHOLD:" + phrase + suffix)
elif unnamed:
    sys.stdout.write("UNNAMEDPAUSE:" + unnamed)
