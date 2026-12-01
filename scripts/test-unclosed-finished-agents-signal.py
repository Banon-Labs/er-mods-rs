#!/usr/bin/env python3
"""Behavioral tests for the cupcake signal `last_assistant_unclosed_finished_agents`.

The signal emits `UNCLOSEDAGENTS:<agent id> ("<description>"); ...` when the turn ends while a
subagent or Workflow run the main session launched has finished and no TaskStop has named it since;
empty otherwise.
User directive 2026-11-11, one quoted line at a time:
  "If I ever see a subagent that is finished but hasn't been closed, I always have VERY HIGH"
  "concerns that you consumed its results."

Each case writes a crafted transcript, hands its path to the signal on stdin the way cupcake does, and
asserts the verdict and, for a halt, which agent ids the output names and which it must not. The
launch, notification, resume and stop texts are the harness's own, copied from session 5ec7b779.
"""
from __future__ import annotations

import json
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
SIGNAL = REPO_ROOT / ".cupcake" / "signals" / "last_assistant_unclosed_finished_agents.sh"

REPORT = "The release model is in the attacks stage, and its selftests are the agent's own five."
A1 = "a4d14f2d4d71a5ba0"
A2 = "ac34f26adeea54127"


def user(text: str) -> dict:
    return {"type": "user", "message": {"content": text}}


