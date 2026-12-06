#!/usr/bin/env bash
# Cupcake signal: task_stop_waiting_agent
#
# Consumed by `.cupcake/policies/claude/no_stop_waiting_agent.rego`. For a TaskStop in the main
# session whose task id is a subagent still running or waiting on its own background work, or a
# shell a subagent started, prints one line
#
#   STOPTARGET|kind=<agent|shell>|id=<id>|state=<running|waiting|shell>|owner=<agent or main>
#     |override=<0|1>|question=<0|1>|description=<description>|prompt=<user's last message>
#
# and nothing for anything else (a finished agent, the main session's own shells and monitors, a
# shell whose agent already handed back its final report through SubagentHandback).
# `override=1` means the user's own last typed message tells the agent to stop it; a question about
# it, or a mention of it, does not. The judgement and the incidents behind it (2026-11-11: a TaskStop
# on agent abce87a3bda959d98 killed its running selftest; 2026-11-28: a question about a subagent and
# its shell was answered with a TaskStop on both) live in `scripts/cupcake_task_stop_waiting_agent.py`.
#
# Fails open: any other tool, a subagent's call, an unreadable transcript or a crash prints nothing,
# and the policy allows on an empty signal. A reader cut off by the time budget prints
# `UNJUDGED|reason=timeout|budget=<s>`, which the policy also allows, so the timeout is visible
# rather than reading as "nothing to judge".
set -uo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || exit 0
reader="$repo_root/scripts/cupcake_task_stop_waiting_agent.py"
[ -f "$reader" ] || exit 0

# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
[ -t 0 ] && exit 0
event="$(cat)"

# Only a TaskStop is judged; skip the python start for everything else.
case "$event" in
*'"tool_name":"TaskStop"'* | *'"tool_name": "TaskStop"'*) ;;
*) exit 0 ;;
esac

# Same budget as `push_authorization.sh`: cupcake drops a discovered signal after 5 s. On the
# 202 MB transcript of session 5ec7b779 and its 367 subagent transcripts the reader spent about
# 3.9 s of CPU on an agent, parsing the whole transcript, and ran past this cap even on a quiet
# machine; it now parses only the lines naming the task, about 0.6 s of CPU for an agent and 0.75 s
# for a shell (measured 2026-11-29, `agent_events` in the reader). A pre-push run that was also
# building DLLs and running the game still cut an older reader off at 4.5 s (2026-11-30).
#
# Cut off, the reader prints nothing, which the policy reads as nothing to judge. So a timeout says
# so: `UNJUDGED|reason=timeout|budget=4.5`, a line the policy does not deny on (it still fails open)
# but a test, and anyone reading the signal, can tell from an allow.
out="$(printf '%s' "$event" | timeout 4.5 python3 "$reader" 2>/dev/null)"
rc=$?
if [ "$rc" -eq 124 ]; then
    printf 'UNJUDGED|reason=timeout|budget=4.5\n'
elif [ -n "$out" ]; then
    printf '%s\n' "$out"
fi
exit 0
