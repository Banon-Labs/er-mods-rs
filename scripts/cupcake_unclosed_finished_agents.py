#!/usr/bin/env python3
"""The `last_assistant_unclosed_finished_agents` signal, run by scripts/cupcake_stop_signal.py.

    .cupcake/signals/last_assistant_unclosed_finished_agents.sh

That file's header says why the signal exists and what it prints. `stop_signal` asks
`cupcake_turn_scan.finished_open_agents` for the agents and workflow runs that finished and were
never closed, and prints `UNCLOSEDAGENTS:<id> ("<description>"); ...`, or nothing. Tested through
the signal by scripts/test-unclosed-finished-agents-signal.py.
"""
from __future__ import annotations

import sys

# Every id is named, since TaskStop needs each one; descriptions go in while the line stays short.
BUDGET = 1400


def stop_signal(hook) -> None:
    open_agents = hook.scan.finished_open_agents(hook.events)
    if not open_agents:
        return
    parts, used = [], 0
    for agent in open_agents:
        desc = " ".join((agent.description or "").split())
        if len(desc) > 60:
            desc = desc[:57] + "..."
        entry = '%s ("%s")' % (agent.agent_id, desc) if desc else agent.agent_id
        if used + len(entry) > BUDGET:
            entry = agent.agent_id
        parts.append(entry)
        used += len(entry) + 2
    sys.stdout.write("UNCLOSEDAGENTS:" + "; ".join(parts))
