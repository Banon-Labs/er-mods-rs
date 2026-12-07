#!/usr/bin/env bash
# Cupcake signal: last_assistant_idle_hold
#
# Scans the most recently completed assistant turn of the current session transcript and returns a
# tagged idle-hold marker, or empty if the turn is clean. Consumed by two policies:
#   * idle_hold (Stop): halts turn-end so the agent does non-overlapping work or justifies the wait.
#   * idle_hold_reminder (UserPromptSubmit): standing reminder + interlock backstop (catches an
#     interrupted turn the Stop halt could not see).
#
# Tags (user directive 2026-07-17):
#   IDLEHOLD:<phrase>      -- the turn announces idling while background work runs ("I'm holding",
#                             "standing by", "I'll wait for", "waiting on X rather than").
#   VERBOSEPAUSE:<n-chars> -- a pure pause whose message is long or multi-topic (>450 chars, >3
#                             sentences, a heading/bullet/numbered line, or two paragraphs). A pause
#                             must only say what it is blocked on. Takes precedence over IDLEHOLD,
#                             justification prose or not.
#   UNNAMED:<report> / UNNAMEDPAUSE:<report> -- on Stop, a pause that names none of the shells or
#                             agents scripts/cupcake_session_tasks.py measures running (user directive
#                             2026-11-11; idle_hold.rego, `ER-EFFECTS-PAUSE-NAMES-BLOCKER`).
#
# Exempt: justification prose ("I would normally <...> but <...>") for IDLEHOLD; a substantive
# tool_use (anything but a status/log peek); a wait blocked on the user near the phrase; and a reply
# phrase handed on a line of its own (`authorize commit`, `authorize <sha>`), which emits no tag.
#
# The whole turn is scanned, and the same signal feeds the UserPromptSubmit interlock, because an
# interrupted turn fires no Stop. Transcript discovery, turn bucketing, the status-peek list and the
# blocked-on-user phrasing come from scripts/cupcake_turn_scan.py. Double-quoted spans are stripped
# before matching. Fail-open (empty output) on any error.
set -uo pipefail
# The program is scripts/cupcake_idle_hold.py; the runner reads the hook event, finds the
# transcript and fails open (see its docstring).
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]:-$0}")/../.." && pwd)"
python3 "$root/scripts/cupcake_stop_signal.py" cupcake_idle_hold 2>/dev/null || true
