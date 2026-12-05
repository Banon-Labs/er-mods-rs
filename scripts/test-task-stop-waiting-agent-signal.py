#!/usr/bin/env python3
"""Behavioral tests for the cupcake signal `task_stop_waiting_agent`.

The signal prints `STOPTARGET|kind=<agent|shell>|id=<id>|state=...|owner=...|override=<0|1>|
question=<0|1>|description=...|prompt=...` for a TaskStop in the main session whose task id is a
subagent still running or waiting on its own background work, or a shell a subagent started, and
nothing otherwise; `no_stop_waiting_agent` denies on `override=0`. The incidents (session 5ec7b779):
on 2026-11-11 a TaskStop on agent abce87a3bda959d98, whose latest notification said it "is waiting on
its own background work", killed its running selftest b7rzimvi4; on 2026-11-28 the user asked "So the
subagent I see you left open and the shell that are still running are needed?" and the main session
called TaskStop on subagent a21ecbf56f657ca3d and on its shell bguy2od6u. The user rejected both:
"Nobody asked you to stop both. What was asked of you is known".

On 2026-12-02 (session 9853a628) agent a69d22b5c9c48336e handed back its report through
SubagentHandback while its moved-to-background glob b4o0x1znn kept running; the signal refused the
TaskStop on that orphaned shell. A shell whose agent's transcript holds a successful hand-back with
nothing after it is now allowed; a refused hand-back, a resumed agent, or no hand-back yet is judged
as before, and so is the handed-back waiting agent itself. Those cases replay that session too.

Each case writes a crafted transcript, and the subagent transcripts beside it under
`<session>/subagents/`, and hands the signal a PreToolUse event for the TaskStop, the way cupcake
does. The launch, notification and stop texts are the harness's own, copied from session 5ec7b779.
The replay cases run that session's own transcript up to each incident's TaskStop calls, and are
skipped when the transcript is not on this machine.

The signal cuts its reader off after 4.5 s and then prints `UNJUDGED|reason=timeout|budget=4.5`.
On 2026-11-30 a pre-push run that was also building DLLs and running the game had the reader cut off
on the 202 MB replay; the signal printed nothing then, and this test reported a wrong verdict. A
timeout is now reported as one (a `note:` line) and the verdict is read from the reader run without
the budget, so the result does not depend on load. Whether the reader fits its budget is checked on
its CPU time, which other load barely changes, on the largest replay.
"""
from __future__ import annotations

import json
import os
import resource
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
SIGNAL = REPO_ROOT / ".cupcake" / "signals" / "task_stop_waiting_agent.sh"
READER = REPO_ROOT / "scripts" / "cupcake_task_stop_waiting_agent.py"

A1 = "abce87a3bda959d98"
D1 = "Strip losing rules, merge dnok, test"
A2 = "ac34f26adeea54127"
D2 = "Fix wall-of-text count of reply line"
STOP_ID = "toolu_stop_under_judgement"

REPLAY = Path.home() / ".claude/projects/-home-banon-projects-er-mods-rs/5ec7b779-1950-45a6-84dd-ef5b2c3e9082.jsonl"
REPLAY_STOP_LINE = 19804  # 0-based line of the TaskStop on abce87a3bda959d98
REPLAY_STOP_ID = "toolu_01DEwwjwBNTxpbY1PY5RP7GR"
# 2026-11-28: the TaskStop on shell bguy2od6u at 0-based line 80819, the one on its agent at 80820.
REPLAY2_SHELL_LINE = 80819
REPLAY2_SHELL_ID = "toolu_011Wi9pMwcvC1JTKVExdBpvz"
REPLAY2_AGENT_LINE = 80820
REPLAY2_AGENT_ID = "toolu_01VbaBsUmGXR5JvA4DSyTQx7"

# The 2026-11-28 agent, its waiter shell, and the user's question.
A3 = "a21ecbf56f657ca3d"
D3 = "Extend ask-without-receiver to GitHub asks"
S3 = "bguy2od6u"
INCIDENT = "So the subagent I see you left open and the shell that are still running are needed?"


def typed(text: str) -> dict:
    return {"type": "user", "origin": {"kind": "human"}, "promptSource": "typed",
            "message": {"role": "user", "content": text}}


