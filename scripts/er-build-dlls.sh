#!/usr/bin/env bash
# Build named ME3 shells and record what they were built from.
#
# Why this exists rather than a bare cargo call
# ---------------------------------------------
# `cargo xwin build --release --target x86_64-pc-windows-msvc` honours
#     default-members = ["crates/er-quickload"]
# so it builds only the product and exits 0 in a fraction of a second having compiled none of
# the other fifteen shells. That is indistinguishable from a successful incremental build,
# and the stale DLL from last week stays exactly where it was. So every package is named with
# an explicit `-p`, taken from scripts/me3-dll-list.py (the single source of truth for which
# cdylibs this workspace ships, including the four whose artifact name is not the package name
# with dashes swapped for underscores).
#
# Provenance is written here because it cannot be reconstructed afterwards: proving a DLL came
# from a given source tree needs a content hash taken while that tree was the one being
# compiled. scripts/er-run-branch.py refuses to launch an artifact without it.
#
# A shell's fetched files (scripts/me3-dll-list.py --fetched, today er-cel-shade's
# dxcompiler.dll) are fetched beside it after the build and required: the build fails without
# them. The first fetch on a machine downloads 32 MB; later ones copy the machine's cache.
#
# Usage:
#   scripts/er-build-dlls.sh er-quickload er-armament-icons     # named packages
#   scripts/er-build-dlls.sh --all                               # every shipped shell
#   scripts/er-build-dlls.sh --closure closure.json              # packages from a closure
#
# A cold cross-compile takes minutes -- run this detached, not in a foreground shell.
set -euo pipefail

REPO_ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

# The heaviest thing this repo does: yield first.
# shellcheck source=lib/cpu-courtesy.sh
# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
. "$REPO_ROOT/scripts/lib/cpu-courtesy.sh"
cpu_courtesy er-build-dlls

# The provenance hash must not be taken while `scripts/prove-gate-positive-controls.py` has tracked
# files mutated (on 2026-09-20 that poisoned all 29 records). The lock is check.sh's machine-wide
# one, taken shared (coexisting with `check.sh --stage` and other builds); the prover takes it
# exclusive. Every worktree is a separate checkout, so a per-checkout lock would guard nothing.
_build_lock="${XDG_RUNTIME_DIR:-/tmp}/er-mods-rs-check-sh.lock"
if command -v flock >/dev/null 2>&1; then
	exec 8<>"$_build_lock" || true
	if ! flock -n -s 8; then
		printf 'er-build-dlls: REFUSED -- something holds %s exclusively.\n' "$_build_lock" >&2
		printf '  The provenance this records is a hash of the working tree, and an exclusive\n' >&2
		printf '  holder (scripts/prove-gate-positive-controls.py, or a whole-suite check.sh)\n' >&2
		printf '  is either editing that tree or reading it. Wait for it, then build.\n' >&2
		exit 1
	fi
fi

TARGET="${ER_BUILD_TARGET:-x86_64-pc-windows-msvc}"
PROFILE_DIR="$REPO_ROOT/target/$TARGET/release"

usage() { sed -n '2,28p' "$0" | sed 's/^# \{0,1\}//'; }

packages=()
case "${1:-}" in
  -h|--help) usage; exit 0 ;;
  --all)
    mapfile -t packages < <(python3 "$REPO_ROOT/scripts/me3-dll-list.py" --pairs | cut -d: -f1)
    ;;
  --closure)
    [[ -f "${2:-}" ]] || { echo "er-build-dlls: no such closure file: ${2:-}" >&2; exit 1; }
    mapfile -t packages < <(python3 -c "
import json,sys
print('\n'.join(json.load(open(sys.argv[1]))['packages']))" "$2")
    ;;
  "")
    echo "er-build-dlls: name at least one package, or pass --all / --closure FILE" >&2
    exit 1
    ;;
  *) packages=("$@") ;;
esac

if [[ ${#packages[@]} -eq 0 ]]; then
  echo "er-build-dlls: nothing to build" >&2
  exit 1
fi

# package -> artifact stem, from the same array (four crates override [lib] name).
declare -A artifact_of
while IFS=: read -r pkg artifact; do
  artifact_of["$pkg"]="$artifact"
done < <(python3 "$REPO_ROOT/scripts/me3-dll-list.py" --pairs)

cargo_args=()
for pkg in "${packages[@]}"; do
  [[ -n "${artifact_of[$pkg]:-}" ]] || {
    echo "er-build-dlls: '$pkg' is not an ME3-loadable shell (see scripts/me3-dll-list.py --pairs)" >&2
    exit 1
  }
  cargo_args+=(-p "$pkg")
done

# Executables a shell needs beside it (scripts/me3-dll-list.py `COMPANIONS`), built in the same cargo
# call because cargo never builds a dependency's [[bin]], and attested like the shells.
companion_pkgs=()
companion_files=()
while IFS=: read -r shell companion file; do
  for pkg in "${packages[@]}"; do
    [[ "$pkg" == "$shell" ]] || continue
    companion_pkgs+=("$companion")
    companion_files+=("$file")
    cargo_args+=(-p "$companion")
  done
done < <(python3 "$REPO_ROOT/scripts/me3-dll-list.py" --companions)

echo "er-build-dlls: building ${#packages[@]} package(s): ${packages[*]}${companion_pkgs[*]:+ (with ${companion_pkgs[*]})}"
( cd "$REPO_ROOT" && cargo xwin build --release --target "$TARGET" "${cargo_args[@]}" )

status=0
for pkg in "${packages[@]}"; do
  dll="$PROFILE_DIR/${artifact_of[$pkg]}.dll"
  if [[ ! -f "$dll" ]]; then
    echo "er-build-dlls: BUILD REPORTED SUCCESS BUT $dll DOES NOT EXIST ($pkg)" >&2
    status=1
    continue
  fi
  python3 "$REPO_ROOT/scripts/er-dll-provenance.py" write --package "$pkg" --artifact "$dll"
done
for i in "${!companion_pkgs[@]}"; do
  file="$PROFILE_DIR/${companion_files[$i]}"
  if [[ ! -f "$file" ]]; then
    echo "er-build-dlls: BUILD REPORTED SUCCESS BUT $file DOES NOT EXIST (${companion_pkgs[$i]})" >&2
    status=1
    continue
  fi
  python3 "$REPO_ROOT/scripts/er-dll-provenance.py" write --package "${companion_pkgs[$i]}" --artifact "$file"
done

# Files a shell needs that nobody here builds (scripts/me3-dll-list.py `FETCHED`, e.g.
# dxcompiler.dll), fetched from the pinned release or the machine's cache and then required:
# without it er_cel_shade.dll loads and compiles nothing.
while IFS=: read -r shell fetched_file script; do
  for pkg in "${packages[@]}"; do
    [[ "$pkg" == "$shell" ]] || continue
    echo "er-build-dlls: $shell needs $fetched_file beside it; fetching with scripts/$script"
    if ! python3 "$REPO_ROOT/scripts/$script" --dest "$PROFILE_DIR" ||
       ! python3 "$REPO_ROOT/scripts/$script" --check --require --dest "$PROFILE_DIR"; then
      echo "er-build-dlls: $shell WAS BUILT BUT $PROFILE_DIR/$fetched_file IS NOT THE PINNED FILE OR IS MISSING;" >&2
      echo "  $shell cannot work without it. The lines above say why; fetch it with" >&2
      echo "  python3 $REPO_ROOT/scripts/$script --dest $PROFILE_DIR" >&2
      status=1
    fi
  done
done < <(python3 "$REPO_ROOT/scripts/me3-dll-list.py" --fetched)

exit "$status"
