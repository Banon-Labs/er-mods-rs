#!/usr/bin/env bash
# Cupcake signal: user_asked_teardown
#
# Consumed by `.cupcake/policies/claude/teardown_must_relaunch.rego`, which excuses a teardown that
# is the whole command when this prints `ASKED`. Prints one tab-separated line for a command that
# names the teardown script:
#
#   `ASKED <message uuid>`   the user's last typed message asks to close the game
#   `NOTASKED <reason>`      anything else
#
# and nothing for a command that does not. The judgement lives in
# `scripts/cupcake_user_asked_teardown.py`, which reads the user's message through the same
# transcript chain walk the push authorization uses; its docstring says why that walk and not a
# newest-prompt grep.
#
# Fails closed: the policy excuses nothing unless it reads `ASKED`, so a missing reader, a crash or
# a timeout leaves the teardown guard exactly as strict as it was. There is deliberately no override
# variable; tests feed the reader a fixture transcript through the event instead.
set -uo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || exit 0
reader="$repo_root/scripts/cupcake_user_asked_teardown.py"
[ -f "$reader" ] || exit 0

# Run by hand from a terminal, stdin is a keyboard; reading it would hang instead of answering.
[ -t 0 ] && exit 0
event="$(cat)"

# Nearly every Bash call names no teardown; skip the python start for those.
case "$event" in
*er-teardown*) ;;
*) exit 0 ;;
esac

# The rulebook gives this signal 8 s; the reader's transcript wait is capped at 3 s.
printf '%s' "$event" | timeout 7 python3 "$reader" 2>/dev/null || true
exit 0
