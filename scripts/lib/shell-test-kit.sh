# shellcheck shell=bash
# Shared scaffolding for the pre-push shell tests (scripts/test-pre-push-*.sh and their kin).
#
# Sourced, never run. Each test used to carry its own copy of these:
#
#   ok <msg> / bad <msg> [context]   one result line each; `bad` prints to stderr, indents an
#                                    optional context block under itself, and marks the run failed.
#   finish <pass line> <fail line>   prints the line that applies and exits 0 or 1.
#   git_clean <git args...>          git with the repository pins a hook inherits scrubbed. These
#                                    suites are themselves run by the pre-push hook, and in a linked
#                                    worktree git exports GIT_DIR to that hook: a `git init` that
#                                    inherits it builds no fixture and edits this repository instead.
#   make_fixture_repo <dir> [branch] a fresh repository at <dir> on <branch> (default `work`) with a
#                                    committer identity and signing off, so a commit never prompts.
#   stub_pass <file...>              a bash script at each <file> that exits 0, standing in for a
#                                    gate the test is not measuring.
#   run_pre_push <cwd> <hook> <out> <err> <ref lines> [env args...]
#                                    one push through <hook> as git drives it: <ref lines> on stdin,
#                                    `origin https://example.invalid/fixture.git` as arguments, run
#                                    from <cwd> with GIT_DIR, GIT_WORK_TREE and GIT_INDEX_FILE unset
#                                    and [env args] (VAR=value or -u VAR) passed to env. Sets
#                                    `status` to the hook's exit code and returns it.
#
# Each test sources this by a path built from its own location, which resolves the same way from a
# linked worktree with GIT_DIR exported:
#     source "$repo_root/scripts/lib/shell-test-kit.sh"

fail=0

ok() { printf '  ok    %s\n' "$1"; }

bad() {
	printf '  FAIL  %s\n' "$1" >&2
	if [ "$#" -gt 1 ] && [ -n "$2" ]; then
		printf '%s\n' "$2" | sed 's/^/          | /' >&2
	fi
	fail=1
}

finish() { # finish <pass line> <fail line>
	if [ "$fail" -ne 0 ]; then
		printf '%s\n' "$2" >&2
		exit 1
	fi
	printf '%s\n' "$1"
	exit 0
}

git_clean() { env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE -u GIT_COMMON_DIR git "$@"; }

make_fixture_repo() { # make_fixture_repo <dir> [branch]
	git_clean init -q -b "${2:-work}" "$1"
	git_clean -C "$1" config user.email selftest@example.invalid
	git_clean -C "$1" config user.name selftest
	git_clean -C "$1" config commit.gpgsign false
}

stub_pass() { # stub_pass <file...>
	local path
	for path in "$@"; do
		printf '#!/usr/bin/env bash\nexit 0\n' >"$path"
	done
}

status=0
run_pre_push() { # run_pre_push <cwd> <hook> <out> <err> <ref lines> [env args...]
	local cwd=$1 hook=$2 out=$3 err=$4 refs=$5
	shift 5
	(
		cd "$cwd" || exit 99
		printf '%s\n' "$refs" | env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE "$@" \
			bash "$hook" origin https://example.invalid/fixture.git >"$out" 2>"$err"
	)
	status=$?
	return "$status"
}

