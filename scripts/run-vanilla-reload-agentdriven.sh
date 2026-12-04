#!/usr/bin/env bash
# Agent-driven vanilla native reload capture: the game's own Continue -> play -> System->Quit ->
# Continue, the baseline the mod's runs are diffed against.
#
# Wiring:
#   1. er-quickload-telemetry-only.txt disarms the product autoload (product_autoload_gates.rs);
#      the product only emits oracle_* telemetry, and its present detour records cadence without
#      the overlay composite.
#   2. er-harness-drive-mode.txt = "full": the input harness's FullBootReload mode (drive.rs) drives
#      the reload through the raw pad device, each step gated on its pane semaphore.
#   3. No er-quickload.toml redirect: the last-active APPDATA save is the Continue target.
#   4. capture-samechar-3x.py --observe-only records the timeseries without teardowns.
#
# The resulting telemetry-timeseries.jsonl is the vanilla baseline for scripts/oracle-steadystate-diff.py
# (steady-state) and scripts/oracle-compare.py (trajectory). REQUIRES: Steam running; correct GAME_DIR.
set -uo pipefail
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

ARTIFACT_DIR="${ARTIFACT_DIR:-$REPO_ROOT/target/runtime-probe/vanilla-reload-agentdriven-$(date +%Y%m%d-%H%M%S)}"
PRODUCT_DLL="$REPO_ROOT/target/x86_64-pc-windows-msvc/release/er_quickload.dll"
TRACE_DLL="$REPO_ROOT/target/x86_64-pc-windows-msvc/release/er_reload_trace.dll"
HARNESS_DLL="$REPO_ROOT/target/x86_64-pc-windows-msvc/release/er_input_harness.dll"
TELEM_DLL="$REPO_ROOT/target/x86_64-pc-windows-msvc/release/er_telemetry.dll"
CAP_SECONDS="$(cat "$REPO_ROOT/.auto/runtime_timeout_cap_seconds" 2>/dev/null || echo 300)"
OBSERVE_SECONDS="${OBSERVE_SECONDS:-$CAP_SECONDS}"

fail() {
	echo "run-vanilla-reload-agentdriven: $*" >&2
	exit 2
}

# --- me3 resolution: the native Linux me3, with the same ME3_BIN / ME3_STEAM_DIR /
# ME3_WINDOWS_BIN_DIR defaults (and overrides) as every other me3 launcher in scripts/. The former
# default, a Windows me3.exe under /mnt/c, belonged to the retired WSL setup and resolves to nothing
# on this machine. Only the defaults are taken from the library; this script keeps its own launch
# line, since it passes `--online false` and its env redirects.
# shellcheck source=scripts/me3-launch-lib.sh
# shellcheck disable=SC1091
source "$REPO_ROOT/scripts/me3-launch-lib.sh"
[[ -x "$ME3_BIN" ]] || fail "me3 not found at $ME3_BIN (set ME3_BIN=<path to the native me3>)"
[[ -d "$ME3_STEAM_DIR/steamapps" ]] || fail \
	"ME3_STEAM_DIR is not a Steam root: $ME3_STEAM_DIR (set ME3_STEAM_DIR=<Steam root>)"
[[ -f "$ME3_WINDOWS_BIN_DIR/me3-launcher.exe" ]] || fail \
	"me3-launcher.exe not found in $ME3_WINDOWS_BIN_DIR (set ME3_WINDOWS_BIN_DIR)"

# --- GAME_DIR resolution ---
if [[ -z "${GAME_DIR:-}" ]]; then
	for c in \
		"$ME3_STEAM_DIR/steamapps/common/ELDEN RING/Game" \
		"$HOME/.local/share/Steam/steamapps/common/ELDEN RING/Game" \
		"$HOME/.steam/steam/steamapps/common/ELDEN RING/Game"; do
		[[ -f "$c/eldenring.exe" ]] && {
			GAME_DIR="$c"
			break
		}
	done
