#!/usr/bin/env bash
# Run one push in the foreground and stream its gate verdicts, so the thing that started the push
# is also the thing that learns it finished.
#
# A push runs the 10-15 minute gate suite, past the harness cap on a background command; a
# detached `setsid nohup git push &` once failed unnoticed for 29 minutes (2026-09-14). Point a
# Monitor at this script and the monitor is the push: it ends when the push ends.
#
#   bash /abs/path/scripts/er-push-watched.sh <local-ref> <remote-branch> [remote]
#
# The throttle cupcake requires of a Monitor is applied inside, resolved relative to this file: a
# helper reached in another checkout once vanished on a branch switch and SIGPIPE killed the push.
#
# A ref that carries no commit main lacks is refused before the gate suite runs: on 2026-09-14 a
# worktree branch that had never moved was pushed to a PR branch and took two commits off it
# (`refuse_a_ref_that_carries_no_work`).
set -uo pipefail

local_ref=${1:?usage: er-push-watched.sh <local-ref> <remote-branch> [remote]}
remote_branch=${2:?usage: er-push-watched.sh <local-ref> <remote-branch> [remote]}
remote=${3:-origin}

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
throttle="$script_dir/monitor-throttle.py"

repo_root=$(git rev-parse --show-toplevel)
cd "$repo_root" || exit 1

# 3: find your commits on another branch. 4: fix the repository or network and retry.
readonly EXIT_REF_CARRIES_NO_WORK=3
readonly EXIT_CANNOT_ANSWER=4

# Refuses when `git rev-list --count <main>..<ref>` is zero, i.e. the ref is an ancestor of main
# (not only equal to it: a stale worktree branch falls behind main as it moves). No deletion can be
# spelled here: the refspec's source is always the ref this script was handed.
#
# Main is fetched, not read from refs/remotes: a stale tracking ref fails open. `FETCH_HEAD` because
# the remote may be a path with no tracking ref. Anything unresolvable refuses.
refuse_a_ref_that_carries_no_work() {
	local tip base ahead

	# The spelled-out way past, for a push that means to point a remote branch at main.
	if [ -n "${ER_PUSH_WATCHED_ALLOW_NO_COMMITS:-}" ]; then
		printf 'push: ER_PUSH_WATCHED_ALLOW_NO_COMMITS is set -- not asking whether %s carries any commit\n' \
			"$local_ref"
		return 0
	fi

	if ! tip=$(git rev-parse --verify --quiet "$local_ref^{commit}"); then
		printf 'push: refusing -- %s does not name a commit in %s, so there is nothing to compare against main\n' \
			"$local_ref" "$repo_root" >&2
		exit "$EXIT_CANNOT_ANSWER"
	fi

	if ! timeout 25 git fetch --quiet "$remote" main; then
		printf 'push: refusing -- could not fetch main from %s, and the alternative is comparing %s against a local view of main that may be old\n' \
			"$remote" "$local_ref" >&2
		exit "$EXIT_CANNOT_ANSWER"
	fi

	if ! base=$(git rev-parse --verify --quiet 'FETCH_HEAD^{commit}'); then
		printf 'push: refusing -- the fetch from %s left no FETCH_HEAD to read main out of\n' \
			"$remote" >&2
		exit "$EXIT_CANNOT_ANSWER"
	fi

	if ! ahead=$(git rev-list --count "$base..$tip"); then
		printf 'push: refusing -- could not count the commits on %s that main does not have\n' \
			"$local_ref" >&2
		exit "$EXIT_CANNOT_ANSWER"
	fi

	if [ "$ahead" -gt 0 ]; then
		return 0
	fi

	# Both tips and subjects: main's subject on the branch is the tell.
	{
		printf 'push: REFUSED -- %s carries no commit that main does not already have.\n' "$local_ref"
		printf '\n'
		printf '  %-30s %s  %s\n' "$local_ref" \
			"$(git rev-parse --short "$tip")" "$(git log -1 --format=%s "$tip")"
		printf '  %-30s %s  %s\n' "$remote/main (just fetched)" \
			"$(git rev-parse --short "$base")" "$(git log -1 --format=%s "$base")"
		printf '  %-30s %s\n' 'commits on it main lacks' "$ahead"
		printf '\n'
		printf '  That is the shape of a branch that never moved. A worktree subagent is created on\n'
		printf '  worktree-agent-<id>, and when its brief sends it to commit on some other branch instead,\n'
		printf '  that branch still points at the main it was created from. Pushing it would overwrite\n'
		printf '  %s/%s with main; on 2026-09-14 that took two commits off PR #448.\n' \
			"$remote" "$remote_branch"
		printf '\n'
		printf '  Find where the work actually went before pushing anything:\n'
		printf '      git log --oneline -3 %s\n' "$local_ref"
		printf '      git for-each-ref --contains <the-sha-you-expect> --format="%%(refname:short)"\n'
		printf '\n'
		printf '  If pointing %s/%s at main really is the intent, say so:\n' "$remote" "$remote_branch"
		printf '      ER_PUSH_WATCHED_ALLOW_NO_COMMITS=1 bash %s %s %s %s\n' \
			"${BASH_SOURCE[0]}" "$local_ref" "$remote_branch" "$remote"
	} >&2
	exit "$EXIT_REF_CARRIES_NO_WORK"
}

# Re-run once with every line throttled; a missing throttle is a hard stop.
if [ -z "${ER_PUSH_WATCHED_THROTTLED:-}" ]; then
	if [ ! -f "$throttle" ]; then
		printf 'push: refusing -- %s is missing, so this stream cannot be throttled\n' "$throttle" >&2
		exit 2
	fi
	# Above the re-exec: one fetch, and the multi-line refusal is not collapsed by the throttle.
	refuse_a_ref_that_carries_no_work
	ER_PUSH_WATCHED_THROTTLED=1 bash "${BASH_SOURCE[0]}" "$local_ref" "$remote_branch" "$remote" |
		python3 "$throttle" 15
	exit "${PIPESTATUS[0]}"
fi

# An explicit refspec, so the pre-push guard sees a destination that cannot be main.
printf 'push: %s -> %s/%s\n' "$local_ref" "$remote" "$remote_branch"

# Stage verdicts and failure signatures alike, so a refusal is never silence.
git push --force-with-lease "$remote" \
	"$local_ref:refs/heads/$remote_branch" 2>&1 |
	grep -E --line-buffered \
		-e '^>>> stage' \
		-e 'RED \(exit' \
		-e '^  FAILED ' \
		-e '^RED --' \
		-e 'REFUSED' \
		-e 'error: failed to push' \
		-e 'rejected' \
		-e "-> $remote_branch"

status=${PIPESTATUS[0]}
if [ "$status" -eq 0 ]; then
	printf 'push: ok %s -> %s/%s\n' "$local_ref" "$remote" "$remote_branch"
else
	printf 'push: failed (exit %s) %s -> %s/%s\n' "$status" "$local_ref" "$remote" "$remote_branch"
fi
exit "$status"
