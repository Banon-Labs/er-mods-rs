#!/usr/bin/env bash
# Prove scripts/hooks/pre-push refuses when the gate would read a tree the push is not sending.
#
# `scripts/check.sh` reads the working tree, so a dirty tree is judged instead of the pushed
# commit: a mid-edit tree once failed `cargo-build` (2026-09-20), and the inverse reports green
# about work the remote never receives.
#
# Behavioral, with its position asserted: below `exec bash scripts/check.sh` it could never run,
# above the deletion skip it would refuse tipless pushes. Every git command names a fixture under a
# temp directory.
set -uo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
hook="$repo_root/scripts/hooks/pre-push"

fail=0
ok() { printf '  ok    %s\n' "$1"; }
bad() {
	printf '  FAIL  %s\n' "$1" >&2
	fail=1
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# A fixture repository with one commit on a branch that is not `main`, so the main-branch guard
# near the top of the hook does not answer first and hide what this is measuring.
fixture="$tmp/fixture"
git init -q -b work "$fixture"
git -C "$fixture" config user.email t@t
git -C "$fixture" config user.name t
printf 'one\n' >"$fixture/file.txt"
git -C "$fixture" add file.txt
git -C "$fixture" commit -q -m 'the commit being pushed'
head=$(git -C "$fixture" rev-parse HEAD)

# A passing stub of the main-push guard, not a symlinked `scripts/`, which would let the clean-tree
# case run `scripts/check.sh` for real. scripts/test-git-pre-push-block-main.sh proves the guard.
mkdir -p "$fixture/scripts"
printf '#!/usr/bin/env bash\nexit 0\n' >"$fixture/scripts/git-pre-push-block-main.sh"

# The ref list git feeds a pre-push hook on stdin: `<local ref> <local sha> <remote ref> <remote
# sha>`. A zero remote sha is a new branch, which is what this push is.
zero=0000000000000000000000000000000000000000
ref_line="refs/heads/work $head refs/heads/work $zero"

# Run the hook exactly as git does, with the fixture as cwd, and capture what it decided. The
# scrub at the top of the hook unsets the GIT_* variables, so exporting GIT_DIR here mimics git
# without letting the hook write anywhere but the fixture.
hook_under_test=$hook
run_hook() {
	(
		cd "$fixture" || exit 99
		printf '%s\n' "$ref_line" | ER_PRE_PUSH_NO_CACHE=1 bash "$hook_under_test" origin https://example.invalid/fixture.git \
			>"$tmp/out" 2>"$tmp/err"
	)
}

# --- clean tree: the refusal must not fire -------------------------------------------------
#
# The hook then runs the real gates, which fail in a fixture, so this asserts on the message.
run_hook
if grep -q 'the working tree differs from the commit being pushed' "$tmp/err"; then
	bad "a clean tree was refused as dirty"
else
	ok "a clean tree is not refused by this check"
fi

# --- a tracked file edited after the commit: refuse ----------------------------------------
printf 'two\n' >>"$fixture/file.txt"
run_hook
status=$?
if [[ $status -eq 1 ]] && grep -q 'the working tree differs from the commit being pushed' "$tmp/err"; then
	ok "an edited tracked file refuses the push"
else
	bad "an edited tracked file was allowed through (exit $status)"
fi
if grep -q 'file.txt' "$tmp/err"; then
	ok "the refusal names the file that differs"
else
	bad "the refusal did not name file.txt, so nobody can act on it"
fi
git -C "$fixture" checkout -q -- file.txt

# --- an untracked file: do not refuse -------------------------------------------------------
#
# check.sh reads tracked source. An untracked scratch file is not content the push is failing to
# carry, and refusing on one would make the hook unusable during ordinary work.
printf 'scratch\n' >"$fixture/scratch.txt"
run_hook
if grep -q 'the working tree differs from the commit being pushed' "$tmp/err"; then
	bad "an untracked file refused the push"
else
	ok "an untracked file does not refuse the push"
fi
rm -f "$fixture/scratch.txt"

# --- a pushed tip that is not this checkout's HEAD: do not refuse ---------------------------
#
# Pushing some other branch's tip is not a tree this checkout can speak for, so the comparison is
# meaningless and the pre-existing behaviour has to stand.
git -C "$fixture" checkout -q -b other
printf 'three\n' >>"$fixture/file.txt"
git -C "$fixture" commit -q -am 'a commit on another branch'
other_head=$(git -C "$fixture" rev-parse HEAD)
git -C "$fixture" checkout -q work
printf 'dirty\n' >>"$fixture/file.txt"
ref_line="refs/heads/other $other_head refs/heads/other $zero"
run_hook
if grep -q 'the working tree differs from the commit being pushed' "$tmp/err"; then
	bad "a dirty tree refused a push of a tip that is not HEAD"
else
	ok "a tip that is not HEAD is not compared against this working tree"
fi

# --- a main-push guard that leaves its stdin unread cannot end the hook ---------------------
#
# A piped ref list to a guard that exits unread lost a race under load, and `pipefail` made the
# broken pipe the hook's exit. A list larger than the pipe buffer makes the loss certain, so this
# is deterministic, and the old pipe form must lose.
big_ref_list=$(for i in $(seq 1 2000); do
	printf 'refs/heads/w%04d %s refs/heads/w%04d %s\n' "$i" "$head" "$i" "$zero"
done)
ref_line=$big_ref_list
run_hook
status=$?
if [[ $status -eq 1 ]] && grep -q 'the working tree differs from the commit being pushed' "$tmp/err"; then
	ok "the refusal is still reached when the guard leaves a ${#big_ref_list}-byte ref list unread"
else
	bad "a guard that did not read its stdin ended the hook before the refusal (exit $status): $(tail -3 "$tmp/err")"
fi
# The hook's own line, and the pipe it replaced, as literal source text.
# shellcheck disable=SC2016
fed_line='bash scripts/git-pre-push-block-main.sh "$@" <<<"$pushed"'
# shellcheck disable=SC2016
piped_line='printf '"'"'%s\n'"'"' "$pushed" | bash scripts/git-pre-push-block-main.sh "$@"'
if FED=$fed_line PIPED=$piped_line awk '
	$0 == ENVIRON["FED"] { print ENVIRON["PIPED"]; n++; next }
	{ print }
	END { exit n != 1 }' "$hook" >"$tmp/pre-push-piped-replay"; then
	hook_under_test="$tmp/pre-push-piped-replay"
	run_hook
	status=$?
	hook_under_test=$hook
	if ! grep -q 'the working tree differs from the commit being pushed' "$tmp/err"; then
		ok "negative control: the same list piped to the guard ends the hook first (exit $status)"
	else
		bad "negative control: the piped replay still reached the refusal -- the case above proves nothing"
	fi
else
	bad "the hook does not feed the ref list to the main-push guard as one here-string"
fi
ref_line="refs/heads/work $head refs/heads/work $zero"

# --- position: after the deletion skip, before the gate that reads the tree -----------------
refusal_line=$(grep -n 'the working tree differs from the commit being pushed' "$hook" | head -1 | cut -d: -f1)
deletion_line=$(grep -n 'deletion-only push' "$hook" | head -1 | cut -d: -f1)
# The first non-comment line that invokes the suite (once per pushed tip).
exec_line=$(awk '!/^[[:space:]]*#/ && /bash scripts\/check\.sh/ { print NR; exit }' "$hook")
if [[ -n $refusal_line && -n $exec_line && $refusal_line -lt $exec_line ]]; then
	ok "the refusal is at line $refusal_line -- before the gate at $exec_line that reads the tree"
else
	bad "the refusal is not before the gate it protects (refusal=$refusal_line exec=$exec_line)"
fi
if [[ -n $deletion_line && $refusal_line -gt $deletion_line ]]; then
	ok "the refusal is after the deletion skip at $deletion_line, so a deletion never reaches it"
else
	bad "the refusal sits before the deletion skip (refusal=$refusal_line deletion=$deletion_line)"
fi

if [[ $fail -ne 0 ]]; then
	printf '[test-pre-push-dirty-tree] FAILED\n' >&2
	exit 1
fi
printf '[test-pre-push-dirty-tree] passed\n'