fi
[[ -n "${GAME_DIR:-}" && -f "$GAME_DIR/eldenring.exe" ]] || fail \
	"GAME_DIR not resolved. Set GAME_DIR=<linux path to the '.../ELDEN RING/Game' dir with eldenring.exe>."

# shellcheck source=scripts/steam-running.sh
# shellcheck disable=SC1091
source "$REPO_ROOT/scripts/steam-running.sh"
steam_running || fail "Steam is not running. Start Steam first."
# Freshness, not existence: a baseline captured against a stale DLL poisons every later diff. All
# four, since the product loads even in telemetry-only mode.
# shellcheck source=scripts/er-dll-freshness.sh
# shellcheck disable=SC1091
source "$REPO_ROOT/scripts/er-dll-freshness.sh"
require_fresh_dlls "$PRODUCT_DLL" "$TRACE_DLL" "$HARNESS_DLL" "$TELEM_DLL" ||
	fail "refusing to launch against DLLs that are not this source tree (see above)"
if tasklist.exe 2>/dev/null | grep -qiE 'eldenring\.exe|start_protected_game\.exe'; then
	fail "An Elden Ring process is already running. Tear it down before launching (never a blanket kill)."
fi

mkdir -p "$ARTIFACT_DIR"
win_path() { python3 -c "import sys;p=sys.argv[1];print((p[5].upper()+':\\\\'+p[7:].replace('/','\\\\')) if p.startswith('/mnt/') and len(p)>6 and p[6]=='/' else p)" "$1"; }

