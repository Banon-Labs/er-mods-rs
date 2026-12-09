#!/usr/bin/env bash
# Cupcake signal: last_assistant_described_next_step
#
# Consumed by:
#   * no_described_next_step (Stop): halts turn-end when the closing message names a concrete next
#     action the agent could have begun in that turn, and the turn begins none of it.
#
# A next step named impersonally ("the next approach follows from the disassembly ...") commits
# nobody, so the first-person promise signal cannot see it (user directive 2026-09-08).
#
# The violation is five facts together:
#   1. a forward-looking prescription of a concrete next action carrying a work word ("the next step
#      is reading X", "the right approach would be to walk the address space");
#   2. no substantive tool call after that sentence;
#   3. no handoff to the user (a question, an either/or fork, "want me to", "once you have X");
#   4. no genuine blocker (sudo, a live game run, approval, a guard refusal, an absent tool);
#   5. no live background work carrying it.
# Emitted as one facts line, the rule living in the policy:
#   NEXTSTEPFACTS|nextstep=<clause>|acted=0|1|blocked=0|1|handoff=0|1|carried=0|1
# Empty output when the turn named no next step at all.
#
# Biased toward quiet, by measurement: replayed over 2,142 real turns
# (`scripts/cupcake_replay.py described-next-step`) it fires on 9 (0.4%). The narrowings:
#   * a word ahead of the phrase demotes it (`PRECEDING_DEMOTERS`: "on the next run:");
#   * a copula is required after the phrase, a bare colon refused;
#   * "what is left is" and "is the right move" are not prescriptions;
#   * a step contingent on something landing or merging is exempt.
# The reversed-copula families (`is_the_next`, `remaining_work`, `still_undone`, `not_yet_done`)
# carry their own notes in scripts/cupcake_described_next_step.py. Fenced, backticked and
# double-quoted spans and markdown table rows are
# stripped first. The shared classification comes from `scripts/cupcake_turn_scan.py`. Fail-open
# (empty output) on any error.
set -uo pipefail
# The program is scripts/cupcake_described_next_step.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_described_next_step 2>/dev/null || true
