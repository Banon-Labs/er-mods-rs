#!/usr/bin/env bash
# Cupcake signal: last_assistant_untailed_long_run
#
# Emits `UNTAILEDRUN:<command> => <tail command>; ...` when the turn being stopped started a long
# run in the background and opened no kitty split (or tab) tailing it. Empty otherwise (fail-open).
#
# User request 2026-10-19: "When we regenerate the board, is there a skill we can make and an agent
# instruction or rego guard to remind you to open a kitty tab tailing the real output from the run?"
# The instance: `python3 scripts/gen-r3-weapon-boards.py --jobs 3`, a run of half an hour or more,
# was backgrounded with no tab, although AGENTS.md ("A long background build is tailed in a kitty
# tab") and the tail-build-task skill both already said to open one.
#
# A long run is a Bash call of this turn whose result is a background acknowledgement
# (`cupcake_turn_scan.RUNNING_TASK_LAUNCH_RE`: run_in_background, a foreground call the harness
# moved to the background, or one the user backgrounded) and whose command matches LONG_RUNS in
# scripts/cupcake_untailed_long_run.py,
# the one list of what counts. It is tailed when a later Bash call in the same turn runs
# scripts/kitty-tail-task.py or scripts/kitty-tail-push.py -- and, for a tool in REAL_OUTPUT whose
# progress goes somewhere other than its own output (the board generator's shard logs), only when
# that call follows those files. A tail call that failed still counts
# when the closing message mentions the split, the tab or kitty, so a refusal the agent reports is
# not punished twice. A run that already finished inside the turn needs no tail. The tail helpers
# open a split in the agent's tab by default since 2026-11-07, and a tab with --tab.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_untailed_long_run.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_untailed_long_run stop_signal 2>/dev/null || true
