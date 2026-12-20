#!/usr/bin/env bash
# Cupcake signal: main_sync_state
#
# Consumed by `.cupcake/policies/claude/no_work_on_stale_main.rego`
# (`ER-EFFECTS-NO-WORK-ON-STALE-MAIN`). For a work-starting tool call (Edit/Write/MultiEdit/
# NotebookEdit, an Agent launch, or a Bash `git worktree add` / branch creation), prints
# `MAINSYNC<TAB>BEHIND|DIVERGED<TAB>...` when that repository's local `main` lacks commits
# origin's `main` has. The reading lives in `scripts/cupcake_main_sync.py` (`--selftest`).
#
# Fails open: a missing reader, a crash or a timeout prints nothing, and the policy allows.
set -uo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || exit 0
reader="$repo_root/scripts/cupcake_main_sync.py"
[ -f "$reader" ] || exit 0

# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
[ -t 0 ] && exit 0
event="$(cat)"

# A Bash command can start work only through git's worktree, checkout, switch or branch verbs;
# skip the python start for every other command.
case "$event" in
*'"tool_name":"Bash"'* | *'"tool_name": "Bash"'* | *'"tool_name":"bash"'* | *'"tool_name": "bash"'*)
	case "$event" in
	*worktree* | *checkout* | *switch* | *branch*) ;;
	*) exit 0 ;;
	esac
	;;
esac

# The rulebook entry gives this script 6 s, and a dropped signal is an allow. The reader's own
# ls-remote stops at 3 s.
printf '%s' "$event" | timeout 5 python3 "$reader" --signal 2>/dev/null || true
exit 0
