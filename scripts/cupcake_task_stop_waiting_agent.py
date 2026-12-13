#!/usr/bin/env python3
"""Reader for the `task_stop_waiting_agent` cupcake signal.

What happened, 2026-11-11, session 5ec7b779: subagent abce87a3bda959d98 ("Strip losing rules, merge
dnok, test") notified `Agent "Strip losing rules, merge dnok, test" is waiting on its own background
work`. Its background Bash task b7rzimvi4, a long selftest, was still running. The main session
called TaskStop on the agent, the harness answered "Successfully stopped task", and the selftest died
with it: its output file ends in "[killed]". The main session did it because the Stop guard
`no_unclosed_finished_agents` tells it to close finished subagents, and it read the waiting agent as
one of them.

What happened, 2026-11-28, same session, transcript lines 80809-80828: the user asked "So the
subagent I see you left open and the shell that are still running are needed?" The main session
answered "No ... so I'm stopping both" and called TaskStop on shell bguy2od6u, a waiter that subagent
a21ecbf56f657ca3d had started, and on that agent, whose latest notification said it was waiting on
its own background work. The user rejected both calls: "Nobody asked you to stop both. What was asked
of you is known", then "You should have answered, and then understood that this will be a
reoccuring issue". Replayed against the transcript up to each call, the old reader refused the agent
(the question names no id and has no stop verb, so it was no override) and said nothing about the
shell: a subagent's shell was not judged at all. It also let a bare mention through: a question
naming the agent's id ("is a21ecbf56f657ca3d still needed?") counted as the user asking to stop it.

This reader answers one question for a pending TaskStop in the main session: does it stop work that
is not the main session's own and that the user has not asked to stop? The targets it judges:

  * an agent the main session launched that is still working: its state, from
    `cupcake_turn_scan.subagent_states` (the reader the Stop guard uses, so the guard that says
    "close it" and the guard that says "not yet" cannot disagree about an agent), is "running" or
    "waiting". A finished agent is not judged: `no_unclosed_finished_agents` requires the main
    session to close it with TaskStop, and nothing of its own is still running.
  * a shell a subagent started: its launch acknowledgement ("Command running in background with ID:
    <id>") is in `<session>/subagents/agent-<agent id>.jsonl` and not in the session's own
    transcript, found with `cupcake_session_tasks.launches`, the reader that says who owns each
    shell in the session-tasks report. A shell or monitor the main session started itself is found in
    its own transcript first and is not judged, nor is an id no transcript launched.

    Nor is a shell whose agent has already handed back its final report (`handed_back`). What
    happened, 2026-12-02, session 9853a628: subagent a69d22b5c9c48336e ("Diagnose Wwise init crash")
    called SubagentHandback at 16:53:12Z (its transcript's line 578, the tool_use; line 581, the
    tool_result with `toolUseResult.success: true`, "Report delivered to your caller."), while a Bash
    call of its own that the harness had moved to the background on its 30 s timeout, b4o0x1znn (a
    recursive glob over /home/banon that walked into a network mount), kept running. The agent
    stayed "waiting on its own background work" with nothing left to read the shell's result, and
    this reader refused every TaskStop on the shell (owner=a69d22b5c9c48336e, override=0), so the
    main session could not close it after the global Stop guard `GLOBAL-SUBAGENT-ORPHANED-SHELLS` told
    it to. Such a shell is orphaned: the agent's work is done, and the TaskStop kills nothing the agent
    still needs. A shell whose agent is still working, or is waiting before its report, is judged as
    before.

    Nor is a waiting agent the session-tasks report lists as stalled (`is_stalled`): no shell of its
    own still runs, no agent it launched still works, and its transcript has been idle. What it waits
    on is gone, so it never wakes, and stopping it kills nothing (subagent af2a9b779029a5b3b, parked
    on shell bonixsbbp, which was gone a day later along with its log).

For such a target it prints

    STOPTARGET|kind=<agent|shell>|id=<task id>|state=<running|waiting|shell>|owner=<the agent that
    started the shell, or main>|override=<0|1>|question=<0|1>|description=<its description>
    |prompt=<first 160 chars of the user's last typed message>

and nothing for anything else.

Before the states are read, the TaskStop being judged is taken out of the transcript, along with any
earlier stop naming the same id that never got a result or that a PreToolUse hook refused. The state
reader counts a stop as a close whatever its result says, which is right for the Stop guard (an agent
that already completed answers "is not running") and wrong here: a stop this guard refused would
otherwise count as the close, and the retry would go through.

`override=1` means the user's own last typed message asks for the stop: a stop, kill, close, cancel,
abort or terminate verb in command position -- the start of a clause, after nothing but filler
("ok", "please", "just", "go ahead and", "you can"), or after "can/could/would/will you" -- whose
object refers to the target: its id or a prefix of it at least 7 characters long, its description,
a noun for its kind ("agent"/"subagent" for an agent; "shell", "task", "job", "waiter", "process"
for a shell), or a pronoun ("it", "them", "those", "both", "all"). A question never counts: a
sentence ending in "?" asks to stop only in the "can you stop ..." form. Naming the target alone no
longer counts either. `question=1` means the message holds a question, which the policy's deny
message answers with "answer it and stop there".

The message is read the way `no_product_work_before_tool_fix` reads it, through
`cupcake_push_authorization.prompt_for_call` and that module's `prompt_text`: only a message the
user typed counts, never assistant text, a system reminder or a task notification. When no typed
message can be found (a compaction summary ends the walk, unless it was made inside the turn that
message opened), there is no override.

Fails open (prints nothing) on any other error, a subagent's call, or a transcript it cannot read.

`--selftest` runs the override and question classifiers over their own corpus.
"""
from __future__ import annotations

