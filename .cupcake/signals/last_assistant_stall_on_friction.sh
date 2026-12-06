#!/usr/bin/env bash
# Cupcake signal: last_assistant_stall_on_friction
#
# Scans the most recently completed assistant turn of the current session transcript, plus the user
# prompt that opened it, and emits one facts line describing what the turn did when it met friction.
# Consumed by the no_stall_on_friction policy (Stop), which owns the rule; this script owns only the
# observation. Keeping the conjunction in rego is deliberate: it makes the rule unit-testable against
# the verbatim corpus instead of hiding it in shell regexes.
#
#   STALLFACTS|friction=<phrase>|admission=<phrase>|handback=<phrase>|blame=<phrase>|blamectx=<text>|acted=<0|1>|blocked=<0|1>|question=<0|1>|owned=<0|1>|mustact=<0|1>
#
# Emitted only when friction or blame was detected; a clean turn emits empty (fail-open).
#
# What each fact means
#   friction   -- the opening user prompt of this turn carried frustration / conflict / correction
#                 ("shut up", "that's a shit thing", "I could have told you", sarcasm like "*you*").
#   admission  -- the assistant turn admitted / retracted / apologised, or conceded-and-closed
#                 ("Retracting:", "were all invented", "I've read none of", "That's the whole delta").
#                 The concession-closure class is here because the observed stall #3 conceded and
#                 stopped without contrition words, and that is the same defect.
#   handback   -- the turn ended by making the user decide ("your call", "let me know how you'd like
#                 to proceed", "say the word", "want me to X?", "two ways forward").
#   blame      -- the turn attributed a consequence to a tool / guard / sentinel / subagent /
#                 environment ("the sentinel tore down the run", "cupcake blocked it"). Read from
#                 the closing message only (prose after the turn's last tool call).
#   blamectx   -- for each blame phrase (up to four), the previous sentence plus its own sentence up
#                 to the phrase, joined by ` ~~ `. The policy looks there for a first-person cause.
#   acted      -- the turn made a substantive tool call (Edit/Write/Bash/Agent/Workflow/...). Any such
#                 call counts, deliberately unlike idle_hold's stricter "status peeks are not work":
#                 here the defect is a turn that changed nothing, and reading the log the user pointed
#                 at is already the corrective direction. Over-blocking is the bigger risk.
#   blocked    -- the turn stated a real dependency on a user action and committed to acting on its
#                 result ("invade now and I'll read the log"). A genuine wait, not a stall.
#   question   -- the friction-carrying prompt asked a question ("?" or an interrogative opener). A
#                 turn that merely answers what was asked must usually not be caught by this guard.
#   owned      -- the turn named its own triggering action ("my edit", "because I", "I tripped it").
#                 Blame is only a defect when the agent's own hand in the outcome goes unmentioned.
#   mustact    -- the prompt is question-shaped, but it names a violated instruction or an agent pause
#                 in front of a known fix. Answering alone is the defect.
#
# Why a whole-turn SCAN: mirrors last_assistant_authority_agreement / last_assistant_idle_hold -- a
# slip in an early message of a multi-message turn must not be masked by a later clean block. "Last
# completed turn" = the last non-empty run of assistant text bounded by real user prompts; tool-result
# carrier "user" events do not split a turn.
#
# Fenced code blocks, backtick spans and double-quoted spans are stripped from the assistant text
# before prose matching, so quoting these phrases (this file, the policy's own remedy text, a
# meta-discussion) does not false-trip; a real unquoted stall still matches. The user's prompt is
# matched raw -- how they quote things is their business. Fail-open (empty output) on any error so a
# transcript hiccup cannot wedge the session.
set -uo pipefail
# The program is scripts/cupcake_stall_on_friction.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_stall_on_friction 2>/dev/null || true
