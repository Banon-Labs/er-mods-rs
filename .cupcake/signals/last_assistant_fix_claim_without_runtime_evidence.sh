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
# The program is `stop_signal` in scripts/cupcake_fix_claim.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_fix_claim stop_signal 2>/dev/null || true
