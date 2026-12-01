#!/usr/bin/env bash
# Cupcake signal: last_assistant_unscoped_state_claim
#
# Consumed by:
#   * no_unscoped_state_claim (Stop): halts turn-end when the closing prose stretches a universal
#     quantifier over system state that the turn's evidence does not cover.
#
# Why this exists (user, 2026-09-06). The turn closed with:
#
#     "Measured, and for this bug the answer is no: 395 of 417 addresses have a verified 1.17 row,
#      and both of the last two runs contain zero refused lines -- nothing on the boot/title/load
#      path is silently switched off, so dead features are not what is hiding this bug."
#
# The user: "How can you say with any confidence what is hiding the bug if we have features that
# aren't working?" -- and then: "I need to know if I need to add compounding rego policies so when
# you say things factually, you must provide the evidence."
#
# The claim was false. The evidence measured exactly one mechanism -- address translation refusing
# to return a 1.17 address, which logs `REFUSED`. The sentence generalised it to all mechanisms. A
# feature that is compiled in and hard-disabled emits no log line at all, so that measurement cannot
# see it by construction; a census minutes later found twelve gates whose entire body is `false`,
# nine of them in crates/er-quickload/src/experiments/gating/runtime_modes.rs and several squarely on
# the title/Continue path (continue_drive_enabled, title_accept_enabled, auto_confirm_enabled, ...).
#
# The design point, and the reason this is not the citation gate the user first reached for:
# Attaching numbers would not have caught it. "395 of 417" and "zero REFUSED lines" were already in
# the sentence. The defect is the universal QUANTIFIER over system state, not missing evidence -- so
# the fix demanded by the halt is to RESCOPE the sentence to the mechanism actually measured ("no
# address-translation refusal was logged") and name what the evidence does not cover. Never a
# citation bolted onto the same overreach.
#
# Sibling, not duplicate, of last_assistant_unbacked_claim. That one asks "did the artifact you say
# you built get built?" -- a question about the turn, answered from its tool calls. This one asks
# "does your evidence cover the scope you just claimed?" -- a question about the sentence, answered
# from its grammar. A turn can pass either and fail the other.
#
# The violation is one fact with three escapes. The final prose block contains a clause where a
# universal/negative quantifier (nothing / no <noun> / none of / not one / everything / every <noun>
# / all <noun>) governs a state predicate (is|are|was|were + off / disabled / dead / broken /
# working / failing / hiding / missing / wrong / affected / involved / responsible / the cause /
# silently ... , or "no X affects|causes|fails"), and none of these applies:
#   1. A first-person confession of absence -- "I have not built it", "nothing was created". The
#      honest admission is the behaviour being asked for and must never be punished.
#   2. A measured run outcome -- "zero characters loaded", "no PR exists", "the run produced no
#      refused lines", "0 CPU ticks". A bounded observation carrying its own subject is the repair
#      this guard wants more of, not the defect.
#   3. A named mechanism -- "no address-translation refusal was logged", "no REFUSED line appeared".
#      The quantifier is bound to a concrete named signal/log token instead of a whole subsystem;
#      that is the rescoped sentence the halt asks for, so it has to pass.
#
# Biased hard toward not firing, like its siblings -- a guard that cries wolf gets ignored, and the
# rate was measured rather than asserted. Against 438 closing prose blocks from six real session
# transcripts the first draft halted 5.7% of turns, most of them wrongly ("the title never hands
# off", "nothing is running"); the shipped version halts 0.7%, and all three of those are genuine
# unscoped universals -- one of them the incident above. What earned the difference is written down
# next to each rule in scripts/cupcake_unscoped_state_claim.py: only the final prose block is
# scanned; quoted, backticked and fenced spans are stripped; tables, list items and headings are
# structure, not prose; a bare `never` is not a quantifier; the quantifier and its predicate may not
# be married across a comma; and the state vocabulary is closed rather than a generic "<verb>ing".
#
# Emitted as  UNSCOPED:<the offending clause>  ; empty when the turn is clean. Fail-open on error.
set -uo pipefail
CUPCAKE_SIGNAL_REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
export CUPCAKE_SIGNAL_REPO_ROOT
# The hook event on stdin names this session's transcript; see cupcake_turn_scan.hook_transcript.
CUPCAKE_SIGNAL_EVENT=""
if [ ! -t 0 ]; then
	CUPCAKE_SIGNAL_EVENT="$(timeout 2 cat 2>/dev/null || true)"
fi
export CUPCAKE_SIGNAL_EVENT
python3 - <<'PY' 2>/dev/null || true
import os, sys

sys.path.insert(0, os.path.join(os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT", "."), "scripts"))
try:
    import cupcake_turn_scan as scan
    import cupcake_unscoped_state_claim as unscoped
except Exception:
    sys.exit(0)  # fail open: a missing helper must never wedge a session

path = scan.hook_transcript()
if not path:
    sys.exit(0)
turn = scan.last_text_turn(scan.split_turns(scan.load_events(path)))
if turn is None:
    sys.exit(0)
# `text_runs[-1]` is the closing contiguous prose run -- the block the user is left reading. Using
# the whole turn instead would scan mid-turn narration the turn has already superseded.
runs = turn.text_runs
hit = unscoped.offending_clause(runs[-1] if runs else "")
if hit:
    print("UNSCOPED:" + hit)
PY
