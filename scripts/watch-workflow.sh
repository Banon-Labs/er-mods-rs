#!/usr/bin/env bash
# Open a new kitty split tailing a dynamic-workflow run with color/formatting.
#
# Usage: scripts/watch-workflow.sh [RUNID|latest|/abs/run/dir] [--full] [--tab]
#   RUNID   a wf_... id (default: latest run under this project)
#   --full  include agent reasoning text, not just tool calls + results
#   --tab   open a new tab instead of a split in the agent's own tab
#
# The split is a new kitty window in the tab holding $KITTY_WINDOW_ID, the agent's window
# (user request 2026-11-07), placed by scripts/kitty-user-command.py's `placement`.
# Requires kitty remote control (KITTY_LISTEN_ON set; `allow_remote_control yes`).
# Falls back to a separate kitty window, then to running inline, if it is off.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RENDER="$REPO/scripts/watch-workflow.py"

# First non-flag positional is the run spec; `--tab` is this launcher's own; everything else
# (flags + their values, e.g. --full, --result-lines N) is forwarded to the renderer verbatim.
ARG="latest"; PASS=(); expect_val=0; got_arg=0; KIND="split"
for a in "$@"; do
  if [[ $expect_val == 1 ]]; then PASS+=("$a"); expect_val=0; continue; fi
  case "$a" in
    --tab) KIND=tab ;;
    --result-lines) PASS+=("$a"); expect_val=1 ;;
    --*) PASS+=("$a") ;;
    *) if [[ $got_arg == 0 ]]; then ARG="$a"; got_arg=1; else PASS+=("$a"); fi ;;
  esac
done

# Resolve the run dir up front so the window title can name it and a bad spec fails
# here, not in a detached window. The renderer prints the dir on header line 2.
RUNDIR="$(python3 "$RENDER" "$ARG" --no-follow 2>/dev/null | sed -n '2p' | sed -E 's/\x1b\[[0-9;]*m//g')"
TITLE="wf:$(basename "${RUNDIR:-run}")"

CMD=(python3 "$RENDER" "$ARG" --follow "${PASS[@]}")

# The `kitty @ launch` options and where they land, in words, from kitty-user-command.py's
# `placement`: NUL-separated, the options first and the words last.
mapfile -d '' PLACE < <(python3 - "$REPO/scripts/kitty-user-command.py" "$KIND" "$TITLE" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("kitty_user_command", sys.argv[1])
kuc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(kuc)
argv, where = kuc.placement(sys.argv[2], sys.argv[3])
sys.stdout.write("\0".join([*argv, where]))
PY
)
if (( ${#PLACE[@]} < 2 )); then
  echo "watch-workflow.sh: kitty-user-command.py placement() gave no launch options" >&2
  exit 1
fi
WHERE="${PLACE[-1]}"; unset 'PLACE[-1]'

if [[ -n "${KITTY_LISTEN_ON:-}" ]] && kitty @ --to "$KITTY_LISTEN_ON" ls >/dev/null 2>&1; then
  kitty @ --to "$KITTY_LISTEN_ON" launch "${PLACE[@]}" --keep-focus \
    --cwd "$REPO" -- "${CMD[@]}"
  echo "opened kitty $KIND '$TITLE' in $WHERE, tailing ${RUNDIR:-latest run} (focus kept on Claude)"
elif command -v kitty >/dev/null 2>&1; then
  kitty --title "$TITLE" --directory "$REPO" "${CMD[@]}" >/dev/null 2>&1 &
  echo "kitty remote control off; opened a separate kitty window '$TITLE'"
else
  echo "no kitty; running inline (Ctrl-C to stop):"
  exec "${CMD[@]}"
fi
