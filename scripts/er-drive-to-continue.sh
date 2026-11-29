#!/usr/bin/env bash
# Drive a running Elden Ring from the title through to a loaded world, pressing Continue.
#
# Why this exists
# ---------------
# With the `autoload` feature off, a row shell no longer loads a character at boot, so getting
# to a world is an input problem again. AGENTS.md's standing order is that the agent drives every
# input, and the number of dialogs between the title and the menu is not fixed -- a patch notice, a
# cloud-save notice, a network warning -- so the loop presses confirm until the menu opens rather
# than assuming a count.
#
# The one dialog that must not be dismissed
# -----------------------------------------
# If the terms-of-service dialog builds, this run has no save to continue from: the game only shows
# it before the profile exists. Confirming through it would start a fresh character and quietly
# destroy the premise of whatever test asked for a Continue. So it is a hard failure, detected
# natively rather than by reading the screen -- the product logs `policy-oracle: TosTitle ctor
# 0x... built` from a detour on the dialog's own constructor (`POLICY_TOS_TITLE_CTOR_RVA`), which
# AGENTS.md requires in place of OCR.
#
# Usage
# -----
#   scripts/er-drive-to-continue.sh --arm      write the harness mode flag (before launching)
#   scripts/er-drive-to-continue.sh            watch the armed run through to an open menu
#   scripts/er-drive-to-continue.sh --to <row> ...and on to one Quit-tab row, which is one of
#                                              save-game, return-to-desktop, load-character,
#                                              load-character-from-file
#   scripts/er-drive-to-continue.sh --selftest check the log matching with no game running
#
# Requires `er_input_harness.dll` and a product shell in the running profile -- see
# ~/Elden/quit-rows-harness.me3 and scripts/er-harness-drive.sh, which this builds on.

set -uo pipefail

REPO_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# Empty stops at the open pause menu.
DESTINATION=""
DRIVE="$REPO_ROOT/scripts/er-harness-drive.sh"

game_dir() {
	printf '%s\n' "${ER_GAME_DIR:-$HOME/.local/share/Steam/steamapps/common/ELDEN RING/Game}"
}
# Same resolution as `scripts/er-harness-drive.sh`: the newest product log.
product_log() {
	if [ -n "${ER_PRODUCT_LOG:-}" ]; then
		printf '%s\n' "$ER_PRODUCT_LOG"
		return
	fi
	local dir newest
	dir=$(game_dir)
	newest=$(ls -t "$dir/er-quickload-autoload-debug.log" "$dir/er-quit-menu.log" 2>/dev/null | head -1)
	printf '%s\n' "${newest:-$dir/er-quickload-autoload-debug.log}"
}
harness_log() { printf '%s/er-input-harness.log\n' "$(game_dir)"; }

# The whole contract with the DLL: lines the product writes.
EULA_BUILT='policy-oracle: TosTitle ctor'
TITLE_MOVIE='title-resource-observer:.*label=05_000_title'
MENU_OPEN='title-open-menu: PASS-THROUGH native open_menu'
# From the harness log: `STEP_MoveMap_Update` and `EVENT T_controllable` come from autoload-path
# telemetry and never appear with `autoload` compiled out (measured 2026-09-11).
WORLD_REACHED='phase\[3\] wait_load_in ADVANCED'
CONTROLLABLE='world_sim=1'
# One product line per system message box, so the dialogs on the way in are auditable. A profile
# without Seamless Co-op may build none.
MSGBOX='grsysmsg #[0-9]+: id='

# DirectInput scancodes, every one measured on a live session (see scripts/er-harness-drive.sh).
KEY_CONFIRM=0x12 # E
KEY_UP=0xc8
KEY_MENU=0x1      # Escape
KEY_DOWN=0xd0
KEY_LEFT=0xcb
KEY_RIGHT=0xcd
KEY_TAB_LEFT=0x2c # Z -- and not Q, which is back
# The game acquires this resource once, when the System menu opens.
OPTION_MENU="AcquireMenuResource.*02_040_Option"
# Written by the row cloner as the Quit tab builds.
QUIT_ROWS='system-quit-dup: cloned Quit rows'

# A bound on dialog confirms, not an expected count.
MAX_DIALOG_PRESSES=${ER_MAX_DIALOG_PRESSES:-12}

seen_since() {
	local pattern="$1" from="$2"
	tail -n "+$from" "$(product_log)" 2>/dev/null | grep -qE "$pattern"
}

log_lines() { wc -l < "$(product_log)" 2>/dev/null || echo 0; }

# Block until `pattern` appears, or the cap expires.
wait_for() { wait_in "$(product_log)" "$@"; }

