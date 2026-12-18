#!/usr/bin/env python3
"""Classifier for the no_done_with_pending_plan Stop guard: a closing message that reports the work
finished while the session's own plan still lists units of it as pending.

    python3 scripts/cupcake_done_with_pending_plan.py --selftest
    python3 scripts/cupcake_done_with_pending_plan.py --replay [N] [glob] [--diag]
    python3 scripts/cupcake_done_with_pending_plan.py --replay-file <transcript> [--diag]

`--replay` judges every closing message of the newest N transcripts (default: this checkout's
Claude Code project directory; a glob such as '~/.claude/projects/*/*.jsonl' widens it). `--diag`
also prints closers that sound finished while units are pending but make no claim the pattern
takes, to check what it misses.

Measured when written: over all 61 transcripts in every ~/.claude/projects directory (6,744
closing messages, 5 completion claims) it halts once, on the incident closer; the 8 transcripts of
this checkout's directory (3,021 closers) give the same single halt.

The incident, session 1c016547. The session ran an 11-wave cleanup plan (a Workflow result). Its
last two compaction summaries listed, under "Pending Tasks", the line "Later: waves 10 and 11." The
session merged six PRs and closed with "... is merged, which finishes the job: all six PRs are in
main ... No tasks are running and no branches are left unpushed or unmerged." The user asked "does
that mean we have completed all cleanup phases?", then "So what are we doing here then?".

What counts as pending plan work. Only numbered plan units: `wave 10`, `waves 7-11`, `phase 2`,
`phases 3 and 4`, `milestone 2`, `batch 5`, `step 4`, `stage 3`. A free-text pending line ("Handle
red CI ...") is not tracked, because nothing in a later message reliably says it was done, and the
summaries list many such hand-off chores that finish within the next few turns. Sources, read in
transcript order:

- a compaction summary (a user event with `isCompactSummary`): the units in its "Pending Tasks"
  section. A summary is a fresh snapshot, so it replaces the pending set rather than adding to it;
- the assistant's prose (any turn, any position): a clause that names a unit next to a pending
  word ("waves 10 and 11 are left", "wave 5 is next", "later: wave 6", "wave 10 waits until ...")
  adds it; a clause that names a unit next to a done word ("wave 9 is merged", "finished wave 4",
  "wave 3 landed") removes it. Clauses split at `;`, `,`, `:`, a dash and a sentence end, so "wave
  9 is merged, wave 10 is next" does both.

The Workflow result that held the plan is not read: it lists every wave, and nothing in it records
which were done, so reading it would make every wave pending until a closer said otherwise.

What counts as a completion claim (`COMPLETION_RE`, on the closer with code, backticked and quoted
spans removed): "finishes the job", "the work is done", "that completes the cleanup", "all done",
"everything is done", "nothing is left to do", "we're done", "all waves are done", "the plan is
complete". Status lines about one kind of thing are not claims: "no branches are left unpushed",
"nothing is left uncommitted", "all five PRs are merged".

It stays quiet when the closer names a still-pending unit (as still to do, as blocked, or in any
way: naming it shows the agent knows it is there), or names an external blocker
(`cupcake_admission_with_defence.externally_blocked`). Done words in the closer itself are applied
first, so "Wave 11 is merged, which finishes the job" still halts on wave 10.

Output, one line, or nothing:

    PENDINGPLAN|items=<wave 10, wave 11>|source=<the line the items came from>|claim=<the clause>
"""
from __future__ import annotations

import json
import os
import re
import sys

if os.path.dirname(os.path.abspath(__file__)) not in sys.path:
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

# --- plan units ---------------------------------------------------------------------------------

_KINDS = {
    "wave": "wave", "waves": "wave",
    "phase": "phase", "phases": "phase",
    "milestone": "milestone", "milestones": "milestone",
    "batch": "batch", "batches": "batch",
    "step": "step", "steps": "step",
    "stage": "stage", "stages": "stage",
}
_NUM_LIST = r"\d{1,2}(?:\s*(?:-|–|—|to|through|and|or|&|,)\s*\d{1,2}\b)*"
UNIT_RE = re.compile(
    r"\b(?P<kind>waves?|phases?|milestones?|batch(?:es)?|steps?|stages?)\s+(?P<nums>" + _NUM_LIST + r")\b",
    re.IGNORECASE,
)


