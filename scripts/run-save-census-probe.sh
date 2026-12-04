#!/usr/bin/env bash
# Agent-owned census probe: run ELDEN RING with only the save-disable DLL loaded and
# record every call site that touches save data on disk.
#
# Split into two fast subcommands so neither exceeds the repo's 30s cap on non-game
# operations; the game portion is bounded separately by the caller against
# .auto/runtime_timeout_cap_seconds.
#
#   bash scripts/run-save-census-probe.sh start   # preflight, snapshot, launch
#   bash scripts/run-save-census-probe.sh finish  # snapshot, verdict, teardown
#   bash scripts/run-save-census-probe.sh resolve <name> <game-dir> <artifact-dir> <launch-epoch>
#                                                 # which file is this run's copy of <name>
#
# `start` prints the artifact directory; `finish` reuses the most recent one unless
# ARTIFACT_DIR is set. Env overrides: ME3_STEAM_DIR, GAME_EXE, ME3_BIN, ARTIFACT_DIR.
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO" || exit 2

ME3_BIN="${ME3_BIN:-me3}"
ME3_STEAM_DIR="${ME3_STEAM_DIR:-$HOME/.local/share/Steam}"
GAME_EXE="${GAME_EXE:-$ME3_STEAM_DIR/steamapps/common/ELDEN RING/Game/eldenring.exe}"
PROBE_ROOT="$REPO/target/runtime-probe"
LATEST_LINK="$PROBE_ROOT/save-census-latest"

TELEMETRY_NAME="er-save-disable-telemetry.json"
DLL_LOG_NAME="er-save-disable.log"
HARNESS_LOG_NAME="er-input-harness.log"
HARNESS_PHASES_NAME="er-input-harness-phases.jsonl"

resolve_artifact_dir() {
	if [[ -n "${ARTIFACT_DIR:-}" ]]; then
		echo "$ARTIFACT_DIR"
	elif [[ -L "$LATEST_LINK" || -d "$LATEST_LINK" ]]; then
		readlink -f "$LATEST_LINK"
	else
		echo ""
	fi
}

# resolve_run_artifact <name> <game_dir> <artifact_dir> <launch_epoch>
#
# This run's copy of <name>: the redirect, else the game-directory fallback (when the env does not
# survive me3 -> Proton), and never a file older than the launch, since the game-directory copy is
# usually the previous run's. With no fresh candidate, the run directory's not-yet-written path.
# `prefer` is explicit: the launch's `env VAR=...` prefix never reached this shell.
resolve_run_artifact() {
	python3 - "$REPO" "$1" "$2" "$3" "$4" <<-'PY'
		import os, sys

		repo, name, game_dir, artifact_dir, launch_epoch = sys.argv[1:6]
		sys.path.insert(0, os.path.join(repo, "scripts"))
		from er_artifact_env import resolve_artifact  # noqa: E402 - repo-local, path set above

		print(resolve_artifact(name, game_dir, prefer=artifact_dir, newer_than=float(launch_epoch)))
	PY
}

preflight() {
	# Sanctioned Steam check: raw pgrep false-negatives on this setup and is guard-blocked.
	# shellcheck source=/dev/null
	source "$REPO/scripts/steam-running.sh"
	if ! steam_running; then
		echo "PREFLIGHT FAIL: Steam is not running. The offline eldenring.exe launch reuses" >&2
		echo "Steam's environment (wineprefix, save dir, account id); with Steam down the run" >&2
		echo "is not representative. Start Steam and retry." >&2
		exit 1
	fi
	if [[ ! -f "$GAME_EXE" ]]; then
		echo "PREFLIGHT FAIL: game executable not found: $GAME_EXE" >&2
		exit 1
	fi
	if ! command -v "$ME3_BIN" >/dev/null 2>&1; then
		echo "PREFLIGHT FAIL: me3 not found (ME3_BIN=$ME3_BIN)" >&2
		exit 1
	fi
}

