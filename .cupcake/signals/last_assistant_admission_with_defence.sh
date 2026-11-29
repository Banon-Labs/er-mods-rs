#!/usr/bin/env bash
# Cupcake signal: last_assistant_admission_with_defence
#
# Scans the most recently completed assistant turn and emits one facts line when that turn admitted
# not following an instruction and then, in the same closing message, diluted the admission:
#
#   ADMISSIONFACTS|admission=..|dilution=..|kind=..|table=..|solicited=..|blocked=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# An admitted omission ("I never drove an invasion myself all session") followed by dilution: a
# `because` clause excusing it, or a table and closing line arguing the user's premise was wrong.
# The stall signal's admissions are contrition about being wrong, not an omission.
#
# Exemptions:
#   solicited -- the user asked for the facts, so the correction is the deliverable; a bare
#                question mark does not count.
#   blocked   -- a dependency the agent cannot dissolve (a credential, sudo, a live game, a guard
#                refusal, a missing tool), not a consequence the agent invented.
#
# A turn that kept going past its last prose exits below, and the dilution must follow the
# admission in the same closing message. Fenced, backticked and double-quoted spans are stripped.
# Turn scan from `scripts/cupcake_turn_scan.py`, classification from
# `scripts/cupcake_admission_with_defence.py`.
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
    import cupcake_admission_with_defence as ad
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

# A turn that kept going past its last prose did not end on that prose, so its admission sat between
# two tool calls and is exactly the shape this rule must never touch.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)

runs = turn.text_runs
if not runs:
    sys.exit(0)
closing = runs[-1]

found = ad.admission(closing)
if not found:
    sys.exit(0)
admitted, index, offset = found

diluted = ad.dilutions(closing, index, offset)
if not diluted:
    sys.exit(0)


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

print(
    "ADMISSIONFACTS|admission={}|dilution={}|kind={}|table={}|solicited={}|blocked={}".format(
        admitted,
        diluted[0][0],
        ad.kinds(diluted),
        int(ad.table_after(closing, index)),
        int(ad.correction_solicited(prompt)),
        int(ad.externally_blocked(closing)),
    )
)
PY
