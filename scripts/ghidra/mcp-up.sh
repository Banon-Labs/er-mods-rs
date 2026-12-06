#!/usr/bin/env bash
# Bring up the Ghidra MCP daemon on one ELDEN RING build's project and validate it.
#
#   scripts/ghidra/mcp-up.sh 1162              # named 1.16.2 runtime dump, :8765
#   scripts/ghidra/mcp-up.sh 1170              # 1.17.0 runtime dump (no names), :8767
#   scripts/ghidra/mcp-up.sh 2720              # deobf-native 2.7.2.0 project, :8768
#   scripts/ghidra/mcp-up.sh 1170 --port 8769  # another port; the validation follows it
#   scripts/ghidra/mcp-up.sh --selftest        # the build table and argument handling, no daemon
#
# 1162 and 1170 are meant to run at the same time, so the same question can be asked of both
# images in one session. :8766 is deliberately not used by any build: it belongs to an unrelated
# DarkSoulsII.exe daemon on this machine, and taking it would collide with a live user session.
#
# Every build needs Ghidra 12.1.2, not 12.1: 12.1 cannot read a 1.16.2-or-newer gzf (x86 language
# V4.7+; bd 1162-gzf-needs-ghidra-1212-not-121-2026-07-20). The install is `$GHIDRA_INSTALL_DIR`,
# else the first of $HOME/tools, /mnt/d/ghidra and /opt that has one; the $HOME/tools copy is the
# live one (/mnt/d is unmounted on this machine). The project directory and name come from the
# table below, overridable with GHIDRA_PROJ_DIR / GHIDRA_PROJ_NAME, and the port with
# GHIDRA_MCP_PORT or --port. The daemon itself is mcp-ghidra-daemon.sh; this wrapper starts it,
# waits for its ready heartbeat, and pings it so callers get one lock-free MCP endpoint
# (bd prefer-ghidra-mcp-daemon-over-perquery-headless-to-avoid-lock).
#
# Projects:
#   1162  $HOME/ghidra_maporch/proj1162 ermaporch1162. Survives only as this imported project;
#         its gzf no longer exists here, so it cannot be re-imported (docs/agents/ghidra.md).
#   1170  $HOME/ghidra_maporch/proj1170 ermaporch1170, from scripts/ghidra/import-runtime-gzf.sh
#         --gzf ~/pc_eldenring_runtime.1.17.0.exe.gzf --proj-dir ~/ghidra_maporch/proj1170
#         --proj-name ermaporch1170
#   2720  $HOME/ghidra_maporch/proj-deobf-2720 erdeobf2720, from scripts/ghidra/import-deobf.sh.
#         Not imported yet as of 2026-12-05 (docs/plans/retire-old-re-inputs.md), so this build
#         refuses with the import command until it is.
set -uo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# build -> "project dir|project name|port|decompiler smoke address|import hint"
build_row() {
	case "$1" in
	1162) echo "$HOME/ghidra_maporch/proj1162|ermaporch1162|8765|1406793d0|the gzf is gone; this project cannot be re-imported" ;;
	1170) echo "$HOME/ghidra_maporch/proj1170|ermaporch1170|8767||scripts/ghidra/import-runtime-gzf.sh --gzf ~/pc_eldenring_runtime.1.17.0.exe.gzf --proj-dir @DIR@ --proj-name @NAME@" ;;
	2720) echo "$HOME/ghidra_maporch/proj-deobf-2720|erdeobf2720|8768||scripts/ghidra/import-deobf.sh" ;;
	*) return 1 ;;
	esac
}

selftest() {
	local fails=0 row
	check() { [[ "$2" == "$3" ]] || { echo "selftest FAIL $1: got '$2', want '$3'"; fails=$((fails + 1)); }; }
	row="$(build_row 1162)"; check "1162 project" "${row%%|*}" "$HOME/ghidra_maporch/proj1162"
	check "1162 port" "$(cut -d'|' -f3 <<<"$row")" "8765"
	check "1162 smoke" "$(cut -d'|' -f4 <<<"$row")" "1406793d0"
	row="$(build_row 1170)"; check "1170 name" "$(cut -d'|' -f2 <<<"$row")" "ermaporch1170"
	check "1170 port" "$(cut -d'|' -f3 <<<"$row")" "8767"
	row="$(build_row 2720)"; check "2720 name" "$(cut -d'|' -f2 <<<"$row")" "erdeobf2720"
	check "2720 port is not the DS2 daemon's" "$(cut -d'|' -f3 <<<"$row")" "8768"
	build_row 1171 >/dev/null; check "unknown build refused" "$?" "1"
	local b
	for b in 1162 1170 2720; do
		[[ "$(cut -d'|' -f3 <<<"$(build_row "$b")")" != 8766 ]] || { echo "selftest FAIL $b takes :8766"; fails=$((fails + 1)); }
	done
	check "--port is read out of the daemon args" "$(parse_port 8765 --readonly --port 8769)" "8769"
	check "no --port keeps the table port" "$(parse_port 8767 --readonly)" "8767"
	echo "selftest: $fails failure(s)"
	return $((fails > 0))
}

