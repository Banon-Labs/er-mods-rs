#!/usr/bin/env bash
# Prove a push from an agent worktree runs scripts/check.sh, with its stage selection, like a push
# from any other checkout, while check.sh run by hand in an agent worktree is still refused.
#
# The defect this pins. Only the main session pushes (git_block_any_push.rego refuses a subagent's
# push), and it pushes from whichever checkout holds the branch, often a `.claude/worktrees/agent-*`
# checkout it took over. The hook skipped check.sh there and ran four ledger gates instead, so one
# such push ran no lint stage, and CI's `stage / lint` went red on check-no-tracker-refs.py, a gate
# the local suite would have run.
#
# How it is measured, in two halves.
#
#   1. The hook. A fixture repository sits at a path ending `.claude/worktrees/agent-*`. Every
#      script the hook calls is stubbed; the stub check.sh appends the marker it was given, the
#      stages it was asked for and the tree it ran in to a log. A push of `HEAD` and a push of another
#      branch's tip (which runs in the hook's pinned gate worktree) must each run check.sh once,
#      with ER_CHECK_PRE_PUSH=1 and the selected stages, and a red suite must refuse the push.
#   2. check.sh itself. This repository's real check.sh is copied to a second path ending
#      `.claude/worktrees/agent-*`, with an er-teardown.py stub that reports a live game. Without
#      the marker it must refuse as an agent worktree. With the marker it must get past that test
#      and stop at the live-game refusal, which shows the marker lifts the path test only, where
#      ER_CHECK_FORCE=1 would lift every refusal.
#
# Nothing here touches the repository it lives in: every git command names a fixture under a temp
# directory, and every run has a fixture as its cwd.
set -uo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
hook="$repo_root/scripts/hooks/pre-push"
# shellcheck source=lib/shell-test-kit.sh
# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
source "$repo_root/scripts/lib/shell-test-kit.sh"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/er-pre-push-agent-worktree.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
tmp=$(cd -- "$tmp" && pwd -P)

# Inherited from an outer run (this test is a step of check.sh, which a push starts), these would
# hide whether the hook sets the marker itself, or turn the refusals under test off.
scrub=(-u ER_CHECK_PRE_PUSH -u ER_CHECK_FORCE -u ER_CHECK_STAGES -u ER_CHECK_LOCK_HELD
	-u ER_PRE_PUSH_NO_CACHE -u ER_SCOPE_ALL -u ER_PRE_PUSH_GREEN_DIR -u ER_PRE_PUSH_GATE_WORKTREE)

# --- 1. the hook ------------------------------------------------------------------------------
fixture="$tmp/hook/.claude/worktrees/agent-hook-fixture"
log="$tmp/suite.log"
mkdir -p "$(dirname -- "$fixture")"
make_fixture_repo "$fixture"
mkdir -p "$fixture/scripts"
stub_pass "$fixture/scripts/git-pre-push-block-main.sh" "$fixture/scripts/check-committed-compiles.sh" \
	"$fixture/scripts/check-runtime-evidence.sh"
# Exit 3 is "nothing cargo compiles changed", so the compile gate is not reached.
printf 'import sys\nsys.exit(3 if "--rust-touched" in sys.argv else 0)\n' >"$fixture/scripts/er-change-scope.py"
printf 'import sys\nsys.exit(0)\n' >"$fixture/scripts/ci-gate-portability.py"
cat >"$fixture/scripts/check-stages.py" <<'PY'
import sys

print("\n".join(["lint", "policy"] if "--stages" in sys.argv else ["lint"]))
PY
cat >"$fixture/scripts/check.sh" <<'SH'
#!/usr/bin/env bash
printf 'pre_push=%s stages=%s which=%s\n' "${ER_CHECK_PRE_PUSH:-}" "${ER_CHECK_STAGES:-}" \
	"$(cat which.txt)" >>"$AGENT_WORKTREE_TEST_LOG"
