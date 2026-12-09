#!/usr/bin/env bash
# Is the pre-push gate installed, by either route git can take? A hook git cannot find looks the
# same as one that passed. Asserts, in the order they fail:
#   1. core.hooksPath is set;
#   2. it resolves to a real directory holding an executable pre-push;
#   3. the value is relative (an absolute one breaks when the checkout is renamed or moved);
#   4. the fallback $GIT_COMMON_DIR/hooks holds scripts/hooks-fallback-shim byte for byte under
#      every name scripts/hooks/ carries, since tools such as beads rewrite core.hooksPath;
#   5. the hook git will run is ours (check_hook_identity).
#
# Not run in CI: a fresh runner has no local hook configuration and does not push.
set -euo pipefail

fail() {
	echo "[check-git-hooks-installed] FAIL: $1" >&2
	cat >&2 <<'FIXEOF'

fix:  bash scripts/install-git-hooks.sh
then: git config --get core.hooksPath        # must print a relative path: scripts/hooks
FIXEOF
	exit 1
}

check_repo() {
	local root=$1 configured resolved raw_configured
	# core.bare=true on a working checkout (seen twice on 2026-08-31 with hooksPath gone) makes
	# every git command die with `fatal: this operation must be run in a work tree`.
	if [[ -d "$root/.git" ]] && [[ "$(git -C "$root" rev-parse --is-bare-repository 2>/dev/null || echo unknown)" == true ]]; then
		fail "$root has a .git directory but core.bare is true, so git treats this checkout as BARE -- every 'git status' / 'git rev-parse --show-toplevel' in it dies with 'fatal: this operation must be run in a work tree'. Repair with 'git config core.bare false' FIRST, then re-run scripts/install-git-hooks.sh (which no longer dies in this state, but the hooks it installs do). See bd main-checkout-went-bare-config-worktree-is-inert-at-repoformat-0-2026-08-31"
	fi
	configured=$(git -C "$root" config --get core.hooksPath || true)
	[[ -n "$configured" ]] || fail "core.hooksPath is unset in $root, so the version-controlled hooks in scripts/hooks are not installed"
	# The absolute spelling of this checkout's own scripts/hooks is repaired, not refused: beads
	# writes it on purpose (`main.configureSharedHooksPath`) every few minutes. Any other absolute
	# path is refused; repairing it would invent a destination.
	if [[ "$configured" == /* ]]; then
		if [[ "$(realpath -m -- "$configured")" == "$(realpath -m -- "$root/scripts/hooks")" ]]; then
			raw_configured=$configured
			git -C "$root" config core.hooksPath scripts/hooks
			configured=scripts/hooks
			printf '[check-git-hooks-installed] repaired -- core.hooksPath held %s, the absolute spelling of scripts/hooks in this checkout (beads writes that form); rewritten to the relative one\n' \
				"$raw_configured"
		else
			fail "core.hooksPath is ABSOLUTE ($configured) and does not name this checkout's scripts/hooks; it breaks the moment this checkout is renamed or moved, which is exactly what happened on 2026-08-31"
		fi
	fi
	resolved=$(cd -- "$root" && git rev-parse --path-format=absolute --git-path hooks)
	[[ -d "$resolved" ]] || fail "core.hooksPath ($configured) resolves to $resolved, which does not exist -- no hook can run"
	[[ -x "$resolved/pre-push" ]] || fail "$resolved/pre-push is missing or not executable -- nothing gates a push"
	printf '[check-git-hooks-installed] ok -- core.hooksPath=%s -> %s (pre-push executable)\n' \
		"$configured" "$resolved"
	check_hook_identity "$root" "$resolved"
	check_fallback "$root"
}

# The route git takes when core.hooksPath is gone. Skipped when the checkout has no shim template.
check_fallback() {
	local root=$1 template fallback_dir name hook
	template="$root/scripts/hooks-fallback-shim"
	[[ -f "$template" ]] || return 0

	fallback_dir=$(cd -- "$root" && git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
	[[ -n "$fallback_dir" ]] || fail "cannot resolve --git-common-dir for $root, so the .git/hooks fallback cannot be verified"
	fallback_dir="$fallback_dir/hooks"
	[[ -d "$fallback_dir" ]] || fail "the fallback hooks directory $fallback_dir does not exist; if core.hooksPath is ever unset, NO hook runs and a push is ungated"

	for hook in "$root"/scripts/hooks/*; do
		[[ -f "$hook" ]] || continue
		name=$(basename -- "$hook")
		[[ -f "$fallback_dir/$name" ]] || fail "$fallback_dir/$name is missing -- with core.hooksPath unset git would run no $name at all"
		[[ -x "$fallback_dir/$name" ]] || fail "$fallback_dir/$name is not executable -- git would skip it and the push would be ungated"
		cmp -s "$template" "$fallback_dir/$name" || fail "$fallback_dir/$name is not scripts/hooks-fallback-shim. A hand-written or stale fallback is how a 537-byte block-main-only pre-push stayed installed for five weeks while the real gate grew around it"
	done
	printf '[check-git-hooks-installed] ok -- fallback %s carries the shim for: %s\n' \
		"$fallback_dir" "$(cd -- "$root/scripts/hooks" && echo *)"
}

# What each hook must still call. A manifest rather than a hash, since the hooks are edited often.
# A hook with no entry gets the byte-identity checks only.
hook_required_invocations() {
	case "$1" in
	pre-push)
		printf '%s\n' \
			scripts/git-pre-push-block-main.sh \
			scripts/check-committed-compiles.sh \
			scripts/check.sh
		;;
	pre-commit)
		printf '%s\n' \
			scripts/check-marker-file-gates.py \
			scripts/check-env-gate-comments.py \
			'cargo fmt'
		;;
	commit-msg)
		printf '%s\n' \
			scripts/conventional-commit-subject.py
		;;
	esac
}

# 0 = worktree file matches the blob at `HEAD`, 1 = it differs, 2 = no such blob (unborn `HEAD` or
# an uncommitted path).
tracked_matches_head() {
	local root=$1 rel=$2 tmpf rc=0
	git -C "$root" rev-parse --verify -q HEAD >/dev/null 2>&1 || return 2
	git -C "$root" cat-file -e "HEAD:$rel" >/dev/null 2>&1 || return 2
	tmpf=$(mktemp "${TMPDIR:-/tmp}/er-hooks-blob.XXXXXX") || return 2
	if ! git -C "$root" cat-file blob "HEAD:$rel" >"$tmpf" 2>/dev/null; then
		rm -f -- "$tmpf"
		return 2
	fi
	cmp -s "$tmpf" "$root/$rel" || rc=$?
	rm -f -- "$tmpf"
	return "$rc"
}

# Is the hook git will run ours? `bd hooks install` honors an existing core.hooksPath and writes
# its shims into it (measured 2026-08-31), here the version-controlled scripts/hooks, and every
# check above stays green. Three depths, each seeing a state the others cannot:
#
#   (a) git executes scripts/hooks/<name>, a byte-identical copy, or the wrapper this repo ships
#       (scripts/hooks-fallback-shim), which must still name scripts/hooks/ and match its
#       committed blob. Catches core.hooksPath aimed elsewhere
#       (`.beads/hooks` is what beads writes when the key is absent).
#   (b) scripts/hooks/<name> matches its blob at `HEAD`, the only independent copy when git runs
#       the worktree file directly. An uncommitted hook edit is refused too.
#   (c) scripts/hooks/<name> still invokes its gate (hook_required_invocations), since one commit
#       defeats (b).
check_hook_identity() {
	local root=$1 resolved=$2 name src exe shim accepted needle rc
	local head_seen=0 head_missing=0
	shim="$root/scripts/hooks-fallback-shim"

	for src in "$root"/scripts/hooks/*; do
		[[ -f "$src" ]] || continue
		name=$(basename -- "$src")
		exe="$resolved/$name"

		[[ -f "$exe" ]] || fail "scripts/hooks/$name is version-controlled but $exe does not exist, so git runs no $name at all"
		[[ -x "$exe" ]] || fail "$exe is not executable; git skips a non-executable hook without a word, so nothing runs"

		# (a), when git will execute a different file from the tracked one.
		if ! [[ "$exe" -ef "$src" ]]; then
			accepted=""
			cmp -s "$src" "$exe" && accepted="$src"
			if [[ -z "$accepted" && -f "$shim" ]] && cmp -s "$shim" "$exe"; then
				# The wrapper is exempt only while it forwards to scripts/hooks/.
				grep -qF -- 'scripts/hooks/' "$shim" ||
					fail "$exe is $shim, which no longer forwards to scripts/hooks/$name -- a wrapper that stopped forwarding is a second implementation of the gate, and nothing keeps a second implementation in step"
				accepted="$shim"
			fi
			[[ -n "$accepted" ]] || fail "git will run $exe, which is neither scripts/hooks/$name nor the wrapper this repo ships (scripts/hooks-fallback-shim) -- some other tool installed its own $name. 'bd hooks install' writes its shims into whatever core.hooksPath already names. Repair: bash scripts/install-git-hooks.sh"
		fi

		# (b)
		rc=0
		tracked_matches_head "$root" "scripts/hooks/$name" || rc=$?
		case "$rc" in
		0) head_seen=1 ;;
		2) head_missing=1 ;;
		*) fail "scripts/hooks/$name does not match the blob committed at HEAD. Either you edited the hook and have not committed it -- commit it, because git is already running it -- or something overwrote it: 'git diff -- scripts/hooks/$name' will show which. 'bd hooks install' rewrites the hooks in whatever directory core.hooksPath names, and here that directory is version-controlled" ;;
		esac

		# (c)
		while read -r needle; do
			[[ -n "$needle" ]] || continue
			grep -qF -- "$needle" "$src" ||
				fail "scripts/hooks/$name no longer invokes '$needle'. That call IS the gate; a hook that skips it passes every 'is it installed' test while checking nothing (scripts/hooks-fallback-shim's header, 2026-07-27). If the hook was deliberately restructured, update hook_required_invocations in $0"
		done < <(hook_required_invocations "$name")
	done

	# The wrapper is executed too, so it must match its own committed blob.
	if [[ -f "$shim" ]]; then
		rc=0
		tracked_matches_head "$root" scripts/hooks-fallback-shim || rc=$?
		[[ "$rc" -ne 1 ]] || fail "scripts/hooks-fallback-shim does not match the blob committed at HEAD -- git runs it whenever core.hooksPath is unset or points at its directory, and nothing else reviews it"
	fi

	if [[ "$head_seen" == 1 ]]; then
		printf '[check-git-hooks-installed] ok -- hook CONTENT verified: executed == tracked, tracked == HEAD blob, required invocations present\n'
	else
		printf '[check-git-hooks-installed] ok -- hook CONTENT verified: executed == tracked, required invocations present (no committed blob to compare against)\n'
	fi
	[[ "$head_missing" == 0 ]] || printf '[check-git-hooks-installed] note -- at least one hook has no blob at HEAD; the committed-content check was skipped for it\n'
}

# --- selftest ---------------------------------------------------------------------------------
# Rebuild each failure in throwaway repos and require a refusal for each.
if [[ "${1:-}" == "--selftest" ]]; then
	# A pre-push from a linked worktree inherits GIT_DIR=<main>/.git/worktrees/<name> (measured by
	# scripts/measure-git-hook-env.sh on git 2.55; the main checkout gets no GIT_DIR). `git -C` does
	# not override it, so the fixtures below would write core.bare=true and unset core.hooksPath
	# in the real shared .git/config. Unset every local git variable first.
	#
	# shellcheck disable=SC2046  # word splitting is the point: one variable name per word.
	unset $(git rev-parse --local-env-vars)
	# Then prove it: the selftest goes red if the ambient config changes at all.
	ambient_config=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)/.git/config
	ambient_before=""
	[[ -f "$ambient_config" ]] && ambient_before=$(cat "$ambient_config")

	tmp=$(mktemp -d "${TMPDIR:-/tmp}/er-hooks-installed-selftest.XXXXXX")
	# Invoked by the `EXIT` trap, which ShellCheck 0.11 does not follow (SC2329). Prose stays above
	# the directive: a following comment line starting with that word parses as one (SC1073).
	# shellcheck disable=SC2329
	selftest_cleanup() {
		local rc=$?
		rm -rf -- "$tmp"
		if [[ -n "$ambient_before" ]] && [[ "$ambient_before" != "$(cat "$ambient_config")" ]]; then
			echo "[check-git-hooks-installed] SELFTEST FAIL: the selftest MUTATED $ambient_config." >&2
			echo "  Fixture-only work reached the real repository. Look for an inherited git" >&2
			echo "  environment variable, or a git call without -C, and repair the checkout with:" >&2
			echo "      bash scripts/install-git-hooks.sh" >&2
			exit 1
		fi
		exit "$rc"
	}
	trap selftest_cleanup EXIT
	# Names the three scripts check (c) requires, without running them.
	fixture_hook=$'#!/usr/bin/env bash\n# stands in for the real hook, which runs:\n#   scripts/git-pre-push-block-main.sh\n#   scripts/check-committed-compiles.sh\n#   scripts/check.sh\nexit 0\n'
	# The shape `bd hooks install` writes.
	beads_shim=$'#!/bin/sh\n# beads git hook (managed by bd)\nexec bd hooks run pre-push "$@"\n'

	git init -q "$tmp/before"
	mkdir -p "$tmp/before/scripts/hooks"
	printf '%s' "$fixture_hook" >"$tmp/before/scripts/hooks/pre-push"
	chmod 0755 "$tmp/before/scripts/hooks/pre-push"

	git -C "$tmp/before" config core.hooksPath "$tmp/before/scripts/hooks"
	mv "$tmp/before" "$tmp/after" # the rename that broke it
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a renamed absolute hooksPath was accepted" >&2
		exit 1
	fi

	git -C "$tmp/after" config core.hooksPath scripts/hooks # the durable form
	"$0" "$tmp/after" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: a correct relative hooksPath was rejected" >&2
		exit 1
	}

	# The absolute spelling beads writes: accepted and rewritten to the relative form.
	git -C "$tmp/after" config core.hooksPath "$tmp/after/scripts/hooks"
	"$0" "$tmp/after" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: the absolute spelling of this checkout's own scripts/hooks was rejected rather than repaired" >&2
		exit 1
	}
	[[ "$(git -C "$tmp/after" config --get core.hooksPath)" == "scripts/hooks" ]] || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: the absolute spelling was accepted but not rewritten to scripts/hooks" >&2
		exit 1
	}

	git -C "$tmp/after" config --unset core.hooksPath
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: an unset hooksPath was accepted" >&2
		exit 1
	fi
	git -C "$tmp/after" config core.hooksPath scripts/hooks

	# --- the fallback half. A shim template switches check_fallback on.
	# shellcheck disable=SC2016  # the $(...) and "$@" are the shim's text, expanded when git runs it.
	printf '#!/usr/bin/env bash\nexec bash "$(git rev-parse --show-toplevel)/scripts/hooks/$(basename -- "$0")" "$@"\n' \
		>"$tmp/after/scripts/hooks-fallback-shim"
	chmod 0755 "$tmp/after/scripts/hooks-fallback-shim"

	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a missing fallback shim was accepted" >&2
		exit 1
	fi

	# A fallback that exists, is executable, and is weaker than the real hook.
	printf '#!/usr/bin/env bash\nexit 0\n' >"$tmp/after/.git/hooks/pre-push"
	chmod 0755 "$tmp/after/.git/hooks/pre-push"
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a weaker hand-written fallback stub was accepted" >&2
		exit 1
	fi

	cp -f "$tmp/after/scripts/hooks-fallback-shim" "$tmp/after/.git/hooks/pre-push"
	chmod 0755 "$tmp/after/.git/hooks/pre-push"
	"$0" "$tmp/after" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: a correctly installed fallback shim was rejected" >&2
		exit 1
	}

	# git skips a non-executable shim.
	chmod 0644 "$tmp/after/.git/hooks/pre-push"
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a non-executable fallback shim was accepted" >&2
		exit 1
	fi

	chmod 0755 "$tmp/after/.git/hooks/pre-push"

	git -C "$tmp/after" config core.bare true
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a bare-flagged working checkout was accepted" >&2
		exit 1
	fi
	git -C "$tmp/after" config core.bare false
	"$0" "$tmp/after" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: a repaired checkout was rejected" >&2
		exit 1
	}

	# --- Content identity: the hook is ours, not merely installed.

	# (a)+(c): the tracked hook overwritten in place, as `bd hooks install` does.
	printf '%s' "$beads_shim" >"$tmp/after/scripts/hooks/pre-push"
	chmod 0755 "$tmp/after/scripts/hooks/pre-push"
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a beads shim written OVER the tracked scripts/hooks/pre-push was accepted -- that is the 'bd hooks install' overwrite verbatim" >&2
		exit 1
	fi
	printf '%s' "$fixture_hook" >"$tmp/after/scripts/hooks/pre-push"
	chmod 0755 "$tmp/after/scripts/hooks/pre-push"
	"$0" "$tmp/after" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: the restored hook was rejected" >&2
		exit 1
	}

	# (a): core.hooksPath redirected at another directory, the other shape beads writes.
	mkdir -p "$tmp/after/.beads/hooks"
	printf '%s' "$beads_shim" >"$tmp/after/.beads/hooks/pre-push"
	chmod 0755 "$tmp/after/.beads/hooks/pre-push"
	git -C "$tmp/after" config core.hooksPath .beads/hooks
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: core.hooksPath aimed at a foreign directory holding a foreign pre-push was accepted" >&2
		exit 1
	fi
	# A relocated directory holding the forwarding shim is legitimate.
	cp -f "$tmp/after/scripts/hooks-fallback-shim" "$tmp/after/.beads/hooks/pre-push"
	chmod 0755 "$tmp/after/.beads/hooks/pre-push"
	"$0" "$tmp/after" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: a relocated hooks directory carrying the forwarding shim was rejected" >&2
		exit 1
	}

	# The shim stops being a wrapper once it no longer names scripts/hooks/.
	cp -f "$tmp/after/scripts/hooks-fallback-shim" "$tmp/shim.keep"
	printf '#!/usr/bin/env bash\n# a second implementation, no longer forwarding\nexit 0\n' \
		>"$tmp/after/scripts/hooks-fallback-shim"
	cp -f "$tmp/after/scripts/hooks-fallback-shim" "$tmp/after/.beads/hooks/pre-push"
	chmod 0755 "$tmp/after/.beads/hooks/pre-push"
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a shim that stopped forwarding was accepted as the wrapper -- that is a second copy of the gate, and nothing keeps a second copy in step" >&2
		exit 1
	fi
	cp -f "$tmp/shim.keep" "$tmp/after/scripts/hooks-fallback-shim"
	chmod 0755 "$tmp/after/scripts/hooks-fallback-shim"

	# A .githooks/<name> forwarder is not a wrapper this repo ships, so a redirection to it is
	# refused (the .githooks/pre-push forwarder was retired; nothing sets core.hooksPath to it).
	mkdir -p "$tmp/after/.githooks"
	printf '#!/usr/bin/env bash\nexec bash scripts/hooks/pre-push "$@"\n' \
		>"$tmp/after/.githooks/pre-push"
	chmod 0755 "$tmp/after/.githooks/pre-push"
	git -C "$tmp/after" config core.hooksPath .githooks
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: core.hooksPath aimed at a retired .githooks forwarder was accepted" >&2
		exit 1
	fi
	rm -rf -- "$tmp/after/.githooks" "$tmp/after/.beads/hooks"
	git -C "$tmp/after" config core.hooksPath scripts/hooks

	# --- (b) and (c) in isolation: each mutant below is invisible to the other layer.
	# Plumbing, not `git add`: this repo forbids the porcelain form.
	fixture_commit() {
		local repo=$1 blob tree commit
		blob=$(git -C "$repo" hash-object -w -- ./scripts/hooks/pre-push)
		git -C "$repo" update-index --add --cacheinfo "100755,$blob,scripts/hooks/pre-push"
		tree=$(git -C "$repo" write-tree)
		commit=$(git -C "$repo" -c user.name=hooks-selftest -c user.email=hooks@invalid \
			commit-tree "$tree" -m "hooks fixture")
		git -C "$repo" update-ref HEAD "$commit"
	}
	fixture_commit "$tmp/after"
	"$0" "$tmp/after" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: a checkout whose hook matches its committed blob was rejected" >&2
		exit 1
	}

	# (b) alone: an uncommitted edit that keeps every required invocation.
	printf '%s# appended after the commit\n' "$fixture_hook" >"$tmp/after/scripts/hooks/pre-push"
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: an uncommitted rewrite of the hook was accepted -- git is running content nobody can review" >&2
		exit 1
	fi
	printf '%s' "$fixture_hook" >"$tmp/after/scripts/hooks/pre-push"

	# (c) alone: the overwrite committed, so (b) is satisfied.
	printf '%s' "$beads_shim" >"$tmp/after/scripts/hooks/pre-push"
	chmod 0755 "$tmp/after/scripts/hooks/pre-push"
	fixture_commit "$tmp/after"
	if "$0" "$tmp/after" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a COMMITTED beads shim was accepted -- the blob comparison agrees with it, so only the required-invocation floor could have caught it" >&2
		exit 1
	fi
	printf '%s' "$fixture_hook" >"$tmp/after/scripts/hooks/pre-push"
	chmod 0755 "$tmp/after/scripts/hooks/pre-push"
	fixture_commit "$tmp/after"
	"$0" "$tmp/after" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: the restored, committed hook was rejected" >&2
		exit 1
	}

	# --- A linked worktree resolves a relative core.hooksPath against its own top level, so its
	# copy can be overwritten independently.
	git -C "$tmp/after" worktree add -q -b hooks-selftest-wt "$tmp/wt" HEAD || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: could not create the linked-worktree fixture" >&2
		exit 1
	}
	"$0" "$tmp/wt" >/dev/null || {
		echo "[check-git-hooks-installed] SELFTEST FAIL: a linked worktree with a correct hook was rejected" >&2
		exit 1
	}
	printf '%s' "$beads_shim" >"$tmp/wt/scripts/hooks/pre-push"
	chmod 0755 "$tmp/wt/scripts/hooks/pre-push"
	if "$0" "$tmp/wt" >/dev/null 2>&1; then
		echo "[check-git-hooks-installed] SELFTEST FAIL: a linked worktree whose own scripts/hooks/pre-push had been overwritten was accepted" >&2
		exit 1
	fi

	# Negative control for the unset above: re-run the selftest with GIT_DIR aimed at a bystander
	# repo and require its config unchanged.
	if [[ -z "${ER_HOOKS_SELFTEST_NO_RECURSE:-}" ]]; then
		git init -q "$tmp/bystander"
		bystander_before=$(cat "$tmp/bystander/.git/config")
		if ! GIT_DIR="$tmp/bystander/.git" ER_HOOKS_SELFTEST_NO_RECURSE=1 "$0" --selftest >/dev/null 2>&1; then
			echo "[check-git-hooks-installed] SELFTEST FAIL: the selftest does not survive an inherited GIT_DIR, which is the environment every git hook runs in" >&2
			exit 1
		fi
		if [[ "$bystander_before" != "$(cat "$tmp/bystander/.git/config")" ]]; then
			echo "[check-git-hooks-installed] SELFTEST FAIL: with GIT_DIR inherited the fixtures rewrote the bystander repository's config -- that is the live-checkout corruption, reproduced" >&2
			exit 1
		fi
	fi

	echo "[check-git-hooks-installed] selftest passed"
	exit 0
fi

check_repo "${1:-$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)}"