# `bash scripts/lib/shell-test-kit.sh --selftest` checks every helper above in a temp directory.
_shell_test_kit_selftest() {
	local tmp out errs rc self=${BASH_SOURCE[0]} failures=0
	tmp=$(mktemp -d "${TMPDIR:-/tmp}/shell-test-kit.XXXXXX")
	# shellcheck disable=SC2064  # expand $tmp now
	trap "rm -rf '$tmp'" RETURN
	expect() { # expect <label> <want> <got>
		if [[ "$2" == "$3" ]]; then
			printf 'ok   %s\n' "$1"
		else
			printf 'FAIL %s: want %q got %q\n' "$1" "$2" "$3"
			failures=$((failures + 1))
		fi
	}

	out=$(bash -c 'source "$1"; ok "fine"; bad "broken" 2>/dev/null; printf "fail=%s\n" "$fail"' _ "$self")
	expect "ok prints to stdout and bad marks the run failed" $'  ok    fine\nfail=1' "$out"
	errs=$(bash -c 'source "$1"; bad "broken" $'"'"'line one\nline two'"'"' 2>&1 >/dev/null' _ "$self")
	expect "bad prints to stderr with its context indented" \
		$'  FAIL  broken\n          | line one\n          | line two' "$errs"
	errs=$(bash -c 'source "$1"; bad "broken" "" 2>&1' _ "$self")
	expect "bad with an empty context prints only its line" '  FAIL  broken' "$errs"
	out=$(bash -c 'source "$1"; ok x >/dev/null; finish "PASSED" "FAILED"' _ "$self" 2>/dev/null)
	rc=$?
	expect "finish with no failure prints the pass line and exits 0" "PASSED/0" "$out/$rc"
	errs=$(bash -c 'source "$1"; bad x 2>/dev/null; finish "PASSED" "FAILED"' _ "$self" 2>&1 >/dev/null)
	rc=$?
	expect "finish after a failure prints the fail line on stderr and exits 1" "FAILED/1" "$errs/$rc"

	# git_clean ignores an inherited GIT_DIR, and make_fixture_repo builds where it is told.
	git init -q "$tmp/decoy"
	out=$(GIT_DIR="$tmp/decoy/.git" GIT_WORK_TREE="$tmp/decoy" GIT_INDEX_FILE="$tmp/decoy/.git/index" \
		GIT_COMMON_DIR="$tmp/decoy/.git" bash -c 'source "$1"; make_fixture_repo "$2/fx" trunk >/dev/null
		git_clean -C "$2/fx" symbolic-ref --short HEAD
		git_clean -C "$2/fx" config user.email
		git_clean -C "$2/fx" config commit.gpgsign' _ "$self" "$tmp")
	expect "make_fixture_repo under an inherited GIT_DIR builds the fixture, not the decoy" \
		$'trunk\nselftest@example.invalid\nfalse' "$out"
	expect "the decoy repository was not touched" "" "$(git -C "$tmp/decoy" config --local --get user.email)"
	out=$(bash -c 'source "$1"; make_fixture_repo "$2/fx2"; git_clean -C "$2/fx2" symbolic-ref --short HEAD' _ "$self" "$tmp")
	expect "make_fixture_repo defaults to the branch work" "work" "$out"

	bash -c 'source "$1"; stub_pass "$2/s1" "$2/s2"' _ "$self" "$tmp"
	bash "$tmp/s1" && bash "$tmp/s2"
	expect "stub_pass writes scripts that exit 0" "0/#!/usr/bin/env bash" "$?/$(head -1 "$tmp/s2")"

	# A stand-in hook that reports its arguments, stdin, cwd and environment, then exits 3.
	cat >"$tmp/hook" <<'HOOK'
printf 'args=%s\n' "$*"
printf 'stdin=%s\n' "$(cat | tr '\n' '|')"
printf 'cwd=%s\n' "$(pwd -P)"
printf 'git_dir=%s extra=%s gone=%s\n' "${GIT_DIR:-unset}" "${EXTRA:-unset}" "${GONE:-unset}"
exit 3
HOOK
	mkdir -p "$tmp/cwd"
	out=$(GIT_DIR=/leak GONE=present bash -c 'source "$1"; run_pre_push "$2/cwd" "$2/hook" "$2/out" "$2/err" "$(printf "%s\n" a b)" -u GONE EXTRA=1
		printf "rc=%s status=%s\n" "$?" "$status"' _ "$self" "$tmp")
	expect "run_pre_push returns the hook's exit code and sets status" "rc=3 status=3" "$out"
	expect "run_pre_push passes origin and the fixture url" "args=origin https://example.invalid/fixture.git" \
		"$(sed -n 1p "$tmp/out")"
	expect "run_pre_push feeds the ref lines on stdin, newline-ended" "stdin=a|b|" "$(sed -n 2p "$tmp/out")"
	expect "run_pre_push runs from the cwd it is given" "cwd=$(cd "$tmp/cwd" && pwd -P)" "$(sed -n 3p "$tmp/out")"
	expect "run_pre_push scrubs GIT_DIR and applies the env arguments" "git_dir=unset extra=1 gone=unset" \
		"$(sed -n 4p "$tmp/out")"

	if ((failures)); then
		printf 'shell-test-kit selftest: %s failure(s)\n' "$failures" >&2
		return 1
	fi
	printf 'shell-test-kit selftest: OK\n'
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
	if [[ ${1:-} == --selftest ]]; then
		_shell_test_kit_selftest
		exit
	fi
	printf 'usage: source this file from a test, or run it with --selftest\n' >&2
	exit 2
fi