def use(uid: str, name: str, inp: dict) -> dict:
    return {"type": "assistant",
            "message": {"content": [{"type": "tool_use", "id": uid, "name": name, "input": inp}]}}


def result(uid: str, text: str, is_error: bool = False) -> dict:
    block = {"type": "tool_result", "tool_use_id": uid, "content": [{"type": "text", "text": text}]}
    if is_error:
        block["is_error"] = True
    return {"type": "user", "message": {"content": [block]}}


def launch(uid: str, agent: str, desc: str) -> list[dict]:
    return [
        use(uid, "Agent", {"description": desc, "prompt": "Do it.", "run_in_background": True}),
        result(uid, "Async agent launched successfully. (This tool result is internal metadata.)\n"
                    f"agentId: {agent} (internal ID - do not mention to user. Use SendMessage with to: "
                    f"'{agent}', summary: '<5-10 word recap>' to continue this agent.)\n"
                    "The agent is working in the background. You will be notified automatically when "
                    "it completes."),
    ]


def note(agent: str, desc: str, tail: str, status: str = "completed") -> dict:
    return {"type": "user", "message": {"content": (
        f"<task-notification>\n<task-id>{agent}</task-id>\n<status>{status}</status>\n"
        f"<summary>Agent \"{desc}\" {tail}</summary>\n<result>Report.</result>\n</task-notification>")}}


def waiting(agent: str, desc: str) -> dict:
    return note(agent, desc, "is waiting on its own background work")


def finished(agent: str, desc: str) -> dict:
    return note(agent, desc, "finished")


def finished_resuming(agent: str, desc: str) -> dict:
    """A finished notification whose note says the agent is being resumed with messages a SendMessage
    queued while it ran (session 9853a628, agent adbff4ec069f94cc0, 2026-11-30T03:38:03Z)."""
    return {"type": "user", "message": {"content": (
        f"<task-notification>\n<task-id>{agent}</task-id>\n<status>completed</status>\n"
        f"<summary>Agent \"{desc}\" finished</summary>\n<note>A task-notification fires each time this "
        "agent stops with no live background children of its own. The user can send it another message "
        "and resume it, so the same task-id may notify more than once. One or more messages sent to this "
        "agent arrived after this run's last step, too late for the result below. The agent is being "
        "resumed with them and will notify again. Wait for that notification before resending.</note>\n"
        "<result>Report.</result>\n<usage><tool_uses>41</tool_uses></usage>\n</task-notification>")}}


def bash_bg(uid: str, task: str, description: str = "") -> list[dict]:
    inp = {"command": "python3 scripts/long-selftest.py", "run_in_background": True}
    if description:
        inp["description"] = description
    return [use(uid, "Bash", inp),
            result(uid, f"Command running in background with ID: {task}. Output is being written to: "
                        f"/tmp/x/{task}.output")]


def monitor(uid: str, task: str) -> list[dict]:
    return [use(uid, "Monitor", {"command": "tail -F /x/run.log | python3 scripts/monitor-throttle.py 10",
                                 "description": "red stages"}),
            result(uid, f"Monitor started (task {task}, timeout 1800000ms). You will be notified on "
                        "each event.")]


def resume(uid: str, agent: str) -> list[dict]:
    return [use(uid, "SendMessage", {"to": agent, "message": "One more pass."}),
            result(uid, f'{{"success":true,"message":"Resuming agent {agent[:7]}",'
                        f'"resumedAgentId":"{agent}"}}')]


def stop_call(uid: str, task: str) -> dict:
    return use(uid, "TaskStop", {"task_id": task})


def hook_refused(uid: str, task: str) -> list[dict]:
    return [stop_call(uid, task),
            result(uid, "PreToolUse:TaskStop hook error: Agent is not finished.", True)]


def chained(events: list[dict], sidechain: bool = False, agent: str = "") -> list[dict]:
    """Give every event a uuid and point it at the one before, as Claude Code's chain does. A
    subagent's transcript marks every event a sidechain and carries its agentId."""
    out = []
    for i, ev in enumerate(events):
        extra = {"agentId": agent} if agent else {}
        out.append({**ev, "uuid": f"e{i}", "parentUuid": f"e{i - 1}" if i else None,
                    "isSidechain": sidechain, **extra})
    return out


