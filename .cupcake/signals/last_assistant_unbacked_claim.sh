#!/usr/bin/env bash
# Cupcake signal: last_assistant_unbacked_claim
#
# Consumed by:
#   * no_unbacked_claim (Stop): halts turn-end when the closing prose claims an artifact was
#     built/changed and nothing in the turn wrote a file.
#
# The past-tense sibling of last_assistant_unexecuted_promise: "I built it", "I added the check"
# when nothing was built (a `bd remember` is not a gate).
#
# The violation is these facts together:
#   1. the final prose block contains a first-person completion claim -- "I built/added/created/
#      wrote/wired/landed/shipped/implemented/patched/updated/removed <x>";
#   2. the claim's object is a REPO ARTIFACT: a path-like token (scripts/..., crates/..., *.py,
#      *.rego, *.rs, *.toml, *.sh) or one of gate/check/hook/policy/test/script/guard/selftest;
#   3. Nothing in the turn wrote a file -- no Edit/Write/NotebookEdit tool_use, and no Bash call
#      carrying a write construct (redirect, tee, sed -i, heredoc-to-python, cp/mv/install, patch,
#      git apply). A `bd remember` on its own is explicitly not a write: it is the substitution
#      this guard exists to catch.
#   4. the claim names no path otherwise accounted for: every path its sentence names (or, naming
#      none, every path the closing prose names) was written earlier in the session, or was shown
#      to exist this turn by a Read or an ls/stat/test -e.
#
# Biased toward not firing:
#   * only the final prose block, with quoted, backticked and fenced spans stripped;
#   * negations and disclaimers suppress the hit ("I have not built it", "nothing was created");
#   * a claim about the game or a run ("the DLL loaded") is not a repo-artifact claim;
#   * the pronoun must open its clause: "the gate I wrote" presupposes the artifact (nine of ten
#     hits over 2,370 real turns; `_opens_a_clause` in scripts/cupcake_unbacked_claim.py).
#
# Not caught: an imperative recommendation that reads as delivered ("Build a conformance gate.").
#
# Emitted as  UNBACKED:<the offending clause>  ; empty when the turn is clean. Fail-open on error,
# so `scripts/test-cupcake-stop-guards.py` drives the real hook to prove it fires.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_unbacked_claim.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_unbacked_claim stop_signal 2>/dev/null || true