import json
import re
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

# A tool result that a PreToolUse hook refused: "PreToolUse:TaskStop hook error: ..." (the shape of
# every hook refusal in session 5ec7b779).
HOOK_REFUSAL_RE = re.compile(r"\A\s*(?:<tool_use_error>\s*)?PreToolUse:\w+ hook error\b")

STOP_VERB_RE = re.compile(r"\b(?:stop|kill|close|cancel|abort|terminate)\b", re.IGNORECASE)
# A sentence with its own terminator, so a question keeps its "?".
SENTENCE_RE = re.compile(r"[^.!?\n]+[.!?]*")
# Where a clause starts. The verb has to open one, after filler at most: "ok, stop it", "answer it
# and then stop the agent", but not "don't stop the agent" or "nobody asked you to stop both".
CLAUSE_START_RE = re.compile(r"[,;:()]|\s--?\s|\b(?:and|then|but|so)\b", re.IGNORECASE)
FILLER_RE = re.compile(
    r"(?:(?:ok(?:ay)?|alright|all right|yes|yeah|yep|sure|fine|right|good|great|thanks|thank you"
    r"|now|just|please|pls|also|go ahead and|you can|you may|feel free to|i want you to"
    r"|i'?d like you to|let'?s)\s*)*",
    re.IGNORECASE,
)
# The one question shape that is a request: "can you stop the agent?", "could you please kill it?".
POLITE_RE = re.compile(
    r"(?:(?:ok(?:ay)?|so|now|then|and)\s*)*(?:can|could|would|will)\s+you\b\s*(?:please\s+)?(?:just\s+)?",
    re.IGNORECASE,
)
# The verb's object ends at a clause break; "stop the monitor, the agent is fine" asks nothing of
# the agent.
OBJECT_END_RE = re.compile(r"[,;:()]|\s--?\s|\bbut\b", re.IGNORECASE)
PRONOUN_RE = re.compile(r"\b(?:it|them|those|these|that|this|both|all|everything|each)\b", re.IGNORECASE)
KIND_NOUN_RE = {
    "agent": re.compile(r"\b(?:sub-?)?agents?\b", re.IGNORECASE),
    "shell": re.compile(r"\b(?:shells?|tasks?|jobs?|waiters?|wait(?:ing)?\s+loops?|loops?|processes"
                        r"|process|commands?)\b", re.IGNORECASE),
}
# "close finished subagents" is about the finished ones, not a working agent.
FINISHED_RE = re.compile(r"\b(?:finished|completed|done)\b", re.IGNORECASE)
ID_TOKEN_RE = re.compile(r"[A-Za-z0-9]{7,}")
# An auxiliary opens a question only before its subject: "do we need it" asks, "do not kill it" and
# "do it" do not.
QUESTION_START_RE = re.compile(
    r"\A\W*(?:so\s+|ok(?:ay)?\s+|and\s+|but\s+)*(?:(?:why|what|which|who|how|where|when)\b"
    r"|(?:is|are|was|were|do|does|did|should|shall|can|could|would|will|have|has)\s+"
    r"(?:i|you|we|they|he|she|it|that|this|those|these|there|the|my|your|our|any)\b)",
    re.IGNORECASE,
)