def units(text: str) -> list[tuple[str, int]]:
    """Every numbered plan unit `text` names, ranges expanded: "waves 7–11" is waves 7 to 11."""
    out: list[tuple[str, int]] = []
    for m in UNIT_RE.finditer(text or ""):
        kind = _KINDS[m.group("kind").lower()]
        nums = m.group("nums")
        parts = re.split(r"\s*(?:,|and|or|&)\s*", nums)
        for part in parts:
            rng = re.match(r"(\d+)\s*(?:-|–|—|to|through)\s*(\d+)$", part.strip())
            if rng:
                lo, hi = int(rng.group(1)), int(rng.group(2))
                if lo <= hi and hi - lo <= 20:
                    out.extend((kind, n) for n in range(lo, hi + 1))
                continue
            if part.strip().isdigit():
                out.append((kind, int(part.strip())))
    seen: list[tuple[str, int]] = []
    for u in out:
        if u not in seen:
            seen.append(u)
    return seen


def label(items) -> str:
    return ", ".join(f"{k} {n}" for k, n in sorted(items))


# --- clauses and their pending or done words ----------------------------------------------------

_CLAUSE_SPLIT_RE = re.compile(r"(?<=[.!?;:])\s+|[;,]\s*|\s+[—–-]\s+|\n+|\|")
PENDING_WORD_RE = re.compile(
    r"\b(?:next|left|remain(?:s|ing)?|later|pending|still\s+to\s+(?:do|come|go)|to\s+do|todo"
    r"|not\s+(?:yet\s+)?(?:started|done|begun|merged)|haven't\s+(?:started|done)|waits?\b|waiting"
    r"|queued|outstanding|after\s+(?:that|it|this)|comes?\s+(?:after|later)|then\s+start"
    r"|start(?:ing)?\b|begin(?:ning)?)\b",
    re.IGNORECASE,
)
DONE_WORD_RE = re.compile(
    r"\b(?:done|merged|complete[d]?|finished|landed|shipped|closed|in\s+main|on\s+main)\b",
    re.IGNORECASE,
)
# A done word negated or still in the future is not done: "not done", "isn't merged", "once wave
# 10 is merged", "until wave 3 lands", "will be done".
NOT_DONE_RE = re.compile(
    r"\b(?:not|n't|never|until|till|once|when|after|before|will|would|to\s+be|needs?\s+to\s+be"
    r"|if|whether)\b",
    re.IGNORECASE,
)


def clauses(text: str) -> list[str]:
    return [c.strip() for c in _CLAUSE_SPLIT_RE.split(text or "") if c and c.strip()]


def scrub(text: str) -> str:
    try:
        import cupcake_turn_scan as scan
        return scan.scrub(text, quote_cap=400, open_fence=True)
    except Exception:  # noqa: BLE001
        return text or ""


def prose_updates(text: str) -> tuple[list[tuple[str, int]], list[tuple[str, int]], dict]:
    """(units the prose marks pending, units it marks done, {unit: the clause that added it})."""
    added, done, where = [], [], {}
    for c in clauses(scrub(text)):
        us = units(c)
        if not us:
            continue
        if DONE_WORD_RE.search(c) and not NOT_DONE_RE.search(c):
            done.extend(us)
        elif PENDING_WORD_RE.search(c):
            added.extend(us)
            for u in us:
                where[u] = " ".join(c.split())[:160]
    return added, done, where


# --- the compaction summary's Pending Tasks section ---------------------------------------------

PENDING_HEAD_RE = re.compile(
    r"^\s*(?:#+\s*)?(?:\d+\.\s*)?\**\s*Pending\s+Tasks?\s*:?\s*\**\s*:?\s*$", re.IGNORECASE | re.MULTILINE
)
# The next section: "8. **Current Work:** ...", "9. Optional Next Step:", "## Current Work". A
# numbered item inside the section ("     1. quickload-reuse-...") is indented and is not one.
NEXT_HEAD_RE = re.compile(
    r"^ ?(?:#+\s*)?\d+\.\s*(?:\*\*[^*\n]{3,80}\*\*|[A-Z][A-Za-z ()/,'-]{2,60}:)|^\s*#+\s", re.MULTILINE
)


def summary_text(ev: dict) -> str:
    c = (ev.get("message") or {}).get("content")
    if isinstance(c, str):
        return c
    if isinstance(c, list):
        return "\n".join(b.get("text", "") for b in c if isinstance(b, dict) and b.get("type") == "text")
    return ""


