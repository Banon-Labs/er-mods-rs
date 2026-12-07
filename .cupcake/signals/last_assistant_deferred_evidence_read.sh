#!/usr/bin/env bash
# Cupcake signal: last_assistant_deferred_evidence_read
#
# Consumed by:
#   * no_deferred_evidence_read (Stop): halts turn-end when the closing message names a concrete
#     piece of evidence that already exists as holding the answer, and the turn never opened it.
#
# A closing message that says existing evidence holds the answer and defers reading it ("... which
# its own log answers, so I am reading that next."). The `unread` arm of
# last_assistant_diagnosis_without_fix covers the plainest shapes; this signal covers the ones its
# narrower model declines (`er-quickload-autoload-debug.log will say which`, `What remains is to
# read the newest er-invasion-warp log`, `reading that log now`), and the policy yields to that arm.
#
# The violation is six facts together:
#   1. the closing text run contains a deferral phrase and, in the same sentence, names an artifact:
#      a path, a filename, an address, a symbol, a run id, or an artifact noun under a determiner;
#   2. no tool call in the turn touched it, keyed on strong tokens (a path, filename, address,
#      hyphenated repo name), since almost every command mentions some log;
#   3. the evidence exists; a log a run has yet to write is a plan;
#   4. the read does not need the user -- no question, no observation only they can make;
#   5. no genuine blocker was stated;
#   6. no live background work is carrying it.
#
# Emitted as one facts line, so the observation lives here and the verdict lives in the policy:
#   DEFERFACTS|deferral=<clause>|consulted=0|1|future=0|1|userneed=0|1|blocked=0|1|carried=0|1
# Empty output when the closing message deferred to no existing evidence.
#
# Fenced, backticked and double-quoted spans are blanked to spaces for phrase matching, keeping
# offsets so the artifact scan reads the raw sentence (artifact names are usually backticked). The
# shared classification comes from `scripts/cupcake_turn_scan.py`. Fail-open on any error.
set -uo pipefail
# The program is scripts/cupcake_deferred_evidence_read.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_deferred_evidence_read 2>/dev/null || true