cmd_start() {
	preflight
	local game_dir stamp artifact profile
	game_dir="$(cd -- "$(dirname -- "$GAME_EXE")" && pwd)"
	stamp="$(date +%Y%m%d-%H%M%S)"
	artifact="$PROBE_ROOT/save-census-$stamp"
	mkdir -p "$artifact" || exit 1

	if ! bash "$REPO/scripts/build-save-census-profile.sh" >"$artifact/build.log" 2>&1; then
		echo "BUILD FAIL -- see $artifact/build.log" >&2
		exit 1
	fi
	profile="$REPO/target/save-census/save-census.me3"

	# The harness pair is archived for the case where the env does not survive me3 -> Proton and
	# this run's fallback write would rotate the previous run's copy to `.prev`.
	local carried="$artifact/carried-over-from-previous-run"
	local carried_any=0
	for stale in "$HARNESS_LOG_NAME" "$HARNESS_PHASES_NAME"; do
		if [[ -s "$game_dir/$stale" ]]; then
			mkdir -p "$carried"
			cp -f "$game_dir/$stale" "$carried/$stale" 2>/dev/null && carried_any=1
		fi
	done
	if [[ "$carried_any" == "1" ]]; then
		echo "NOTE: a previous run left un-finished artifacts; archived to $carried" >&2
	fi
	# Nothing is deleted from the game directory: other sessions' runs live there, and
	# `er_game_base::log::begin_fresh_run` drops a stale `<name>.prev` when the live file is absent.
	# Freshness comes from the redirect and the `newer_than` floor instead.

	# The harness reads its drive mode from a CWD-relative flag file. `full` reaches System->Quit,
	# the return-to-title save; booting alone shows only the system-slot save.
	if [[ "${WITH_INPUT_HARNESS:-0}" == "1" ]]; then
		printf '%s\n' "${HARNESS_DRIVE_MODE:-full}" >"$game_dir/er-harness-drive-mode.txt"
		# The NativeQuit branch of `full` invokes the quit job's two slots (save request, then
		# return-to-title); injected menu input does not reliably reach the Scaleform menu.
		printf 'save-census: drive System->Quit natively, not by menu input\n' \
			>"$game_dir/er-harness-native-quit.txt"
	else
		rm -f "$game_dir/er-harness-drive-mode.txt" "$game_dir/er-harness-native-quit.txt"
	fi

	python3 "$REPO/scripts/save-write-witness.py" snapshot --out "$artifact/before.json" \
		>"$artifact/before.log" 2>&1 || exit 1

	# `finish` refuses any candidate older than this.
	local launch_epoch
	launch_epoch="$(date +%s)"

	# Shell-quoted: "ELDEN RING" unquoted would split under `source`.
	{
		printf 'game_dir=%q\n' "$game_dir"
		printf 'profile=%q\n' "$profile"
		printf 'launch_epoch=%q\n' "$launch_epoch"
		printf 'telemetry=%q\n' "$artifact/$TELEMETRY_NAME"
		printf 'dll_log=%q\n' "$artifact/$DLL_LOG_NAME"
	} >"$artifact/run-context.env"

	ln -sfn "$artifact" "$LATEST_LINK"

	(
		cd "$game_dir" || exit 1
		# Every allowed CPU, not the caller's: a game on the agent's narrowed mask dies in Wwise
		# init (scripts/er-cpu-affinity.sh).
		# shellcheck source=scripts/er-cpu-affinity.sh
		source "$REPO/scripts/er-cpu-affinity.sh"
		er_widen_affinity || exit 1
		# Every per-run artifact goes into this run's directory: a GAME_DIR artifact is single-slot
		# (the DLL rotates `<name>` to `<name>.prev` on first write).
		nohup env ER_QUICKLOAD_SAVE_MODE_HINT=vanilla \
			ER_QUICKLOAD_TELEMETRY_PATH="$artifact/er-quickload-telemetry.json" \
			ER_QUICKLOAD_INVASION_WARP_LOG_PATH="$artifact/er-invasion-warp.log" \
			ER_QUICKLOAD_INVASION_WARP_TELEMETRY_PATH="$artifact/er-invasion-warp-telemetry.json" \
			ER_QUICKLOAD_INVASION_WARP_RUN_PATH="$artifact/er-invasion-warp-run.json" \
			ER_QUICKLOAD_AUTOLOAD_DEBUG_PATH="$artifact/er-quickload-autoload-debug.log" \
			ER_QUICKLOAD_CRASH_LOG_PATH="$artifact/er-quickload-crash-log.txt" \
			ER_QUICKLOAD_TRACE_CONTINUE_PATH="$artifact/er-quickload-continue-trace.log" \
			ER_QUICKLOAD_INPUT_TRACE_PATH="$artifact/er-quickload-input-trace.jsonl" \
			ER_QUICKLOAD_BOOTSTRAP_PATH="$artifact/er-quickload-bootstrap.jsonl" \
			ER_QUICKLOAD_BOOTSTRAP_STATE_PATH="$artifact/er-quickload-bootstrap-state.json" \
			ER_QUICKLOAD_PROFILE_PATH="$artifact/er-quickload-profile.jsonl" \
			ER_QUICKLOAD_RELOAD_TRACE_PATH="$artifact/er-reload-trace.log" \
			ER_QUICKLOAD_DIAG_HARNESS_PATH="$artifact/er-diag-harness.log" \
			ER_QUICKLOAD_TIMESERIES_PATH="$artifact/er-telemetry-timeseries.jsonl" \
			ER_QUICKLOAD_CPU_PROFILE_PATH="$artifact/er-cpu-profile.txt" \
			ER_QUICKLOAD_ARMAMENT_ICONS_PATH="$artifact/er-armament-icons.log" \
			ER_QUICKLOAD_CRASH_LOGGING_LOG_PATH="$artifact/er-crash-log.txt" \
			ER_QUICKLOAD_CRASH_LOGGING_LATEST_PATH="$artifact/er-crash-latest.txt" \
			ER_QUICKLOAD_CRASH_LOGGING_BREADCRUMB_PATH="$artifact/er-crash-breadcrumb-latest.txt" \
			ER_QUICKLOAD_CRASH_LOGGING_MODULES_PATH="$artifact/er-crash-modules.txt" \
			ER_QUICKLOAD_FOCUS_INPUT_LOG_PATH="$artifact/er-focus-input.log" \
			ER_QUICKLOAD_QUIT_MENU_LOG_PATH="$artifact/er-quit-menu.log" \
			ER_QUICKLOAD_CEL_SHADE_TELEMETRY_PATH="$artifact/er-cel-shade-telemetry.json" \
			ER_QUICKLOAD_RENDER_SCALE_TELEMETRY_PATH="$artifact/er-render-scale-telemetry.json" \
			ER_QUICKLOAD_SAVE_DISABLE_LOG_PATH="$artifact/$DLL_LOG_NAME" \
			ER_QUICKLOAD_SAVE_DISABLE_TELEMETRY_PATH="$artifact/$TELEMETRY_NAME" \
			ER_QUICKLOAD_LOADING_PORTRAIT_PATH="$artifact/er-loading-portrait.log" \
			ER_QUICKLOAD_LOADING_PORTRAIT_CRASH_LOG_PATH="$artifact/er-loading-portrait-crash-log.txt" \
			ER_QUICKLOAD_CRASH_LOGGING_LOG_PATH="$artifact/er-crash-log.txt" \
			ER_QUICKLOAD_CRASH_LOGGING_LATEST_PATH="$artifact/er-crash-latest.txt" \
			ER_QUICKLOAD_CRASH_LOGGING_BREADCRUMB_PATH="$artifact/er-crash-breadcrumb-latest.txt" \
			ER_QUICKLOAD_CRASH_LOGGING_MODULES_PATH="$artifact/er-crash-modules.txt" \
			ER_QUICKLOAD_FOCUS_INPUT_LOG_PATH="$artifact/er-focus-input.log" \
			ER_QUICKLOAD_QUIT_MENU_LOG_PATH="$artifact/er-quit-menu.log" \
			ER_QUICKLOAD_CEL_SHADE_TELEMETRY_PATH="$artifact/er-cel-shade-telemetry.json" \
			ER_QUICKLOAD_RENDER_SCALE_TELEMETRY_PATH="$artifact/er-render-scale-telemetry.json" \
			ER_QUICKLOAD_INPUT_HARNESS_LOG_PATH="$artifact/$HARNESS_LOG_NAME" \
			ER_QUICKLOAD_INPUT_HARNESS_PHASES_PATH="$artifact/$HARNESS_PHASES_NAME" \
			ER_QUICKLOAD_BUILD_IMPORT_LOG_PATH="$artifact/er-build-import.log" \
			"$ME3_BIN" \
			--steam-dir "$ME3_STEAM_DIR" launch \
			-p "$profile" -g eldenring -e "$GAME_EXE" \
			>"$artifact/me3.log" 2>&1 &
		echo $! >"$artifact/me3.pid"
	)

	echo "== census probe started =="
	echo "artifact:  $artifact"
	echo "telemetry: $artifact/$TELEMETRY_NAME"
	echo "dll log:   $artifact/$DLL_LOG_NAME"
	echo "me3 log:   $artifact/me3.log"
}