def say(text: str) -> dict:
    return {"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}}


def use(uid: str, name: str, inp: dict) -> dict:
    return {
        "type": "assistant",
        "message": {"content": [{"type": "tool_use", "id": uid, "name": name, "input": inp}]},
    }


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


# The note the harness adds when a SendMessage queued to a running agent reached it after its last
# step (session 9853a628, agent adbff4ec069f94cc0, 2026-11-30T03:38:03Z, verbatim).
RESUMING_NOTE = (" The user can send it another message and resume it, so the same task-id may notify "
                 "more than once. One or more messages sent to this agent arrived after this run's last "
                 "step, too late for the result below. The agent is being resumed with them and will "
                 "notify again. Wait for that notification before resending.")


def note(agent: str, desc: str, tail: str = "finished", status: str = "completed", uses: int = 111,
         resuming: bool = False) -> str:
    """`uses` sets the `<usage>` block, which the harness keeps cumulative across resumes, so a later
    stop of the same agent carries larger numbers than an earlier one. `resuming` adds the note that
    says the agent is being resumed with messages that came too late."""
    return (f"<task-notification>\n<task-id>{agent}</task-id>\n<output-file>/tmp/x/{agent}.output"
            f"</output-file>\n<status>{status}</status>\n<summary>Agent \"{desc}\" {tail}</summary>\n"
            "<note>A task-notification fires each time this agent stops with no live background "
            f"children of its own.{RESUMING_NOTE if resuming else ''}</note>\n"
            "<result>Done; the changed files are listed below.</result>\n"
            f"<usage><subagent_tokens>{uses * 2860}</subagent_tokens><tool_uses>{uses}</tool_uses>"
            f"<duration_ms>{uses * 28641}</duration_ms></usage>\n"
            "</task-notification>")


def finished(agent: str, desc: str, uses: int = 111) -> dict:
    return user(note(agent, desc, uses=uses))


def waiting(agent: str, desc: str) -> dict:
    return user(note(agent, desc, "is waiting on its own background work"))


def queued(agent: str, desc: str, uses: int = 111) -> dict:
    return {"type": "attachment",
            "attachment": {"type": "queued_command", "prompt": note(agent, desc, uses=uses)}}


def enqueued(agent: str, desc: str, uses: int = 111, operation: str = "enqueue",
             resuming: bool = False) -> dict:
    return {"type": "queue-operation", "operation": operation,
            "content": note(agent, desc, uses=uses, resuming=resuming)}


def resuming_copies(agent: str, desc: str, uses: int = 41) -> list[dict]:
    """The four copies session 9853a628 wrote of adbff4ec069f94cc0's finished-but-resuming
    notification: enqueue (event 6751), remove (6781), the queued_command attachment (6783) and a
    request copy (6794)."""
    body = note(agent, desc, uses=uses, resuming=True)
    return [
        {"type": "queue-operation", "operation": "enqueue", "content": body},
        {"type": "queue-operation", "operation": "remove", "content": body},
        {"type": "attachment", "attachment": {"type": "queued_command", "prompt": body}},
        {"type": "api-request-blob", "message": {"role": "user", "content": body}},
    ]


def blob(agent: str, desc: str) -> dict:
    return {"type": "api-request-blob", "message": {"role": "user", "content": note(agent, desc)}}


def stop(uid: str, agent: str, outcome: str = "completed") -> list[dict]:
    text = {
        "completed": f"<tool_use_error>Task {agent} is not running (status: completed)</tool_use_error>",
        "missing": f"<tool_use_error>No task found with ID: {agent}.</tool_use_error>",
        "ok": f'{{"message":"Successfully stopped task: {agent} (agent)"}}',
    }[outcome]
    return [use(uid, "TaskStop", {"task_id": agent}), result(uid, text, outcome != "ok")]


def resume(uid: str, agent: str, ok: bool = True) -> list[dict]:
    text = (f'{{"success":true,"message":"Resuming agent {agent[:7]}","resumedAgentId":"{agent}",'
            f'"pin":{{"id":"{agent}","name":"{agent}","ref":"f20d54"}}}}' if ok
            else f"<tool_use_error>No agent found with ID: {agent}</tool_use_error>")
    return [use(uid, "SendMessage", {"to": agent, "message": "One more pass."}), result(uid, text, not ok)]


W1 = "w7o94dimq"
W1_RUN = "wf_015a442b-193"
W1_DESC = ("Find and fix the Golden Land set blowup, shrink worker memory, and harden resumable runs, "
           "then adversarially verify each change")


def workflow_launch(uid: str, task: str = W1, run: str = W1_RUN, desc: str = W1_DESC) -> list[dict]:
    """The Workflow tool's launch and its result, as session 5ec7b779 recorded them on 2026-11-18."""
    scripts = "/home/u/.claude/projects/p/s/workflows/scripts/long-run-%s.js" % run
    return [
        use(uid, "Workflow", {"script": "export const meta = {name: 'long-run'};"}),
        result(uid, f"Workflow launched in background. Task ID: {task}\nSummary: {desc}\n"
                    f"Transcript dir: /home/u/.claude/projects/p/s/subagents/workflows/{run}\n"
                    f"Script file: {scripts}\nRun ID: {run}\n"
                    f'To resume after editing the script: Workflow({{scriptPath: "{scripts}", '
                    f'resumeFromRunId: "{run}"}})\n\n'
                    "You will be notified when it completes. Use /workflows to watch live progress."),
    ]


def workflow_note(task: str = W1, desc: str = W1_DESC, status: str = "completed") -> str:
    return (f"<task-notification>\n<task-id>{task}</task-id>\n<tool-use-id>w1</tool-use-id>\n"
            f"<output-file>/tmp/x/{task}.output</output-file>\n<status>{status}</status>\n"
            f"<summary>Dynamic workflow \"{desc}\" {status}</summary>\n"
            "<result>[null,null,{\"key\":\"resume\"}]</result>\n</task-notification>")


def queued_message(uid: str, agent: str) -> list[dict]:
    text = (f'{{"success":true,"message":"Message queued for delivery to {agent} at its next tool '
            'round. If it finishes first, it is resumed with the message and notifies again, so wait '
            'for that notification before resending."}')
    return [use(uid, "SendMessage", {"to": agent, "message": "Also this."}), result(uid, text)]


def run_signal(events: list[dict]) -> str:
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "session.jsonl"
        path.write_text("".join(json.dumps(e) + "\n" for e in events), encoding="utf-8")
        proc = subprocess.run(
            ["bash", str(SIGNAL)],
            input=json.dumps({"transcript_path": str(path), "hook_event_name": "Stop"}),
            cwd=REPO_ROOT, text=True, capture_output=True, timeout=25,
        )
        return proc.stdout.strip()


HALT = "halt"
ALLOW = "allow"

D1 = "Model release frame unknown to defender"
D2 = "Fix wall-of-text count of reply line"

# (name, events, verdict, ids the output must name, ids it must not name)
CASES = [
    ("nothing launched", [user("go"), say(REPORT)], ALLOW, (), ()),
    ("finished then closed (TaskStop refused: not running)",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), *stop("s1", A1), say(REPORT)], ALLOW, (), ()),
    ("finished then closed (TaskStop refused: no task found)",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), *stop("s1", A1, "missing"), say(REPORT)],
     ALLOW, (), ()),
    ("finished, not closed",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), say(REPORT)], HALT, (A1, D1), ()),
    ("waiting on its own background work is not finished",
     [user("go"), *launch("l1", A1, D1), waiting(A1, D1), say(REPORT)], ALLOW, (), ()),
    ("finished, resumed by SendMessage, still running",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), *resume("r1", A1), say(REPORT)], ALLOW, (), ()),
    ("finished, resumed, finished again, closed only before the resume",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), *stop("s1", A1), *resume("r1", A1),
      finished(A1, D1, uses=140), say(REPORT)], HALT, (A1,), ()),
    ("finished, resumed, finished again, closed after the second finish",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), *resume("r1", A1), finished(A1, D1, uses=140),
      *stop("s1", A1), say(REPORT)], ALLOW, (), ()),
    # Session 9853a628, agent adbff4ec069f94cc0: its finished notification was enqueued, the main
    # session resumed it, and only then were the remove and the queued_command attachment of that
    # same notification written. They end the run before the resume, not the resumed one.
    ("finished copy enqueued before a resume, delivered after it: the resumed run is still running",
     [user("go"), *launch("l1", A1, D1), enqueued(A1, D1), *resume("r1", A1),
      enqueued(A1, D1, operation="remove"), queued(A1, D1), say(REPORT)], ALLOW, (), ()),
    ("same, and then the resumed run really finishes",
     [user("go"), *launch("l1", A1, D1), enqueued(A1, D1), *resume("r1", A1),
      enqueued(A1, D1, operation="remove"), queued(A1, D1), enqueued(A1, D1, uses=140),
      queued(A1, D1, uses=140), say(REPORT)], HALT, (A1, D1), ()),
    ("same, the real finish delivered only as a user event",
     [user("go"), *launch("l1", A1, D1), enqueued(A1, D1), *resume("r1", A1), queued(A1, D1),
      finished(A1, D1, uses=140), say(REPORT)], HALT, (A1,), ()),
    # Session 9853a628, agent adbff4ec069f94cc0: a SendMessage queued while it ran, then a finished
    # notification whose note says "The agent is being resumed with them and will notify again".
    # Its own transcript shows it working on the queued messages after that.
    ("finished with the being-resumed note after a queued message: still running",
     [user("go"), *launch("l1", A1, D1), *queued_message("q1", A1), *resuming_copies(A1, D1),
      say(REPORT)], ALLOW, (), ()),
    ("being-resumed note delivered only as a user event: still running",
     [user("go"), *launch("l1", A1, D1), *queued_message("q1", A1), user(note(A1, D1, resuming=True)),
      say(REPORT)], ALLOW, (), ()),
    ("being-resumed note, then the resumed run's own finish (larger usage): halts",
     [user("go"), *launch("l1", A1, D1), *queued_message("q1", A1), *resuming_copies(A1, D1),
      enqueued(A1, D1, uses=58), queued(A1, D1, uses=58), say(REPORT)], HALT, (A1, D1), ()),
    ("being-resumed note, the real finish, then a TaskStop: closed",
     [user("go"), *launch("l1", A1, D1), *queued_message("q1", A1), *resuming_copies(A1, D1),
      finished(A1, D1, uses=58), *stop("s1", A1), say(REPORT)], ALLOW, (), ()),
    ("a copy of the finished notification delivered after the TaskStop does not reopen it",
     [user("go"), *launch("l1", A1, D1), enqueued(A1, D1), *stop("s1", A1), queued(A1, D1), say(REPORT)],
     ALLOW, (), ()),
    ("workflow: a copy of its completed notification delivered after the TaskStop does not reopen it",
     [user("go"), *workflow_launch("w1"),
      {"type": "queue-operation", "operation": "enqueue", "content": workflow_note()},
      *stop("s1", W1, "missing"),
      {"type": "attachment", "attachment": {"type": "queued_command", "prompt": workflow_note()}},
      say(REPORT)], ALLOW, (), ()),
    ("two agents, one closed and one not: names only the open one",
     [user("go"), *launch("l1", A1, D1), *launch("l2", A2, D2), finished(A1, D1), finished(A2, D2),
      *stop("s2", A2, "missing"), say(REPORT)], HALT, (A1, D1), (A2, D2)),
    ("still running, no notification yet",
     [user("go"), *launch("l1", A1, D1), say("The agent is modelling the release frame.")], ALLOW, (), ()),
    ("finished in an earlier turn and never closed",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), say(REPORT), user("and the docs?"),
      say("The docs say the same.")], HALT, (A1,), ()),
    ("finished notification delivered mid-turn as a queued_command attachment",
     [user("go"), *launch("l1", A1, D1), queued(A1, D1), say(REPORT)], HALT, (A1,), ()),
    ("waiting, then finished on its own",
     [user("go"), *launch("l1", A1, D1), waiting(A1, D1), finished(A1, D1), say(REPORT)], HALT, (A1,), ()),
    ("finished, then waiting again after a resume is not finished",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), *resume("r1", A1), waiting(A1, D1),
      say(REPORT)], ALLOW, (), ()),
    ("a refused SendMessage does not resume it",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), *resume("r1", A1, ok=False), say(REPORT)],
     HALT, (A1,), ()),
    ("a message queued to a running agent reopens nothing; its finish still counts",
     [user("go"), *launch("l1", A1, D1), *queued_message("q1", A1), finished(A1, D1), say(REPORT)],
     HALT, (A1,), ()),
    ("stopped while running, then the killed notification",
     [user("go"), *launch("l1", A1, D1), *stop("s1", A1, "ok"),
      user(note(A1, D1, "was stopped by Claude", "killed")), say(REPORT)], ALLOW, (), ()),
    ("an agent a subagent launched: notification with no launch here",
     [user("go"), enqueued("a8d369a23e434bf65", "Survey charged skill AtkParams"),
      {"type": "queue-operation", "operation": "remove",
       "content": note("a8d369a23e434bf65", "Survey charged skill AtkParams")}, say(REPORT)], ALLOW, (), ()),
    ("a request copy of the finished notification after the TaskStop",
     [user("go"), *launch("l1", A1, D1), finished(A1, D1), *stop("s1", A1), blob(A1, D1), say(REPORT)],
     ALLOW, (), ()),
    ("a sidechain launch and finish are not the main session's",
     [user("go"), *[dict(e, isSidechain=True) for e in launch("l1", A1, D1)],
      dict(finished(A1, D1), isSidechain=True), say(REPORT)], ALLOW, (), ()),
    ("launch refused by a hook",
     [user("go"), use("l1", "Agent", {"description": D1, "prompt": "x", "run_in_background": True}),
      result("l1", "PreToolUse:Agent hook error: refused", True), say(REPORT)], ALLOW, (), ()),
    ("a launch with no agentId (older fixture shape) is not tracked",
     [user("go"), use("l1", "Agent", {"description": D1, "prompt": "x"}),
      result("l1", "Async agent launched successfully. You will be notified when it completes."),
      user("<task-notification><tool-use-id>l1</tool-use-id><status>completed</status>the agent "
           "finished</task-notification>"), say(REPORT)], ALLOW, (), ()),
    ("notification quoted in the agent's own prose is not a notification",
     [user("go"), *launch("l1", A1, D1), say("A finished one reads: " + note(A1, D1))], ALLOW, (), ()),
    # Workflow runs. Session 5ec7b779 read w7o94dimq's completed notification and never closed it;
    # the user, 2026-11-29: "Who was responsible for closing it?"
    ("workflow completed, not closed: names the task id and the run id",
     [user("go"), *workflow_launch("w1"), user(workflow_note()), say(REPORT)], HALT, (W1, W1_RUN), ()),
    ("workflow completed, notification delivered as a queue-operation",
     [user("go"), *workflow_launch("w1"),
      {"type": "queue-operation", "operation": "enqueue", "content": workflow_note()}, say(REPORT)],
     HALT, (W1,), ()),
    ("workflow failed, not closed",
     [user("go"), *workflow_launch("w1"), user(workflow_note(status="failed")), say(REPORT)],
     HALT, (W1,), ()),
    ("workflow completed, then closed (TaskStop refused: no task found)",
     [user("go"), *workflow_launch("w1"), user(workflow_note()), *stop("s1", W1, "missing"), say(REPORT)],
     ALLOW, (), ()),
    ("workflow completed, then closed (TaskStop refused: not running)",
     [user("go"), *workflow_launch("w1"), user(workflow_note()), *stop("s1", W1), say(REPORT)],
     ALLOW, (), ()),
    ("workflow still running, no notification yet",
     [user("go"), *workflow_launch("w1"), say("The workflow is running its three investigators.")],
     ALLOW, (), ()),
    ("workflow stopped while running, then the killed notification",
     [user("go"), *workflow_launch("w1"), *stop("s1", W1, "ok"), user(workflow_note(status="killed")),
      say(REPORT)], ALLOW, (), ()),
    ("workflow launch refused by a hook is not tracked",
     [user("go"), use("w1", "Workflow", {"script": "x"}),
      result("w1", "PreToolUse:Workflow hook error: refused", True), user(workflow_note()), say(REPORT)],
     ALLOW, (), ()),
    ("a workflow notification with no launch here changes nothing",
     [user("go"), user(workflow_note()), say(REPORT)], ALLOW, (), ()),
    ("one workflow closed, one agent open: names only the agent",
     [user("go"), *workflow_launch("w1"), *launch("l1", A1, D1), user(workflow_note()), finished(A1, D1),
      *stop("s1", W1, "missing"), say(REPORT)], HALT, (A1,), (W1,)),
    ("one agent closed, one workflow open: names only the workflow",
     [user("go"), *workflow_launch("w1"), *launch("l1", A1, D1), user(workflow_note()), finished(A1, D1),
      *stop("s1", A1), say(REPORT)], HALT, (W1,), (A1,)),
    ("a sidechain workflow launch is not the main session's",
     [user("go"), *[dict(e, isSidechain=True) for e in workflow_launch("w1")], user(workflow_note()),
      say(REPORT)], ALLOW, (), ()),
]


def main() -> int:
    failures = 0
    for name, events, want, must, must_not in CASES:
        out = run_signal(events)
        got = HALT if out.startswith("UNCLOSEDAGENTS:") else ALLOW if out == "" else f"odd:{out!r}"
        problems = []
        if got != want:
            problems.append(f"want {want}, got {got}")
        problems += [f"output lacks {s!r}" for s in must if s not in out]
        problems += [f"output names {s!r}" for s in must_not if s in out]
        if problems:
            failures += 1
            print(f"FAIL {name}: {'; '.join(problems)} ({out[:200]!r})", file=sys.stderr)
        else:
            print(f"ok   [{want}] {name}")
    if failures:
        print(f"test-unclosed-finished-agents-signal: {failures} failure(s)", file=sys.stderr)
        return 1
    print(f"test-unclosed-finished-agents-signal: OK ({len(CASES)} cases)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