# --- stage the 4 DLLs + a 4-native me3 profile (product first for the union export) ---
PRODUCT_GAMEDIR="$GAME_DIR/er_quickload.dll"
TRACE_GAMEDIR="$GAME_DIR/er_reload_trace.dll"
HARNESS_GAMEDIR="$GAME_DIR/er_input_harness.dll"
TELEM_GAMEDIR="$GAME_DIR/er_telemetry.dll"
cp -f "$PRODUCT_DLL" "$PRODUCT_GAMEDIR"
cp -f "$TRACE_DLL" "$TRACE_GAMEDIR"
cp -f "$HARNESS_DLL" "$HARNESS_GAMEDIR"
cp -f "$TELEM_DLL" "$TELEM_GAMEDIR"
# Every per-run artifact goes into this run's directory: a GAME_DIR artifact is single-slot (the DLL
# rotates `<name>` to `<name>.prev` on first write).
LAUNCH_ENV_VARS=(
	"ER_QUICKLOAD_TELEMETRY_PATH=$ARTIFACT_DIR/er-quickload-telemetry.json"
	"ER_QUICKLOAD_AUTOLOAD_DEBUG_PATH=$ARTIFACT_DIR/er-quickload-autoload-debug.log"
	"ER_QUICKLOAD_CRASH_LOG_PATH=$ARTIFACT_DIR/er-quickload-crash-log.txt"
	"ER_QUICKLOAD_TRACE_CONTINUE_PATH=$ARTIFACT_DIR/er-quickload-continue-trace.log"
	"ER_QUICKLOAD_INVASION_WARP_LOG_PATH=$ARTIFACT_DIR/er-invasion-warp.log"
	"ER_QUICKLOAD_INVASION_WARP_TELEMETRY_PATH=$ARTIFACT_DIR/er-invasion-warp-telemetry.json"
	"ER_QUICKLOAD_INVASION_WARP_RUN_PATH=$ARTIFACT_DIR/er-invasion-warp-run.json"
	"ER_QUICKLOAD_INPUT_TRACE_PATH=$ARTIFACT_DIR/er-quickload-input-trace.jsonl"
	"ER_QUICKLOAD_BOOTSTRAP_PATH=$ARTIFACT_DIR/er-quickload-bootstrap.jsonl"
	"ER_QUICKLOAD_BOOTSTRAP_STATE_PATH=$ARTIFACT_DIR/er-quickload-bootstrap-state.json"
	"ER_QUICKLOAD_PROFILE_PATH=$ARTIFACT_DIR/er-quickload-profile.jsonl"
	"ER_QUICKLOAD_RELOAD_TRACE_PATH=$ARTIFACT_DIR/er-reload-trace.log"
	"ER_QUICKLOAD_INPUT_HARNESS_LOG_PATH=$ARTIFACT_DIR/er-input-harness.log"
	"ER_QUICKLOAD_INPUT_HARNESS_PHASES_PATH=$ARTIFACT_DIR/er-input-harness-phases.jsonl"
	"ER_QUICKLOAD_DIAG_HARNESS_PATH=$ARTIFACT_DIR/er-diag-harness.log"
	"ER_QUICKLOAD_TIMESERIES_PATH=$ARTIFACT_DIR/er-telemetry-timeseries.jsonl"
	"ER_QUICKLOAD_CPU_PROFILE_PATH=$ARTIFACT_DIR/er-cpu-profile.txt"
	"ER_QUICKLOAD_ARMAMENT_ICONS_PATH=$ARTIFACT_DIR/er-armament-icons.log"
	"ER_QUICKLOAD_SAVE_DISABLE_LOG_PATH=$ARTIFACT_DIR/er-save-disable.log"
	"ER_QUICKLOAD_SAVE_DISABLE_TELEMETRY_PATH=$ARTIFACT_DIR/er-save-disable-telemetry.json"
	"ER_QUICKLOAD_LOADING_PORTRAIT_PATH=$ARTIFACT_DIR/er-loading-portrait.log"
	"ER_QUICKLOAD_LOADING_PORTRAIT_CRASH_LOG_PATH=$ARTIFACT_DIR/er-loading-portrait-crash-log.txt"
	"ER_QUICKLOAD_CRASH_LOGGING_LOG_PATH=$ARTIFACT_DIR/er-crash-log.txt"
	"ER_QUICKLOAD_CRASH_LOGGING_LATEST_PATH=$ARTIFACT_DIR/er-crash-latest.txt"
	"ER_QUICKLOAD_CRASH_LOGGING_BREADCRUMB_PATH=$ARTIFACT_DIR/er-crash-breadcrumb-latest.txt"
	"ER_QUICKLOAD_CRASH_LOGGING_MODULES_PATH=$ARTIFACT_DIR/er-crash-modules.txt"
	"ER_QUICKLOAD_FOCUS_INPUT_LOG_PATH=$ARTIFACT_DIR/er-focus-input.log"
	"ER_QUICKLOAD_QUIT_MENU_LOG_PATH=$ARTIFACT_DIR/er-quit-menu.log"
	"ER_QUICKLOAD_CEL_SHADE_TELEMETRY_PATH=$ARTIFACT_DIR/er-cel-shade-telemetry.json"
	"ER_QUICKLOAD_RENDER_SCALE_TELEMETRY_PATH=$ARTIFACT_DIR/er-render-scale-telemetry.json"
	"ER_QUICKLOAD_BUILD_IMPORT_LOG_PATH=$ARTIFACT_DIR/er-build-import.log"
)

PROFILE="$ARTIFACT_DIR/vanilla-reload-agentdriven.me3"
# renderdoc.dll as an me3 native stalls the boot (run59); use RDC_CAPTURE below instead.
{
	echo 'profileVersion = "v1"'
	echo
	echo '[[supports]]'
	echo 'game = "eldenring"'
	echo
	echo '[[natives]]'
	echo "path = '$(win_path "$PRODUCT_GAMEDIR")'"
	echo
	echo '[[natives]]'
	echo "path = '$(win_path "$TRACE_GAMEDIR")'"
	echo
	echo '[[natives]]'
	echo "path = '$(win_path "$HARNESS_GAMEDIR")'"
	echo
	echo '[[natives]]'
	echo "path = '$(win_path "$TELEM_GAMEDIR")'"
} >"$PROFILE"

