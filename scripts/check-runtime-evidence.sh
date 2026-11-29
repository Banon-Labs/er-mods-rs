#!/usr/bin/env bash
# Refuse a push of code that runs inside ELDEN RING when nothing has run it.
#
# Called by scripts/hooks/pre-push before the gate suite. Run its selftest directly:
#
#     bash scripts/check-runtime-evidence.sh --selftest
#
# Evidence is a run log whose first line names the pushed commit, never a file timestamp:
#
#     build git=b6b459560dfa module=er_invasion_warp.dll base=0x... pe=0x... (2026-09-09T02:05:18Z)
#
# Which directories hold those logs, and when a `+dirty` line counts, is decided by
# `scripts/er-runtime-evidence.py`, which the cupcake signals also read.
#
# Left alone: a push that changes no crate; whether the run went well; a tree it cannot measure
# (it says so and allows).
#
# `scripts/hooks/pre-push` cds to the pushed working tree and unsets the local git variables first,
# so every `git` below resolves there. The relative `python3 scripts/er-change-scope.py` must stay
# relative: `$repo_root` is the main checkout when core.hooksPath points at it.
#
# The override is `ER_ALLOW_UNPROVEN_PUSH=1`, and it prints what is being waived.
set -uo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"

# evidence_for <tip sha> [changed-paths file] -> 0 evidence, 1 no evidence, 2 unmeasurable.
# Prints one line of prose on stdout and `candidate <sha> <where>` lines on stderr. A `+dirty` log
# counts only when its shell compiles every crate in the changed-paths file, so without the file
# none does.
evidence_for() {
	local tip="$1" changed_file="${2:-}"
	local out status
	if [ -n "$changed_file" ] && [ -f "$changed_file" ]; then
		out="$(python3 "$repo_root/scripts/er-runtime-evidence.py" --head "$tip" --exhaustive \
			<"$changed_file" 2>/dev/null)"
	else
		out="$(python3 "$repo_root/scripts/er-runtime-evidence.py" --head "$tip" --exhaustive \
			</dev/null 2>/dev/null)"
	fi
	status=$?
	printf '%s\n' "$out" | sed -n 's/^note //p' | head -1
	printf '%s\n' "$out" | grep '^candidate ' >&2 || true
	return "$status"
}

# A run proves the tip when the tip adds nothing cargo would compile on top of what ran.
#
# scripts/er-change-scope.py `--rust-touched` exits 3 for "provably no cargo work" and fails
# open (0) otherwise. It treats `.github/` as a build input, right for CI and wrong here, so a diff
# confined to `.github/`, `.cupcake/` and `scripts/` also carries forward: none of the workspace's
# build scripts reads those (checked; their only `Command::new` is `git`). `docs/` is absent
# because `er-invasion-warp-core` `include_str!`s files under it.
# Split out so the selftest can assert each half separately.
scope_says_no_cargo_work() { # scope_says_no_cargo_work <base> <rev>
	local rc=0
	python3 scripts/er-change-scope.py --rust-touched --base "$1" --rev "$2" >/dev/null 2>&1 || rc=$?
	[ "$rc" -eq 3 ]
}

carried_forward() { # carried_forward <run build sha> <tip>
	scope_says_no_cargo_work "$1" "$2" && return 0

	local changed
	changed="$(git diff --name-only "$1".."$2" 2>/dev/null)" || return 1
	[ -n "$changed" ] || return 1
	# Confined when `grep -qv` finds no path outside the safe roots. A here-string, never
	# `printf | grep -q`: git runs the hook with SIGPIPE ignored, so under `pipefail` the write
	# error on the closed pipe became the status and `!` read it as "confined".
	! grep -qv '^\(\.github/\|\.cupcake/\|scripts/\)' <<<"$changed"
}

