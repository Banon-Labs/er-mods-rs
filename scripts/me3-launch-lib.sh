# shellcheck shell=bash
# er-artifact-redirect: library
# The ER_QUICKLOAD_*_PATH redirects belong to each caller (audited per caller by
# `scripts/er-artifact-redirect-audit.py`); a list here would silently override theirs.
#
# Shared me3 launch helpers; me3 is the only supported loader for er_quickload.dll. Source this
# file; callers own artifact dirs, env, backgrounding and teardown. me3 launches
# Game/eldenring.exe through the Steam compat tool, never a Steam AppID/URL form or the EAC
# launcher.

# shellcheck source=scripts/user-runtime-gate.sh
# shellcheck disable=SC1091
source "${REPO_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}/scripts/user-runtime-gate.sh"
# shellcheck source=scripts/er-cpu-affinity.sh
# shellcheck disable=SC1091
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/er-cpu-affinity.sh"

ME3_BIN="${ME3_BIN:-$HOME/.local/bin/me3}"
# me3 auto-detects the flatpak Steam on this machine but Elden Ring lives in the host
# library -- always pin the host Steam dir.
ME3_STEAM_DIR="${ME3_STEAM_DIR:-$HOME/.local/share/Steam}"
ME3_WINDOWS_BIN_DIR="${ME3_WINDOWS_BIN_DIR:-$HOME/.local/share/me3/windows-bin}"
ME3_LOG_DIR="${ME3_LOG_DIR:-$HOME/.local/share/me3/logs}"

# Validate the me3 installation and that me3 can resolve a Proton compat tool for
# Elden Ring. me3 resolves strictly: per-app CompatToolMapping (config.vdf) -> global
# "0" mapping -> its hardcoded per-game default (proton_8 for Elden Ring, me3 0.11.0
# crates/mod-protocol/src/game.rs); there is no me3-side override. Returns non-zero
# with guidance on stderr instead of burning a launch.
me3_preflight() {
  local launch_scope="${1:-full-product}"
  [[ -x "$ME3_BIN" ]] || { echo "me3-launch-lib: missing me3 binary: $ME3_BIN" >&2; return 2; }
  [[ -f "$ME3_WINDOWS_BIN_DIR/me3-launcher.exe" ]] || { echo "me3-launch-lib: missing $ME3_WINDOWS_BIN_DIR/me3-launcher.exe" >&2; return 2; }
  [[ -f "$ME3_WINDOWS_BIN_DIR/me3_mod_host.dll" ]] || { echo "me3-launch-lib: missing $ME3_WINDOWS_BIN_DIR/me3_mod_host.dll" >&2; return 2; }
  python3 - "$ME3_STEAM_DIR" <<'PY'
import os
import re
import sys

steam = sys.argv[1]
cfg_path = os.path.join(steam, "config/config.vdf")
try:
    cfg = open(cfg_path, encoding="utf-8", errors="replace").read()
except OSError:
    print(f"me3-launch-lib: cannot read {cfg_path}", file=sys.stderr)
    sys.exit(1)
i = cfg.find('"CompatToolMapping"')
seg = cfg[i:i + 20000] if i >= 0 else ""
tools = dict(re.findall(r'"(\d+)"\s*\{[^{}]*?"name"\s*"([^"]*)"', seg))
name = tools.get("1245620") or tools.get("0")
if name:
    print(f"me3-launch-lib: compat tool resolves -> {name}")
    sys.exit(0)
if os.path.exists(os.path.join(steam, "steamapps/appmanifest_2348590.acf")):
    print("me3-launch-lib: no Steam mapping; me3's hardcoded proton_8 fallback is installed")
    sys.exit(0)
print(
    "me3-launch-lib: me3 cannot resolve a Proton compat tool for Elden Ring "
    "(no CompatToolMapping for 1245620 or global default; Proton 8 fallback not installed). "
    "Fix once in the running Steam client: ELDEN RING -> Properties -> Compatibility -> "
    "force 'Proton Experimental'.",
    file=sys.stderr,
)
sys.exit(1)
PY
  me3_launch_gate "$launch_scope" || return 2
}

# Refuse a launch whose changed code path has never been shown to execute, checked offline against
# existing recordings by `scripts/er-launch-gate.py` (fail-closed). ER_LAUNCH_GATE_SKIP=1 is for a
# launch that validates no code path; the skip is logged so the run is never cited as proof.
me3_launch_gate() {
  local launch_scope="${1:-full-product}"
  if [[ "${ER_LAUNCH_GATE_SKIP:-0}" == "1" ]]; then
    echo "me3-launch-lib: launch gate SKIPPED by ER_LAUNCH_GATE_SKIP=1 -- this run is not validation evidence" >&2
    return 0
  fi
  local repo_root
  repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
  local gate="$repo_root/scripts/er-launch-gate.py"
  if [[ ! -f "$gate" ]]; then
    echo "me3-launch-lib: launch gate missing at $gate -- refusing to launch" >&2
    return 2
  fi
  python3 "$gate" --scope "$launch_scope" || return 2
}