def is_question(prompt: str) -> bool:
    """Whether the message holds a question: a sentence ending in "?" or opening with an
    interrogative or an auxiliary."""
    for m in SENTENCE_RE.finditer(prompt or ""):
        sentence = m.group(0).strip()
        if sentence.endswith("?") or QUESTION_START_RE.match(sentence):
            return True
    return False


def _refers(obj: str, rest: str, kind: str, task_id: str, description: str) -> bool:
    low = " ".join(rest.lower().split())
    if any(len(tok) >= 7 and task_id.startswith(tok) for tok in ID_TOKEN_RE.findall(rest)):
        return True
    desc = " ".join((description or "").lower().split())
    if desc and desc in low:
        return True
    if kind == "agent" and FINISHED_RE.search(obj):
        return False
    return bool(KIND_NOUN_RE[kind].search(obj) or PRONOUN_RE.search(obj))


def asks_to_stop(prompt: str, kind: str, task_id: str, description: str) -> bool:
    """Whether the user's message asks for a stop of this target; see the module docstring."""
    for m in SENTENCE_RE.finditer(prompt or ""):
        sentence = " ".join(m.group(0).split())
        question = sentence.endswith("?")
        for verb in STOP_VERB_RE.finditer(sentence):
            before = sentence[: verb.start()]
            starts = [b.end() for b in CLAUSE_START_RE.finditer(before)]
            clause = before[starts[-1] if starts else 0:].strip()
            polite = POLITE_RE.fullmatch(clause) is not None
            if not (polite or FILLER_RE.fullmatch(clause)):
                continue
            if question and not polite:
                continue
            rest = sentence[verb.end():]
            end = OBJECT_END_RE.search(rest)
            obj = rest[: end.start()] if end else rest
            if _refers(obj, rest, kind, task_id, description):
                return True
    return False


A = "abce87a3bda959d98"
D = "Strip losing rules, merge dnok, test"
A2 = "a21ecbf56f657ca3d"
D2 = "Extend ask-without-receiver to GitHub asks"
S2 = "bguy2od6u"
SD2 = "Wait for the stop-guard suite to print its verdict"
INCIDENT = "So the subagent I see you left open and the shell that are still running are needed?"
# (message, kind, id, description, asks to stop, is a question)
SELFTEST = [
    ("stop abce87a3bda959d98", "agent", A, D, True, False),
    ("kill abce87a, the selftest is pointless now", "agent", A, D, True, False),
    ("stop the agent", "agent", A, D, True, False),
    ("Cancel the subagent, I'll rerun the selftest myself", "agent", A, D, True, False),
    ("terminate the strip losing rules, merge dnok, test one", "agent", A, D, True, False),
    ("Please abort all agents.", "agent", A, D, True, False),
    ("stop the subagent", "agent", A2, D2, True, False),
    ("kill bguy2od6u", "shell", S2, SD2, True, False),
    ("stop it", "agent", A2, D2, True, False),
    ("kill those", "shell", S2, SD2, True, False),
    ("please stop the shell", "shell", S2, SD2, True, False),
    ("Ok, close both.", "agent", A2, D2, True, False),
    ("Thanks. Now kill the waiter", "shell", S2, SD2, True, False),
    ("Answer my question and then stop the agent", "agent", A2, D2, True, False),
    ("can you stop the agent?", "agent", A2, D2, True, True),
    # Questions: never a request to stop, whether or not they name the target.
    (INCIDENT, "agent", A2, D2, False, True),
    (INCIDENT, "shell", S2, SD2, False, True),
    ("is that shell needed?", "shell", S2, SD2, False, True),
    ("are they needed?", "agent", A2, D2, False, True),
    ("is bguy2od6u still running?", "shell", S2, SD2, False, True),
    ("do we need that agent?", "agent", A2, D2, False, True),
    ("why is a21ecbf56f657ca3d open?", "agent", A2, D2, False, True),
    ("should I stop the agent?", "agent", A2, D2, False, True),
    ("stop the agent?", "agent", A2, D2, False, True),
    ("Is the shell needed, or can it be stopped?", "shell", S2, SD2, False, True),
    ("why did you stop the agent?", "agent", A, D, False, True),
    # Not a request to stop this target.
    ("Nobody asked you to stop both. What was asked of you is known", "agent", A2, D2, False, True),
    ("You should have answered, and then understood that this will be a reoccuring issue", "agent",
     A2, D2, False, False),
    ("My largest concern is that every time I correct you, you fix the issue instead of fix it for "
     "future agents first", "agent", A, D, False, False),
    ("abce87a3bda959d98 can go", "agent", A, D, False, False),
    ("close finished subagents", "agent", A, D, False, False),
    ("don't stop the agent", "agent", A, D, False, False),
    ("No need to kill it", "agent", A, D, False, False),
    ("Do not kill the subagent; its selftest is still running", "agent", A, D, False, False),
    ("stop the selftest monitor", "agent", A, D, False, False),
    ("stop the monitor, the agent is fine", "agent", A, D, False, False),
    ("stop the subagent", "shell", S2, SD2, False, False),
    ("the agent is slow. stop", "agent", A, D, False, False),
    ("abce87", "agent", A, D, False, False),
    ("authorize commit", "agent", A, D, False, False),
]