# The port the daemon will listen on: the last `--port N` in the pass-through args, else $1.
parse_port() {
	local port="$1"; shift
	while [[ $# -gt 0 ]]; do
		[[ "$1" == "--port" && $# -ge 2 ]] && { port="$2"; shift; }
		shift
	done
	echo "$port"
}

[[ "${1:-}" == "--selftest" ]] && { selftest; exit $?; }
BUILD="${1:-}"
ROW="$(build_row "$BUILD")" || { echo "usage: $0 1162|1170|2720 [daemon args] (or --selftest)" >&2; exit 2; }
shift
IFS='|' read -r TABLE_DIR TABLE_NAME TABLE_PORT SMOKE IMPORT_HINT <<<"$ROW"

if [[ -z "${GHIDRA_INSTALL_DIR:-}" ]]; then
	for c in "$HOME/tools/ghidra_12.1.2_PUBLIC" /mnt/d/ghidra/ghidra_12.1.2_PUBLIC /opt/ghidra_12.1.2_PUBLIC; do
		[[ -x "$c/support/analyzeHeadless" ]] && { GHIDRA_INSTALL_DIR="$c"; break; }
	done
fi
export GHIDRA_INSTALL_DIR="${GHIDRA_INSTALL_DIR:-$HOME/tools/ghidra_12.1.2_PUBLIC}"
export JAVA_HOME="${JAVA_HOME:-/usr/lib/jvm/java-21-openjdk-amd64}"
PROJ_DIR="${GHIDRA_PROJ_DIR:-$TABLE_DIR}"
PROJ_NAME="${GHIDRA_PROJ_NAME:-$TABLE_NAME}"
PORT="$(parse_port "${GHIDRA_MCP_PORT:-$TABLE_PORT}" "$@")"

[[ -x "$GHIDRA_INSTALL_DIR/support/analyzeHeadless" ]] || {
	echo "12.1.2 analyzeHeadless not found under $GHIDRA_INSTALL_DIR" >&2; exit 2; }
[[ -f "$PROJ_DIR/$PROJ_NAME.gpr" ]] || {
	echo "$BUILD project not found: $PROJ_DIR/$PROJ_NAME.gpr" >&2
	HINT="${IMPORT_HINT//@DIR@/$PROJ_DIR}"
	echo "import it first: ${HINT//@NAME@/$PROJ_NAME}" >&2
	exit 2; }

bash "$REPO/scripts/ghidra/mcp-ghidra-daemon.sh" start \
	--proj-dir "$PROJ_DIR" --proj-name "$PROJ_NAME" --port "$PORT" "$@"

# Per-port log, matching the daemon's own naming (8765 keeps the legacy unsuffixed name).
SUF=""; [[ "$PORT" != "8765" ]] && SUF="-$PORT"
LOG="$HOME/ghidra_maporch/mcp/daemon${SUF}.log"

# Loading a multi-GB project exceeds the daemon's own 30s ready wait, so block event-driven on its
# ready heartbeat in bounded 30s segments (per-op 30s cap). No polling sleeps. Bail early on failed.
for _ in 1 2 3 4 5 6 7 8; do
	timeout 30 grep -m1 "MCP_HEADLESS: READY" <(tail -F -n +1 "$LOG" 2>/dev/null) >/dev/null 2>&1 && break
	grep -q "MCP_HEADLESS: FAILED" "$LOG" 2>/dev/null && break
done

if python3 "$REPO/scripts/ghidra/mcp_query.py" ping --port "$PORT" >/dev/null 2>&1; then
	echo "== MCP daemon READY on :$PORT =="
	# getContext names the program, which is the check that matters: a wrong-project daemon answers
	# every query confidently and wrongly. Confirm it names the build before trusting it.
	python3 "$REPO/scripts/ghidra/mcp_query.py" getContext --port "$PORT"
	if [[ -n "$SMOKE" ]]; then
		# Decompiler smoke: a fresh/copied install can lose +x on the native `decompile` binary,
		# which fails all decompiles while other queries work. The daemon start self-heals the
		# bits (fix_native_exec_bits in mcp-ghidra-daemon.sh); this proves end-to-end decompiled C.
		if python3 "$REPO/scripts/ghidra/mcp_query.py" getDecompiledCode \
				--params "{\"address\":\"$SMOKE\"}" --port "$PORT" 2>/dev/null \
				| python3 -c 'import sys,json; r=json.load(sys.stdin).get("result",""); sys.exit(0 if isinstance(r,str) and "{" in r and "failed" not in r.lower() else 1)'; then
			echo "== decompiler OK =="
		else
			echo "== WARNING: decompiler smoke FAILED (check exec bits on Ghidra/Features/Decompiler/os/linux_x86_64/decompile) ==" >&2
		fi
	fi
	exit 0
fi
echo "== daemon did not answer ping on :$PORT; see $LOG ==" >&2
exit 1
