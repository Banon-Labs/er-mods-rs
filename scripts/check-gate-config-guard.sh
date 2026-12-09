#!/usr/bin/env bash
# The gate suite must not damage the config it gates. A pre-push hook in a linked worktree inherits
# GIT_DIR (measured on git 2.55 by scripts/measure-git-hook-env.sh), which `git -C <fixture>` does
# not override, so a gate's fixture commands land on the shared config: on 2026-08-31 that wrote
# core.bare = true and unset core.hooksPath. This catches any gate that does it.
#
# A sourced file, so scripts/test-check-config-guard.sh drives the real text. Scoped to the two
# keys the damage lands on (a whole-file comparison would trip on other agents' writes), read
# through an explicit --git-dir, which outranks GIT_DIR and works after core.bare went true.
#
# Usage (sourced, never executed):
#   source scripts/check-gate-config-guard.sh
#   gate_config_snapshot "$repo_root"      # before any gate runs
#   ... gates ...
#   gate_config_report || failed=$((failed + 1))   # returns 1 and prints when the config moved

gate_config_key() {
	[[ -z "${GATE_CONFIG_COMMON_DIR:-}" ]] ||
		git --git-dir="$GATE_CONFIG_COMMON_DIR" config --get "$1" || true
}

# The hooks directory a configured value names, so that `scripts/hooks` and
# `<root>/scripts/hooks` compare equal.
#
# beads rewrites the first spelling to the second (`main.configureSharedHooksPath`); that is not
# damage, and scripts/check-git-hooks-installed.sh owns the spelling. An unset key or a redirect at
# another directory (`.beads/hooks`, `.githooks`) still compares unequal.
gate_config_hookdir() {
	local value=$1
	[[ -n "$value" ]] || return 0
	[[ "$value" == /* ]] || value="${GATE_CONFIG_ROOT:-.}/$value"
	# `-m` so a path whose last component does not exist still resolves, rather than printing
	# nothing and making two different directories compare equal as the empty string.
	realpath -m -- "$value" 2>/dev/null || printf '%s' "$value"
}

# The checkout-relative name a configured value gives its hooks directory: `scripts/hooks` for
# `scripts/hooks`, `<root>/scripts/hooks` and `<main checkout>/scripts/hooks` alike.
#
# In a linked worktree those are two directories, and beads writes the absolute spelling of the
# main checkout's one into the shared config: a suite run from .worktrees/cleanup-rust failed with
# `core.hooksPath scripts/hooks -> /home/banon/projects/er-mods-rs/scripts/hooks`, a re-spelling
# no gate made. A value outside both checkouts keeps its absolute path, so a redirect anywhere
# else still compares unequal.
gate_config_hookrel() {
	local dir prefix
	dir=$(gate_config_hookdir "$1")
	[[ -n "$dir" ]] || return 0
	# This checkout first: a linked worktree may live inside the main checkout (.worktrees/<name>).
	for prefix in "${GATE_CONFIG_ROOT:-}" "${GATE_CONFIG_MAIN_ROOT:-}"; do
		[[ -n "$prefix" ]] || continue
		prefix=$(realpath -m -- "$prefix" 2>/dev/null || printf '%s' "$prefix")
		[[ "$dir" == "$prefix"/* ]] || continue
		printf '%s' "${dir#"$prefix"/}"
		return 0
	done
	printf '%s' "$dir"
}

gate_config_snapshot() {
	local root=${1:-.}
	GATE_CONFIG_ROOT=$(cd -- "$root" && pwd)
	GATE_CONFIG_COMMON_DIR=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
	# The main checkout is the directory holding the common `.git`; a bare or separate git dir
	# names none, and then only this checkout's spelling is taken as the same directory.
	GATE_CONFIG_MAIN_ROOT=
	if [[ "${GATE_CONFIG_COMMON_DIR##*/}" == .git ]]; then
		GATE_CONFIG_MAIN_ROOT=$(realpath -m -- "${GATE_CONFIG_COMMON_DIR%/.git}" 2>/dev/null || true)
	fi
	GATE_CONFIG_BARE_BEFORE=$(gate_config_key core.bare)
	GATE_CONFIG_HOOKSPATH_BEFORE=$(gate_config_key core.hooksPath)
	GATE_CONFIG_HOOKDIR_BEFORE=$(gate_config_hookdir "$GATE_CONFIG_HOOKSPATH_BEFORE")
}

# 0 = the config is unchanged. 1 = it moved, and the report naming both keys has been printed.
gate_config_report() {
	local bare_after hookspath_after hookdir_after
	[[ -n "${GATE_CONFIG_COMMON_DIR:-}" ]] || return 0
	bare_after=$(gate_config_key core.bare)
	hookspath_after=$(gate_config_key core.hooksPath)
	hookdir_after=$(gate_config_hookdir "$hookspath_after")
	if [[ "$GATE_CONFIG_BARE_BEFORE" == "$bare_after" &&
		"$GATE_CONFIG_HOOKDIR_BEFORE" == "$hookdir_after" ]]; then
		# Same directory; report a re-spelling anyway.
		[[ "$GATE_CONFIG_HOOKSPATH_BEFORE" == "$hookspath_after" ]] ||
			printf 'note: core.hooksPath was re-spelled %s -> %s during this run; same directory (%s), so not a config change. beads writes the absolute form.\n' \
				"$GATE_CONFIG_HOOKSPATH_BEFORE" "$hookspath_after" "$hookdir_after" >&2
		return 0
	fi
	# From a linked worktree, `R` and `<main checkout>/R` (either way round) name the same
	# checkout-relative hooks directory: beads' spelling, reported but not refused.
	local rel_before rel_after
	rel_before=$(gate_config_hookrel "$GATE_CONFIG_HOOKSPATH_BEFORE")
	rel_after=$(gate_config_hookrel "$hookspath_after")
	if [[ "$GATE_CONFIG_BARE_BEFORE" == "$bare_after" && -n "$rel_before" && "$rel_before" == "$rel_after" ]]; then
		printf 'note: core.hooksPath was re-spelled %s -> %s during this run; both name %s of a checkout (this one %s, the main one %s), so not a config change. beads writes the main checkout'"'"'s absolute form.\n' \
			"$GATE_CONFIG_HOOKSPATH_BEFORE" "$hookspath_after" "$rel_after" \
			"$GATE_CONFIG_ROOT" "${GATE_CONFIG_MAIN_ROOT:-<none>}" >&2
		return 0
	fi
	echo "FAIL: this gate suite CHANGED the repository configuration it was checking." >&2
	echo "  $GATE_CONFIG_COMMON_DIR/config" >&2
	echo "    core.bare      ${GATE_CONFIG_BARE_BEFORE:-<unset>} -> ${bare_after:-<unset>}" >&2
	echo "    core.hooksPath ${GATE_CONFIG_HOOKSPATH_BEFORE:-<unset>} -> ${hookspath_after:-<unset>}" >&2
	echo "  A gate built a git fixture without scrubbing its environment first. If this ran from a" >&2
	echo "  LINKED WORKTREE, its hooks inherit GIT_DIR and 'git -C <fixture>' does not override it," >&2
	echo "  so fixture-only work lands on the shared config. Confirm with:" >&2
	echo "      bash scripts/measure-git-hook-env.sh" >&2
	# Every `--stage` child runs this guard too, so the culprit stage's own log has this block.
	echo "  WHICH stage did it: the same block is in that stage's own log, because every --stage" >&2
	echo "  child runs this guard too. Look there first:" >&2
	echo "      grep -l 'CHANGED the repository configuration' /run/user/1000/er-mods-rs-check-stages/*.log" >&2
	echo "  Fix the offending script with: unset \$(git rev-parse --local-env-vars)" >&2
	echo "  Repair this checkout with: git config core.bare false && bash scripts/install-git-hooks.sh" >&2
	return 1
}
