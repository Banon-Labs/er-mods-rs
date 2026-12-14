#!/usr/bin/env bash
# Cupcake signal: last_assistant_authorize_all_pending
#
# Emits `AUTHALLPENDING:<branch>: authorize <tip>[\t...]` when the closing prose of the last
# assistant turn hands the user `authorize <sha>` lines but leaves out a branch the session
# committed that is still unpushed (its local tip exists, is not on origin/main and differs from
# origin/<branch>), and does not name that branch either. Empty otherwise, and empty when git
# cannot be run or the transcript cannot be read (fail-open).
#
# The incident: a session committed 11 branches across two repositories, pushed none, and its
# closer handed over one `authorize` line, for the newest branch; the user had to ask "only one
# authorize push?". The classification lives in `scripts/cupcake_authorize_all_pending.py`
# (`--selftest`); transcript discovery and turn bucketing come from `scripts/cupcake_turn_scan.py`.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_authorize_all_pending stop_signal 2>/dev/null || true
