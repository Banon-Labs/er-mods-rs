#!/usr/bin/env bash
# Elden Ring through Proton with no me3: no mod host, no dearxan, no asset hooks, no natives.
#
# A diagnostic launcher for telling a game or Proton failure apart from one me3 brings in. It runs
# the command me3 0.11.0 logged for its own launches (run br-20261202-163230-6d4a's
# `injector_command`), with eldenring.exe where me3 puts me3-launcher.exe: the Steam Linux Runtime
# entry point, then Proton's `waitforexitandrun`. eldenring.exe directly, never
# start_protected_game.exe, so it is offline (AGENTS.md, "Elden Ring launch, bundle and save
# boundaries").
#
#   bash scripts/er-run-direct-no-me3.sh [LOG_DIR]
#
# LOG_DIR (default: a fresh directory under ${TMPDIR:-/tmp}) receives Proton's log, with
# WINEDEBUG=+loaddll,+mmdevapi unless WINEDEBUG is already set.
set -euo pipefail
SCRIPTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
STEAM="${ME3_STEAM_DIR:-$HOME/.local/share/Steam}"
COMMON="$STEAM/steamapps/common"
GAME="$COMMON/ELDEN RING/Game"
PROTON_DIR="${ER_PROTON_DIR:-$COMMON/Proton - Experimental}"
RUNTIME_DIR="${ER_STEAM_RUNTIME_DIR:-$COMMON/SteamLinuxRuntime_4}"
LOG_DIR="${1:-$(mktemp -d "${TMPDIR:-/tmp}/er-direct-no-me3.XXXXXX")}"
mkdir -p "$LOG_DIR"
for need in "$GAME/eldenring.exe" "$PROTON_DIR/proton" "$RUNTIME_DIR/_v2-entry-point"; do
    [[ -e "$need" ]] || { echo "er-run-direct-no-me3: missing $need" >&2; exit 2; }
done
echo "er-run-direct-no-me3: proton log in $LOG_DIR"
cd "$GAME"
export STEAM_COMPAT_APP_ID=1245620
export STEAM_COMPAT_CLIENT_INSTALL_PATH="$STEAM"
export STEAM_COMPAT_DATA_PATH="$STEAM/steamapps/compatdata/1245620"
export STEAM_COMPAT_INSTALL_PATH="$COMMON/ELDEN RING"
export STEAM_COMPAT_LIBRARY_PATHS="$STEAM"
export STEAM_COMPAT_MOUNTS="/home:"
export STEAM_COMPAT_TOOL_PATH="$PROTON_DIR:$RUNTIME_DIR"
export SteamAppId=1245620 SteamGameId=1245620 SteamOverlayGameId=1245620
export PROTON_LOG=1 PROTON_LOG_DIR="$LOG_DIR" WINEDEBUG="${WINEDEBUG:-+loaddll,+mmdevapi}"
# Every allowed CPU, not the caller's: a game on the agent's narrowed mask dies in Wwise init.
# shellcheck source=scripts/er-cpu-affinity.sh
source "$SCRIPTS_DIR/er-cpu-affinity.sh"
er_widen_affinity
exec"$RUNTIME_DIR/_v2-entry-point" --verb=waitforexitandrun -- \
    "$PROTON_DIR/proton" waitforexitandrun "$GAME/eldenring.exe"
