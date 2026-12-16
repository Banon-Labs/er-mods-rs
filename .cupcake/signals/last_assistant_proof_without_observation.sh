#!/usr/bin/env bash
# Cupcake signal: last_assistant_proof_without_observation
#
# Scans the most recently completed assistant turn and emits one facts line when that turn closed by
# calling something proven while citing nothing that watched it happen in the game.
#
#   PROOFFACTS|claim=<clause>|observed=<0|1>
#
# Emitted only when the word was used as a claim; a clean turn emits empty (fail-open).
#
# User directive 2026-09-09: "proven" means observed in the real game, not a boot log line (an
# address resolving does not show one frame of the feature ran).
#
#   observed in the real game -- someone watched the animation, no popup appeared, the session state
#                                moved. This is the only thing "proven" may name.
#   measured in-process       -- an oracle read a value, a hook fired, a counter moved. That is
#                                "measured", and it names the oracle.
#   the harness ran           -- it compiled, it launched, an address resolved, a detour installed,
#                                a gate went green, a test passed. Say exactly that. A DLL that
#                                loads has shown that it loads and nothing else.
#
# So the signal is a conjunction of two facts, and the policy joins them:
#   claim    -- the closing prose used the word "proven" as a claim, outside a quotation.
#   observed -- the same turn cited a real-game observation: a `br-YYYYMMDD-HHMMSS-xxxx` run id, an
#               `er-me3-runs` artifact path, a named `oracle_` field, a screenshot or image
#               artifact, a pixel diff, or prose putting an observation verb next to the game or
#               the screen.
#
# Biased toward not firing:
#   * one word only, "proven" (the measurement is beside PROOF_RE);
#   * only the closing prose run, with fenced, backticked and double-quoted spans stripped;
#   * skipped: a slug or path token (`docs/proven.md`, but not `runtime-proven`), a table cell, an
#     attributive use ("a proven exception"), and a negated, modal or reported occurrence ("not
#     proven", "can be proven", "what is proven and what isn't");
#   * skipped: the uppercase verdict word `scripts/er-frida-evidence.py --check` prints, when the
#     sentence marks it as output (a reporting verb before it, the verdict's fields after it, or
#     the tool named in the sentence), e.g. "`--check --crate` now says PROVEN";
#   * the evidence half searches the whole turn's prose unstripped, since a run id usually sits in
#     a fenced block.
#
# The turn scan comes from `scripts/cupcake_turn_scan.py`. Fail-open (empty output) on any error.
set -uo pipefail
# The program is scripts/cupcake_proof_without_observation.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_proof_without_observation 2>/dev/null || true