def run_signal(events: list[dict], task: str, extra: dict | None = None,
               subs: dict[str, list[dict]] | None = None, label: str = "") -> str:
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "session.jsonl"
        path.write_text("".join(json.dumps(e) + "\n" for e in chained(events)), encoding="utf-8")
        for agent, sub_events in (subs or {}).items():
            sub = Path(tmp) / "session" / "subagents" / f"agent-{agent}.jsonl"
            sub.parent.mkdir(parents=True, exist_ok=True)
            sub.write_text("".join(json.dumps(e) + "\n" for e in chained(sub_events, True, agent)),
                           encoding="utf-8")
        event = {"session_id": "s", "transcript_path": str(path), "cwd": str(REPO_ROOT),
                 "hook_event_name": "PreToolUse", "tool_name": "TaskStop",
                 "tool_input": {"task_id": task}, "tool_use_id": STOP_ID, **(extra or {})}
        return run_event(event, label)


#: The cases the signal ran out of its time budget on, whose verdict was read from the reader run
#: without one. A loaded machine cuts the signal off (2026-11-30: a pre-push run also building DLLs
#: and running the game got an empty line on the 202 MB replay and reported it as a wrong verdict),
#: so a timeout is reported as a timeout, never scored as an allow.
TIMED_OUT: list[str] = []
UNJUDGED_LINE = "UNJUDGED|reason=timeout|budget=4.5"
#: The CPU the reader may spend on the largest replay: half the signal's 4.5 s budget, so it still
#: finishes with half a core. CPU, not wall time, because wall time is what other load changes; the
#: reader that failed under load on 2026-11-30 spent 2.6 s of CPU there; `agent_events` now parses
#: only the lines naming the task.
READER_CPU_BUDGET_S = 2.25


def run_reader(event: dict) -> tuple[str, float]:
    """The reader's output outside the signal's 4.5 s budget (capped at 30 s), and its CPU seconds."""
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    proc = subprocess.run([sys.executable, str(READER)], input=json.dumps(event), cwd=REPO_ROOT,
                          text=True, capture_output=True, timeout=30)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    cpu = (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime)
    return proc.stdout.strip(), cpu


def run_event(event: dict, label: str = "") -> str:
    proc = subprocess.run(["bash", str(SIGNAL)], input=json.dumps(event), cwd=REPO_ROOT, text=True,
                          capture_output=True, timeout=25)
    out = proc.stdout.strip()
    if out == UNJUDGED_LINE:
        TIMED_OUT.append(label or str(event.get("tool_input")))
        out, _cpu = run_reader(event)
    return out


DENY, OVERRIDE, ALLOW = "deny", "override", "allow"


def verdict(out: str) -> str:
    if out.startswith("STOPTARGET|") and "|override=0" in out:
        return DENY
    if out.startswith("STOPTARGET|") and "|override=1" in out:
        return OVERRIDE
    return ALLOW if out == "" else f"odd:{out[:80]!r}"


GO = typed("Strip the losing rules and run the selftest.")
BASE = [GO, *launch("l1", A1, D1)]

# 2026-11-28: the main session's own monitor and shell, agent A3 waiting, and A3's waiter shell S3,
# whose launch only A3's transcript acknowledges.
BASE3 = [typed("Extend the ask guard to GitHub asks."), *monitor("m1", "bmon1"),
         *bash_bg("b1", "bmain0001"), *launch("l3", A3, D3), waiting(A3, D3)]
SUBS3 = {A3: [typed("Extend the ask guard."), *bash_bg("sb1", S3, "Wait for the stop-guard suite")]}
SHELL_OWNED = (f"kind=shell|id={S3}", f"owner={A3}")


def asked(text: str) -> list[dict]:
    return [*BASE3, typed(text)]