def summary_pending(text: str) -> tuple[list[tuple[str, int]], dict]:
    """The units in a compaction summary's Pending Tasks section, and the line naming each."""
    m = PENDING_HEAD_RE.search(text or "")
    if not m:
        return [], {}
    rest = text[m.end():]
    nxt = NEXT_HEAD_RE.search(rest)
    section = rest[: nxt.start()] if nxt else rest
    found, where = [], {}
    for line in section.splitlines():
        us = units(line)
        if not us:
            continue
        # A line that reports a unit done ("wave 9 merged") is not pending work.
        if DONE_WORD_RE.search(line) and not NOT_DONE_RE.search(line) and not PENDING_WORD_RE.search(line):
            continue
        for u in us:
            if u not in found:
                found.append(u)
                where[u] = "Pending Tasks: " + " ".join(line.strip(" -*").split())[:140]
    return found, where


# --- the completion claim -----------------------------------------------------------------------

_WORK = r"(?:job|work|task|cleanup|clean-up|plan|project|effort|whole\s+thing|migration|refactor)"
COMPLETION_RE = re.compile(
    rf"\b(?:finish(?:es|ed)?|complete[sd]?|wraps?\s+up|wrapped\s+up|concludes?|concluded|ends)\s+"
    rf"(?:the|this|our|my|that)\s+(?:whole\s+|entire\s+)?{_WORK}\b"
    # "That work is finished" points back at one piece of work named before it, so only "the"
    # and "this" open a claim.
    rf"|\b(?:the|this)\s+(?:whole\s+|entire\s+)?{_WORK}\s+(?:is|'s|was)\s+(?:now\s+)?"
    rf"(?:all\s+)?(?:done|finished|complete|over)\b"
    # "Everything is done", and "All done." as a sentence of its own; "Mine have all finished" is
    # about the agents named before it.
    r"|\beverything\s+(?:is\s+|'s\s+)?(?:now\s+)?(?:done|finished|complete|merged|in\s+main)\b"
    r"|(?:^|[.!?:]\s*)all\s+(?:done|finished|complete)\b"
    r"|\b(?:all|every)\s+(?:the\s+|of\s+the\s+)?(?:waves|phases|steps|stages|batches|milestones)"
    r"\s+(?:are\s+)?(?:now\s+)?(?:done|complete|finished|merged)\b"
    # "nothing left to do on it" and "the old session has nothing left to do" are about one thing.
    r"|(?<!has\s)(?<!have\s)\bnothing\s+(?:else\s+)?(?:is\s+)?(?:left|remains|remaining)\s+"
    r"(?:to\s+(?:do|be\s+done)|in\s+the\s+plan)\b(?!\s+(?:on|for|with|in|about|there)\b)"
    r"|\bno\s+(?:more\s+)?work\s+(?:is\s+)?(?:left|remains)\b"
    r"(?!\s+(?:running|open|unpushed|uncommitted|out|behind))"
    r"|\bno\s+(?:more\s+)?tasks?\s+(?:are\s+|is\s+)?(?:left|remain(?:s|ing)?)\s+(?:to\s+do|in\s+the\s+plan)\b"
    r"|\b(?:we're|we\s+are|i'm|i\s+am)\s+(?:all\s+)?done\b"
    r"|\bthat'?s\s+(?:everything|the\s+last\s+of\s+it)\b",
    re.IGNORECASE,
)


def completion_claim(closing: str) -> str:
    """The clause of `closing` that reports the work finished, or ""."""
    text = scrub(closing)
    for m in COMPLETION_RE.finditer(text):
        start = max(text.rfind(c, 0, m.start()) for c in ".!?\n") + 1
        ends = [i for i in (text.find(c, m.end()) for c in ".!?\n") if i >= 0]
        end = min(ends) if ends else len(text)
        sentence = text[start:end]
        # A question or a negated claim is not a claim: "Is the job done?", "the work is not done".
        if text[end:end + 1] == "?" or re.search(r"\b(?:not|n't|isn't|never)\b", sentence[: m.end() - start]):
            continue
        return " ".join(sentence.split())[:200]
    return ""


# --- the state through a transcript -------------------------------------------------------------