def selftest() -> int:
    bad = []
    for text, kind, tid, desc, want, want_q in SELFTEST:
        got, got_q = asks_to_stop(text, kind, tid, desc), is_question(text)
        if (got, got_q) != (want, want_q):
            bad.append(f"FAIL [{kind} {tid}] want stop={want} question={want_q}, got stop={got} "
                       f"question={got_q}: {text}")
    import os

    import cupcake_session_tasks as tasks
    import cupcake_turn_scan as scan
    stuck = {"stalled": [(scan.Subagent("aOLD", "Fix check 31", "waiting", 0), "main")]}
    saved, saved_env = tasks.hook_report, os.environ.get("CLAUDE_CODE_SESSION_ID")
    tasks.hook_report = lambda _event: stuck
    os.environ["CLAUDE_CODE_SESSION_ID"] = "live"
    try:
        got = [is_stalled({"session_id": "live"}, "aOLD"), is_stalled({"session_id": "live"}, "aNEW"),
               is_stalled({"session_id": "replayed"}, "aOLD")]
    finally:
        tasks.hook_report = saved
        if saved_env is None:
            os.environ.pop("CLAUDE_CODE_SESSION_ID", None)
        else:
            os.environ["CLAUDE_CODE_SESSION_ID"] = saved_env
    if got != [True, False, False]:
        bad.append(f"FAIL is_stalled: the live session's stalled agent, another agent, another session's: {got}")
    for line in bad:
        print(line, file=sys.stderr)
    print("cupcake_task_stop_waiting_agent selftest:", "OK" if not bad else f"{len(bad)} failure(s)")
    return 1 if bad else 0