# --- Vanilla wiring markers ---
# MOD_ARMED=1 arms the product instead: the mod side of the A/B diff.
[[ -z "${MOD_ARMED:-}" ]] && : >"$GAME_DIR/er-quickload-telemetry-only.txt"
[[ -n "${NO_COMPOSITE:-}" ]] && : >"$GAME_DIR/er-quickload-measure-no-composite.txt"
# 'full' drives the whole reload; 'boot' holds in-world after Continue, for a steady-state window.
echo -n "${DRIVE_MODE:-full}" >"$GAME_DIR/er-harness-drive-mode.txt"
# With DRIVE_MODE=probe, HOLD_VKID=<1000..1080> holds one vk-id instead of sweeping
# (HOLD_VKID=1034 tests return-to-title).
[[ -n "${HOLD_VKID:-}" ]] && echo -n "${HOLD_VKID}" >"$GAME_DIR/er-harness-probe-hold-id.txt"
[[ -n "${OS_INPUT:-}" ]] && : >"$GAME_DIR/er-harness-os-input.txt"
[[ -n "${NATIVE_QUIT:-}" ]] && : >"$GAME_DIR/er-harness-native-quit.txt"
if [[ -n "${DIAG_NO_AUTOLOAD:-}" ]]; then : >"$GAME_DIR/er-quickload-diag-no-autoload.txt"; else rm -f "$GAME_DIR/er-quickload-diag-no-autoload.txt"; fi
# DISABLE_SWITCH_OWNLOAD=1 skips the menu-free own_load_switch_reload_fire, leaving the harness's
# menu-driven Continue as the only reload path.
if [[ -n "${DISABLE_SWITCH_OWNLOAD:-}" ]]; then : >"$GAME_DIR/er-quickload-disable-switch-reload-ownload.txt"; else rm -f "$GAME_DIR/er-quickload-disable-switch-reload-ownload.txt"; fi
# The harness stands down to Passive when the product DLL is loaded; this capture needs it to drive.
: >"$GAME_DIR/er-harness-force-drive.txt"
# BOOT_FILE: a read-only redirect, so the vanilla run uses the same character as the mod run.
[[ -f "$GAME_DIR/er-quickload.toml" ]] && cp -f "$GAME_DIR/er-quickload.toml" "$ARTIFACT_DIR/er-quickload.toml.bak"
if [[ -n "${BOOT_FILE:-}" ]]; then
	[[ -f "$BOOT_FILE" ]] || {
		echo "BOOT_FILE not found: $BOOT_FILE" >&2
		exit 1
	}
	echo "save_file = '$(win_path "$BOOT_FILE")'" >"$GAME_DIR/er-quickload.toml"
	echo "==   SAVE REDIRECT (read-only, D_van same-char as D_mod): $BOOT_FILE"
else
	rm -f "$GAME_DIR/er-quickload.toml"
fi
# Stale probe/switch markers from a prior run.
rm -f "$GAME_DIR"/er-quickload-system-quit-repro.txt "$GAME_DIR"/er-quickload-system-quit-load-switch.txt \ \
	"$GAME_DIR"/er-quickload-prove-movement.txt 2>/dev/null
# No GAME_DIR log sweep: `begin_fresh_run` drops `<name>.prev` when the live file is absent, and
# those are other runs' logs.
# Only the PIDs this run spawns are torn down.
win_pids_for() {
	tasklist.exe /FI "IMAGENAME eq $1" /FO CSV /NH 2>/dev/null |
		python3 -c "import sys,csv; print(' '.join(r[1] for r in csv.reader(sys.stdin) if len(r)>1 and r[1].isdigit()))"
}
PRE_ER_PIDS=" $(win_pids_for eldenring.exe) "
PRE_ME3_PIDS=" $(win_pids_for me3.exe) $(win_pids_for me3-launcher.exe) "

