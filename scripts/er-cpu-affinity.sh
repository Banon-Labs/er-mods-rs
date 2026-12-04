#!/usr/bin/env bash
# shellcheck shell=bash
# Widen this shell's CPU affinity to every CPU its cgroup allows, so Elden Ring started from it
# never inherits a narrowed mask. Source it, then call `er_widen_affinity` right before the
# command that starts me3, ~/Elden/launch.sh or Proton.
#
# Why (measured 2026-12-02): the Claude Code process runs pinned to CPUs 6,7,14,15 (0xc0c0) so heavy
# agent runs stay on few cores, and every game launched from it inherited that mask. Wine refuses a
# SetThreadAffinityMask mask that is not a subset of the process mask (ERROR_INVALID_PARAMETER,
# scripts/proton-affinity-probe.rs) while still reporting 16 CPUs; Wwise's thread creation
# (eldenring.exe 1.17.2 0x14228bcc3 / 0x1422a55b2) takes that as failure, MOSoundManager::Initialize
# fails and the game asserts at MoWwiseMan.cpp line 0x373 about 9 s in. The same launch under
# `taskset -c 0-15` booted (run br-20261202-165344-ba61).
#
#   bash scripts/er-cpu-affinity.sh --selftest

# The CPU list (kernel list format, e.g. "0-15") of the nearest cgroup that has the cpuset
# controller, walking up from this process's own cgroup; the online CPUs when none has it.
er_allowed_cpus() {
  local rel dir cpus
  rel="$(sed -n 's/^0:://p' /proc/self/cgroup 2>/dev/null || true)"
  if [[ -n "$rel" ]]; then
    dir="/sys/fs/cgroup${rel%/}"
    while :; do
      if [[ -r "$dir/cpuset.cpus.effective" ]]; then
        cpus="$(<"$dir/cpuset.cpus.effective")"
        if [[ -n "$cpus" ]]; then
          printf '%s\n' "$cpus"
          return 0
        fi
      fi
      [[ "$dir" == /sys/fs/cgroup || "$dir" != /sys/fs/cgroup/* ]] && break
      dir="${dir%/*}"
    done
  fi
  cat /sys/devices/system/cpu/online
}

# Set the current (sub)shell's affinity to er_allowed_cpus; every command it starts after this
# inherits it. $BASHPID, not $$: inside `( ... ) &` the subshell is the process that will exec me3.
er_widen_affinity() {
  local cpus
  cpus="$(er_allowed_cpus)" || return 1
  if ! command -v taskset >/dev/null 2>&1; then
    echo "er-cpu-affinity: taskset (util-linux) not found; cannot widen CPU affinity to $cpus" >&2
    return 1
  fi
  taskset -pc "$cpus" "$BASHPID" >/dev/null || {
    echo "er-cpu-affinity: taskset -pc $cpus $BASHPID failed" >&2
    return 1
  }
}

_er_cpu_affinity_selftest() {
  local ok=0 allowed first got self
  self="${BASH_SOURCE[0]}"
  allowed="$(er_allowed_cpus)"
  first="${allowed%%[-,]*}"
  echo "  allowed CPUs: $allowed; narrowing the test shells to CPU $first"
  got="$(taskset -c "$first" bash -c 'source "$1"; er_widen_affinity; sed -n "s/^Cpus_allowed_list:[[:space:]]*//p" /proc/self/status' _ "$self")"
  if [[ "$got" == "$allowed" ]]; then
    echo "  ok   a shell narrowed to CPU $first starts children on $got"
  else
    echo "  FAIL a shell narrowed to CPU $first starts children on '$got', want '$allowed'"
    ok=1
  fi
  got="$(taskset -c "$first" bash -c 'source "$1"; ( er_widen_affinity; sed -n "s/^Cpus_allowed_list:[[:space:]]*//p" /proc/self/status )' _ "$self")"
  if [[ "$got" == "$allowed" ]]; then
    echo "  ok   a subshell widens itself, not only its parent (\$BASHPID)"
  else
    echo "  FAIL a subshell's children run on '$got', want '$allowed'"
    ok=1
  fi
  echo "selftest: $([[ $ok == 0 ]] && echo PASS || echo FAIL)"
  return "$ok"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  case "${1:-}" in
    --selftest) _er_cpu_affinity_selftest; exit $? ;;
    *) echo "usage: bash ${BASH_SOURCE[0]} --selftest   (otherwise source it)" >&2; exit 2 ;;
  esac
fi