# 2026-12-02, session 9853a628: agent A4 handed back its report through SubagentHandback while its
# Bash call S4, moved to the background on its 30 s timeout, kept running; the harness then said
# A4 "is waiting on its own background work". Shapes from that agent's transcript: line 249 the
# moved-to-background result, line 578 the SubagentHandback tool_use, lines 579-580 the hook
# attachments, line 581 the tool_result with `toolUseResult.success: true`.
A4 = "a69d22b5c9c48336e"
D4 = "Diagnose Wwise init crash"
S4 = "b4o0x1znn"
GLOB = ("ls -la --time-style=full-iso $HOME/steam-*.log 2>/dev/null; python3 - <<'EOF'\nimport os,glob\n"
        "for root in ['/home/banon','/tmp']:\n    for p in glob.glob(root+'/**/steam-1245620*.log',recursive=True):\n"
        "        try: print(os.path.getmtime(p),os.path.getsize(p),p)\n        except: pass\nEOF")


def bash_moved(uid: str, task: str) -> list[dict]:
    return [use(uid, "Bash", {"command": GLOB, "description": "Find other Proton logs for Elden Ring",
                              "timeout": 30000}),
            result(uid, f"Command did not complete within its 30s timeout and was moved to the background "
                        f"(ID: {task}). Output is being written to: /tmp/x/tasks/{task}.output. You will be "
                        "notified when it completes. To check interim output, use Read on that file path.")]


def handback(uid: str, ok: bool = True) -> list[dict]:
    text = "Report delivered to your caller." if ok else "Refused: call it once your work is done."
    return [use(uid, "SubagentHandback", {"message": "## The cause ... the glob ends by itself."}),
            {"type": "attachment", "attachment": {"type": "hook_success",
                                                  "hookName": "PreToolUse:SubagentHandback", "toolUseID": uid}},
            {**result(uid, json.dumps({"success": ok, "message": text})),
             "toolUseResult": {"success": ok, "message": text}}]


BASE4 = [typed("Find why Wwise init crashes."), *launch("l4", A4, D4), waiting(A4, D4)]
WORK4 = [typed("Diagnose the Wwise init crash."), *bash_moved("sb4", S4)]
SUBS4_HANDED = {A4: [*WORK4, *handback("hb4")]}
SUBS4_REFUSED = {A4: [*WORK4, *handback("hb4", ok=False)]}
SUBS4_RESUMED = {A4: [*WORK4, *handback("hb4"), typed("One more pass on the crash."),
                      {"type": "assistant", "message": {"content": [{"type": "text", "text": "Looking."}]}}]}
SUBS4_WORKING = {A4: WORK4}
ORPHAN_ASK = typed("90 older worktrees. Damn. We really need to get in a better habit of deleting them.")


