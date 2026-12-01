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
`cupcake_tool_miss_report.prompt_for_call` and the push guard's `prompt_text`: only a message the
user typed counts, never assistant text, a system reminder or a task notification. When no typed
message can be found (a compaction summary ends the walk), there is no override.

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
    for line in bad:
        print(line, file=sys.stderr)
    print("cupcake_task_stop_waiting_agent selftest:", "OK" if not bad else f"{len(bad)} failure(s)")
    return 1 if bad else 0


def _result_text(block: dict) -> str:
    content = block.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(
            (sub.get("text") or "") if isinstance(sub, dict) else str(sub) for sub in content
        )
    return ""


def without_void_stops(events: list[dict], task_id: str, tool_use_id: str, stop_tools) -> list[dict]:
    """The events with every stop that has not closed anything taken out: the call being judged, and
    each earlier stop naming `task_id` that got no result or a PreToolUse hook refusal."""
    answered: dict[str, str] = {}
    for ev in events:
        content = (ev.get("message") or {}).get("content") if isinstance(ev.get("message"), dict) else None
        if isinstance(content, list):
            for block in content:
                if isinstance(block, dict) and block.get("type") == "tool_result":
                    answered[str(block.get("tool_use_id") or "")] = (
                        _result_text(block) if block.get("is_error") else ""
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


def _lines_holding(buf, needle: bytes, start_at: int = 0):
    """(start, end) of each line of `buf` from `start_at` on that holds `needle`, in order."""
    i = buf.find(needle, start_at)
    while i >= 0:
        start = buf.rfind(b"\n", 0, i) + 1
        end = buf.find(b"\n", i)
        end = len(buf) if end < 0 else end
        yield start, end
        i = buf.find(needle, end)


def _event_at(buf, start: int, end: int) -> dict | None:
    """The conversation event on one line, or None for a request copy or a line that is not one."""
    import cupcake_session_tasks as tasks
    import cupcake_turn_scan as scan

    raw = buf[start:end]
    if tasks.REQUEST_COPY_RE.search(raw, 0, 300):
        return None
    try:
        ev = json.loads(raw)
    except ValueError:
        return None
    return ev if isinstance(ev, dict) and ev.get("type") not in scan.REPLAY_EVENT_TYPES else None


def _blocks(ev: dict) -> list:
    msg = ev.get("message")
    content = msg.get("content") if isinstance(msg, dict) else None
    return [b for b in content if isinstance(b, dict)] if isinstance(content, list) else []


def agent_events(path: str, stop_tools, task_id: str) -> list[dict]:
    """The events `subagent_states` and `without_void_stops` act on, in transcript order: the lines
    that hold one of `cupcake_session_tasks.AGENT_LINE_NEEDLES` (the filter the session-tasks report
    reads agents through, whose selftest checks it reads the agents a whole parse does), plus the
    result of each stop call among them that names `task_id`, found by the call's tool_use id
    because the result names neither the tool nor the task. `subagent_states` counts a stop as a
    close whatever its result says, so only `without_void_stops` reads a result, and only for
    `task_id`. [] when the transcript cannot be read.

    Cost, on the 202 MB transcript of session 5ec7b779 up to its 2026-11-28 TaskStop (cProfile,
    2026-11-30): parsing every line took 1.8 s of the reader's 3.1 s, and the agent-line regex run on
    every line still took 1.0 s. Each needle searched for over the whole mapped file, skipping the
    rest of a line once it is taken, takes 0.7 s. A result is searched for from its call's line on and
    the search ends at the first line that carries it (the harness's request copies and hook progress
    lines name the id too, and are passed over): searching the whole file for each of that session's
    560 stops took 7 s. The signal is cut off after 4.5 s."""
    import mmap
    import os

    import cupcake_session_tasks as tasks

    try:
        fh = open(path, "rb")
    except OSError:
        return []
    with fh:
        if os.fstat(fh.fileno()).st_size == 0:
            return []
        with mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ) as buf:
            ends: dict[int, int] = {}
            for needle in tasks.AGENT_LINE_NEEDLES:
                for start, end in _lines_holding(buf, needle):
                    ends.setdefault(start, end)
            parsed = {s: ev for s in sorted(ends) if (ev := _event_at(buf, s, ends[s])) is not None}
            stops: list[tuple[str, int]] = []
            for start, ev in parsed.items():
                for block in _blocks(ev):
                    if block.get("type") != "tool_use" or block.get("name") not in stop_tools:
                        continue
                    inp = block.get("input") if isinstance(block.get("input"), dict) else {}
                    if block.get("id") and str(inp.get("task_id") or inp.get("shell_id") or "") == task_id:
                        stops.append((str(block["id"]), ends[start]))
            for stop_id, after in stops:
                for start, end in _lines_holding(buf, stop_id.encode(), after):
                    ev = parsed.get(start) or _event_at(buf, start, end)
                    if ev is not None and any(b.get("type") == "tool_result" and b.get("tool_use_id") == stop_id
                                              for b in _blocks(ev)):
                        parsed[start] = ev
                        break
    return [parsed[s] for s in sorted(parsed)]


def last_typed_prompt(path: str, tool_use_id: str) -> str | None:
    """The user's last typed message before this call, or None when none can be found."""
    import cupcake_push_authorization as shared
    import cupcake_tool_miss_report as miss

    try:
        if tool_use_id:
            # No wait for the call's own line: in the main session it lands only after the hooks
            # return, and the walk from the chain's head reaches the same prompt.
            _uuid, text = miss.prompt_for_call(shared, path, tool_use_id, time.monotonic())
        else:
            _uuid, text = miss.prompt_at_head(shared, path)
    except shared.Refused:
        return None
    return text


def shell_owner(path: str, task_id: str) -> tuple[str, str] | None:
    """(owner, description) of the shell `task_id` by the transcript that acknowledges its launch:
    "main" for the session's own, else the subagent's id. None when no transcript launched it. The
    session's own transcript is searched first, so a shell it started is never read as a
    subagent's."""
    import glob
    import os

    import cupcake_session_tasks as tasks

    subs = sorted(glob.glob(os.path.join(path[: -len(".jsonl")], "subagents", "agent-*.jsonl")))
    hit = tasks.launches([path, *subs], [task_id]).get(task_id)
    if hit is None:
        return None
    where, description, _command = hit
    if where == path:
        return "main", description
    return os.path.basename(where)[len("agent-"):-len(".jsonl")], description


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
    # A shell first: the byte search is cheap, and the session's own shells and monitors, the stops
    # the main session must stay free to make, end here without the transcript being parsed.
    owner = shell_owner(path, task_id)
    if owner is not None:
        if owner[0] == "main":
            return ""
        kind, state, who, description = "shell", "shell", owner[0], owner[1]
    else:
        events = without_void_stops(agent_events(path, scan.STOP_TOOLS, task_id), task_id,
                                    tool_use_id, scan.STOP_TOOLS)
        agent = next((a for a in scan.subagent_states(events) if a.agent_id == task_id), None)
        if agent is None or agent.state not in ("running", "waiting"):
            return ""
        kind, state, who, description = "agent", agent.state, "main", agent.description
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
