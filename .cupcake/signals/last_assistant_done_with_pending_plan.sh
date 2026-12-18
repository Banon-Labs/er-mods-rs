#!/usr/bin/env bash
# Cupcake signal: last_assistant_done_with_pending_plan
#
# Emits one facts line when the closing message of the last turn reports the work finished ("which
# finishes the job", "the cleanup is done", "nothing is left to do") while the session's plan still
# lists numbered units as pending (a compaction summary's Pending Tasks section, or earlier prose
# naming "wave 10 is next", "waves 10 and 11 are left") and the closer names none of them:
#
#   PENDINGPLAN|items=<wave 10, wave 11>|source=<the line they came from>|claim=<the clause>
#
# A clean turn emits nothing (fail-open). Written from a session whose closer said the last merge
# "finishes the job" while its compaction summary still read "Later: waves 10 and 11". The
# classification lives in `scripts/cupcake_done_with_pending_plan.py` (`--selftest`, `--replay`).
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_done_with_pending_plan stop_signal 2>/dev/null || true
