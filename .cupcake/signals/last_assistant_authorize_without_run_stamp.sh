#!/usr/bin/env bash
# Cupcake signal: last_assistant_authorize_without_run_stamp
#
# Emits `AUTHNORUNSTAMP:<sha>\t<checkout>\t<evidence note>` when the closing prose of the last
# assistant turn asks the user for `authorize <sha>` (the push escape hatch read by
# scripts/cupcake_push_authorization.py) and `bash scripts/check-runtime-evidence.sh <full sha>`
# exits 1 for that sha: the commits change code under crates/ and no DLL log carries
# `build git=<sha>`. Empty otherwise, and empty on anything it cannot measure (fail-open).
#
# User, 2026-10-16, after an agent asked for `authorize <sha>` on a branch and the push was then
# refused by the pre-push hook and by `ER-EFFECTS-REQUIRE-RUNTIME-EVIDENCE` for want of a run
# stamp: "I knew it needed a run stamp to push. I was hoping you would figure it out (again) prior
# to asking me to authorize a push". Building the DLL at the tip and launching it needed nothing
# from the user, so the authorization was asked for one step too early, and not for the first
# time.
#
# What it reads:
#   * the closing prose run of the last turn (`Turn.text_runs[-1]`), through the Stop event's
#     `transcript_path`. Backticks are not stripped: the ask is normally written as
#     `authorize 1a2b3c4d`, in code spans.
#   * every `authorize <7..40 hex digits>` in it. A message with no `authorize` token returns
#     before git or the evidence script is touched, so an ordinary turn pays only the transcript
#     read every Stop signal pays.
#
# Where a sha is resolved: the event's `cwd` first, then every checkout `git worktree list` names
# from that directory and from this repository. The agent often works in `.worktrees/<name>`
# while the session sits elsewhere, and the evidence script has to run in the checkout that knows
# the commit, as the pre-push hook would. A sha no checkout knows is allowed.
#
# The verdict is the exit status of that checkout's own scripts/check-runtime-evidence.sh (this
# repository's copy when the checkout has none), run there with the full sha, exactly as
# scripts/hooks/pre-push runs it: 1 halts; 0 (evidence present, carried forward, or no crate
# changed) and anything else (2, a crash, a timeout) allow.
#
# Timing. With a log naming the tip the script answers in about 0.15 s. Without one it tries to
# carry forward every older run, and that took 37 to 47 s for 23 candidates on 2026-10-16 until
# scripts/er-change-scope.py learned to stop at the first code path; it now takes about 4 s. That
# is still past the 5 s cupcake gives a discovered signal, so this signal is registered in
# .cupcake/rulebook.yml with its own timeout, and the evidence run is capped below that.
#
# Test seam: `CUPCAKE_AUTHORIZE_EVIDENCE_CHECK` replaces the evidence command with a command line
# that gets the full sha appended and runs in the resolved checkout. Only the regression tests set
# it; the Stop hook's environment is Claude Code's, which the agent cannot write.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_authorize_without_run_stamp.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_authorize_without_run_stamp stop_signal 2>/dev/null || true
