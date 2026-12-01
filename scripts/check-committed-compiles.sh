#!/usr/bin/env bash
# Does the committed state compile?  -- not "does my working tree compile".
#
# A pathspec commit can carry a consumer without its producer: the author's working tree still
# holds the producer, so every working-tree gate passes while the commit compiles for nobody else
# (15b32ab0 and 11af0c60, 2026-08-31). This type-checks a worktree pinned to the commit.
#
#   cargo xwin clippy --workspace --all-targets --keep-going --target x86_64-pc-windows-msvc
#   * --workspace: `default-members = ["crates/er-quickload"]`, so a bare check compiles one crate.
#   * --all-targets: test modules can name helpers the commit lacks (measured 2026-08-31, cold:
#     100 s and 3.1 GB, against 105 s and 2.6 GB without).
#   * the windows target: most crates are `#![cfg(windows)]` and compile empty on the host, and
#     the workspace does not build for Linux as a whole (er-invasion-path, windows-future).
#   * --keep-going: one broken crate does not hide the rest.
#   * clippy, not check: the workspace denies `[workspace.lints.clippy]`, which nothing else in the
#     pre-push path ran (CI run 33793058851 went red on a lint no local gate checked).
#
# There is no bypass flag or environment escape.
#
# Usage:
#   scripts/check-committed-compiles.sh [<rev>...]        # default: Head
#   scripts/check-committed-compiles.sh --selftest        # prove the gate can go red
#
# Env:
#   ER_COMMITTED_CHECK_WORKTREE   worktree path   (default <repo>/.worktrees/committed-compiles)
#   ER_COMMITTED_CHECK_TARGET_DIR CARGO_TARGET_DIR (default <repo>/target/committed-compiles)
# Both are reused between runs: cargo fingerprints include the absolute source path, so a fresh
# directory is a cold build (~10 min). Concurrent runs serialize on a flock.
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

# The heaviest step of a push (it froze the desktop on 2026-09-06), so it yields from inside.
# shellcheck source=lib/cpu-courtesy.sh
# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
. "$repo_root/scripts/lib/cpu-courtesy.sh"
cpu_courtesy check-committed-compiles
# shellcheck source=lib/pinned-worktree.sh
# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
. "$repo_root/scripts/lib/pinned-worktree.sh"
target="x86_64-pc-windows-msvc"
worktree="${ER_COMMITTED_CHECK_WORKTREE:-$repo_root/.worktrees/committed-compiles}"
target_dir="${ER_COMMITTED_CHECK_TARGET_DIR:-$repo_root/target/committed-compiles}"

# A hook's exported GIT_* variables make `git -C "$worktree" checkout` act on the caller's checkout
# (it once stranded a push at 11af0c60), so clear them after deriving repo_root.
_git_local_env_seen=0
while IFS= read -r _git_env_name; do
	if [[ -n $_git_env_name && -v $_git_env_name ]]; then
		_git_local_env_seen=1
		unset "$_git_env_name"
	fi
done < <(git rev-parse --local-env-vars)
unset _git_env_name

selftest=0
git_env_selftest_child=0
revs=()
for arg in "$@"; do
	case "$arg" in
		--selftest) selftest=1 ;;
		--selftest-git-env-child) git_env_selftest_child=1 ;;
		-*) echo "[committed-compiles] unknown flag: $arg" >&2; exit 2 ;;
		*) revs+=("$arg") ;;
	esac
