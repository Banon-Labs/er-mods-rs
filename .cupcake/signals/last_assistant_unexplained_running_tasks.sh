#!/usr/bin/env bash
# Cupcake signal: last_assistant_unexplained_running_tasks
#
# Emits `UNEXPLAINEDTASKS:<id> (<kind>: <command>); ...` when the turn is ending while background
# tasks the agent started are still running and the closing message does not account for each one
# by its task id. Empty otherwise (fail-open).
#
# User directive 2026-10-07, in their words: "any time you have a monitor that runs after you don't
# need it, the first thing you should do is stop it". The instance: a stage-log copier loop and an
# until-loop waiter were left running in the background long after the push they served had
# finished, and were only stopped when the user complained.
#
# What counts as still running is `cupcake_turn_scan.running_background_tasks`, read from the
# transcript (the Stop hook's `transcript_path` and nothing else, via hook_transcript): a Bash or
# Monitor call whose result acknowledged a background task id ("running in background with ID:",
# "moved to the background (ID:", "backgrounded by user with ID:", "Monitor started (task ...") and
# that has had no finished `<task-notification>`, no Monitor expiry/timeout event, no finished
# `task_status` attachment and no TaskStop/KillShell naming it since.
#
# What counts as accounted for: the closing prose run of the turn names the task id, and the
# sentence (or line) that names it carries at least four other words -- the reason it is still
# needed. A bare id list ("bx1 bx2") is not a reason. Ids are matched as whole tokens anywhere in
# the closing run, backticks included, since that is how an id is normally written.
#
# A blank reply that answers a Stop hook's halt -- the lone U+00A0 ~/AGENTS.md asks for when nothing
# new can be done (stored as whitespace; see cupcake_turn_scan.stop_loop_blank_reply) -- is judged by
# the latest closing message of the same stop loop that said something, and any task launched after
# that message still halts.
#
# A closing message that is one question and nothing else (`cupcake_one_question.question_only`)
# accounts for every task: it ends the turn on the user, and one_question_per_message refuses any
# statement beside the question. So does a closer that is only reply phrase lines
# (`cupcake_turn_scan.reply_phrase_only`, such as `authorize commit` alone).
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_unexplained_running_tasks.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_unexplained_running_tasks stop_signal 2>/dev/null || true
