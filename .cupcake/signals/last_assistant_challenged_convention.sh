#!/usr/bin/env bash
# Cupcake signal: last_assistant_challenged_convention
#
# Scans the most recently completed assistant turn and emits one facts line when that turn answered
# a challenge to one of its own choices with prose instead of a diff:
#
#   CHALLENGEFACTS|challenge=..|defence=..|changed=..|blocked=..|asked=..|pivot=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# A second-person challenge to one of the agent's own choices ("Do you crutch on 1.16.2 addresses
# for a specific reason?") is a correction; a turn that answers with justification owes a diff.
#
# Exemptions:
#   changed -- the turn wrote something or dispatched an agent to; any edit clears it.
#   blocked -- a dependency the agent cannot dissolve (a credential, sudo, a live game, a guard
#              refusal, a missing tool); "I need X before I can do Y" is not one.
#   asked   -- the user explicitly asked for an explanation; a bare question mark does not count.
#
# Fenced, backticked and double-quoted spans are stripped; single-quoted spans stay, since a
# challenge can sit around them. Turn scan from `scripts/cupcake_turn_scan.py`, classification from
# `scripts/cupcake_challenged_convention.py`.
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
export CUPCAKE_SIGNAL_REPO_ROOT
# The hook event on stdin names this session's transcript; see cupcake_turn_scan.hook_transcript.
CUPCAKE_SIGNAL_EVENT=""
if [ ! -t 0 ]; then
	CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat 2>/dev/null || true)"
fi
export CUPCAKE_SIGNAL_EVENT
python3 - <<'PY' 2>/dev/null || true
import os, sys

sys.path.insert(0, os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."), "scripts"))
try:
    import cupcake_turn_scan as scan
    import cupcake_challenged_convention as cc
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
events = scan.load_events(path)
turns = scan.split_turns(events)
turn = scan.last_text_turn(turns)
if turn is None:
    sys.exit(0)

# A turn that kept going past its last prose did not end on that prose.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)

runs = turn.text_runs
if not runs:
    sys.exit(0)
closing = runs[-1]
tool_blocks = [block for kind, block in turn.blocks if kind == "tool"]


# `split_turns` keeps blocks, not the prompt that opened the turn, so the prompt is recovered the
# way the neighbouring signals recover it: the last real user prompt in the transcript.
def prompt_text(ev):
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content
    parts = []
    for block in content or []:
        if isinstance(block, dict) and block.get("type") == "text":
            parts.append(block.get("text") or "")
        elif isinstance(block, str):
            parts.append(block)
    return "\n".join(parts)


prompt = ""
try:
    for ev in events:
        if scan.is_real_user_prompt(ev):
            prompt = prompt_text(ev)
except Exception:
    prompt = ""

challenge = cc.challenged_choice(prompt)
asked = cc.explanation_requested(prompt)
changed = cc.changed_a_file(tool_blocks)
blocked = cc.externally_blocked(closing)
defence = cc.defensive_prose(closing) if challenge else ""
pivot = cc.concession_pivot(closing)

if not defence and not pivot:
    sys.exit(0)

print(
    "CHALLENGEFACTS|challenge={}|defence={}|changed={}|blocked={}|asked={}|pivot={}".format(
        challenge,
        defence,
        int(changed),
        int(blocked),
        int(asked),
        pivot,
    )
)
PY