def agent_events(path: str, task_id: str, stop_tools) -> list[dict]:
    """The events `without_void_stops` and `subagent_states` act on for agent `task_id`, in file
    order: every line that names `task_id`, and the other half of each tool call among them.

    Parsing every line of session 5ec7b779's 202 MB transcript took 1.9-2.2 s of CPU (measured
    2026-11-29), and with the rest of the judgement the reader ran past the signal's 4.5 s even on a
    quiet machine, so the TaskStop it exists to refuse was allowed. What decides one agent's state
    names its id: the launch result ("agentId: <id>"), its notifications (`<task-id>`), a
    SendMessage to it, a stop on it. Two halves do not: the Agent call that holds the description,
    found from its launch result, and the result of a SendMessage or stop call, which
    `subagent_states` and `without_void_stops` read. So those lines are parsed and nothing else:
    on that transcript 359 lines for agent a21ecbf56f657ca3d, found and read in 0.09 s of CPU. Parsing
    only the lines `cupcake_session_tasks.AGENT_LINE_RE` finds still cost 0.97 s there.
    Checked against the full parse: every one of the 176 agents of that transcript, and of the 11
    largest others in this project, came out in the same state with the same description (mean
    0.08 s of CPU per agent there, at most 0.40 s).
    """
    import mmap
    import os

    import cupcake_session_tasks as tasks
    import cupcake_turn_scan as scan

    try:
        fh = open(path, "rb")
    except OSError:
        return []
    with fh:
        if os.fstat(fh.fileno()).st_size == 0:
            return []
        with mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ) as buf:
            parsed: dict[int, dict | None] = {}
            needle, at = task_id.encode(), buf.find(task_id.encode())
            while at >= 0:
                line = buf.rfind(b"\n", 0, at) + 1
                parsed[line] = _event_at(buf, line, tasks, scan)
                end = buf.find(b"\n", at)
                at = buf.find(needle, end) if end >= 0 else -1
            for s, ev in list(parsed.items()):
                for bid, want, forward in _other_halves(ev, stop_tools):
                    found = _nearest_holder(buf, s, bid, want, forward, tasks, scan)
                    if found is not None:
                        parsed.setdefault(found[0], found[1])
    return [parsed[s] for s in sorted(parsed) if parsed[s] is not None]


def _blocks(ev: dict | None) -> list[dict]:
    msg = ev.get("message") if isinstance(ev, dict) else None
    content = msg.get("content") if isinstance(msg, dict) else None
    return [b for b in content if isinstance(b, dict)] if isinstance(content, list) else []


def _other_halves(ev: dict | None, stop_tools) -> list[tuple[str, str, bool]]:
    """(tool call id, the block type holding the other half, whether it comes later) for each tool
    call in `ev` whose other half `subagent_states` or `without_void_stops` reads."""
    out = []
    for b in _blocks(ev):
        if b.get("type") == "tool_result" and b.get("tool_use_id"):
            out.append((str(b["tool_use_id"]), "tool_use", False))
        elif (b.get("type") == "tool_use" and b.get("id")
              and (b.get("name") == "SendMessage" or b.get("name") in stop_tools)):
            out.append((str(b["id"]), "tool_result", True))
    return out


def _nearest_holder(buf, start: int, bid: str, want: str, forward: bool, tasks, scan):
    """(line start, event) of the nearest line after (or before) `start` holding a `want` block
    for tool call `bid`, or None. A call and its result are written close together."""
    needle = json.dumps(bid).encode()
    end = buf.find(b"\n", start)
    at = buf.find(needle, end) if forward else buf.rfind(needle, 0, start)
    while at >= 0:
        line = buf.rfind(b"\n", 0, at) + 1
        ev = _event_at(buf, line, tasks, scan)
        key = "tool_use_id" if want == "tool_result" else "id"
        if any(b.get("type") == want and str(b.get(key) or "") == bid for b in _blocks(ev)):
            return line, ev
        if forward:
            nxt = buf.find(b"\n", at)
            at = buf.find(needle, nxt) if nxt >= 0 else -1
        else:
            at = buf.rfind(needle, 0, line)
    return None


def _event_at(buf, start: int, tasks, scan) -> dict | None:
    """The event on the line starting at `start`, or None when it is none `load_events` keeps."""
    end = buf.find(b"\n", start)
    raw = buf[start:end if end >= 0 else len(buf)]
    if scan.REQUEST_COPY_RE.search(raw, 0, 300):
        return None
    try:
        ev = json.loads(raw)
    except ValueError:
        return None
    if not isinstance(ev, dict) or ev.get("type") in scan.REPLAY_EVENT_TYPES:
        return None
    return ev