class PlanState:
    """The pending plan units, updated event by event in transcript order."""

    def __init__(self) -> None:
        self.pending: dict[tuple[str, int], str] = {}

    def summary(self, text: str) -> None:
        found, where = summary_pending(text)
        self.pending = {u: where[u] for u in found}

    def prose(self, text: str) -> None:
        added, done, where = prose_updates(text)
        for u in added:
            self.pending.setdefault(u, where.get(u, ""))
        for u in done:
            self.pending.pop(u, None)

    def feed(self, ev: dict) -> None:
        if ev.get("type") == "user" and ev.get("isCompactSummary"):
            self.summary(summary_text(ev))
        elif ev.get("type") == "assistant":
            for b in (ev.get("message") or {}).get("content") or []:
                if isinstance(b, dict) and b.get("type") == "text" and b.get("text"):
                    self.prose(b["text"])


def judge(pending: dict, closing: str) -> tuple[list, str]:
    """(the pending units the closer leaves out, the claim clause) when the closer claims the work
    finished while units are still pending; ([], "") otherwise. `pending` is the state before the
    closer's own prose was applied."""
    claim = completion_claim(closing)
    if not claim or not pending:
        return [], ""
    try:
        import cupcake_admission_with_defence as ad
        if ad.externally_blocked(closing):
            return [], ""
    except Exception:  # noqa: BLE001
        pass
    left = dict(pending)
    _, done, _ = prose_updates(closing)
    for u in done:
        left.pop(u, None)
    named = set(units(scrub(closing)))
    if any(u in named for u in left):
        return [], ""
    return sorted(left), claim


def facts_line(missing: list, pending: dict, claim: str) -> str:
    sources = []
    for u in missing:
        s = pending.get(u, "")
        if s and s not in sources:
            sources.append(s)
    clean = lambda s: s.replace("|", "/")  # noqa: E731
    return "PENDINGPLAN|items={}|source={}|claim={}".format(
        clean(label(missing)), clean("; ".join(sources))[:300], clean(claim)
    )


def evaluate_events(events: list[dict], closing: str) -> str:
    """The facts line for a closer `closing` judged against everything in `events` before it, or ""."""
    state = PlanState()
    for ev in events:
        state.feed(ev)
    missing, claim = judge(state.pending, closing)
    return facts_line(missing, state.pending, claim) if missing else ""


def stop_signal(hook) -> None:
    """The `last_assistant_done_with_pending_plan` signal, run by scripts/cupcake_stop_signal.py."""
    turn = hook.closing_turn()
    if turn is None or not turn.text_runs:
        return
    closing = turn.text_runs[-1]
    if not completion_claim(closing):
        return
    # The plan state as it stood before the closing run: every event, with the closer's own text
    # left for `judge` to apply.
    events = list(hook.events)
    cut = len(events)
    for i in range(len(events) - 1, -1, -1):
        ev = events[i]
        if ev.get("type") == "assistant" and any(
            isinstance(b, dict) and b.get("type") == "text" and b.get("text") and b["text"] in closing
            for b in (ev.get("message") or {}).get("content") or []
        ):
            cut = i
        elif ev.get("type") == "assistant" and any(
            isinstance(b, dict) and b.get("type") == "tool_use"
            for b in (ev.get("message") or {}).get("content") or []
        ):
            break
        elif hook.scan.is_real_user_prompt(ev):
            break
    line = evaluate_events(events[:cut], closing)
    if line:
        print(line)


# --- replay -------------------------------------------------------------------------------------

BROAD_DONE_RE = re.compile(r"\b(?:done|finished|complete[sd]?|wrap(?:s|ped)?\s+up|nothing\s+(?:is\s+)?left)\b", re.I)