# (name, events, task id, verdict, substrings the output must carry, extra event fields[, subagent
# transcripts])
CASES = [
    # --- 2026-11-28: a question about a subagent and its shell -------------------------------------
    ("incident: TaskStop on the agent the user asked about", asked(INCIDENT), A3, DENY,
     (f"kind=agent|id={A3}|state=waiting", "question=1"), None, SUBS3),
    ("incident: TaskStop on the subagent's shell the user asked about", asked(INCIDENT), S3, DENY,
     (*SHELL_OWNED, "question=1"), None, SUBS3),
    ("'stop the subagent' lets the agent stop through", asked("stop the subagent"), A3, OVERRIDE, (),
     None, SUBS3),
    ("'stop the subagent' does not let its shell stop through", asked("stop the subagent"), S3, DENY,
     SHELL_OWNED, None, SUBS3),
    ("'kill bguy2od6u' lets the shell stop through", asked(f"kill {S3}"), S3, OVERRIDE, (), None, SUBS3),
    ("'kill those' lets the shell stop through", asked("kill those"), S3, OVERRIDE, (), None, SUBS3),
    ("'is that shell needed?' is refused", asked("is that shell needed?"), S3, DENY,
     (*SHELL_OWNED, "question=1"), None, SUBS3),
    ("a question naming the agent's id is refused", asked(f"is {A3} still needed?"), A3, DENY,
     ("question=1",), None, SUBS3),
    ("'Nobody asked you to stop both' is refused", asked("Nobody asked you to stop both."), A3, DENY,
     (), None, SUBS3),
    ("the main session's own monitor, unrelated message", asked("Rebase the stack on main."), "bmon1",
     ALLOW, (), None, SUBS3),
    ("the main session's own background shell, unrelated message", asked("Rebase the stack on main."),
     "bmain0001", ALLOW, (), None, SUBS3),
    ("the main session's own monitor while the user asks a question", asked(INCIDENT), "bmon1", ALLOW,
     (), None, SUBS3),
    ("a subagent's shell after its agent finished", [*BASE3, finished(A3, D3), typed("keep going")], S3,
     DENY, SHELL_OWNED, None, SUBS3),
    ("a subagent's own TaskStop on its shell is not judged", asked(INCIDENT), S3, ALLOW, (),
     {"agent_id": A3}, SUBS3),
    # --- 2026-12-02: a shell orphaned by its agent's hand-back --------------------------------------
    ("orphaned: the agent handed back, its moved-to-background shell may be stopped",
     [*BASE4, ORPHAN_ASK], S4, ALLOW, (), None, SUBS4_HANDED),
    ("orphaned: allowed whatever the user's last message says", [*BASE4, typed(INCIDENT)], S4, ALLOW, (),
     None, SUBS4_HANDED),
    ("the agent's SubagentHandback was refused: its shell is still refused", [*BASE4, ORPHAN_ASK], S4, DENY,
     (f"kind=shell|id={S4}", f"owner={A4}"), None, SUBS4_REFUSED),
    ("the agent was resumed after its hand-back: its shell is refused again", [*BASE4, ORPHAN_ASK], S4,
     DENY, (f"kind=shell|id={S4}", f"owner={A4}"), None, SUBS4_RESUMED),
    ("the agent has not handed back yet: its shell is refused", [*BASE4, ORPHAN_ASK], S4, DENY,
     (f"kind=shell|id={S4}", f"owner={A4}"), None, SUBS4_WORKING),
    ("the handed-back waiting agent itself is still refused", [*BASE4, ORPHAN_ASK], A4, DENY,
     (f"kind=agent|id={A4}|state=waiting",), None, SUBS4_HANDED),
    # --- 2026-11-11: a waiting agent ---------------------------------------------------------------
    ("waiting, then TaskStop on it", [*BASE, waiting(A1, D1)], A1, DENY, (A1, D1), None),
    ("finished, then TaskStop on it", [*BASE, finished(A1, D1)], A1, ALLOW, (), None),
    ("waiting, then finished, then TaskStop", [*BASE, waiting(A1, D1), finished(A1, D1)], A1, ALLOW,
     (), None),
    ("a bash task id while an agent waits", [*BASE, *bash_bg("b1", "b7rzimvi4"), waiting(A1, D1)],
     "b7rzimvi4", ALLOW, (), None),
    ("user's last message names the agent id", [*BASE, waiting(A1, D1), typed(f"stop {A1}")], A1,
     OVERRIDE, (), None),
    ("user's last message only names a 7-character prefix",
     [*BASE, waiting(A1, D1), typed("abce87a can go, the selftest is moot")], A1, DENY, (), None),
    ("user's last message kills a 7-character prefix",
     [*BASE, waiting(A1, D1), typed("kill abce87a, the selftest is moot")], A1, OVERRIDE, (), None),
    ("user's last message asks to stop the agent",
     [*BASE, waiting(A1, D1), typed("Cancel the subagent, I'll rerun it myself.")], A1, OVERRIDE, (),
     None),
    ("user's last message is about something else", [*BASE, waiting(A1, D1), typed("close finished subagents")],
     A1, DENY, (), None),
    ("an earlier message named it, the latest does not",
     [*BASE, typed(f"stop {A1}"), waiting(A1, D1), typed("keep going")], A1, DENY, (), None),
    ("the TaskStop's own line already on disk", [*BASE, waiting(A1, D1), stop_call(STOP_ID, A1)], A1,
     DENY, (A1,), None),
    ("a retry after a hook refused the first TaskStop",
     [*BASE, waiting(A1, D1), *hook_refused("s0", A1)], A1, DENY, (A1,), None),
    ("waiting, then resumed by SendMessage (running) is refused too",
     [*BASE, waiting(A1, D1), *resume("r1", A1)], A1, DENY, ("state=running",), None),
    ("finished with the being-resumed note (running) is refused",
     [*BASE, finished_resuming(A1, D1)], A1, DENY, ("state=running",), None),
    ("being-resumed note, then the resumed run's own finish, then TaskStop",
     [*BASE, finished_resuming(A1, D1), finished(A1, D1)], A1, ALLOW, (), None),
    ("a running agent the user said to stop", [*BASE, typed("stop the agent")], A1, OVERRIDE, (), None),
    ("stopped with the user's word, killed notification, stopped again",
     [*BASE, waiting(A1, D1), stop_call("s0", A1), result("s0", '{"message":"Successfully stopped"}'),
      note(A1, D1, "was stopped by Claude", "killed")], A1, ALLOW, (), None),
    # The reader parses only the lines that can change an agent's state, and the result of a stop
    # names neither the tool nor the agent: it is picked up by the stop's tool_use id. Without it the
    # earlier stop would read as one that never got a result, and this second stop would be refused.
    ("stopped, its result naming nothing but the call id, no notification yet, stopped again",
     [*BASE, waiting(A1, D1), stop_call("s0", A1), result("s0", '{"message":"Successfully stopped"}')],
     A1, ALLOW, (), None),
    # The harness's request copies carry the same result block; one written before the real result
    # line must not end the search for it.
    ("stopped, a request copy of its result before the result itself, stopped again",
     [*BASE, waiting(A1, D1), stop_call("s0", A1),
      {"type": "api-request-blob", "message": {"content": [
          {"type": "tool_result", "tool_use_id": "s0", "content": "Successfully stopped"}]}},
      result("s0", '{"message":"Successfully stopped"}')],
     A1, ALLOW, (), None),
    ("two agents: the finished one may be stopped while the other waits",
     [*BASE, *launch("l2", A2, D2), waiting(A1, D1), finished(A2, D2)], A2, ALLOW, (), None),
    ("two agents: the waiting one is refused", [*BASE, *launch("l2", A2, D2), waiting(A1, D1),
                                                finished(A2, D2)], A1, DENY, (A1,), None),
    ("an id nobody launched", [*BASE, waiting(A1, D1)], "a0000000000000000", ALLOW, (), None),
    ("a subagent's own TaskStop is not judged", [*BASE, waiting(A1, D1)], A1, ALLOW, (),
     {"agent_id": "a1111111111111111"}),
    ("the deprecated shell_id names the agent", [*BASE, waiting(A1, D1)], A1, DENY, (A1,),
     {"tool_input": {"shell_id": A1}}),
]


