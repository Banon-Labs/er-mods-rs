# OPA unit tests for worktree_ledger_context (the SessionStart count of week-old worktrees from
# scripts/worktree-ledger.py's cache). Run with:
#   opa test .cupcake/policies/claude/worktree_ledger_context.rego \
#     .cupcake/tests/worktree_ledger_context_test.rego
package cupcake.policies.claude.worktree_ledger_context_test

import rego.v1

import data.cupcake.policies.claude.worktree_ledger_context as ctx

line := concat("", [
	"WORKTREES (python3 scripts/worktree-ledger.py, inventory taken 2 h ago): of 275 worktrees, ",
	"40 idle over 7 days are removable (clean, nothing unmerged, no live process) and 90 idle over ",
	"7 days hold uncommitted or unmerged work to review.",
])

start_event(sig) := {
	"hook_event_name": "SessionStart",
	"signals": {"worktree_ledger": sig},
}

test_context_carries_the_line if {
	ctxs := ctx.add_context with input as start_event(line)
	count(ctxs) == 1
	some c in ctxs
	contains(c, "40 idle over 7 days are removable")
	contains(c, "90 idle over 7 days hold")
}

test_context_on_object_signal if {
	ctxs := ctx.add_context with input as start_event({"output": concat("", [line, "\n"]), "exit_code": 0})
	count(ctxs) == 1
}

test_no_context_on_empty_signal if {
	ctxs := ctx.add_context with input as start_event("")
	count(ctxs) == 0
}

test_no_context_on_unrelated_output if {
	ctxs := ctx.add_context with input as start_event("Traceback (most recent call last):")
	count(ctxs) == 0
}

test_no_context_on_other_event if {
	ctxs := ctx.add_context with input as {"hook_event_name": "UserPromptSubmit", "signals": {"worktree_ledger": line}}
	count(ctxs) == 0
}
