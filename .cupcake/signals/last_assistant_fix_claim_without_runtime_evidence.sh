#!/usr/bin/env bash
# Cupcake signal: last_assistant_fix_claim_without_runtime_evidence
#
# Scans the most recently completed assistant turn and emits one facts line when that turn changed
# code that ships inside the game, called the change a fix, and never opened anything a run wrote:
#
#   FIXFACTS|claim=..|changed=..|evidence=..|hedged=..|blocked=..|hostobject=..
#
# A clean turn emits nothing (fail-open, like every neighbouring signal).
#
# User directive 2026-09-11: no "fix" without runtime evidence.
#
#   evidence   -- the turn opened something a game run produced, at or after the edit (the
#                 allowlist is `_RUNTIME_ARTIFACT` in `scripts/cupcake_fix_claim.py`). Not a build,
#                 not a launch, and not arming a watch (`Monitor`, `run_in_background`, `tail -f`).
#                 Evidence counts from the first edit onward, the anchor moving forward only at a
#                 rebuild, since an earlier read describes the previous artifact.
#   hedged     -- the closing run says somewhere the change is unverified or needs a run.
#   blocked    -- a dependency the agent cannot dissolve (sudo, a credential, the user's eyes or
#                 decision).
#   hostobject -- the sentence fixes a gate, check, test or lint and names nothing in the game.
#   changed=0  -- no crate that can reach a DLL was edited.
#
# Fenced, backticked and double-quoted spans are stripped, so a scare-quoted "fix" is no claim. The
# turn scan comes from `scripts/cupcake_turn_scan.py`, the classification from
# `scripts/cupcake_fix_claim.py`. Fail-open (empty output) on any error. Measured 2026-09-13 over
# 2,820 real closing turns: 299 call something a fix, three halt; false positives are pinned in
# `scripts/test-fix-claim-classifier.py`.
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

repo_root = os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", ".")
sys.path.insert(0, os.path.join(repo_root, "scripts"))
try:
    import cupcake_turn_scan as scan
    import cupcake_fix_claim as fc
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
turn = scan.last_text_turn(scan.split_turns(scan.load_events(path)))
if turn is None:
    sys.exit(0)

# A turn that kept going past its last prose did not end on that prose, so the sentence was a
# working note between two tool calls rather than a claim delivered to anyone.
if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
    sys.exit(0)

runs = turn.text_runs
if not runs:
    sys.exit(0)
closing = runs[-1]

claim = fc.fix_claim(closing)
if not claim:
    sys.exit(0)

changed, evidence = fc.runtime_evidence(turn.blocks, fc.runtime_crates(repo_root))
# The prose citing a run artifact counts as evidence on its own. Searched unscrubbed over the whole
# turn, the way the proof-without-observation guard searches its own evidence half: a run id most
# often arrives inside a fenced block, and a generous evidence search fails toward silence.
cited = evidence or fc.cites_run_artifact(turn.text)

print(
    "FIXFACTS|claim={}|changed={}|evidence={}|hedged={}|blocked={}|hostobject={}".format(
        claim,
        int(changed),
        int(cited),
        int(fc.hedged(closing)),
        int(fc.externally_blocked(closing)),
        int(fc.host_object(claim)),
    )
)
PY
