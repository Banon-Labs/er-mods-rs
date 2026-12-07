# METADATA
# scope: package
# title: Put the count of week-old worktrees in front of every session
# authors: ["er-quickload agents"]
# custom:
#   severity: LOW
#   id: ER-EFFECTS-WORKTREE-LEDGER-CONTEXT
#   description: >-
#     User directive 2026-12-02, verbatim: "90 older worktrees. Damn. We really really really
#     really really need to get in a better habit of tracking these and deleting them when we are
#     done". On SessionStart, inject what scripts/worktree-ledger.py last measured (signal
#     worktree_ledger, read from the ledger's cache): how many worktrees idle for 7 days or more
#     are removable, how many hold work to review, and the commands that act on them. Nothing is
#     injected when none is a week old. The merge half is merged_pr_worktree.rego
#     (ER-EFFECTS-MERGED-PR-WORKTREE).
#   routing:
#     required_events: ["SessionStart"]
#     required_signals: ["worktree_ledger"]
package cupcake.policies.claude.worktree_ledger_context

import rego.v1

add_context contains context if {
	input.hook_event_name == "SessionStart"
	startswith(report, "WORKTREES")
	context := report
}

report := trim(matched, " \t\r\n")

# Signal value tolerates both the bare-string and {output: ...} shapes cupcake may hand back.
matched := p if {
	p := input.signals.worktree_ledger
	is_string(p)
} else := p if {
	p := input.signals.worktree_ledger.output
	is_string(p)
} else := ""