def replay_file(path: str, out=print, diag: bool = False) -> tuple[int, int, int]:
    """Judge every closing message of one transcript in order. Returns (closers, claims, halts).
    `diag` also prints closers that sound finished while units are pending but make no claim the
    pattern takes, to check what the claim pattern misses."""
    import cupcake_turn_scan as scan

    state = PlanState()
    closers = claims = halts = 0
    turn_texts: list[str] = []
    turn_tool_after = False
    stamp = ""

    def close_turn():
        nonlocal closers, claims, halts
        if not turn_texts or turn_tool_after:
            return
        closers += 1
        closing = turn_texts[-1]
        if diag and state.pending and BROAD_DONE_RE.search(scrub(closing)) and not completion_claim(closing):
            # Recall check: a closer that sounds finished, with units pending, that the claim
            # pattern does not take.
            first = " ".join(scrub(closing).split())[:200]
            out(f"{os.path.basename(path)[:8]} {stamp} unclaimed pending={label(state.pending)} :: {first}")
        if completion_claim(closing):
            claims += 1
            missing, claim = judge(state.pending, closing)
            if missing:
                halts += 1
                out(f"{os.path.basename(path)[:8]} {stamp} HALT {facts_line(missing, state.pending, claim)}")
            else:
                out(f"{os.path.basename(path)[:8]} {stamp} claim-pass pending={label(state.pending)} :: {completion_claim(closing)[:120]}")

    # A closing run is the prose after the turn's last tool call; earlier prose updates the state at
    # once, the closing run only after it has been judged.
    run: list[str] = []
    for ev in scan.load_events(path):
        if scan.is_real_user_prompt(ev):
            turn_texts = ["\n\n".join(run)] if run else []
            turn_tool_after = False
            close_turn()
            for t in run:
                state.prose(t)
            run = []
            if ev.get("isCompactSummary"):
                state.summary(summary_text(ev))
            continue
        if ev.get("type") != "assistant":
            continue
        for b in (ev.get("message") or {}).get("content") or []:
            if not isinstance(b, dict):
                continue
            if b.get("type") == "text" and b.get("text"):
                run.append(b["text"])
                stamp = ev.get("timestamp", stamp)
            elif b.get("type") == "tool_use":
                for t in run:
                    state.prose(t)
                run = []
    turn_texts = ["\n\n".join(run)] if run else []
    turn_tool_after = False
    close_turn()
    return closers, claims, halts


def replay(limit: int, pattern: str = "", diag: bool = False) -> int:
    """Replay the `limit` newest transcripts matching `pattern` (a glob; default: this checkout's
    Claude Code project directory)."""
    import glob
    import cupcake_turn_scan as scan

    pattern = pattern or os.path.join(scan.default_transcript_dir(), "*.jsonl")
    files = sorted(glob.glob(os.path.expanduser(pattern)), key=os.path.getmtime, reverse=True)[:limit]
    tc = tl = th = 0
    for f in files:
        try:
            c, cl, h = replay_file(f, diag=diag)
        except Exception as exc:  # noqa: BLE001 -- one unreadable transcript does not end the replay
            print(f"{os.path.basename(f)[:8]} unreadable: {exc}")
            continue
        tc, tl, th = tc + c, tl + cl, th + h
    print(f"transcripts={len(files)} closers={tc} completion_claims={tl} halts={th}")
    return 0


# --- selftest -----------------------------------------------------------------------------------

