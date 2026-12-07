# OPA unit tests for merged_pr_worktree (the Stop-event halt on a turn that merged a PR, or said
# one merged, while that PR's worktree is still on disk). Run with:
#   opa test .cupcake/policies/claude/merged_pr_worktree.rego \
#     .cupcake/tests/merged_pr_worktree_test.rego
package cupcake.policies.claude.merged_pr_worktree_test

import rego.v1

import data.cupcake.policies.claude.merged_pr_worktree as guard

facts := concat("", [
	"MERGEDWT|prs=#673|commands=python3 scripts/after-merge-cleanup.py 673",
	"|worktrees=#673: /r/.worktrees/data-true-combos-toml (data/true-combos-toml)",
])

facts_two := concat("", [
	"MERGEDWT|prs=#673, #674",
	"|commands=python3 scripts/after-merge-cleanup.py 673; python3 scripts/after-merge-cleanup.py 674",
	"|worktrees=#673: /r/.worktrees/a (data/a); #674: /r/.worktrees/b (data/b)",
])

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_merged_worktree": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_facts_string_signal if {
	halts := guard.halt with input as stop_event(facts)
	"ER-EFFECTS-MERGED-PR-WORKTREE" in rule_ids(halts)
}

test_halt_on_facts_object_signal if {
	halts := guard.halt with input as stop_event({"output": facts, "exit_code": 0})
	"ER-EFFECTS-MERGED-PR-WORKTREE" in rule_ids(halts)
}

test_reason_names_pr_worktree_and_command if {
	halts := guard.halt with input as stop_event(facts)
	some d in halts
	contains(d.reason, "PR #673 merged")
	contains(d.reason, "/r/.worktrees/data-true-combos-toml (data/true-combos-toml)")
	contains(d.reason, "python3 scripts/after-merge-cleanup.py 673")
	contains(d.reason, "deleting them when we are done")
}

test_reason_names_a_command_per_pr if {
	halts := guard.halt with input as stop_event(facts_two)
	some d in halts
	contains(d.reason, "python3 scripts/after-merge-cleanup.py 673; python3 scripts/after-merge-cleanup.py 674")
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_unrelated_output if {
	halts := guard.halt with input as stop_event("something else")
	count(halts) == 0
}

test_no_halt_on_other_event if {
	halts := guard.halt with input as {"hook_event_name": "PreToolUse", "signals": {"last_assistant_merged_worktree": facts}}
	count(halts) == 0
}
