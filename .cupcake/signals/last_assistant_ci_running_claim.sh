#!/usr/bin/env bash
# Cupcake signal: last_assistant_ci_running_claim
#
# Emits `UNWATCHEDCI:<claim sentence> => <what to start>` when the closing message of the turn being
# stopped says GitHub CI is still running, pending, queued or unfinished, and no background task of
# this session that is still running follows that pull request's checks. Empty otherwise
# (fail-open).
#
# The instance, 2026-11-25: after a push, the main session closed with "CI on GitHub is still
# running; `compiles` and `cargo-test` hadn't finished at last check." The state came from the
# UserPromptSubmit `CI STATE (measured, not remembered)` line, read once; nothing in the session was
# watching the checks and no kitty split tailed a watcher. The user: "\" CI on GitHub is still
# running\" I don't believe you because your rego policy that told you to open a kitty tab/split to
# tail the output didn't run". Remote CI is not a local task, so the background-task guards had
# nothing to fire on.
#
# The claim is `cupcake_ci_running_claim.ci_running_claims` over the closing prose run (quotes
# folded away, so quoting the injection or the user is not a claim; a report that CI finished has
# no running predicate). A watcher is a task from `cupcake_turn_scan.running_background_tasks` --
# a Bash or Monitor task with no finished notification, expiry or TaskStop since its launch --
# whose command `cupcake_ci_running_claim.follows`: `gh pr checks [<pr>] --watch`, `gh run watch`,
# or an until/while loop polling `gh pr checks` / `gh run view`, for the PR the claim names (a
# watcher naming no PR, or a claim naming none, matches any). The PR number in the suggestion is
# the one the claim names, else the latest `CI STATE` injection's.
#
# A watcher of that PR that already ran to its end does not back the claim: `gh pr checks --watch`
# and `gh run watch` exit when the checks settle, so CI they saw end is not running unless a later
# push restarted it. The halt names such watchers (`cupcake_pr_ci_watch.finished_ci_watchers`) so the
# fix it points at is reading their output rather than starting another watcher.
#
# Tailing that watcher in a kitty split is `no_untailed_long_run`'s job: its LONG_RUNS list holds
# `gh pr checks --watch` and `gh run watch`.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_ci_running_claim.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_ci_running_claim stop_signal 2>/dev/null || true