def replay_cases() -> list[tuple[str, str, str]]:
    """(name, verdict wanted, output) for the real transcript, or [] when it is not here."""
    if not REPLAY.is_file():
        return []
    with REPLAY.open(encoding="utf-8", errors="replace") as fh:
        lines = [next(fh) for _ in range(REPLAY_STOP_LINE + 1)]
    if REPLAY_STOP_ID not in lines[REPLAY_STOP_LINE]:
        return [("replay: transcript line 19805 is not the TaskStop", DENY, "line moved")]
    out = []
    for label, keep in (("before the call's line lands", REPLAY_STOP_LINE),
                        ("with the call's own line on disk", REPLAY_STOP_LINE + 1)):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "5ec7b779.jsonl"
            path.write_text("".join(lines[:keep]), encoding="utf-8")
            name = f"replay of session 5ec7b779 at the TaskStop on {A1}, {label}"
            got = run_event({"session_id": "5ec7b779-1950-45a6-84dd-ef5b2c3e9082",
                             "transcript_path": str(path), "cwd": "/home/banon/projects/er-mods-rs",
                             "hook_event_name": "PreToolUse", "tool_name": "TaskStop",
                             "tool_input": {"task_id": A1}, "tool_use_id": REPLAY_STOP_ID}, name)
        out.append((name, DENY, got))
    out += replay_question_cases()
    return out