selftest() {
	local failures=0
	local tmp
	tmp="$(mktemp -d)"
	# Removed explicitly, not by a `RETURN` trap, which stays armed for `main`'s return.

	expect() { # expect <wanted rc> <description> ... runs evidence_for with the caller's env
		local wanted="$1" description="$2"
		shift 2
		"$@" >/dev/null 2>&1
		local got=$?
		if [ "$got" = "$wanted" ]; then
			printf '  ok    %s\n' "$description"
		else
			printf '  FAIL  %s (wanted rc %s, got %s)\n' "$description" "$wanted" "$got"
			failures=$((failures + 1))
		fi
	}

	# Every case names both log directories, so this machine's real logs stay out.
	mkdir -p "$tmp/nogame"

	# Logs live in a run directory; the scan skips a file loose in the run root.
	mkdir -p "$tmp/runs/br-good"
	printf 'build git=deadbeef1234 module=er_invasion_warp.dll base=0x1 pe=0x2 (t)\nmore\n' \
		>"$tmp/runs/br-good/er-invasion-warp.log"
	ER_ME3_RUN_ROOT="$tmp/runs" ER_GAME_DIR="$tmp/nogame" \
		expect 0 "a log whose build sha is the commit counts as evidence" \
		evidence_for "deadbeef1234"
	ER_ME3_RUN_ROOT="$tmp/runs" ER_GAME_DIR="$tmp/nogame" \
		expect 0 "an abbreviated tip sha matches the log's full sha" \
		evidence_for "deadbeef"
	ER_ME3_RUN_ROOT="$tmp/runs" ER_GAME_DIR="$tmp/nogame" \
		expect 1 "a log from a different build is refused" \
		evidence_for "0e0842402b18"

	# A `~/Elden/launch.sh` run writes its logs only into the game directory.
	mkdir -p "$tmp/game"
	printf 'build git=cafebabe5678 module=er_quit_menu.dll base=0x1 pe=0x2 (t)\nmore\n' \
		>"$tmp/game/er-quit-menu.log"
	ER_ME3_RUN_ROOT="$tmp/nonexistent" ER_GAME_DIR="$tmp/game" \
		expect 0 "a clean game-directory log naming the commit counts as evidence" \
		evidence_for "cafebabe5678"
	ER_ME3_RUN_ROOT="$tmp/nonexistent" ER_GAME_DIR="$tmp/game" \
		expect 1 "a game-directory log built from a different sha is still refused" \
		evidence_for "0e0842402b18"

	mkdir -p "$tmp/dirty/br-dirty"
	printf 'build git=deadbeef1234+dirty module=er_invasion_warp.dll base=0x1 pe=0x2 (t)\n' \
		>"$tmp/dirty/br-dirty/er-invasion-warp.log"
	ER_ME3_RUN_ROOT="$tmp/dirty" ER_GAME_DIR="$tmp/nogame" \
		expect 1 "a dirty build with a matching sha is refused when nothing proves its closure" \
		evidence_for "deadbeef1234"

	# A file newer than the commit, from an older build.
	mkdir -p "$tmp/mtime/br-old"
	printf 'build git=aaaaaaaaaaaa module=er_invasion_warp.dll\n' >"$tmp/mtime/br-old/er-old.log"
	touch -d '+1 hour' "$tmp/mtime/br-old/er-old.log" 2>/dev/null ||
		touch "$tmp/mtime/br-old/er-old.log"
	ER_ME3_RUN_ROOT="$tmp/mtime" ER_GAME_DIR="$tmp/nogame" \
		expect 1 "a newer file from an older build is still refused" \
		evidence_for "deadbeef1234"

	ER_ME3_RUN_ROOT="$tmp/nonexistent" ER_GAME_DIR="$tmp/nonexistent" \
		expect 2 "with neither log directory present the answer is unmeasurable, not refused" \
		evidence_for "deadbeef1234"

	mkdir -p "$tmp/nobuild/br-nobuild"
	printf 'some other log\n' >"$tmp/nobuild/br-nobuild/er-thing.log"
	ER_ME3_RUN_ROOT="$tmp/nobuild" ER_GAME_DIR="$tmp/nogame" \
		expect 1 "a log with no build line is not evidence" \
		evidence_for "deadbeef1234"

	# Carry-forward against this repository's own history (the scope tool needs real commits);
	# skipped when the commits are absent.
	local ran_sha tip_sha other_sha
	ran_sha=466e3dd4 # policy + hook only on top of it
	tip_sha=63525d77
	other_sha=392b4b3c # a commit under crates/ sits between this one and the tip
	if git cat-file -e "$ran_sha^{commit}" 2>/dev/null &&
		git cat-file -e "$tip_sha^{commit}" 2>/dev/null &&
		git cat-file -e "$other_sha^{commit}" 2>/dev/null; then
		expect 0 "a run carries forward to a tip that adds no cargo work" \
			carried_forward "$ran_sha" "$tip_sha"
		expect 1 "a run does NOT carry forward across a change cargo compiles" \
			carried_forward "$other_sha" "$tip_sha"

		# The `.github/` case, which the scope tool alone refuses.
		local workflow_only_sha workflow_base_sha
		workflow_only_sha=bd7cbc7b # ci: pin OPA -- .github/workflows/check.yml and nothing else
		workflow_base_sha=b69c1e79 # its parent, so the diff between them is that one file
		if git cat-file -e "$workflow_only_sha^{commit}" 2>/dev/null &&
			git cat-file -e "$workflow_base_sha^{commit}" 2>/dev/null; then
			expect 0 "a workflow-only commit carries forward" \
				carried_forward "$workflow_base_sha" "$workflow_only_sha"
			expect 1 "the scope tool alone would have refused it" \
				scope_says_no_cargo_work "$workflow_base_sha" "$workflow_only_sha"
		fi
	else
		printf '  skip  carry-forward (the fixture commits are not in this clone)\n'
	fi

	# A deletion under crates/ is unprovable, not unproven: a run would exercise the removed code.
	local del="$tmp/deletion"
	mkdir -p "$del/crates/er-gone"
	(
		cd "$del" || exit 1
		git init -q . 2>/dev/null
		git config user.email selftest@example.invalid
		git config user.name selftest
		git config commit.gpgsign false
		printf 'fn main() {}\n' >crates/er-gone/lib.rs
		git add -A && git commit -qm "add the crate" --no-verify
		git rm -q -r crates/er-gone && git commit -qm "delete the crate" --no-verify
	) >/dev/null 2>&1
	if git -C "$del" rev-parse --verify --quiet HEAD >/dev/null 2>&1; then
		local deleted_paths kept_paths
		deleted_paths="$(git -C "$del" show --name-only --diff-filter=d --format= HEAD)"
		kept_paths="$(git -C "$del" show --name-only --format= HEAD)"
		names_a_crate() { grep -q '^crates/' <<<"$1"; }
		expect 1 "a crates/ deletion leaves no path the gate would ask a run to prove" \
			names_a_crate "$deleted_paths"
		expect 0 "without the filter the same commit does look like changed game code" \
			names_a_crate "$kept_paths"
	else
		printf '  skip  deletion (a throwaway repository could not be created)\n'
	fi

	# The gate judges the pushed sha, not the checked-out one: `HEAD` changes a crate, the pushed
	# branch only a script.
	local two="$tmp/two-branches"
	mkdir -p "$two/crates/er-thing" "$two/scripts"
	(
		cd "$two" || exit 1
		git init -q -b base . 2>/dev/null
		git config user.email selftest@example.invalid
		git config user.name selftest
		git config commit.gpgsign false
		printf 'fn main() {}\n' >crates/er-thing/lib.rs
		git add -A && git commit -qm "the base" --no-verify
		git checkout -q -b scripts-only
		printf 'echo hi\n' >scripts/thing.sh
		git add -A && git commit -qm "a script only" --no-verify
		git checkout -q base
		printf 'fn main() { todo!() }\n' >crates/er-thing/lib.rs
		git add -A && git commit -qm "game code" --no-verify
	) >/dev/null 2>&1
	if git -C "$two" rev-parse --verify --quiet scripts-only >/dev/null 2>&1; then
		judge_in() { # judge_in <sha to push>
			(
				cd "$two" || exit 1
				# Unset, not inherited from a pre-push run under the override.
				unset ER_ALLOW_UNPROVEN_PUSH
				ER_ME3_RUN_ROOT="$tmp/nobuild" ER_GAME_DIR="$tmp/nogame" \
					bash "$repo_root/scripts/check-runtime-evidence.sh" "$1"
			)
		}
		expect 0 "a pushed sha touching no crate is allowed from a checkout whose HEAD does" \
			judge_in "$(git -C "$two" rev-parse scripts-only)"
		expect 1 "a pushed sha that does change a crate is still refused" \
			judge_in "$(git -C "$two" rev-parse base)"
	else
		printf '  skip  pushed-sha judging (a throwaway repository could not be created)\n'
	fi

	# A long diff with SIGPIPE ignored, as git runs the hook (see `carried_forward`; measured
	# 2026-10-13 with 8000 paths). Plumbing, one blob under every path, so no files are written.
	local many="$tmp/many-paths"
	mkdir -p "$many"
	(
		cd "$many" || exit 1
		git init -q -b base . 2>/dev/null
		git config user.email selftest@example.invalid
		git config user.name selftest
		git config commit.gpgsign false
		printf 'seed\n' >seed
		git add seed && git commit -qm "the base" --no-verify
		blob="$(git hash-object -w seed)"
		for heavy in crate:crates/er-many/src script:scripts/many; do
			git read-tree base
			for ((i = 1; i <= 8000; i++)); do
				printf '100644 blob %s\t%s/file-%05d.rs\n' "$blob" "${heavy#*:}" "$i"
			done | git update-index --index-info
			git branch "${heavy%%:*}-heavy" \
				"$(git commit-tree -p base -m "${heavy#*:}" "$(git write-tree)")"
		done
	) >/dev/null 2>&1
	if git -C "$many" rev-parse --verify --quiet crate-heavy >/dev/null 2>&1 &&
		git -C "$many" rev-parse --verify --quiet script-heavy >/dev/null 2>&1; then
		# expect_piped <wanted rc> <empty|no-broken-pipe> <description> <command...>
		# Also judges stderr: `empty` wants nothing, `no-broken-pipe` admits refusal text only.
		expect_piped() {
			local wanted="$1" stderr_rule="$2" description="$3" err got
			shift 3
			err="$(
				cd "$many" || exit 1
				trap '' PIPE
				unset ER_ALLOW_UNPROVEN_PUSH
				ER_ME3_RUN_ROOT="$tmp/nobuild" ER_GAME_DIR="$tmp/nogame" "$@" 2>&1 >/dev/null
			)"
			got=$?
			local stderr_ok=1
			case "$stderr_rule" in
			empty) [ -z "$err" ] || stderr_ok=0 ;;
			no-broken-pipe) ! grep -q 'Broken pipe' <<<"$err" || stderr_ok=0 ;;
			esac
			if [ "$got" = "$wanted" ] && [ "$stderr_ok" -eq 1 ]; then
				printf '  ok    %s\n' "$description"
			else
				printf '  FAIL  %s (wanted rc %s, got %s; stderr: %s)\n' \
					"$description" "$wanted" "$got" "$(head -1 <<<"$err")"
				failures=$((failures + 1))
			fi
		}
		expect_piped 1 empty "8000 changed paths under crates/ do not carry forward, silently" \
			carried_forward base crate-heavy
		expect_piped 0 empty "8000 changed paths under scripts/ still carry forward, silently" \
			carried_forward base script-heavy
		expect_piped 1 no-broken-pipe "a pushed sha with 8000 crate paths is refused" \
			bash "$repo_root/scripts/check-runtime-evidence.sh" crate-heavy
	else
		printf '  skip  long diff (a throwaway repository could not be created)\n'
	fi

	# Against this repository's history (2026-10-19): the newest logs are another branch's tip
	# (`90f5bcf6`) and an unrelated commit (`1a4b82ed`); the proving run is an older `f8716805`, and
	# the commits from there to tip `581fb93f` touch only docs/ and scripts/. The capped scan stops
	# after the two newest build shas. Skipped once the tip is in origin/main.
	local x_tip=581fb93f x_ran=f8716805 x_other=90f5bcf6 x_third=1a4b82ed
	local x_have=1 x_sha
	for x_sha in "$x_tip" "$x_ran" "$x_other" "$x_third"; do
		git cat-file -e "$x_sha^{commit}" 2>/dev/null || x_have=0
	done
	if [ "$x_have" -eq 1 ] &&
		git rev-parse --verify --quiet refs/remotes/origin/main >/dev/null 2>&1 &&
		grep -q '^crates/' <<<"$(git diff --name-only --diff-filter=d "refs/remotes/origin/main...$x_tip" 2>/dev/null)"; then
		local x="$tmp/cross-branch"
		mkdir -p "$x/runs/br-20261020-000550-3548" "$x/runs/br-20261020-010000-aaaa" \
			"$x/runs/br-20261020-020000-bbbb" "$x/game"
		x_log() { # x_log <sha> <file> <age>
			printf 'build git=%s module=er_quickload.dll base=0x1 pe=0x2 (t)\nmore\n' \
				"$(git rev-parse "$1")" >"$2"
			touch -d "$3" "$2" 2>/dev/null || true
		}
		x_log "$x_ran" "$x/runs/br-20261020-000550-3548/er-quickload-autoload-debug.log" '-3 hours'
		x_log "$x_third" "$x/runs/br-20261020-010000-aaaa/er-quickload-autoload-debug.log" '-2 hours'
		x_log "$x_other" "$x/runs/br-20261020-020000-bbbb/er-quickload-autoload-debug.log" '-1 hour'
		x_log "$x_other" "$x/game/er-quickload-autoload-debug.log" 'now'
		mkdir -p "$x/runs-without"
		cp -rf "$x/runs/br-20261020-010000-aaaa" "$x/runs/br-20261020-020000-bbbb" "$x/runs-without/"
		judge_cross() { # judge_cross <run root>
			(
				cd "$repo_root" || exit 1
				unset ER_ALLOW_UNPROVEN_PUSH
				ER_ME3_RUN_ROOT="$1" ER_GAME_DIR="$x/game" \
					bash "$repo_root/scripts/check-runtime-evidence.sh" "$x_tip"
			)
		}
		capped_sees_ran() { # the scan the signal used to read, uncapped only by --exhaustive
			ER_ME3_RUN_ROOT="$x/runs" ER_GAME_DIR="$x/game" \
				python3 "$repo_root/scripts/er-runtime-evidence.py" --head "$x_tip" </dev/null |
				grep -q "^candidate $(git rev-parse "$x_ran") "
		}
		expect 1 "the capped scan never reaches the older run that proves the ancestor" \
			capped_sees_ran
		expect 0 "an older run proving an ancestor carries past newer logs from another branch" \
			judge_cross "$x/runs"
		expect 1 "without that older run the same push is refused" \
			judge_cross "$x/runs-without"
	else
		printf '  skip  cross-branch carry-forward (the fixture commits are not in this clone, or are merged)\n'
	fi

	# The cupcake signal must agree with this script, driven end to end on the same shape as above
	# in a throwaway repository.
	local signal="$repo_root/.cupcake/signals/runtime_evidence_for_head.sh"
	local sg="$tmp/signal-agrees"
	mkdir -p "$sg/repo/crates/er-thing" "$sg/repo/scripts" "$sg/game"
	(
		cd "$sg/repo" || exit 1
		git init -q -b main . 2>/dev/null
		git config user.email selftest@example.invalid
		git config user.name selftest
		git config commit.gpgsign false
		printf 'fn a() {}\n' >crates/er-thing/lib.rs
		git add -A && git commit -qm "the base" --no-verify
		git update-ref refs/remotes/origin/main HEAD
		git checkout -q -b other
		printf 'fn b() {}\n' >crates/er-thing/lib.rs
		git add -A && git commit -qm "another branch's game code" --no-verify
		printf 'fn c() {}\n' >crates/er-thing/lib.rs
		git add -A && git commit -qm "another branch's tip" --no-verify
		git checkout -q -b mine main
		printf 'fn d() {}\n' >crates/er-thing/lib.rs
		git add -A && git commit -qm "game code that ran" --no-verify
		printf 'echo 1\n' >scripts/one.sh
		git add -A && git commit -qm "a script" --no-verify
		printf 'echo 2\n' >scripts/two.sh
		git add -A && git commit -qm "another script" --no-verify
	) >/dev/null 2>&1
	if [ -f "$signal" ] && git -C "$sg/repo" rev-parse --verify --quiet mine >/dev/null 2>&1; then
		sg_log() { # sg_log <rev> <file> <age>
			mkdir -p "$(dirname "$2")"
			printf 'build git=%s module=er_quickload.dll base=0x1 pe=0x2 (t)\n' \
				"$(git -C "$sg/repo" rev-parse "$1")" >"$2"
			touch -d "$3" "$2" 2>/dev/null || true
		}
		sg_log mine~2 "$sg/runs/br-1-older/er-quickload-autoload-debug.log" '-3 hours'
		sg_log other~1 "$sg/runs/br-2-newer/er-quickload-autoload-debug.log" '-2 hours'
		sg_log other "$sg/runs/br-3-newest/er-quickload-autoload-debug.log" '-1 hour'
		sg_log other "$sg/game/er-quickload-autoload-debug.log" 'now'
		mkdir -p "$sg/runs-without"
		cp -rf "$sg/runs/br-2-newer" "$sg/runs/br-3-newest" "$sg/runs-without/"
		signal_says() { # signal_says <word> <run root> <command>
			local got
			got="$(
				cd "$sg/repo" || exit 1
				unset ER_ALLOW_UNPROVEN_PUSH CUPCAKE_RUNTIME_EVIDENCE_OVERRIDE
				printf '{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"%s"}}' "$3" |
					ER_ME3_RUN_ROOT="$2" ER_GAME_DIR="$sg/game" bash "$signal"
			)"
			[ "$got" = "$1" ]
		}
		judge_sg() { # judge_sg <run root>
			(
				cd "$sg/repo" || exit 1
				unset ER_ALLOW_UNPROVEN_PUSH
				ER_ME3_RUN_ROOT="$1" ER_GAME_DIR="$sg/game" bash "$repo_root/scripts/check-runtime-evidence.sh"
			)
		}
		expect 0 "this script carries the older run past another branch's newer logs" \
			judge_sg "$sg/runs"
		expect 0 "the signal agrees: OK on the push" \
			signal_says OK "$sg/runs" "git push origin mine"
		expect 1 "this script refuses once the older run is gone" \
			judge_sg "$sg/runs-without"
		expect 0 "the signal agrees: MISSING on the same push" \
			signal_says MISSING "$sg/runs-without" "git push origin mine"
		expect 0 "a command that is not a push gets no verdict from the signal" \
			signal_says UNKNOWN "$sg/runs-without" "cargo test -p er-thing"
	else
		printf '  skip  signal agreement (a throwaway repository could not be created)\n'
	fi

	rm -rf "$tmp"
	if [ "$failures" -eq 0 ]; then
		printf 'check-runtime-evidence selftest: PASS\n'
		return 0
	fi
	printf 'check-runtime-evidence selftest: %d failure(s)\n' "$failures"
	return 1
}

