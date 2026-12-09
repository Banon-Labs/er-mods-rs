#!/usr/bin/env bash
# Does the CONFIG guard actually catch a gate that REWRITES the repository CONFIG?
#
# scripts/check-gate-config-guard.sh compares core.bare and core.hooksPath in the shared git dir
# before and after the gate suite, because on 2026-08-31 the suite itself flipped core.bare to true
# and unset core.hooksPath in the live checkout -- twice, silently, from a push made in a linked
# worktree (bd hooks-selftest-under-git-hook-blanks-the-live-config-2026-08-31).
#
# A guard nobody has watched fail is a guard nobody knows is wired up. This proves it in both
# directions against the real text: the fixture sources the guard file rather than copying it, so a
# rename, a rewrite or a deletion changes this test's behaviour or stops it finding the guard at
# all -- it cannot drift into testing a stale copy of the logic. (Before 2026-09-03 the guard was
# the opening trap of scripts/ci-local-check.sh and this test copied that file's head; the hook now
# runs scripts/check.sh, the same suite CI runs, and the guard moved into its own sourced file.)
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
guard="$repo_root/scripts/check-gate-config-guard.sh"
label='[test-check-config-guard]'

if [[ ! -f "$guard" ]]; then
	echo "$label FAIL: $guard does not exist -- the guard this test proves is gone, or was renamed." >&2
	exit 1
fi
for required in gate_config_snapshot gate_config_report gate_config_key; do
	if ! grep -q "^$required()" "$guard"; then
		echo "$label FAIL: $guard defines no $required -- check.sh's calls into it cannot work." >&2
		exit 1
	fi
done

# The fixtures below run git commands in throwaway repositories. If this script inherits a git
# environment -- which is exactly the bug under test -- those commands would retarget the real
# checkout and the test would corrupt the thing it is defending.
# shellcheck disable=SC2046  # word splitting is the point: one variable name per word.
unset $(git rev-parse --local-env-vars)

