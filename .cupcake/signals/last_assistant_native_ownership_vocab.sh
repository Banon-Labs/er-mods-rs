#!/usr/bin/env bash
# Cupcake signal: last_assistant_native_ownership_vocab
#
# Scans the most recently completed assistant turn of the current session transcript and returns a
# tagged list of risky implementation-vocabulary hits, or empty if the turn is clean. Consumed by
# native_ownership_vocab_reminder.rego, which injects an ADVISORY/non-blocking reminder on the next
# prompt. The reminder is intentionally not a halt: the user asked for caution text sent back to the
# LLM, not a stop/address/pause requirement.
#
# This detects vocabulary that has repeatedly correlated with address-level steering instead of native
# job/queue ownership in this repo: pulse/pump/poke/manual per-frame writes/repeated direct field
# adjustment/broad ad-hoc state windows/address-level steering. It scans assistant prose and tool_use
# inputs from the previous turn so Edit/Write/Bash-introduced comments or code paths are caught too.
# Fail-open (empty output) on errors so a transcript hiccup cannot wedge the session.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_native_ownership_vocab.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_native_ownership_vocab stop_signal 2>/dev/null || true
