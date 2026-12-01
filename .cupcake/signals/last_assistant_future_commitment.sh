#!/usr/bin/env bash
# Cupcake signal: last_assistant_future_commitment
#
# Scans the most recently completed assistant turn and emits one facts line when that turn ended on
# work that had not happened:
#
#   FUTUREFACTS|commit=..|actionclass=..|timemarker=..|acted=..|blocked=..|planasked=..|deferred=..
#            |conditional=..|delegation=..|reported=..|instructed=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# Two shapes, one transcript walk:
#   commit     -- a first-person future promise closing the turn ("Next run I'll build this in and
#                 re-attach Frida ..."), which the promise signal exempts as a handoff to "next
#                 run" or as carried by an unrelated running job. Convicted by whether the turn made
#                 a tool call of the class the promise names.
#   delegation -- a just-dispatched agent's contents described as delivered; the caller knows
#                 nothing of its results until the completion notification.
#
# Exemptions:
#   acted       -- the turn already did work of the promised class (an Edit keeps no promise to
#                  rebuild); every branch is generous.
#   blocked     -- a dependency outside the agent's reach (the user's observation or decision, a
#                  credential, a login, a purchase, an instruction to stop); not "blocked on the user".
#   planasked   -- the user asked what the plan is; a bare question mark does not count.
#   deferred    -- the work waits on something this turn started.
#   conditional -- a decision the user has not made (that is ER-EFFECTS-NO-ZERO-INFORMATION-STOP's)
#                  or a contingency not yet due.
#   reported    -- the delegate's completion notification is in the transcript.
#   instructed  -- the sentence describes what was asked of the delegate.
#
# Fenced, backticked and double-quoted spans are stripped; only the last two sentences of the
# closing prose are read. Turn scan from `scripts/cupcake_turn_scan.py`, classification from
# `scripts/cupcake_future_commitment.py`.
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
    import cupcake_future_commitment as fc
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

promise = fc.promised_action(closing)
commit, action_class, time_marker, conditional = promise if promise else ("", "", False, False)

acted = bool(commit) and fc.action_taken(action_class, tool_blocks)
blocked = bool(fc.EXTERNAL_BLOCKER_RE.search(fc.strip_quoted(closing)))
try:
    live_background = bool(scan.live_background_work(events))
except Exception:
    live_background = False
# The promise sentence, not the whole message: see `deferred_to_started_work`.
deferred = bool(commit) and fc.deferred_to_started_work(commit, tool_blocks, live_background)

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
planasked = fc.plan_requested(prompt)

delegation = ""
reported = True
instructed = False
if fc.unreported_dispatch(tool_blocks, events):
    delegation = fc.delegation_claim(closing)
    reported = False
    # Only when no claim survived: a message that describes its instruction and then asserts the
    # output still convicts on the assertion. See `delegation_instruction_framed`.
    instructed = not delegation and fc.delegation_instruction_framed(closing)

if not commit and not delegation:
    sys.exit(0)

print(
    "FUTUREFACTS|commit={}|actionclass={}|timemarker={}|acted={}|blocked={}|planasked={}"
    "|deferred={}|conditional={}|delegation={}|reported={}|instructed={}".format(
        commit,
        action_class,
        int(time_marker),
        int(acted),
        int(blocked),
        int(planasked),
        int(deferred),
        int(conditional),
        delegation,
        int(reported),
        int(instructed),
    )
)
PY
