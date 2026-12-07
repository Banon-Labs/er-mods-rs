#!/usr/bin/env bash
# Cupcake signal: last_assistant_filed_not_started
#
# Emits one facts line when the most recently completed assistant turn filed work (`bd create`) and
# ended without starting it -- no Agent, Workflow, Edit or Write after the last `bd create` -- and
# its closing message names no blocker:
#
#   FILEDFACTS|kind=filed|filed=<count>|closing=<first sentence>
#
# or, when the closing message parks a written fix behind a running job ("I'll apply it when the
# kit run (b3fgttzcf) ends", added 2026-11-20):
#
#   FILEDFACTS|kind=deferred|closing=<the clause that defers it>
#
# A clean turn emits nothing (fail-open, like every neighbouring signal). Written from 2026-11-10:
# a mechanic the model lacked was filed as a beads issue and the turn closed on "It waits
# for the homing and requirement-line changes", which blocked nothing. The classification and its
# history live in `scripts/cupcake_filed_not_started.py` (`--selftest`); transcript discovery and
# turn bucketing come from `scripts/cupcake_turn_scan.py`, as for the other Stop signals.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_filed_not_started stop_signal 2>/dev/null || true