# Invoked only through the exit trap below, which shellcheck cannot see.
# shellcheck disable=SC2317,SC2329
cleanup() {
	local pid
	for pid in $(win_pids_for eldenring.exe); do
		[[ "$PRE_ER_PIDS" == *" $pid "* ]] || taskkill.exe /F /PID "$pid" >/dev/null 2>&1
	done
	for pid in $(win_pids_for me3.exe) $(win_pids_for me3-launcher.exe); do
		[[ "$PRE_ME3_PIDS" == *" $pid "* ]] || taskkill.exe /F /PID "$pid" >/dev/null 2>&1
	done
	rm -f "$GAME_DIR/er-quickload-measure-no-composite.txt" "$GAME_DIR/er-quickload-telemetry-only.txt" "$GAME_DIR/er-harness-drive-mode.txt" \
		"$GAME_DIR/er-harness-force-drive.txt" "$GAME_DIR/er-harness-probe-hold-id.txt" "$GAME_DIR/er-harness-os-input.txt" "$GAME_DIR/er-harness-native-quit.txt" 2>/dev/null
	# Only the path that created them; the A/B driver shares its .on markers across arms.
	[[ "${TEARDOWN_ON_TITLE_REBUILD:-0}" == "1" ]] &&
		rm -f "$GAME_DIR/er-oracle-title-binding.on" "$GAME_DIR/er-oracle-stream-overlap.on" "$GAME_DIR/er-oracle-dialog-active.on" 2>/dev/null
	[[ -f "$ARTIFACT_DIR/er-quickload.toml.bak" ]] && cp -f "$ARTIFACT_DIR/er-quickload.toml.bak" "$GAME_DIR/er-quickload.toml"
}
trap cleanup EXIT

echo "======================================================================"
echo "== LAUNCHING ELDEN RING (offline, me3) -- VANILLA agent-driven reload  =="
echo "==   telemetry-only product (no autoload) + harness FULL drive mode    =="
echo "==   harness drives: Continue -> play -> System->Quit -> Continue      =="
echo "==   pure APPDATA vanilla save (no redirect)   cap=${CAP_SECONDS}s     =="
echo "==   INPUT WILL BE DRIVEN (raw-pad taps) -- agent-owned bounded run    =="
echo "==   artifacts -> $ARTIFACT_DIR"
echo "======================================================================"

# RDC_CAPTURE=1: RenderDoc can hook only at D3D12 device creation (inject-after-boot fails, run62),
# so `renderdoccmd capture --opt-hook-children` wraps me3 -> me3-launcher -> eldenring. The telemetry
# DLL's trigger_capture fires at the slow reload frame (er-quickload-rdoc-slow-ms.txt). Boot is slower.
if [[ "${RDC_CAPTURE:-0}" == "1" ]]; then
	RDCMD="${RENDERDOCCMD:-/mnt/c/Program Files/RenderDoc/renderdoccmd.exe}"
	[[ -f "$RDCMD" ]] || fail "RDC_CAPTURE=1 but renderdoccmd.exe not found at '$RDCMD'"
	rm -f "$GAME_DIR"/er_cap_frame*.rdc
	[[ -f "$GAME_DIR/er-quickload-rdoc-slow-ms.txt" ]] || echo -n "15" >"$GAME_DIR/er-quickload-rdoc-slow-ms.txt"
	"$RDCMD" capture --opt-hook-children \
		--capture-file 'C:\SteamLibrary\steamapps\common\ELDEN RING\Game\er_cap_frame' \
		env "${LAUNCH_ENV_VARS[@]}" \
		"$ME3_BIN" --steam-dir "$ME3_STEAM_DIR" --windows-binaries-dir "$ME3_WINDOWS_BIN_DIR" \
		launch -g eldenring --online false -p "$PROFILE" \
		>"$ARTIFACT_DIR/me3-launch.log" 2>&1 &
