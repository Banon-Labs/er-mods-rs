#!/usr/bin/env bash
# Cupcake signal: last_assistant_unclosed_finished_agents
#
# Emits `UNCLOSEDAGENTS:<agent or task id> ("<description>"); ...` when the turn is ending while a
# subagent or Workflow run the main session launched has finished and the main session has not closed
# it with TaskStop. Empty otherwise (fail-open).
#
# User directive 2026-11-11, verbatim, one quoted line at a time:
#   "If I ever see a subagent that is finished but hasn't been closed, I always have VERY HIGH"
#   "concerns that you consumed its results. I'm VERY WORRIED that you missed the changes UNTIL"
#   "you close it"
#
# What counts is `cupcake_turn_scan.finished_open_agents`, read from the transcript (the Stop hook's
# `transcript_path` and nothing else, via hook_transcript): an agent whose launch result in this
# transcript named its agentId, whose latest notification says `Agent "<description>" finished`, and
# that no TaskStop has named since. "Is waiting on its own background work" is not finished, and a
# SendMessage answered "Resuming agent" makes it running again until it notifies. Agents a subagent
# launched are not counted: their launches are not in this transcript.
#
# A Workflow run counts the same way (`cupcake_turn_scan.workflow_states`): launched by the Workflow
# tool ("Workflow launched in background. Task ID: <id>"), finished by a completed or failed
# notification for that task id, closed by a TaskStop naming it, refused or not. Its entry is the task
# id, and its description starts "workflow <run id>:", the id its status-bar pill shows. Session
# 5ec7b779 left w7o94dimq (wf_015a442b-193) open for days; the user, 2026-11-29: "Who was responsible
# for closing it?"
#
# Unlike the running-tasks guard, nothing in the closing message excuses an open agent. The close is
# the act the user watches for, so the only way past this signal is the TaskStop.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_unclosed_finished_agents.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_unclosed_finished_agents stop_signal 2>/dev/null || true