cmd_finish() {
	local artifact game_dir
	artifact="$(resolve_artifact_dir)"
	if [[ -z "$artifact" || ! -d "$artifact" ]]; then
		echo "no census artifact directory found; set ARTIFACT_DIR" >&2
		exit 2
	fi
	# shellcheck source=/dev/null
	source "$artifact/run-context.env"

	# Resolved against the launch clock, never copied over this run's own files.
	local census_telemetry census_log resolved
	census_telemetry="$(resolve_run_artifact "$TELEMETRY_NAME" "$game_dir" "$artifact" "${launch_epoch:-0}")"
	census_log="$(resolve_run_artifact "$DLL_LOG_NAME" "$game_dir" "$artifact" "${launch_epoch:-0}")"
	# A fallback write in the game directory is copied in; the source stays (the next run's `.prev`).
	for resolved in "$census_telemetry" "$census_log" \
		"$(resolve_run_artifact "$HARNESS_LOG_NAME" "$game_dir" "$artifact" "${launch_epoch:-0}")" \
		"$(resolve_run_artifact "$HARNESS_PHASES_NAME" "$game_dir" "$artifact" "${launch_epoch:-0}")"; do
		if [[ -f "$resolved" && "$(dirname "$resolved")" != "$artifact" ]]; then
			cp -f "$resolved" "$artifact/$(basename "$resolved")"
		fi
	done

	python3 "$REPO/scripts/save-write-witness.py" snapshot --out "$artifact/after.json" \
		>"$artifact/after.log" 2>&1

	echo "== census verdict =="
	echo "telemetry: $census_telemetry"
	echo "dll log:   $census_log"
	python3 "$REPO/scripts/check-save-suppression.py" \
		--telemetry "$census_telemetry" \
		--before "$artifact/before.json" \
		--after "$artifact/after.json" | tee "$artifact/verdict.txt"
	local verdict_status=${PIPESTATUS[0]}

	echo
	echo "artifact: $artifact"
	exit "$verdict_status"
}

case "${1:-}" in
start) cmd_start ;;
finish) cmd_finish ;;
# The same answer `finish` uses; `er-artifact-redirect-audit.py --selftest` drives it across all
# four states.
resolve)
	shift
	if (($# != 4)); then
		echo "usage: $0 resolve <artifact-name> <game-dir> <artifact-dir> <launch-epoch>" >&2
		exit 2
	fi
	resolve_run_artifact "$1" "$2" "$3" "$4"
	;;
*)
	echo "usage: $0 {start|finish|resolve <name> <game-dir> <artifact-dir> <launch-epoch>}" >&2
	exit 2
	;;
esac
