#!/usr/bin/env bash
# Cupcake signal: last_assistant_authorize_sha_tip
#
# Emits `AUTHSHANOTIP:<sha>[ <sha>...]\t<nearest branch>\t<its tip>` when the closing prose of the
# last assistant turn hands the user `authorize <sha>` and that sha is a prefix of the tip of no
# local branch (`git for-each-ref refs/heads`, read in the event's cwd and in this checkout; linked
# worktrees share the refs). Empty otherwise, and empty when git cannot be run (fail-open).
#
# The incident: a closer handed over `authorize e4c790bf1ac9ab5b5b0f47b0b0b3e3baa7e7c0c4` for a
# branch whose tip was e4c790bfda34632b5d83c8395f6e5c505f4a6a99: the full sha was written out from
# an 8-character prefix, and the push guard would have refused the pasted reply. The
# classification lives in `scripts/cupcake_authorize_sha_tip.py` (`--selftest`); transcript
# discovery and turn bucketing come from `scripts/cupcake_turn_scan.py`, as for the other Stop
# signals.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_authorize_sha_tip stop_signal 2>/dev/null || true