# judge_tip <tip sha> -> 0 allow the push, 1 refuse it. The sha is the pushed one, which
# `scripts/hooks/pre-push` reads from git's stdin, not necessarily the one checked out.
judge_tip() {
	local tip="$1"
	[ -n "$tip" ] || return 0

	# `--diff-filter=d` drops deleted paths: a deletion cannot be proven by a run.
	local changed
	if git rev-parse --verify --quiet refs/remotes/origin/main >/dev/null 2>&1; then
		changed="$(git diff --name-only --diff-filter=d "refs/remotes/origin/main...$tip" 2>/dev/null)"
	else
		changed="$(git show --name-only --diff-filter=d --format= "$tip" 2>/dev/null)"
	fi
	# A here-string, for the reason in `carried_forward`.
	if ! grep -q '^crates/' <<<"$changed"; then
		return 0
	fi

	local note rc candidates changed_file
	candidates="$(mktemp)"
	changed_file="$(mktemp)"
	printf '%s\n' "$changed" >"$changed_file"
	note="$(evidence_for "$tip" "$changed_file" 2>"$candidates")"
	rc=$?
	rm -f "$changed_file"

	# No log names the tip: take the newest candidate whose diff to the tip reaches no cargo.
	local carried_sha="" carried_where=""
	if [ "$rc" -eq 1 ]; then
		local sha where
		while read -r _ sha where; do
			[ -n "$sha" ] || continue
			if carried_forward "$sha" "$tip"; then
				carried_sha="$sha"
				carried_where="$where"
				break
			fi
		done <"$candidates"
	fi
	rm -f "$candidates"
	if [ -n "$carried_sha" ]; then
		printf 'pre-push: runtime evidence for %s carried forward -- %s ran %s, and %s adds nothing cargo compiles on top of it\n' \
			"$tip" "$carried_where" "${carried_sha:0:8}" "$tip" >&2
		return 0
	fi

	if [ "$rc" -eq 0 ]; then
		printf 'pre-push: runtime evidence for %s -- %s\n' "$tip" "$note" >&2
		return 0
	fi
	if [ "$rc" -eq 2 ]; then
		printf 'pre-push: runtime evidence unmeasurable for %s -- %s. Allowing.\n' "$tip" "$note" >&2
		return 0
	fi

	if [ "${ER_ALLOW_UNPROVEN_PUSH:-}" = "1" ]; then
		printf 'pre-push: pushing unproven code by ER_ALLOW_UNPROVEN_PUSH=1 -- %s\n' "$note" >&2
		return 0
	fi

	{
		printf '\n'
		printf 'pre-push: REFUSING -- this push changes code under crates/ that has never run.\n'
		printf '  tip       %s\n' "$tip"
		printf '  evidence  %s\n' "$note"
		printf '\n'
		printf '  A DLL log names the commit it was built from on its first line, and no log names\n'
		printf '  this one -- neither under the run root nor in the game directory, both of which\n'
		printf '  were read. Build it, launch it, and let the DLL write:\n'
		printf '\n'
		printf '    bash scripts/er-build-dlls.sh <package>\n'
		printf '    python3 scripts/er-run-branch.py --with <package> --stamp-only\n'
		printf '\n'
		printf '  A launcher run counts too -- its logs land in the game directory rather than the\n'
		printf '  run root. Commit before you build: the sha is stamped at build time, so building\n'
		printf '  first leaves the artifact carrying the previous commit (scripts/er-ship.sh does\n'
		printf '  the ordering for you). A tree left dirty in some other crate is fine; a tree\n'
		printf '  dirty inside the shell under test is not, and the evidence line above says which.\n'
		printf '\n'
		printf '  Or push a commit that does not change game code.\n'
		printf '  Deliberate override, which says so in the log: ER_ALLOW_UNPROVEN_PUSH=1\n'
		printf '\n'
	} >&2
	return 1
}

# Every pushed tip is judged; one refusal refuses the push. With no argument, the checked-out tip.
main() {
	if [ "${1:-}" = "--selftest" ]; then
		selftest
		return $?
	fi

	command -v git >/dev/null 2>&1 || return 0
	git rev-parse --git-dir >/dev/null 2>&1 || return 0

	local tips=() sha short
	for sha in "$@"; do
		[ -n "$sha" ] || continue
		short="$(git rev-parse --short "$sha" 2>/dev/null)" || continue
		tips+=("$short")
	done
	if [ "${#tips[@]}" -eq 0 ]; then
		short="$(git rev-parse --short HEAD 2>/dev/null)" || return 0
		[ -n "$short" ] || return 0
		tips+=("$short")
	fi

	local rc=0
	for short in "${tips[@]}"; do
		judge_tip "$short" || rc=1
	done
	return "$rc"
}

main "$@"
