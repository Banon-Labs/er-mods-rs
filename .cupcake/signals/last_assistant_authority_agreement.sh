#!/usr/bin/env bash
# Cupcake signal: last_assistant_authority_agreement
#
# Scans the most recently completed assistant turn of the current session transcript and returns a
# tagged banned-phrase marker, or empty if the turn is clean. Consumed by two policies:
#   * no_authority_agreement (Stop): halts turn-end so the agent must correct.
#   * no_authority_agreement_reminder (UserPromptSubmit): injects a mandatory correction directive.
#
# Two banned classes (2026-07-17 directives):
#   Category A -- Authority-coded agreement ("You're right", "That's right", "Correct,", "Exactly,",
#     "Absolutely,", "Precisely,"). Banned outright. Emitted as  AUTH:<phrase>.
#   Category B -- Feedback-acknowledgement / receipt-announcement prose ("Point taken", "Got it",
#     "Understood", "Noted", "Fair point", "Makes sense", ...). Banned outright. Emitted as
#     ACK:<phrase>.
#
#     This used to carry an exception: the prose was allowed when the same turn recorded a beads
#     memory, on the theory that announcing you internalized feedback is fine if you actually did.
#     User directive 2026-09-20 removed it. The exception made a memory the price of replying to a
#     correction, so corrections turned into memories rather than into behaviour, and the store grew
#     by a memory per slip. Applying the correction silently was always the better answer, and the
#     repo's own rule already said so: `bd remember` is for findings "worth keeping (validated,
#     durable, non-obvious) -- not eagerly for every intermediate hypothesis or run".
# Category A always wins over Category B (checked first).
# A clean turn emits empty. Consumers also treat any non-empty UNTAGGED value as a Category-A hit
# (backward compat with crafted/bare signal values).
#
# Why a whole-turn scan, not just the last message (2026-07-17 fix): the old signal kept only the last
# assistant text block, so (a) a slip in an earlier message of a multi-message turn was overwritten by a
# later clean block and escaped, and (b) when the user interrupts a turn, the Stop event never fires at
# all -- the halt could not catch it. Scanning the whole last-completed turn fixes (a); routing the same
# signal into the UserPromptSubmit reminder (which always runs on the next prompt, even after an
# interrupt) fixes (b). "Last completed turn" = the last non-empty run of assistant text bounded by real
# user prompts; on UserPromptSubmit the just-submitted prompt opens a new empty run, so the prior turn is
# still the last non-empty one -- the same value both events need.
#
# Double-quoted spans are stripped before matching so quoting the ban (this file, the reminder text, or a
# meta-discussion like `the phrase "You're right"`) does not false-trip; a real unquoted slip
# (`You're right, ...`) still matches. Fail-open (empty output) on any error so a transcript hiccup
# cannot wedge the session.
set -uo pipefail
# The program is `stop_signal` in scripts/cupcake_authority_agreement.py.
# The runner reads the hook event, finds the transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_authority_agreement stop_signal 2>/dev/null || true