def replay_question_cases() -> list[tuple[str, str, str]]:
    """The two TaskStops of 2026-11-28, against the transcript up to the agent's call: the shell's
    call is on disk, the agent's is not, as when the agent's hook ran. The subagent transcripts are
    the session's own, linked beside the copy."""
    subagents = REPLAY.with_suffix("") / "subagents"
    if not subagents.is_dir():
        return []
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / REPLAY.name
        (Path(tmp) / REPLAY.stem).mkdir()
        (Path(tmp) / REPLAY.stem / "subagents").symlink_to(subagents)
        last = ""
        with REPLAY.open(encoding="utf-8", errors="replace") as src, path.open("w", encoding="utf-8") as dst:
            for i, line in enumerate(src):
                if i == REPLAY2_AGENT_LINE:
                    last = line
                    break
                if i == REPLAY2_SHELL_LINE and REPLAY2_SHELL_ID not in line:
                    return [("replay: transcript line 80820 is not the TaskStop on bguy2od6u", DENY,
                             "line moved")]
                dst.write(line)
        if REPLAY2_AGENT_ID not in last:
            return [("replay: transcript line 80821 is not the TaskStop on a21ecbf", DENY, "line moved")]
        out = []
        for task, uid, must in ((S3, REPLAY2_SHELL_ID, f"owner={A3}"), (A3, REPLAY2_AGENT_ID, "state=waiting")):
            name = f"replay of session 5ec7b779 at the 2026-11-28 TaskStop on {task}"
            event = {"session_id": "5ec7b779-1950-45a6-84dd-ef5b2c3e9082",
                     "transcript_path": str(path), "cwd": "/home/banon/projects/er-mods-rs",
                     "hook_event_name": "PreToolUse", "tool_name": "TaskStop",
                     "tool_input": {"task_id": task}, "tool_use_id": uid}
            got = run_event(event, name)
            ok = must in got and "question=1" in got and INCIDENT in got
            out.append((name, DENY, got if ok else f"lacks {must!r}, question=1 or the prompt: {got}"))
            if task == A3:
                # The largest transcript any case reads: the reader has to fit the budget here with
                # room to spare, whatever else the machine is doing.
                _out, cpu = run_reader(event)
                over = cpu > READER_CPU_BUDGET_S
                out.append((f"{name}: reader CPU {cpu:.2f} s within {READER_CPU_BUDGET_S} s", DENY,
                            f"lacks: over budget, {cpu:.2f} s" if over else got))
    return out


REPLAY4 = Path.home() / ".claude/projects/-home-banon-projects-er-mods-rs/9853a628-1518-44fe-961a-d50c974ffbc8.jsonl"
#: The main transcript through the harness's "waiting on its own background work" notification for
#: A4 (1-based lines 26083 enqueue, 26103 delivered), and A4's own transcript: its SubagentHandback
#: tool_use is 1-based line 578, its successful result line 581.
REPLAY4_MAIN_LINES = 26110
REPLAY4_HANDBACK_LINE = 578


def replay_orphan_cases() -> list[tuple[str, str, str]]:
    """The 2026-12-02 TaskStop on S4 against that session's own transcripts: with A4's transcript
    whole (handed back: allowed), and cut just before its SubagentHandback line (not yet: refused)."""
    agent = REPLAY4.with_suffix("") / "subagents" / f"agent-{A4}.jsonl"
    if not REPLAY4.is_file() or not agent.is_file():
        return []
    with REPLAY4.open(encoding="utf-8", errors="replace") as fh:
        main_lines = [line for _, line in zip(range(REPLAY4_MAIN_LINES), fh)]
    agent_lines = agent.read_text(encoding="utf-8", errors="replace").splitlines(keepends=True)
    if f"<task-id>{A4}</task-id>" not in "".join(main_lines[26000:]) \
            or '"SubagentHandback"' not in agent_lines[REPLAY4_HANDBACK_LINE - 1]:
        return [("replay: the 2026-12-02 transcripts' lines moved", ALLOW, "line moved")]
    # A4's transcript as it stood at the main cut: at 20:00 that day the kill of S4 woke A4 again,
    # and those later lines (an assistant reply after the hand-back) did not exist at the TaskStop.
    cutoff = max(json.loads(line).get("timestamp") or "" for line in main_lines if '"timestamp"' in line)
    at_cut = next((i for i, line in enumerate(agent_lines)
                   if (json.loads(line).get("timestamp") or "") > cutoff), len(agent_lines))
    out = []
    for label, keep, want in (("after its hand-back", at_cut, ALLOW),
                              ("cut before its hand-back", REPLAY4_HANDBACK_LINE - 1, DENY)):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / REPLAY4.name
            path.write_text("".join(main_lines), encoding="utf-8")
            sub = Path(tmp) / REPLAY4.stem / "subagents" / agent.name
            sub.parent.mkdir(parents=True)
            sub.write_text("".join(agent_lines[:keep]), encoding="utf-8")
            name = f"replay of session 9853a628: TaskStop on {S4}, {A4} {label}"
            got = run_event({"session_id": REPLAY4.stem, "transcript_path": str(path),
                             "cwd": "/home/banon/projects/er-mods-rs", "hook_event_name": "PreToolUse",
                             "tool_name": "TaskStop", "tool_input": {"task_id": S4},
                             "tool_use_id": "toolu_replay_orphan_stop"}, name)
            if want == DENY and f"owner={A4}" not in got:
                got = f"lacks owner={A4}: {got}"
            out.append((name, want, got))
    return out