exit "$(cat verdict.txt)"
SH
printf '.worktrees/\n' >"$fixture/.gitignore"
printf 'head\n' >"$fixture/which.txt"
printf '0\n' >"$fixture/verdict.txt"
git_clean -C "$fixture" add -A
git_clean -C "$fixture" commit -q -m head
sha_head=$(git_clean -C "$fixture" rev-parse HEAD)
git_clean -C "$fixture" checkout -q -b other
printf 'other\n' >"$fixture/which.txt"
git_clean -C "$fixture" commit -q -am other
sha_other=$(git_clean -C "$fixture" rev-parse HEAD)
git_clean -C "$fixture" checkout -q -b red work
printf 'red\n' >"$fixture/which.txt"
printf '1\n' >"$fixture/verdict.txt"
git_clean -C "$fixture" commit -q -am red
sha_red=$(git_clean -C "$fixture" rev-parse HEAD)
git_clean -C "$fixture" checkout -q work

zero=0000000000000000000000000000000000000000
status=0
run_hook() { # run_hook <ref line> -- one push through the hook, as git drives it
	: >"$log"
	run_pre_push "$fixture" "$hook" "$tmp/out" "$tmp/err" "$1" "${scrub[@]}" ER_PRE_PUSH_NO_CACHE=1 \
		AGENT_WORKTREE_TEST_LOG="$log" ER_PRE_PUSH_LOG_DIR="$tmp/logs"
}

run_hook "refs/heads/work $sha_head refs/heads/work $zero"
if [[ $status -eq 0 && $(cat "$log") == "pre_push=1 stages=lint which=head" ]]; then
	ok "a push of HEAD from an agent worktree runs check.sh once, marked, on the selected stages"
else
	bad "HEAD push (exit $status) ran: $(cat "$log")" "$(tail -20 "$tmp/err")"
fi
if grep -q 'skipping scripts/check.sh' "$tmp/err"; then
	bad "the hook still prints the agent-worktree skip" "$(grep 'skipping' "$tmp/err")"
else
	ok "the hook no longer skips check.sh in an agent worktree"
fi

run_hook "refs/heads/other $sha_other refs/heads/other $zero"
if [[ $status -eq 0 && $(cat "$log") == "pre_push=1 stages=lint which=other" ]]; then
	ok "a push of another branch's tip runs check.sh in the gate worktree, marked"
else
	bad "non-HEAD push (exit $status) ran: $(cat "$log")" "$(tail -20 "$tmp/err")"
fi

run_hook "refs/heads/red $sha_red refs/heads/red $zero"
if [[ $status -ne 0 && $(cat "$log") == "pre_push=1 stages=lint which=red" ]]; then
	ok "a red suite refuses the push from an agent worktree (exit $status)"
else
	bad "red push (exit $status) ran: $(cat "$log")" "$(tail -20 "$tmp/err")"
fi

# --- 2. check.sh itself -----------------------------------------------------------------------
direct="$tmp/direct/.claude/worktrees/agent-direct-fixture"
mkdir -p "$direct/scripts"
cp -f "$repo_root/scripts/check.sh" "$direct/scripts/check.sh"
# The live line er-teardown.py --status prints, which check.sh's live-game refusal matches on.
printf 'print("game health: pid=1 threads=1 cpu_ticks_in_3000ms=0 -> running")\n' \
	>"$direct/scripts/er-teardown.py"
run_check() { # run_check [env args...] -- the real check.sh, run by hand in the agent-path fixture
	status=0
	(cd "$direct" && env "${scrub[@]}" "$@" bash scripts/check.sh >"$tmp/out" 2>"$tmp/err") || status=$?
}

run_check
if [[ $status -eq 2 ]] && grep -q 'REFUSED -- this is an agent worktree' "$tmp/err"; then
	ok "check.sh run by hand in an agent worktree is still refused"
else
	bad "check.sh in an agent worktree was not refused as one (exit $status)" "$(head -5 "$tmp/err")"
fi

run_check ER_CHECK_PRE_PUSH=1
if [[ $status -eq 2 ]] && grep -q 'REFUSED -- Elden Ring is running' "$tmp/err" &&
	! grep -q 'this is an agent worktree' "$tmp/err"; then
	ok "the pre-push marker lifts only the agent-worktree refusal; the live-game refusal still holds"
else
	bad "with ER_CHECK_PRE_PUSH=1 (exit $status) check.sh did not stop at the live-game refusal" \
		"$(head -5 "$tmp/err")"
fi

finish '[test-pre-push-agent-worktree] passed' '[test-pre-push-agent-worktree] FAILED'
