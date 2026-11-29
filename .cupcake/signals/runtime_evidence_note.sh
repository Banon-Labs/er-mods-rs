#!/usr/bin/env bash
# Cupcake signal: runtime_evidence_note
#
# Consumed by:
#   * git_require_runtime_evidence (PreToolUse/Bash): refuses `git push` when the commits being
#     pushed change code that runs inside ELDEN RING and no run has produced evidence since.
#
# Emits one line of prose naming what ran, for the denial message; never branched on. The verdict
# word is the sibling signal `runtime_evidence_for_head`'s. Both read `scripts/er-runtime-evidence.py`,
# so the sentence names the module and log the verdict came from. The sha on a log's `build git=`
# line decides, never a timestamp.
#
# Safe on every Bash call: three git reads and a bounded directory scan, no network, no writes.
set -uo pipefail

# The regression tests drive the policy through this, the same way the branch guards use
# CUPCAKE_CURRENT_BRANCH_OVERRIDE.
if [ -n "${CUPCAKE_RUNTIME_EVIDENCE_NOTE_OVERRIDE:-}" ]; then
  printf '%s' "$CUPCAKE_RUNTIME_EVIDENCE_NOTE_OVERRIDE"
  exit 0
fi

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." 2>/dev/null && pwd)" || exit 0

command -v git >/dev/null 2>&1 || exit 0

# The same repository the verdict is about (`scripts/cupcake_push_target_repo.py`), or the sentence
# would send the reader to the wrong log.
event=""
if [ ! -t 0 ]; then
  event="$(cat)"
fi

# Here-strings rather than pipes into `grep -q`, for the reason in the sibling signal's matching
# comment: on a long input the piped form inverted the test.
target_dir=""
if grep -q 'push' <<<"$event"; then
  push_repo="$(printf '%s' "$event" |
    python3 "$repo_root/scripts/cupcake_push_target_repo.py" 2>/dev/null)"
  case "$push_repo" in
  UNKNOWN)
    printf 'the push targets a checkout this signal could not measure'
    exit 0
    ;;
  "REPO "*)
    target_dir="${push_repo#REPO }"
    ;;
  esac
fi

git_at() {
  if [ -n "$target_dir" ]; then
    git -C "$target_dir" "$@"
  else
    git "$@"
  fi
}

git_at rev-parse --git-dir >/dev/null 2>&1 || exit 0

head_sha="$(git_at rev-parse --short HEAD 2>/dev/null)" || exit 0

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
  printf 'no crate under crates/ changed since origin/main'
  exit 0
fi

# One `note` line always comes back, printed under an explicit `exit 0`: `er-runtime-evidence.py`
# exits 1 when no log names the tip, and a non-zero signal reaches the policy as
#
#     {"error": "", "exit_code": 1, "output": "...the newest log...", "success": false}
#
# instead of the string. `run_runtime_evidence_signal_checks` in `scripts/test-cupcake-policies.py`
# fails on any non-zero status.
repo_args=()
if [ -n "$target_dir" ]; then
  repo_args=(--repo "$target_dir")
fi
note="$(printf '%s\n' "$changed" |
  python3 "$repo_root/scripts/er-runtime-evidence.py" --head "$head_sha" "${repo_args[@]}" 2>/dev/null |
  sed -n 's/^note //p' |
  head -1 |
  tr -d '\n')"
printf '%s' "$note"
exit 0