done
[[ ${#revs[@]} -eq 0 ]] && revs=(HEAD)

# --- serialise -------------------------------------------------------------------------------
mkdir -p "$(dirname -- "$worktree")" "$target_dir"
exec 9>"$target_dir/.gate.lock"
flock 9

# --- the sibling checkout and the vendored C the workspace cannot load without -----------------
# `../fromsoftware-rs` path dependencies resolve from the worktree to a directory that does not
# exist without this link.
link_sibling() {
	# Shared with the pre-push hook's gate worktree.
	if ! pinned_worktree_link_sibling "$repo_root/../fromsoftware-rs" "$worktree"; then
		echo "[committed-compiles] FAIL: no sibling checkout at $repo_root/../fromsoftware-rs" >&2
		echo "  the workspace uses ../fromsoftware-rs path dependencies and cannot be loaded without it" >&2
		exit 2
	fi
}

link_vendor() {
	# vendor/ is gitignored, so a worktree starts without MinHook. When `$repo_root` is itself an
	# agent worktree it lacks one too, so the main checkout (the parent of `--git-common-dir`) is
	# searched as well.
	if [[ -f "$worktree/vendor/minhook/src/buffer.c" ]]; then
		return
	fi
	local common main_checkout source=""
	common="$(git -C "$repo_root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
	main_checkout="${common:+$(dirname -- "$common")}"
	for candidate in "$repo_root" "$main_checkout"; do
		if [[ -n "$candidate" && -f "$candidate/vendor/minhook/src/buffer.c" ]]; then
			source="$candidate/vendor/minhook"
			break
		fi
	done
	if [[ -z "$source" ]]; then
		echo "[committed-compiles] FAIL: no vendor/minhook in $repo_root${main_checkout:+ or $main_checkout}" >&2
		echo "  git clone --depth 1 --branch v1.3.4 https://github.com/TsudaKageyu/minhook.git vendor/minhook" >&2
		exit 2
	fi
	mkdir -p "$worktree/vendor"
	ln -sfn "$source" "$worktree/vendor/minhook"
}

# --- pin the worktree to one commit -----------------------------------------------------------
pin_worktree() {
	# Checkout plus `git clean -qxfd`; CARGO_TARGET_DIR is outside the worktree, so the cache survives.
	pinned_worktree_pin "$repo_root" "$worktree" "$1"
	link_vendor
}

run_one() {
	local rev=$1 sha subject status
	sha=$(git -C "$repo_root" rev-parse --verify "$rev^{commit}")
	subject=$(git -C "$repo_root" log -1 --format=%s "$sha")
	echo "[committed-compiles] $rev -> ${sha:0:8}  $subject"
	pin_worktree "$sha"
	echo "[committed-compiles] cargo xwin clippy --workspace --all-targets --keep-going --target $target"
	status=0
	( cd "$worktree" && CARGO_TARGET_DIR="$target_dir" \
		cargo xwin clippy --workspace --all-targets --keep-going --target "$target" ) || status=$?
	if [[ "$status" != 0 ]]; then
		echo "[committed-compiles] FAIL: commit ${sha:0:8} does not compile or fails clippy (exit $status)" >&2
		return 1
	fi
	echo "[committed-compiles] ok: ${sha:0:8}"
	return 0
}

# --- a deliberately broken commit, built without touching any working tree -------------------
# For the selftest when the historical failures are unreachable: a call to a missing symbol on a
# leaf crate (E0433/E0425), assembled with plumbing against a temporary index so no checkout or
# index is touched. `git gc` reaps the dangling commit.
synth_broken_rev() {
	local base=$1 tmp_index src_path blob tree orig
	src_path=crates/er-enemynpc-effects/src/lib.rs
	tmp_index=$(mktemp "${TMPDIR:-/tmp}/er-committed-compiles-index.XXXXXX")
	rm -f -- "$tmp_index"
	GIT_INDEX_FILE="$tmp_index" git -C "$repo_root" read-tree "$base^{tree}"
	orig=$(git -C "$repo_root" show "$base:$src_path")
	blob=$(printf '%s\npub fn __committed_compiles_selftest() { er_game_base::mem::__no_such_symbol(); }\n' \
		"$orig" | git -C "$repo_root" hash-object -w --stdin)
	GIT_INDEX_FILE="$tmp_index" git -C "$repo_root" update-index --add --cacheinfo "100644,$blob,$src_path"
	tree=$(GIT_INDEX_FILE="$tmp_index" git -C "$repo_root" write-tree)
	rm -f -- "$tmp_index"
	git -C "$repo_root" commit-tree "$tree" -p "$base" -m 'committed-compiles selftest: deliberately broken'
}

git_env_child_selftest() {
	if [[ "$_git_local_env_seen" != 1 ]]; then
		echo "[committed-compiles] SELFTEST FAIL: child saw no local Git env to clear" >&2
		exit 1
	fi
	git -C "$repo_root" worktree remove --force "$worktree" >/dev/null 2>&1 || rm -rf -- "$worktree"
	git -C "$repo_root" worktree add --detach --force "$worktree" HEAD >/dev/null
	trap 'git -C "$repo_root" worktree remove --force "$worktree" >/dev/null 2>&1 || rm -rf -- "$worktree"' EXIT
	local top expected
	top=$(git -C "$worktree" rev-parse --show-toplevel)
	expected=$(cd -- "$worktree" && pwd -P)
	if [[ "$top" != "$expected" ]]; then
		echo "[committed-compiles] SELFTEST FAIL: local Git env leaked into scratch worktree" >&2
		echo "  got:      $top" >&2
		echo "  expected: $expected" >&2
		exit 1
	fi
	echo "[committed-compiles] selftest: local Git hook env does not leak into -C worktree"
}

run_git_env_selftest() {
	local git_dir probe_worktree probe_target_dir
	git_dir=$(git -C "$repo_root" rev-parse --path-format=absolute --git-dir)
	probe_worktree="$repo_root/.worktrees/committed-compiles-env-selftest-$$"
	probe_target_dir="$repo_root/target/committed-compiles-env-selftest-$$"
	GIT_DIR="$git_dir" GIT_WORK_TREE="$repo_root" \
		ER_COMMITTED_CHECK_WORKTREE="$probe_worktree" \
		ER_COMMITTED_CHECK_TARGET_DIR="$probe_target_dir" \
		bash "$repo_root/scripts/check-committed-compiles.sh" --selftest-git-env-child
}

if [[ "$git_env_selftest_child" == 1 ]]; then
	git_env_child_selftest
	exit 0
fi

link_sibling

# --- selftest ---------------------------------------------------------------------------------
# A broken commit must go red and `HEAD` green. The red half uses the real historical failures when
# reachable, else the synthetic one.
if [[ "$selftest" == 1 ]]; then
	run_git_env_selftest
	proved=0
	for bad in 15b32ab0 11af0c60; do
		git -C "$repo_root" rev-parse --verify --quiet "$bad^{commit}" >/dev/null || continue
		if run_one "$bad" >/dev/null 2>&1; then
			echo "[committed-compiles] SELFTEST FAIL: known-broken commit $bad compiled clean" >&2
			exit 1
		fi
		echo "[committed-compiles] selftest: historical failure $bad went red, as it must"
		proved=$((proved + 1))
	done
	if [[ "$proved" == 0 ]]; then
		synth=$(synth_broken_rev HEAD)
		if run_one "$synth" >/dev/null 2>&1; then
			echo "[committed-compiles] SELFTEST FAIL: a synthesised broken tree compiled clean" >&2
			exit 1
		fi
		echo "[committed-compiles] selftest: no historical failure reachable; synthesised ${synth:0:8} went red"
	fi
	if ! run_one HEAD >/dev/null 2>&1; then
		echo "[committed-compiles] SELFTEST FAIL: HEAD does not compile, so a red verdict proves nothing" >&2
		exit 1
	fi
	echo "[committed-compiles] selftest: HEAD went green, as it must"
	echo "[committed-compiles] selftest passed"
	exit 0
fi

failed=()
for rev in "${revs[@]}"; do
	run_one "$rev" || failed+=("$rev")
done

if [[ ${#failed[@]} -ne 0 ]]; then
	cat >&2 <<EOF

[committed-compiles] REFUSING: ${#failed[@]} commit(s) fail: ${failed[*]}

READ THE cargo OUTPUT ABOVE FIRST -- this gate now asks two questions, and they have opposite
fixes. Do not reach for the second diagnosis when the error says lint.

  A LINT error (\`error: <lint text>\` ending in a clippy note such as
  \`-D clippy::all\`) means the code compiles and the workspace's own
  [workspace.lints.clippy] denial rejects it. Fix the code, or add a scoped
  \`#[allow(...)]\` with a reason. Your working tree has the same defect.

  A RESOLUTION error (unresolved import, no such module, cannot find) is the
  "consumer without its producer" shape: your working tree compiles because it
  still holds a file the commit does not carry. Find it with

      git status --short     # the producer is probably untracked or modified here
      git show --stat <rev>  # what the commit actually contains

  then amend or add a follow-up commit carrying the closure.
EOF
	exit 1
fi