# me3_write_profile PROFILE_PATH DLL_PATH [EXTRA_NATIVE_PATH]
# Writes a v1 ModProfile loading DLL_PATH as a native. DLL_PATH may be absolute
# (per-run artifact copies) or relative (resolved against the profile's directory --
# used by the relocatable release payload). EXTRA_NATIVE_PATH (optional) is emitted as
# an additional native before the DLL: seamless-mode probes load the installed
# SeamlessCoop/ersc.dll in place by absolute path, never copied or staged.
me3_write_profile() {
  local profile_path="$1" dll_path="$2" extra_native="${3:-}"
  cat > "$profile_path" <<EOF
profileVersion = "v1"

[[supports]]
game = "eldenring"
EOF
  if [[ -n "$extra_native" ]]; then
    cat >> "$profile_path" <<EOF

[[natives]]
path = '$extra_native'
EOF
  fi
  cat >> "$profile_path" <<EOF

[[natives]]
path = '$dll_path'
EOF
}

# me3_write_telemetry_only_profile PROFILE_PATH TELEMETRY_DLL_PATH
# Writes a v1 ModProfile that loads only the standalone er_telemetry.dll (the
# read-side telemetry-only DLL from crates/er-telemetry). Runs alone -- no
# product DLL, no hooks -- so it emits er-telemetry-standalone.json from RAM/PE
# reads only. Build the DLL with:
#   cargo xwin build --release --target x86_64-pc-windows-msvc -p er-telemetry
# -> target/x86_64-pc-windows-msvc/release/er_telemetry.dll
me3_write_telemetry_only_profile() {
  local profile_path="$1" telemetry_dll="$2"
  cat > "$profile_path" <<EOF
profileVersion = "v1"

[[supports]]
game = "eldenring"

[[natives]]
path = '$telemetry_dll'
EOF
}

# me3_append_native PROFILE_PATH DLL_PATH
# Appends one additional [[natives]] block to an existing profile. Used to add the
# standalone er_telemetry.dll as a 4th native alongside the product +
# reload-trace + input-harness DLLs (companion DLLs are enabled purely by presence
# in the profile; product must be listed first so its er_effects_union_register_2720
# export is mapped before companions resolve it).
me3_append_native() {
  local profile_path="$1" dll_path="$2"
  cat >> "$profile_path" <<EOF

[[natives]]
path = '$dll_path'
EOF
}

# me3_launch PROFILE_PATH -- runs me3 launch in the foreground of the caller's shell.
# The caller decides env, redirection, and backgrounding; the me3 CLI stays alive as
# the launch owner for the lifetime of the game.
me3_launch() {
  local profile_path="$1"
  require_user_runtime_go || return $?
  # me3 resolves me3-launcher.exe/me3_mod_host.dll from a CWD-relative
  # target/x86_64-pc-windows-msvc/release when one exists, and the run dies silently in the
  # compat tool. Callers cd to GAME_DIR first.
  if [[ -d "$PWD/target/x86_64-pc-windows-msvc/release" ]]; then
    echo "me3-launch-lib: refusing to launch from $PWD -- CWD contains target/x86_64-pc-windows-msvc/release, which hijacks me3's launcher payload resolution; cd to GAME_DIR first" >&2
    return 2
  fi
  # `--windows-binaries-dir` names the directory me3_preflight checked, so the cwd cannot choose
  # one (measured 2026-10-22: from the repo root me3 took target/ and hung in wait_for_partner).
  # It is a top-level option: after `launch` me3 rejects it as an unexpected argument.
  # Every allowed CPU, not the caller's: a game on the agent's narrowed mask dies in Wwise init
  # (scripts/er-cpu-affinity.sh).
  er_widen_affinity || return 2
  "$ME3_BIN" --steam-dir "$ME3_STEAM_DIR" --windows-binaries-dir "$ME3_WINDOWS_BIN_DIR" launch -g eldenring -p "$profile_path"
}

# Fail closed if a leftover LazyLoader proxy is still active in GAME_DIR: an me3 native
# plus a dinput8 chainload would double-load the DLL (two modules, two DllMains).
me3_require_no_lazyloader() {
  local game_dir="$1"
  if [[ -f "$game_dir/dinput8.dll" ]]; then
    echo "me3-launch-lib: $game_dir/dinput8.dll is present (LazyLoader proxy) -- refusing the double-load run; LazyLoader was removed 2026-07-04, delete or stage away the proxy" >&2
    return 2
  fi
  return 0
}