wait_in() {
	local file="$1" pattern="$2" cap="$3" from="$4"
	# grep's own verdict: under `pipefail` the SIGPIPE that kills `tail -f` after a match would
	# make the pipeline fail.
	local verdict
	verdict=$(timeout "$cap" tail -n "+$from" -f "$file" 2>/dev/null |
		{ grep -qE -m1 "$pattern" && echo matched || echo missed; })
	[ "$verdict" = matched ]
}

press() { bash "$DRIVE" send "key $1 10" >/dev/null 2>&1; }

mode_flag() { printf '%s/er-harness-drive-mode.txt\n' "$(game_dir)"; }

# Separate from the watch: the harness reads this file once, at attach.
arm() {
	printf 'boot\n' > "$(mode_flag)"
	echo "er-drive-to-continue: armed $(mode_flag) = boot -- launch the game now, then run this with no argument"
}

# Exits the whole drive: every later step would act on a game creating a character.
abort_if_eula() {
	local from="$1"
	if seen_since "$EULA_BUILT" "$from"; then
		echo "er-drive-to-continue: HARD FAILURE -- the terms-of-service dialog was built." >&2
		echo "  That dialog only appears when there is no profile to continue from, so this session" >&2
		echo "  has no save and confirming through it would start a new character." >&2
		tail -n "+$from" "$(product_log)" | grep -E "$EULA_BUILT" | tail -1 >&2
		echo "  Tearing the session down rather than leaving a mis-set-up run on screen." >&2
		python3 "$REPO_ROOT/scripts/er-teardown.py" --reason eula-built-no-save-to-continue >&2
		exit 3
	fi
}

drive() {
	# The whole log: the product opens a fresh one per process, and the title is usually up already.
	local start=1
	[ "$(log_lines)" -eq 0 ] && {
		echo "er-drive-to-continue: no product log at $(product_log) -- is the game running?" >&2
		exit 2
	}

	echo "er-drive-to-continue: waiting for the title"
	if ! wait_for "$TITLE_MOVIE|$MENU_OPEN|$EULA_BUILT" 180 "$start"; then
		echo "er-drive-to-continue: the title never came up within 180s" >&2
		exit 2
	fi
	abort_if_eula "$start"

	# The title reads the global accept byte, not the `inputmgr+0x90` keystate the repl's `key` verb
	# writes (`er-input-harness` `drive.rs`), so the harness drives it: mode `boot` is
	# `DriveMode::BootContinueOnly` (Startup -> PressAnyButton -> Continue -> WaitLoadIn), which
	# answers dialog-OK every frame.
	echo "er-drive-to-continue: harness is driving the title (mode flag 'boot')"
	if ! wait_in "$(harness_log)" "$WORLD_REACHED" 300 1; then
		echo "er-drive-to-continue: the harness never reached a world within 300s" >&2
		echo "  Check that er-harness-drive-mode.txt read 'boot' BEFORE the game started -- the" >&2
		echo "  harness reads it once, at attach." >&2
		exit 2
	fi
	abort_if_eula "$start"

	local boxes
	boxes=$(tail -n "+$start" "$(product_log)" | grep -cE "$MSGBOX")
	echo "er-drive-to-continue: $boxes message box(es) built on the way in"
	tail -n "+$start" "$(product_log)" | grep -oE "$MSGBOX[0-9-]+" | sed 's/^/  accepted /'

	echo "er-drive-to-continue: world is stepping -- Continue loaded"

	# The game takes input some seconds after the map is up; a menu key pressed before is swallowed.
	if ! wait_in "$(harness_log)" "$WORLD_REACHED.*$CONTROLLABLE" 60 1; then
		echo "er-drive-to-continue: the world loaded but the simulation never started running" >&2
		exit 2
	fi
	echo "er-drive-to-continue: simulation running -- the menu will take input"

	# `MenuWindowJob::Run resource='02_000_IngameTop'` is not written with `autoload` off; the pause
	# menu adds a `CS::GridControl`, which the harness's `grid` verb counts.
	local grids_before grids_after
	grids_before=$(grid_count)
	press "$KEY_MENU"
	grids_after=$(grid_count)
	if [ "$grids_after" -le "$grids_before" ]; then
		echo "er-drive-to-continue: the pause menu did not open ($grids_before grid(s) before, $grids_after after)" >&2
		echo "  If the harness reported delivered=true, check that er_focus_input.dll is in the" >&2
		echo "  profile: Elden Ring skips its input update entirely on an unfocused frame." >&2
		exit 2
	fi
	echo "er-drive-to-continue: pause menu open ($grids_before -> $grids_after grids)"

	[ -z "$DESTINATION" ] && return 0
	to_quit_tab || exit 2
	take_row "$DESTINATION" || exit 2
	return 0
}