def timeout_case() -> str:
    """The signal's output when its reader overruns the budget: a `python3` that only sleeps is put
    first on `PATH`, so the real `timeout 4.5` in the signal cuts it off."""
    with tempfile.TemporaryDirectory() as tmp:
        fake = Path(tmp) / "python3"
        fake.write_text("#!/bin/sh\nexec sleep 30\n", encoding="utf-8")
        fake.chmod(0o755)
        event = {"session_id": "s", "transcript_path": str(Path(tmp) / "session.jsonl"),
                 "hook_event_name": "PreToolUse", "tool_name": "TaskStop",
                 "tool_input": {"task_id": A1}, "tool_use_id": STOP_ID}
        env = {**os.environ, "PATH": f"{tmp}:{os.environ.get('PATH', '')}"}
        proc = subprocess.run(["bash", str(SIGNAL)], input=json.dumps(event), cwd=REPO_ROOT, text=True,
                              capture_output=True, timeout=25, env=env)
        return proc.stdout.strip()


def main() -> int:
    failures = 0
    total = 0
    total += 1
    out = timeout_case()
    if out != UNJUDGED_LINE:
        failures += 1
        print(f"FAIL a reader cut off by the budget says so: want {UNJUDGED_LINE!r}, got {out!r}",
              file=sys.stderr)
    else:
        print(f"ok   [unjudged] a reader cut off by the budget says so: {out}")
    for name, events, task, want, must, extra, *subs in CASES:
        total += 1
        out = run_signal(events, task, extra, subs[0] if subs else None, name)
        got = verdict(out)
        problems = [] if got == want else [f"want {want}, got {got}"]
        problems += [f"output lacks {s!r}" for s in must if s not in out]
        if problems:
            failures += 1
            print(f"FAIL {name}: {'; '.join(problems)} ({out[:200]!r})", file=sys.stderr)
        else:
            print(f"ok   [{want}] {name}")
    replays = replay_cases()
    if not replays:
        print(f"skip: replay cases ({REPLAY} not on this machine)")
    orphan_replays = replay_orphan_cases()
    if not orphan_replays:
        print(f"skip: 2026-12-02 replay cases ({REPLAY4} not on this machine)")
    replays += orphan_replays
    for name, want, out in replays:
        total += 1
        got = verdict(out) if out != "line moved" and not out.startswith("lacks ") else out[:40]
        if got != want:
            failures += 1
            print(f"FAIL {name}: want {want}, got {got} ({out[:200]!r})", file=sys.stderr)
        else:
            print(f"ok   [{want}] {name}: {out[:160]}")
    for name in TIMED_OUT:
        print(f"note: the signal ran out of its 4.5 s budget on '{name}' (printed {UNJUDGED_LINE!r}); "
              "its verdict above is the reader's, run without the budget")
    if failures:
        print(f"test-task-stop-waiting-agent-signal: {failures} failure(s) of {total}", file=sys.stderr)
        return 1
    print(f"test-task-stop-waiting-agent-signal: OK ({total} cases)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