def selftest() -> int:
    bad = 0

    def case(name, got, want):
        nonlocal bad
        if got != want:
            bad += 1
            print(f"FAIL {name}: got {got!r} want {want!r}")

    case("units range", units("Later: waves 7–11 and U1–U6."), [("wave", n) for n in range(7, 12)])
    case("units and", units("Later: waves 10 and 11."), [("wave", 10), ("wave", 11)])
    case("units single", units("Start wave 5 (stop-signal-runner-rest)"), [("wave", 5)])
    case("units none", units("stage / policy went red"), [])

    incident_summary = (
        "7. **Pending Tasks:**\n"
        "   - The user must mark the PRs ready (drafts):\n"
        "     - https://github.com/Banon-Labs/er-mods-rs/pull/793\n"
        "   - Handle red CI or a conflict when merge-when-ready exits non-zero.\n"
        "   - Later: waves 10 and 11.\n\n"
        "8. **Current Work:** Five merge-when-ready background tasks are running.\n"
        "   - wave 12 appears here and is not pending.\n"
    )
    found, _ = summary_pending(incident_summary)
    case("summary pending", found, [("wave", 10), ("wave", 11)])
    found, _ = summary_pending("7. Pending Tasks:\n   - Later: plan waves 7–11 and U1–U6.\n9. Optional Next Step:\n")
    case("summary plain heading", found, [("wave", n) for n in range(7, 12)])

    incident = ("#797 is merged, which finishes the job: all six PRs are in main (#793–#797 and "
                "cupcake-config #25). No tasks are running and no branches are left unpushed or unmerged.")
    claims = [
        (incident, True),
        ("The cleanup is done.", True),
        ("That's everything.", True),
        ("All waves are done.", True),
        ("Nothing is left to do.", True),
        ("No branches are left unpushed or unmerged.", False),
        ("Nothing is left uncommitted.", False),
        ("All five PRs are merged and their worktrees removed.", False),
        ("Is the job done?", False),
        ("The job is not done: waves 10 and 11 remain.", False),
        # Replayed closers of other sessions, each about one thing rather than the session's work.
        ("I'd already closed the flicker issue, so there's nothing left to do on it.", False),
        ("- **No work is left out** of the list.", False),
        ("The other message was a leftover timer from the stairs agent; that work is finished and merged.", False),
        ("The old session in kitty window 2399 works again but has nothing left to do, so you can close it.", False),
        ("`the work is done` is what the guard looks for.", False),
    ]
    for text, want in claims:
        case(f"claim {text[:40]!r}", bool(completion_claim(text)), want)

    pending = {("wave", 10): "Pending Tasks: Later: waves 10 and 11.",
               ("wave", 11): "Pending Tasks: Later: waves 10 and 11."}
    missing, _ = judge(pending, incident)
    case("incident halts", missing, [("wave", 10), ("wave", 11)])
    missing, _ = judge(pending, "#797 is merged, which finishes the merges; waves 10 and 11 are still to do.")
    case("names pending (no claim)", missing, [])
    missing, _ = judge(pending, "#797 is merged, which finishes the job for today. Waves 10 and 11 are next.")
    case("claim but names pending", missing, [])
    missing, _ = judge(pending, "Wave 11 is merged, which finishes the job.")
    case("done word in closer applied first", missing, [("wave", 10)])
    missing, _ = judge(pending, "The job is done, except that it needs sudo, which I do not have.")
    case("external blocker", missing, [])
    missing, _ = judge({}, incident)
    case("nothing pending", missing, [])

    st = PlanState()
    st.prose("Wave 9 is merged, wave 10 is next.")
    case("prose adds", sorted(st.pending), [("wave", 10)])
    st.prose("Wave 10 is merged.")
    case("prose removes", sorted(st.pending), [])
    st.prose("Once wave 3 is merged I'll start wave 4.")
    case("future done is not done", sorted(st.pending), [("wave", 3), ("wave", 4)])
    st.summary("7. Pending Tasks:\n - Push the branch.\n8. Current Work:\n")
    case("summary replaces", sorted(st.pending), [])

    # The signal end to end, on a transcript in a temp dir.
    import tempfile
    import subprocess
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    sig = os.path.join(root, ".cupcake", "signals", "last_assistant_done_with_pending_plan.sh")
    with tempfile.TemporaryDirectory() as tmp:
        def run(lines):
            p = os.path.join(tmp, "t.jsonl")
            with open(p, "w") as fh:
                for ev in lines:
                    fh.write(json.dumps(ev) + "\n")
            ev = json.dumps({"hook_event_name": "Stop", "transcript_path": p})
            r = subprocess.run(["bash", sig], input=ev, capture_output=True, text=True, timeout=20)
            return r.stdout.strip()

        def user(t, compact=False):
            e = {"type": "user", "message": {"role": "user", "content": t}}
            if compact:
                e["isCompactSummary"] = True
            return e

        def say(t):
            return {"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": t}]}}

        base = [user(incident_summary, compact=True), user("authorize bcacd450")]
        got = run(base + [say(incident)])
        case("signal halts", got.startswith("PENDINGPLAN|items=wave 10, wave 11|"), True)
        got = run(base + [say(incident + " Waves 10 and 11 of the cleanup plan are still to do; starting them now.")])
        case("signal passes when named", got, "")
        got = run([user("go"), say(incident)])
        case("signal quiet with no plan", got, "")
    print(f"selftest {'ok' if not bad else 'FAILED'}")
    return 1 if bad else 0


if __name__ == "__main__":
    args = sys.argv[1:]
    if "--selftest" in args:
        sys.exit(selftest())
    diag = "--diag" in args
    args = [a for a in args if a != "--diag"]
    if args[:1] == ["--replay"]:
        n = int(args[1]) if len(args) > 1 else 200
        sys.exit(replay(n, args[2] if len(args) > 2 else "", diag))
    if args[:1] == ["--replay-file"] and len(args) > 1:
        c, cl, h = replay_file(args[1], diag=diag)
        print(f"closers={c} completion_claims={cl} halts={h}")
        sys.exit(0)
    sys.exit(0)
