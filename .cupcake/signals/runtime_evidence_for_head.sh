#!/usr/bin/env bash
# Cupcake signal: runtime_evidence_for_head
#
# Consumed by:
#   * git_require_runtime_evidence (PreToolUse/Bash): refuses `git push` when the commits being
#     pushed change code that runs inside ELDEN RING and no run has produced evidence since.
#
# What it emits, one line, one word:
#
#   `OK`         a run executed this code: a DLL log names the tip on its own `build git=` line,
#                or names a commit the tip adds no cargo work on top of.
#   `MISSING`    no run did. This is the case that denies.
#   `NOTRUNTIME` the commits about to be pushed touch no crate that ships in a DLL, so there is
#                nothing for a run to prove. Never denies.
#   `UNKNOWN`    the signal could not measure (no git, no log directory, unreadable, too slow), or
#                the command is not a push. Never denies: a guard that cannot see must not invent
#                a verdict, and the pre-push hook plus CI still stand behind it.
#
# One word, no fields: the sentence for the refusal is the sibling signal `runtime_evidence_note`.
# (The policy must not use `sprintf`, which cupcake's wasm runtime does not implement.)
#
# Which logs count, and what `+dirty` means, is decided by `scripts/er-runtime-evidence.py`, which
# reads the run root and the game directory (a `~/Elden/launch.sh` run writes only to the latter).
# Which repository is pushed is decided by `scripts/cupcake_push_target_repo.py` from the pending
# event on stdin, since `cd <worktree> && git push` is not about this process's checkout. The sha in
# the log decides, never a timestamp. The verdict on a push is that of
# `scripts/check-runtime-evidence.sh`, the pre-push hook's script, called rather than copied.
#
# Cost: a Bash call that is not a push answers after three git reads. A push pays the pre-push
# script's scan, ~0.1 s when a log names the tip and seconds when older runs are tried for
# carry-forward, hence the 30 s rulebook timeout (a dropped signal is an allow).
set -uo pipefail

# The regression tests drive the policy through this, the same way the branch guards use
# CUPCAKE_CURRENT_BRANCH_OVERRIDE.
if [ -n "${CUPCAKE_RUNTIME_EVIDENCE_OVERRIDE:-}" ]; then
  printf '%s' "$CUPCAKE_RUNTIME_EVIDENCE_OVERRIDE"
  exit 0
fi

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || exit 0

command -v git >/dev/null 2>&1 || exit 0

# The pending event, when there is one. Guarded on a pipe: run by hand from a terminal this script
# has a keyboard on stdin, and reading that would hang instead of answering.
event=""
if [ ! -t 0 ]; then
  event="$(cat)"
fi

# Which working tree the push would run in; skipped unless the event says `push`, as the policy's
# own pattern requires.
#
# Every `grep -q` here reads a here-string, never a pipe: `-q` exits at its first match, a `printf`
# still writing hits a closed pipe, and `pipefail` turns that into the status (measured 2026-10-13
# with 8000 crate paths).
target_dir=""
if grep -q 'push' <<<"$event"; then
  push_repo="$(printf '%s' "$event" |
    python3 "$repo_root/scripts/cupcake_push_target_repo.py" 2>/dev/null)"
  case "$push_repo" in
  UNKNOWN)
    # An unresolvable redirect: not this process's directory, which would judge the wrong repository.
    printf 'UNKNOWN'
    exit 0
    ;;
  "REPO "*)
    target_dir="${push_repo#REPO }"
    ;;
  esac
fi

# Every git read that decides the verdict, aimed at the checkout being pushed. With no redirect in
# the command this is `git` exactly as before.
git_at() {
  if [ -n "$target_dir" ]; then
    git -C "$target_dir" "$@"
  else
    git "$@"
  fi
}

git_at rev-parse --git-dir >/dev/null 2>&1 || exit 0

head_sha="$(git_at rev-parse --short HEAD 2>/dev/null)" || exit 0
head_epoch="$(git_at log -1 --format=%ct HEAD 2>/dev/null)" || exit 0
[ -n "$head_epoch" ] || exit 0

# Which commits are about to go out. `origin/main` is the merge base for every branch in this repo;
# when it is unknown, fall back to the tip alone rather than guessing a range.
if git_at rev-parse --verify --quiet refs/remotes/origin/main >/dev/null 2>&1; then
  changed="$(git_at diff --name-only refs/remotes/origin/main...HEAD 2>/dev/null)"
else
  changed="$(git_at show --name-only --format= HEAD 2>/dev/null)"
fi

# Only code that ends up inside the game can be proven by a run. A push that moves docs, scripts or
# policies has nothing to demonstrate and must not be blocked -- a guard that fires on everything is
# one the next agent learns to override by reflex.
if ! grep -q '^crates/' <<<"$changed"; then
  printf 'NOTRUNTIME'
  exit 0
fi

# Nothing is being pushed, so there is nothing to judge, and the exhaustive scan below is not paid
# on every Bash call. The policy reads this verdict only for a push. A run with no event at all is
# someone at a terminal asking, and gets the full answer.
if [ -n "$event" ] && ! grep -q 'push' <<<"$event"; then
  printf 'UNKNOWN'
  exit 0
fi

# The verdict is `scripts/check-runtime-evidence.sh`'s, run the way `scripts/hooks/pre-push` runs
# it: from the top of the working tree being pushed, that tree's own copy of the script, with the
# variables that pin a repository unset. See the header for the disagreement this replaced.
toplevel="$(git_at rev-parse --show-toplevel 2>/dev/null)" || exit 0
[ -n "$toplevel" ] || exit 0
checker="$toplevel/scripts/check-runtime-evidence.sh"
[ -f "$checker" ] || checker="$repo_root/scripts/check-runtime-evidence.sh"
[ -f "$checker" ] || exit 0

# 25 s, inside the 30 s the rulebook gives this signal, so a slow scan comes back as `UNKNOWN`
# from here rather than as a dropped signal.
report="$(
  cd "$toplevel" || exit 2
  # shellcheck disable=SC2046 # word splitting is the point: one variable name per word
  unset $(git rev-parse --local-env-vars 2>/dev/null)
  timeout 25 bash "$checker" "$head_sha" 2>&1 >/dev/null
)"
status=$?

case "$status" in
0)
  # Every allow the pre-push script has, told apart by the line it prints for each. A crate change
  # it does not count -- a deletion, under its `--diff-filter=d` -- prints nothing at all.
  if [ -z "$report" ]; then
    printf 'NOTRUNTIME'
  elif grep -q 'unmeasurable' <<<"$report"; then
    printf 'UNKNOWN'
  else
    printf 'OK'
  fi
  ;;
1)
  printf 'MISSING'
  ;;
*)
  # A timeout, or the script itself failed. That is not a verdict.
  printf 'UNKNOWN'
  ;;
esac
exit 0
