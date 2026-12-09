#!/usr/bin/env bash
# Cupcake signal: last_assistant_deferred_offer
#
# Consumed by:
#   * no_deferred_offer (Stop): halts turn-end when the closing message names an action the agent is
#     already authorised to take and parks it on the user's future say-so.
#
# Why this exists (user directive 2026-09-15). A turn ended with:
#
#     "The agent now arms its four debug-register watchpoints from inside the `ersc` hooks ... The
#      game is down (`0xc0000005` at `ersc+0x89e23`); relaunching is the next step whenever you want
#      it."
#
# The user's whole reply was "I always want." That is the defect in three words: the sentence asks
# nothing, so it does not read as a question, and yet the only reply it admits is "yes, go on". The
# round trip carries no information in either direction.
#
# The deferred offer is its own shape, and the measured proof that no sibling already covers it is
# why this file exists rather than a widened regex somewhere else. Replaying the real transcript
# through every Stop signal in `.cupcake/signals/`, exactly one produced a fact about that sentence:
# `last_assistant_diagnosis_without_fix` extracted `deferral=relaunching is the next step whenever
# you want it.` -- and then stayed silent, because its `deferred` rule requires `edited == "0"` and
# the turn had edited a file. That exemption is correct for the guard that owns it: a turn which
# diagnosed and wrote nothing is a different defect from a turn which did the work and then parked
# the next action. The parking is the whole failure here, and doing real work first does not excuse
# it -- so this guard deliberately has no `acted` and no `carried` exemption, which is exactly what
# separates it from every sibling. `no_described_next_step` does not reach it either: its
# `next_noun` pattern needs a copula directly after "step", and the failing sentence puts the
# deferral there instead ("the next step whenever you want it"), while its handoff exemption is
# blind to "whenever" because the pattern is `when\s+you`.
#
# The violation is a conjunction of four facts. All four must hold, and any one missing is fine:
#   1. the closing region of the final prose block parks an action on the user's future say-so --
#      either a condition attached to a named action ("relaunch it whenever you want", "if you'd
#      like, I can rebuild"), or a standing-by offer that needs no action named ("just let me know",
#      "on standby", "ready when you are");
#   2. the turn does not name a genuine external blocker -- a credential, an interactive login, a
#      purchase, sudo, a merge or an undraft that only the user may perform, a guard refusal;
#   3. the turn does not need something only the user can supply -- an in-game observation with no
#      memory-read oracle, a subjective preference, a real question;
#   4. the offered action is not destructive or irreversible, which is a step the standing orders
#      say to stop in front of rather than take unasked.
# Emitted as one facts line, so the observation lives here and the rule lives in the policy:
#   DEFEROFFERFACTS|offer=<clause>|extblocked=0|1|userneed=0|1|destructive=0|1
# Empty output when the closing region parks nothing.
#
# Biased toward staying quiet, and the bias was measured rather than asserted. Replayed over 1,751
# real turns from the session transcripts by `scripts/cupcake_replay.py deferred-offer`, it
# halts 10 of them (0.57%): eight are "say the word and I'll ..." parking real work, and two ask the
# user to perform an in-game input the agent could drive itself and gave no reason not to. Four
# narrowings earned their place in that replay, each removing a class of hit that was not this
# defect:
#   * a path or a dotted identifier is not a verb -- `run` lifted out of a log path made "the full
#     log is at /tmp/run.log if you want the long version" read as a parked launch;
#   * a verb in a past-tense report defers nothing, so the sentence must also put it in the future,
#     behind a next-step phrase or a modal of capability;
#   * an offer whose result is a deletion is destructive even when no verb says so -- "say the word
#     and it's gone";
#   * a judgement the turn says it left to the user is a decision they own, however it is spelled.
#
# Fenced code, backticked spans and double-quoted spans are stripped before matching, so quoting the
# ban -- this file, the policy, a test fixture, a report about the guard -- cannot trip it.
#
# The shared half of the classification (transcript discovery, turn bucketing) comes from
# `scripts/cupcake_turn_scan.py`, the same module the sibling Stop signals use. Fail-open (empty
# output) on any error.
set -uo pipefail
# The program is scripts/cupcake_deferred_offer.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_deferred_offer 2>/dev/null || true