tmp=$(mktemp -d "${TMPDIR:-/tmp}/er-gate-config-guard-test.XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT

# A fixture "suite": snapshot, run one line standing in for the gates, report. The real suite is
# ~150 gates; the guard is indifferent to what happens between the snapshot and the report, which
# is the whole point of comparing endpoints rather than watching writes.
build_fixture() {
	local dir=$1 body=$2
	rm -rf -- "$dir"
	mkdir -p "$dir/scripts"
	git init -q "$dir"
	git -C "$dir" config core.hooksPath scripts/hooks
	cp -f "$guard" "$dir/scripts/check-gate-config-guard.sh"
	cat >"$dir/scripts/fixture-suite.sh" <<FIXTURE
#!/usr/bin/env bash
set -uo pipefail
repo_root=\$(cd -- "\$(dirname -- "\${BASH_SOURCE[0]}")/.." && pwd)
source "\$repo_root/scripts/check-gate-config-guard.sh"
gate_config_snapshot "\$repo_root"
$body
gate_config_report || exit 1
exit 0
FIXTURE
}

run_fixture() { (cd "$1" && bash scripts/fixture-suite.sh 2>&1); }

fail=0

# --- negative control: a gate that touches nothing must stay green ------------------------------
build_fixture "$tmp/clean" 'echo "gates ran"'
if run_fixture "$tmp/clean" >/dev/null; then
	echo "$label ok -- an honest suite passes"
else
	echo "$label FAIL: the guard rejected a suite that changed nothing." >&2
	echo "  A guard that fires on a clean run gets disabled by the next person to hit it." >&2
	fail=1
fi

# --- the 2026-08-31 damage, one key at a time --------------------------------------------------
# Two separate cases rather than one combined mutation: a guard that only noticed core.bare would
# still miss the ninety-minute ungated-push window, which was the hooksPath half.
check_case() {
	local name=$1 body=$2 expect=$3
	build_fixture "$tmp/$name" "$body"
	local out rc
	out=$(run_fixture "$tmp/$name") && rc=0 || rc=$?
	if ((rc == 0)); then
		echo "$label FAIL: $name was ACCEPTED. The gate rewrote the repository config and the" >&2
		echo "  suite exited 0 -- the silent failure, restored." >&2
		fail=1
		return
	fi
	if ! grep -q "$expect" <<<"$out"; then
		echo "$label FAIL: $name was refused, but the message never named the key that changed" >&2
		echo "  (expected to see: $expect). Got:" >&2
		printf '%s\n' "$out" | sed 's/^/    /' >&2
		fail=1
		return
	fi
	echo "$label ok -- $name is refused, and the message names the key"
}

check_case bare_flipped 'git config core.bare true' 'core.bare      false -> true'
check_case hookspath_unset 'git config --unset core.hooksPath' 'core.hooksPath scripts/hooks -> <unset>'
check_case hookspath_redirected 'git config core.hooksPath .beads/hooks' 'core.hooksPath scripts/hooks -> .beads/hooks'

# --- and the re-spelling that is not damage ------------------------------------------------------
# beads rewrites this key to the absolute spelling of the same directory (`FIX: Worktree hooks use
# absolute core.hooksPath (GH#2414)`), and it does so in whatever tree an agent happens to run `bd`
# in. Compared as strings that reads as a gate rewriting the config it is checking, and on
# 2026-09-14 it failed two pushes after 344s and 148s of green gates. The directory did not move,
# so the guard must pass -- while the redirect case above, which does move it, stays refused.
build_fixture "$tmp/absolutised" "git config core.hooksPath \"$tmp/absolutised/scripts/hooks\""
if out=$(run_fixture "$tmp/absolutised"); then
	echo "$label ok -- an absolute re-spelling of the same hooks directory is accepted"
	if ! grep -q 'same directory' <<<"$out"; then
		echo "$label FAIL: the re-spelling passed silently. It has to be reported, or a config" >&2
		echo "  that moved under the run looks afterwards like a checkout nothing touched." >&2
		fail=1
	fi
else
	echo "$label FAIL: absolutised was REFUSED. core.hooksPath was re-spelled, not repointed:" >&2
	echo "  scripts/hooks and <root>/scripts/hooks are one directory, and beads writes the second." >&2
	fail=1
fi

# --- the same re-spelling seen from a linked WORKTREE ---------------------------------------------
# beads writes the absolute spelling of the main checkout's scripts/hooks into the shared config.
# Run from a linked worktree, the relative value resolves against the worktree, so the two
# spellings name two directories and the guard used to refuse a change no gate made (a suite run
# from .worktrees/cleanup-rust: `core.hooksPath scripts/hooks -> <main>/scripts/hooks`). It must
# pass with a note, either way round, while a different directory or a core.bare flip still fails.
#
# build_worktree_fixture <name> <worktree path relative to the main checkout> <before> <body>
build_worktree_fixture() {
	local name=$1 wt_rel=$2 before=$3 body=$4 main="$tmp/$1-main"
	build_fixture "$main" "$body"
	git -C "$main" add scripts
	git -C "$main" -c user.name=fixture -c user.email=fixture@invalid commit -q --no-verify -m fixture
	git -C "$main" worktree add -q "$main/$wt_rel" 2>/dev/null
	git -C "$main" config core.hooksPath "$before"
	wt_dir="$main/$wt_rel"
}

expect_pass_note() {
	local name=$1 dir=$2 out
	if out=$(run_fixture "$dir"); then
		if grep -q 'both name scripts/hooks of a checkout' <<<"$out"; then
			echo "$label ok -- $name is accepted as a re-spelling, and reported"
		else
			echo "$label FAIL: $name passed silently; the re-spelling has to be reported. Got:" >&2
			printf '%s\n' "$out" | sed 's/^/    /' >&2
			fail=1
		fi
	else
		echo "$label FAIL: $name was REFUSED, but both values name scripts/hooks of a checkout. Got:" >&2
		printf '%s\n' "$out" | sed 's/^/    /' >&2
		fail=1
	fi
}

expect_refused() {
	local name=$1 dir=$2 expect=$3 out
	if out=$(run_fixture "$dir"); then
		echo "$label FAIL: $name was ACCEPTED from a linked worktree. Got:" >&2
		printf '%s\n' "$out" | sed 's/^/    /' >&2
		fail=1
	elif ! grep -qF -- "$expect" <<<"$out"; then
		echo "$label FAIL: $name was refused without naming the change (expected: $expect). Got:" >&2
		printf '%s\n' "$out" | sed 's/^/    /' >&2
		fail=1
	else
		echo "$label ok -- $name is refused from a linked worktree"
	fi
}

# The live shape: the worktree inside the main checkout, relative before, main's absolute after.
build_worktree_fixture wt_inside .worktrees/wt scripts/hooks \
	"git config core.hooksPath \"$tmp/wt_inside-main/scripts/hooks\""
expect_pass_note wt_inside_relative_to_main_absolute "$wt_dir"

# A worktree beside the main checkout rather than inside it.
build_worktree_fixture wt_beside ../wt_beside-wt scripts/hooks \
	"git config core.hooksPath \"$tmp/wt_beside-main/scripts/hooks\""
expect_pass_note wt_beside_relative_to_main_absolute "$wt_dir"

# The reverse: main's absolute spelling before, repaired to the relative one during the run.
build_worktree_fixture wt_reverse .worktrees/wt "$tmp/wt_reverse-main/scripts/hooks" \
	'git config core.hooksPath scripts/hooks'
expect_pass_note wt_main_absolute_to_relative "$wt_dir"

# A genuinely different directory in the main checkout is still a redirect.
build_worktree_fixture wt_redirect .worktrees/wt scripts/hooks \
	"git config core.hooksPath \"$tmp/wt_redirect-main/.beads/hooks\""
expect_refused wt_redirected_to_main_beads "$wt_dir" \
	"core.hooksPath scripts/hooks -> $tmp/wt_redirect-main/.beads/hooks"

# A directory outside both checkouts is a redirect too, whatever its last components are.
build_worktree_fixture wt_elsewhere .worktrees/wt scripts/hooks \
	"git config core.hooksPath \"$tmp/elsewhere/scripts/hooks\""
expect_refused wt_redirected_outside "$wt_dir" "core.hooksPath scripts/hooks -> $tmp/elsewhere/scripts/hooks"

# The re-spelling does not cover a core.bare flip made in the same run.
build_worktree_fixture wt_bare .worktrees/wt scripts/hooks \
	"git config core.hooksPath \"$tmp/wt_bare-main/scripts/hooks\"; git config core.bare true"
expect_refused wt_respelled_and_bare_flipped "$wt_dir" 'core.bare      false -> true'

# An unset key is still damage from a worktree.
build_worktree_fixture wt_unset .worktrees/wt scripts/hooks 'git config --unset core.hooksPath'
expect_refused wt_hookspath_unset "$wt_dir" 'core.hooksPath scripts/hooks -> <unset>'

if ((fail)); then
	exit 1
fi
echo "$label passed"
