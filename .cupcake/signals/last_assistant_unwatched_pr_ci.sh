#!/usr/bin/env bash
# Cupcake signal: last_assistant_unwatched_pr_ci
#
# Emits `UNWATCHEDPRCI:PR #<n> (<url>, head <branch>): nothing has watched its checks since ... =>
# run with run_in_background: true `gh pr checks <n> --watch --repo <owner>/<repo>`, then
# `python3 scripts/kitty-tail-task.py --split --title 'CI: PR #<n>' --file <its output file>`; ...`
# when the turn is ending while a pull request this session opened with `gh pr create` (and has not
# seen merged or closed) has no watcher of its checks since the later of its creation and the latest
# push that landed on its head branch. Empty otherwise (fail-open).
#
# The instance: `gh pr create --draft ... --head <branch>` printed the new PR's URL, the
# only background task about it polled `isDraft`, CI failed on the merge with main, and the user
# had to say "its failing CI".
#
# The judgement is `scripts/cupcake_pr_ci_watch.py` (`--selftest`), which reuses
# `cupcake_ci_running_claim.watched_pr` for what a watcher is and reads the Stop hook's own
# transcript through `cupcake_turn_scan`.
set -uo pipefail
# The runner reads the hook event, finds the transcript and fails open; see its docstring.
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_pr_ci_watch stop_signal 2>/dev/null || true
