#!/usr/bin/env python3
"""Decide whether the user's last message asks for the game to be closed.

Read by `.cupcake/signals/user_asked_teardown.sh`, consumed by
`.cupcake/policies/claude/teardown_must_relaunch.rego`, which excuses a teardown that is the whole
command when this answers `ASKED`. Written 2026-10-16, after the user typed "do I need to keep the
game up? If no, close it", the agent ran `er-teardown.py --reason=user-asked-close` as the whole
command, and the guard refused it because no Frida measurement existed -- the run was a pre-push
evidence launch, not a Frida session, so none ever could. The agent then had to hand the user a
command for the one thing they had asked it to do.

Input: the PreToolUse event cupcake writes to the signal's stdin. Output: one tab-separated line,
or nothing when the command does not name the teardown script:

    `ASKED <message uuid>`       the user's last message asks to close/quit/kill/tear down the game
    `NOTASKED <reason>`          anything else, including every failure

Which message is "the user's last message" is not decided here. It is the same chain walk the push
authorization uses -- `last_prompt` in `scripts/cupcake_push_authorization.py`, which starts from
this tool call's own transcript line and follows `parentUuid` back to the first prompt the user
typed -- so a line appended to the transcript by anyone else cannot stand in for the user, and a
subagent, whose chain never reaches a typed prompt, is never `ASKED`. What is local is only the
reading of that text.

The reading asks for a close verb with the game as its object ("close it", "quit the game", "kill
elden ring", "shut it down", "tear down"), not preceded by a negation ("don't close it"). "stop" is
accepted only with an explicit game or run object, because "stop it" is as often about the agent.
A conditional like "if no, close it" is accepted on purpose: the agent answering the condition is
what it was asked to do, and refusing it is the defect above.

Fails closed: any error prints `NOTASKED`, and the policy excuses nothing on that.

`--selftest` runs the classifier and the transcript walk against fixtures and exits non-zero on a
mismatch.
"""
from __future__ import annotations

import json
import os
import re
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from cupcake_push_authorization import (  # noqa: E402 -- the path insert above is what finds it
    LOCATE_DEADLINE_SECONDS,
    Refused,
    last_prompt,
)

# What the close verb has to land on. `it`/`that` count because the user's message is about the
# game whenever this signal is consulted at all: it only runs for a command naming the teardown.
_GAME = r"(?:it|that|this|the\s+game|this\s+game|that\s+game|game|elden\s*ring|eldenring|er|the\s+run|this\s+run|that\s+run|the\s+session|everything|all)"
_GAME_STRICT = r"(?:the\s+game|this\s+game|that\s+game|game|elden\s*ring|eldenring|er|the\s+run|this\s+run|that\s+run|the\s+session)"

ASK_PATTERNS = [
    re.compile(rf"\b(?:close|quit|kill|exit|end|shut\s*down|tear\s*down)\s+(?:down\s+)?{_GAME}\b"),
    re.compile(rf"\b(?:shut|tear|close|wind)\s+{_GAME}\s+(?:down|out)\b"),
    re.compile(rf"\bstop\s+{_GAME_STRICT}\b"),
    # "tear down" with no object, ending the clause: "tear down", "teardown and relaunch later".
    re.compile(r"\btear\s*down\b(?=\s*(?:$|[.,;:!?]|and\b|now\b|please\b|then\b))"),
]

NEGATIONS = {"don't", "dont", "do not", "didn't", "did not", "not", "never", "no need to", "shouldn't", "won't",
             "wouldn't", "without", "before you", "instead of"}


def _negated(text: str, start: int) -> bool:
    before = re.sub(r"\s+", " ", text[max(0, start - 24):start]).strip()
    words = before.split(" ")
    tail1 = " ".join(words[-1:])
    tail2 = " ".join(words[-2:])
    tail3 = " ".join(words[-3:])
    return any(t in NEGATIONS for t in (tail1, tail2, tail3))


def asks_to_close(text: str) -> bool:
    """True when `text` asks for the game to be closed."""
    lowered = text.lower().replace("’", "'")
    # A quoted span is someone else's words; the user quoting the guard is not an order.
    lowered = re.sub(r'"[^"\n]*"|`[^`\n]*`', " ", lowered)
    for pattern in ASK_PATTERNS:
        for m in pattern.finditer(lowered):
            if not _negated(lowered, m.start()):
                return True
    return False


def emit(verdict: str, detail: str) -> None:
    sys.stdout.write(f"{verdict}\t{detail.replace(chr(9), ' ').replace(chr(10), ' ')}")


