#!/usr/bin/env bash
# Cupcake signal: last_assistant_ask_without_receiver
#
# Emits `ASKNORECEIVER:<sentence>` when the closing prose of the last assistant turn asks the user
# for an action or an event the agent means to observe, and nothing is armed that would wake the
# agent when it happens. Empty otherwise (fail-open).
#
# User directive 2026-10-02: asking for something means already being armed to receive it.
#
# Receivers, read from the transcript the Stop hook names (cupcake_turn_scan.hook_transcript):
#   * a Monitor whose result said "Monitor started", not finished or stopped since;
#   * a `run_in_background` Bash that waits for something and exits (an `until`/`while` loop,
#     `inotifywait`, `grep -m`, `tail -f | grep -m`), still running. A job that merely runs (a
#     watcher, a build, a server) is not one: its exit is not the awaited event.
# Whether a task still runs comes from `cupcake_turn_scan.running_background_tasks`, which reads a
# finished notification in every carrier the harness uses.
#
# An ask for a change on GitHub (user correction 2026-11-28: mark ready, approve, merge, re-run, ...
# about a PR, CI, a workflow or a repository; EXTERNAL_ACTION_RE, EXTERNAL_OBJECT_RE) is answered
# only by a live wait that polls GitHub (POLL_CMD_RE) and names one of the PR numbers the ask or the
# sentence before it names. The tag is then `ASKNORECEIVER:EXTERNAL:<sentence>`. A `for n in <PR
# numbers>` loop names its list in each call that reads `$n`, and a PR the text names as already
# merged or closed is not one the ask names.
#
# A hand-over split (scripts/kitty-user-command.py) whose command runs `gh pr ready|merge|close|
# reopen` is such an ask whatever the prose says, while it is open (not consumed or closed) and its
# status file holds no `exit=` line (cupcake_ready_ask_link.github_change_splits). A Monitor on that
# status file is no receiver for it: the user can make the change outside the split.
#
# Exempt: an ask answered by the user's typed reply (a judgement, preference, decision, approval,
# credential, something to paste, what they see with no oracle, what they know or can perceive),
# and "I need its <output>" on a line naming a running task, with no "you" (TASK_OUTPUT_NEED_RE).
#
# Only the closing prose run is scanned; quoted, backticked and fenced spans are stripped.
set -uo pipefail
# The program is scripts/cupcake_ask_without_receiver.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_ask_without_receiver 2>/dev/null || true
