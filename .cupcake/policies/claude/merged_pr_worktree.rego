# METADATA
# scope: package
# title: A merged PR's worktree goes when the PR merges
# authors: ["er-quickload agents"]
# custom:
#   severity: MEDIUM
#   id: ER-EFFECTS-MERGED-PR-WORKTREE
#   description: >-
#     User directive 2026-12-02, verbatim: "90 older worktrees. Damn. We really really really
#     really really need to get in a better habit of tracking these and deleting them when we are
#     done". The inventory that day (scripts/worktree-ledger.py) counted 275 registered worktrees,
#     dozens of them holding the branch of a PR merged days before. The signal fires when the last
#     turn ran gh pr merge <N> without an error, or its closing message says a PR merged, the PR is
#     MERGED on GitHub, a worktree other than the main checkout still holds its head branch, and the
#     session never ran scripts/after-merge-cleanup.py <N> (scripts/cupcake_merged_worktree.py,
#     --selftest). The halt names each PR, its worktree and the command.
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_merged_worktree"]
package cupcake.policies.claude.merged_pr_worktree

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	startswith(raw, "MERGEDWT")
	decision := {
		"rule_id": "ER-EFFECTS-MERGED-PR-WORKTREE",
		"reason": concat("", [
			"PR ", prs, " merged, and its worktree is still on disk: ", worktrees, ". ",
			"Run python3 scripts/after-merge-cleanup.py <N> for each (", commands,
			"): it removes the worktree and deletes the merged branch, or prints what in it still needs review ",
			"(uncommitted files, commits neither origin/main nor the PR holds, a live process). Either answer ends this halt; ",
			"the next merge can chain it: gh pr merge <N> --merge && python3 scripts/after-merge-cleanup.py <N>. ",
			"User directive 2026-12-02: \"90 older worktrees. Damn. We really really really really really need to get in a better habit of tracking these and deleting them when we are done\".",
		]),
		"severity": "MEDIUM",
	}
}

# --- signal parsing ------------------------------------------------------------------------------
# MERGEDWT|prs=..|commands=..|worktrees=..
fact[k] := v if {
	some kv in split(raw, "|")
	n := indexof(kv, "=")
	n > 0
	k := trim(substring(kv, 0, n), " \t\r\n")
	v := trim(substring(kv, n + 1, -1), " \t\r\n")
}

prs := object.get(fact, "prs", "the PR")

worktrees := object.get(fact, "worktrees", "")

commands := object.get(fact, "commands", "python3 scripts/after-merge-cleanup.py <N>")

raw := trim(matched_facts, " \t\r\n")

# Signal value tolerates both the bare-string and {output: ...} shapes cupcake may hand back.
matched_facts := p if {
	p := input.signals.last_assistant_merged_worktree
	is_string(p)
} else := p if {
	p := input.signals.last_assistant_merged_worktree.output
	is_string(p)
} else := ""
