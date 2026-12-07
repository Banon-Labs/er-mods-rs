#!/usr/bin/env bash
# Cupcake signal: last_assistant_untailed_agent
#
# Emits `UNTAILEDAGENT:<agent id> ("<description>"); ... => python3 scripts/kitty-tail-agent.py <id> ...`
# when the turn being stopped started a background subagent that is still working and opened no
# kitty tab following its transcript. Empty otherwise (fail-open).
#
# User, 2026-11-11: "I don't understand how you could have a round running without me being able to
# see the output". The main session had launched a background Agent ("Speed up attack sets, round
# 2") with no view the user could open.
#
# What counts is `scripts/cupcake_untailed_agent.py` (`untailed_agents`, documented there; `--replay`
# judges recent transcripts): an Agent call answered with a background launch naming its agentId, or
# a SendMessage that resumed one, with no later `scripts/kitty-tail-agent.py` call naming that id,
# while the agent has not finished. Transcript discovery is `cupcake_turn_scan.hook_transcript`.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_untailed_agent stop_signal 2>/dev/null || true