def without_void_stops(events: list[dict], task_id: str, tool_use_id: str, stop_tools) -> list[dict]:
    """The events with every stop that has not closed anything taken out: the call being judged, and
    each earlier stop naming `task_id` that got no result or a PreToolUse hook refusal."""
    import cupcake_turn_scan as scan

    answered: dict[str, str] = {}
    for ev in events:
        content = (ev.get("message") or {}).get("content") if isinstance(ev.get("message"), dict) else None
        if isinstance(content, list):
            for block in content:
                if isinstance(block, dict) and block.get("type") == "tool_result":
                    answered[str(block.get("tool_use_id") or "")] = (
                        scan._result_text(block) if block.get("is_error") else ""
                    )

    def void(block: object) -> bool:
        if not isinstance(block, dict) or block.get("type") != "tool_use":
            return False
        if block.get("name") not in stop_tools:
            return False
        bid = str(block.get("id") or "")
        if tool_use_id and bid == tool_use_id:
            return True
        inp = block.get("input") if isinstance(block.get("input"), dict) else {}
        if str(inp.get("task_id") or inp.get("shell_id") or "") != task_id:
            return False
        return bid not in answered or bool(HOOK_REFUSAL_RE.search(answered[bid]))

    out: list[dict] = []
    for ev in events:
        msg = ev.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        if isinstance(content, list) and any(void(b) for b in content):
            ev = dict(ev, message=dict(msg, content=[b for b in content if not void(b)]))
        out.append(ev)
    return out


def last_typed_prompt(path: str, tool_use_id: str) -> str | None:
    """The user's last typed message before this call, or None when none can be found."""
    import cupcake_push_authorization as shared

    try:
        if tool_use_id:
            # No wait for the call's own line: in the main session it lands only after the hooks
            # return, and the walk from the chain's head reaches the same prompt.
            _uuid, text = shared.prompt_for_call(path, tool_use_id, time.monotonic())
        else:
            _uuid, text = shared.prompt_at_head(path)
    except shared.Refused:
        return None
    return text


def shell_owner(path: str, task_id: str, subagents: bool = True) -> tuple[str, str] | None:
    """(owner, description) of the shell `task_id` by the transcript that acknowledges its launch:
    "main" for the session's own, else the subagent's id. None when no transcript launched it. The
    session's own transcript is searched first, so a shell it started is never read as a
    subagent's. With `subagents` false only the session's own is searched."""
    import glob
    import os

    import cupcake_session_tasks as tasks

    subs = sorted(glob.glob(os.path.join(path[: -len(".jsonl")], "subagents", "agent-*.jsonl")))
    hit = tasks.launches([path, *(subs if subagents else ())], [task_id]).get(task_id)
    if hit is None:
        return None
    where, description, _command = hit
    if where == path:
        return "main", description
    return os.path.basename(where)[len("agent-"):-len(".jsonl")], description


HANDBACK_TOOL = b"SubagentHandback"


def handed_back(agent_path: str) -> bool:
    """Whether the subagent transcript at `agent_path` ends in a successful hand-back: its latest
    assistant tool_use named SubagentHandback has a tool_result whose `toolUseResult.success` is
    true, and no assistant event follows it (a SendMessage that resumed the agent puts one there). A
    refused call (success false), or none, is not a hand-back. Only the lines from the latest
    SubagentHandback call on are parsed; the request copies that quote the tool's name are skipped
    by `_event_at`."""
    import mmap
    import os

    import cupcake_session_tasks as tasks
    import cupcake_turn_scan as scan

    try:
        fh = open(agent_path, "rb")
    except OSError:
        return False
    with fh:
        if os.fstat(fh.fileno()).st_size == 0:
            return False
        with mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ) as buf:
            at, call, start = buf.rfind(HANDBACK_TOOL), None, -1
            while at >= 0 and call is None:
                start = buf.rfind(b"\n", 0, at) + 1
                ev = _event_at(buf, start, tasks, scan)
                if isinstance(ev, dict) and ev.get("type") == "assistant":
                    call = next((str(b.get("id") or "") for b in _blocks(ev) if b.get("type") == "tool_use"
                                 and b.get("name") == HANDBACK_TOOL.decode()), None)
                at = buf.rfind(HANDBACK_TOOL, 0, start) if call is None else at
            if not call:
                return False
            end = buf.find(b"\n", start)
            delivered = False
            while end >= 0:
                line = end + 1
                end = buf.find(b"\n", line)
                ev = _event_at(buf, line, tasks, scan)
                if not isinstance(ev, dict):
                    continue
                if ev.get("type") == "assistant":
                    return False
                result = ev.get("toolUseResult")
                if any(b.get("type") == "tool_result" and str(b.get("tool_use_id") or "") == call
                       for b in _blocks(ev)):
                    delivered = isinstance(result, dict) and result.get("success") is True
            return delivered