else
	# From GAME_DIR: me3 resolves its launcher payload from a CWD-relative
	# target/x86_64-pc-windows-msvc/release when one exists (see me3_launch in me3-launch-lib.sh).
	# `--windows-binaries-dir` is a top-level option and must come before `launch`.
	(
		cd "$GAME_DIR" || exit 1
		env "${LAUNCH_ENV_VARS[@]}" \
			"$ME3_BIN" --steam-dir "$ME3_STEAM_DIR" --windows-binaries-dir "$ME3_WINDOWS_BIN_DIR" \
			launch -g eldenring --online false -p "$PROFILE" >"$ARTIFACT_DIR/me3-launch.log" 2>&1
	) &
fi

if [[ "${TEARDOWN_ON_TITLE_REBUILD:-0}" == "1" ]]; then
	# Tear down as soon as the decisive oracle (the dialog+0xb78 title-binding at the warm title after
	# quit) is captured. The oracle streams are append-only, so stale ones are swept first.
	: >"$GAME_DIR/er-oracle-title-binding.on"
	: >"$GAME_DIR/er-oracle-stream-overlap.on"
	: >"$GAME_DIR/er-oracle-dialog-active.on"
	rm -f "$GAME_DIR"/er-oracle-title-binding.jsonl "$GAME_DIR"/er-oracle-stream-overlap.jsonl "$GAME_DIR"/er-oracle-dialog-active.jsonl 2>/dev/null
	WATCH_MAX="$CAP_SECONDS"
	[[ "$WATCH_MAX" -gt 180 ]] && WATCH_MAX=180 # clamp the backstop small (not the 300s runtime cap)
	python3 "$REPO_ROOT/scripts/wait-title-rebuild-teardown.py" \
		--game-dir "$GAME_DIR" \
		--artifact-dir "$ARTIFACT_DIR" \
		--max-seconds "$WATCH_MAX" \
		--feature "${TEARDOWN_FEATURE:-title-binding}"
	RC=$?
else
	python3 "$REPO_ROOT/scripts/capture-samechar-3x.py" \
		--game-dir "$GAME_DIR" \
		--artifact-dir "$ARTIFACT_DIR" \
		--max-seconds "$CAP_SECONDS" \
		--report "$ARTIFACT_DIR/vanilla-reload-report.md" \
		--observe-only --observe-seconds "$OBSERVE_SECONDS"
	RC=$?
fi

# Fallback for when the env did not survive me3 -> Proton.
[[ -f "$ARTIFACT_DIR/er-input-harness.log" ]] ||
	{ [[ -f "$GAME_DIR/er-input-harness.log" ]] && cp -f "$GAME_DIR/er-input-harness.log" "$ARTIFACT_DIR/er-input-harness.log"; }
[[ -f "$ARTIFACT_DIR/er-reload-trace.log" ]] ||
	{ [[ -f "$GAME_DIR/er-reload-trace.log" ]] && cp -f "$GAME_DIR/er-reload-trace.log" "$ARTIFACT_DIR/er-reload-trace.log"; }
{
	echo "git_head: $(git -C "$REPO_ROOT" rev-parse --short HEAD 2>/dev/null || echo '?')"
	for d in er_quickload.dll er_reload_trace.dll er_input_harness.dll er_telemetry.dll; do
		f="$REPO_ROOT/target/x86_64-pc-windows-msvc/release/$d"
		[[ -f "$f" ]] && echo "$d: mtime=$(date -r "$f" +%Y%m%d-%H%M%S) sha=$(sha256sum "$f" | cut -c1-16)"
	done
} >"$ARTIFACT_DIR/dll-versions.txt"

echo "== vanilla capture done rc=$RC ; artifacts in $ARTIFACT_DIR =="
exit "$RC"