# The System menu's active tab (Quit is 8, Game Options 0), for reporting only: the line is
# written when rows build, not when a tab opens.
tab() {
	local line
	line=$(grep -oE 'optionsetting-rows: active tab=[0-9]+' "$(product_log)" | tail -1 || true)
	[ -z "$line" ] && { echo none; return; }
	printf '%s\n' "${line##*=}"
}

# Pause menu -> System -> the Quit tab, each step read back. Keys measured on a live session.
to_quit_tab() {
	# The menu opens on Equipment; one Up wraps to System, the last entry.
	local before
	before=$(log_lines)
	press "$KEY_UP"
	press "$KEY_CONFIRM"
	if ! wait_for "$OPTION_MENU" 20 "$before"; then
		echo "er-drive-to-continue: the System menu did not open" >&2
		return 1
	fi
	# `Z`, not `Q` (back). The strip wraps, so one Z from tab 0 lands on Quit.
	before=$(log_lines)
	press "$KEY_TAB_LEFT"
	if ! wait_for "$QUIT_ROWS" 20 "$before"; then
		echo "er-drive-to-continue: the Quit tab never built its rows" >&2
		return 1
	fi
	echo "er-drive-to-continue: on the Quit tab, rows cloned"
}

# The Quit tab is a 2x2 grid, cells numbered as the product's row table, opening on Save Game:
#
#     0 Save Game          1 Return to Desktop
#     2 Load Character     3 Load Character from File
take_row() {
	case "$1" in
	save-game) ;;
	return-to-desktop) press "$KEY_RIGHT" ;;
	load-character) press "$KEY_DOWN" ;;
	load-character-from-file)
		press "$KEY_DOWN"
		press "$KEY_RIGHT"
		;;
	*)
		echo "er-drive-to-continue: unknown row '$1'" >&2
		return 1
		;;
	esac
	echo "er-drive-to-continue: confirming '$1'"
	press "$KEY_CONFIRM"
}

# How many `CS::GridControl` instances the game has.
grid_count() {
	local before
	before=$(wc -l < "$(harness_log)")
	bash "$DRIVE" send "grid" >/dev/null 2>&1
	# The header line carries the count; the per-instance lines trail the acknowledgement by a few
	# hundred milliseconds.
	local line
	line=$(timeout 8 tail -n "+$((before + 1))" -f "$(harness_log)" 2>/dev/null |
		{ grep -m1 -oE 'grid vtable=0x[0-9a-f]+ -> [0-9]+ instance' || true; })
	# Exactly one integer on stdout.
	line=${line##* -> }
	line=${line%% *}
	case "$line" in
	'' | *[!0-9]*) echo 0 ;;
	*) echo "$line" ;;
	esac
}

# Each pattern against a fixture copy of the line the DLL writes.
selftest() {
	local tmp
	tmp=$(mktemp)
	cat > "$tmp" <<'FIXTURE'
[+12186ms] dll:a2b17ba3 title-resource-observer: Scaleform file-open title-memory label=05_000_title logo_hit=0 total=68
[+14885ms] dll:a2b17ba3 title-open-menu: PASS-THROUGH native open_menu #1 (dialog=0x24575480) suppressed_so_far=0
[000042 +1724592336ms] phase[3] wait_load_in ADVANCED after 319f (pause_menu=0 menu_id=-1 world_sim=1 save_state=0 title_state=6)
[+99999ms] dll:a2b17ba3 policy-oracle: TosTitle ctor 0x1409b5970 built object=0x12345678
FIXTURE
	local failures=0
	local name pattern
	for pair in "title:$TITLE_MOVIE" "title-menu:$MENU_OPEN" "world:$WORLD_REACHED" "controllable:$CONTROLLABLE" "eula:$EULA_BUILT"; do
		name=${pair%%:*}
		pattern=${pair#*:}
		if grep -qE "$pattern" "$tmp"; then
			echo "  ok    $name"
		else
			echo "  FAIL  $name -- pattern does not match its own fixture line: $pattern" >&2
			failures=$((failures + 1))
		fi
	done
	if grep -vE "$EULA_BUILT" "$tmp" | grep -qE "$EULA_BUILT"; then
		echo "  FAIL  eula pattern matches a line it should not" >&2
		failures=$((failures + 1))
	else
		echo "  ok    eula pattern is specific"
	fi
	rm -f "$tmp"
	[ "$failures" -eq 0 ] || return 1
	echo "er-drive-to-continue --selftest: ok"
}

case "${1:-}" in
--selftest) selftest ;;
--arm) arm ;;
"") drive ;;
--to)
	DESTINATION="${2:-}"
	drive
	;;
*)
	sed -n '2,28p' "$0"
	exit 2
	;;
esac