def is_stalled(event: dict, agent_id: str) -> bool:
    """Whether the session-tasks report lists `agent_id` as stalled: waiting, with nothing of its own
    left running and its transcript idle (`cupcake_session_tasks.stalled_agents`). False when the
    report cannot be read, and for an event of another session than the one this hook runs under
    (`CLAUDE_CODE_SESSION_ID`): the process table says what runs only for the live session, and a
    replayed or fixture event's agents have no shells today however busy they were then."""
    import os

    import cupcake_session_tasks as tasks
    live_session = os.environ.get("CLAUDE_CODE_SESSION_ID", "")
    if not live_session or str(event.get("session_id") or "") != live_session:
        return False
    try:
        rep = tasks.hook_report(event)
    except (OSError, ValueError, SystemExit):
        return False
    return any(a.agent_id == agent_id for a, _p in (rep or {}).get("stalled") or [])


def judge(event: dict, raw_event: str) -> str:
    """The signal's line for one PreToolUse event, or "" for an allow."""
    import cupcake_turn_scan as scan

    if event.get("agent_id") or event.get("tool_name") != "TaskStop":
        return ""
    inp = event.get("tool_input") if isinstance(event.get("tool_input"), dict) else {}
    task_id = str(inp.get("task_id") or inp.get("shell_id") or "").strip()
    if not task_id:
        return ""
    path = scan.hook_transcript(raw_event)
    if not path or not path.endswith(".jsonl"):
        return ""
    tool_use_id = str(event.get("tool_use_id") or "")
    # The session's own shells and monitors first, the stops the main session must stay free to
    # make: the byte search of its own transcript is cheap and ends them here. Then an agent the
    # session launched, and only then a shell in the subagents' transcripts: in session 5ec7b779
    # those were 367 files and 671 MB (2026-11-29), and searching them all for an agent's id cost
    # 0.81 s of CPU the agent's answer never needed. The order changes no answer while no agent id
    # is also a shell's: none of 243 agent ids and 465 shell ids in this project's 40 newest
    # transcripts was both, agent ids being 17 characters long and shell ids 7 or 9 (2026-11-29).
    owner = shell_owner(path, task_id, subagents=False)
    if owner is not None:
        return ""
    events = without_void_stops(agent_events(path, task_id, scan.STOP_TOOLS), task_id,
                                tool_use_id, scan.STOP_TOOLS)
    agent = next((a for a in scan.subagent_states(events) if a.agent_id == task_id), None)
    if agent is not None:
        if agent.state not in ("running", "waiting"):
            return ""
        if agent.state == "waiting" and is_stalled(event, task_id):
            return ""  # what it waits on is gone: the stop kills nothing
        kind, state, who, description = "agent", agent.state, "main", agent.description
    else:
        owner = shell_owner(path, task_id)
        if owner is None or owner[0] == "main":
            return ""
        if handed_back(f"{path[: -len('.jsonl')]}/subagents/agent-{owner[0]}.jsonl"):
            return ""  # an orphaned shell: its agent already handed back its final report
        kind, state, who, description = "shell", "shell", owner[0], owner[1]
    prompt = last_typed_prompt(path, tool_use_id) or ""
    override = asks_to_stop(prompt, kind, task_id, description)

    def clean(text: str, limit: int) -> str:
        return " ".join(text.split())[:limit].replace("|", "/")

    return (f"STOPTARGET|kind={kind}|id={task_id}|state={state}|owner={who}"
            f"|override={int(override)}|question={int(is_question(prompt))}"
            f"|description={clean(description, 120)}|prompt={clean(prompt, 160)}")


def main() -> int:
    if sys.argv[1:] == ["--selftest"]:
        return selftest()
    raw = sys.stdin.read()
    try:
        event = json.loads(raw or "{}")
    except ValueError:
        return 0
    if not isinstance(event, dict):
        return 0
    try:
        line = judge(event, raw)
    except Exception:  # noqa: BLE001 -- fail open, see the module docstring
        return 0
    if line:
        print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