def decide(event: dict, started: float) -> None:
    tool_input = event.get("tool_input") if isinstance(event.get("tool_input"), dict) else {}
    command = tool_input.get("command") if isinstance(tool_input.get("command"), str) else ""
    if "er-teardown" not in command:
        return
    if event.get("agent_id"):
        emit("NOTASKED", "a subagent never acts on the user's message directly")
        return
    path, tool_use_id = event.get("transcript_path"), event.get("tool_use_id")
    if not isinstance(path, str) or not os.path.isfile(path):
        emit("NOTASKED", "the session transcript is not readable")
        return
    if not isinstance(tool_use_id, str) or not tool_use_id:
        emit("NOTASKED", "the event names no tool call")
        return
    try:
        uuid, text = last_prompt(path, tool_use_id, started + LOCATE_DEADLINE_SECONDS)
    except Refused as r:
        emit("NOTASKED", r.reason)
        return
    if asks_to_close(text):
        emit("ASKED", uuid)
    else:
        emit("NOTASKED", "the user's last message does not ask to close the game")


def main() -> int:
    started = time.monotonic()
    try:
        event = json.loads(sys.stdin.read() or "{}")
    except ValueError:
        return 0
    if not isinstance(event, dict):
        return 0
    try:
        decide(event, started)
    except Exception as exc:  # noqa: BLE001 -- any failure must refuse, and say so
        emit("NOTASKED", f"the reader failed: {type(exc).__name__}")
    return 0


# --- selftest ----------------------------------------------------------------------------------

ASKS = [
    "do I need to keep the game up? If no, close it",
    "close the game",
    "Quit Elden Ring please",
    "kill it",
    "shut it down",
    "shut down the game",
    "tear down",
    "teardown and stop there",
    "stop the run",
    "ok we're done, close it out",
    "you can exit the game now",
]
NOT_ASKS = [
    "don't close it",
    "do not close the game, I'm still playing",
    "stop it",
    "why did you tear down the guard?",
    "what does `er-teardown.py --reason=x` do",
    'the policy says "close it" somewhere',
    "authorize abc1234",
    "Has that branch been merged already?",
    "never kill the game while I'm in it",
    "You didn't close it...why?",
    "",
]


def _fixture_transcript(prompt: str, tool_use_id: str, *, typed: bool = True) -> str:
    entries = [
        {"type": "user", "uuid": "u1", "parentUuid": None,
         "origin": {"kind": "human"}, "promptSource": "typed" if typed else "suggestion_accepted",
         "message": {"role": "user", "content": prompt}},
        {"type": "assistant", "uuid": "a1", "parentUuid": "u1",
         "message": {"role": "assistant", "content": [
             {"type": "tool_use", "id": tool_use_id, "name": "Bash",
              "input": {"command": "python3 scripts/er-teardown.py --reason=user-asked-close"}}]}},
    ]
    fd, path = tempfile.mkstemp(prefix="user-asked-teardown-", suffix=".jsonl")
    with os.fdopen(fd, "w", encoding="utf-8") as fh:
        fh.write("".join(json.dumps(e) + "\n" for e in entries))
    return path


def _run(event: dict) -> str:
    import io
    saved = sys.stdout
    sys.stdout = io.StringIO()
    try:
        decide(event, time.monotonic())
        return sys.stdout.getvalue()
    finally:
        sys.stdout = saved


def selftest() -> int:
    failures = []
    for text in ASKS:
        if not asks_to_close(text):
            failures.append(f"should ask: {text!r}")
    for text in NOT_ASKS:
        if asks_to_close(text):
            failures.append(f"should not ask: {text!r}")

    command = "python3 scripts/er-teardown.py --reason=user-asked-close"
    cases = [
        ("close it", True, {}, "ASKED\tu1"),
        ("what is this?", True, {}, "NOTASKED"),
        ("close it", False, {}, "NOTASKED"),  # a suggestion the model wrote is not the user's order
        ("close it", True, {"agent_id": "sub"}, "NOTASKED"),
    ]
    for prompt, typed, extra, want in cases:
        path = _fixture_transcript(prompt, "toolu_fixture", typed=typed)
        try:
            got = _run({"transcript_path": path, "tool_use_id": "toolu_fixture",
                        "tool_input": {"command": command}, **extra})
        finally:
            os.unlink(path)
        if not got.startswith(want):
            failures.append(f"{prompt!r} typed={typed} {extra}: want {want!r}, got {got!r}")
    if _run({"tool_input": {"command": "cargo build"}}) != "":
        failures.append("a command that names no teardown must print nothing")
    if not _run({"tool_input": {"command": command},
                 "transcript_path": "/nonexistent.jsonl", "tool_use_id": "x"}).startswith("NOTASKED"):
        failures.append("an unreadable transcript must refuse")

    for f in failures:
        print(f"FAIL {f}")
    print(f"selftest: {len(ASKS) + len(NOT_ASKS) + len(cases) + 2 - len(failures)} ok, "
          f"{len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    sys.exit(main())
