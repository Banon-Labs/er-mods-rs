# OPA unit tests for no_work_on_stale_main.
#
# Not loaded by the cupcake engine. Run with:
#   opa test .cupcake/policies/claude/no_work_on_stale_main.rego \
#            .cupcake/tests/no_work_on_stale_main_test.rego
# Which tool calls start work, and the repository measurement, are the signal's
# (`python3 scripts/cupcake_main_sync.py --selftest`); these tests cover the policy's reading.
package cupcake.policies.claude.no_work_on_stale_main_test

import rego.v1

import data.cupcake.policies.claude.no_work_on_stale_main as guard

RULE := "ER-EFFECTS-NO-WORK-ON-STALE-MAIN"

BEHIND := "MAINSYNC\tBEHIND\t/home/banon/projects/er-mods-rs\t55\t2593744ef235\t0aafbf04aaaa\tgit -C /home/banon/projects/er-mods-rs pull --ff-only origin main\tEdit of /home/banon/projects/er-mods-rs/AGENTS.md"

UNFETCHED := "MAINSYNC\tBEHIND\t/r\t?\t111111111111\t222222222222\tgit -C /r fetch origin main:main\tgit worktree add"

DIVERGED := "MAINSYNC\tDIVERGED\t/r\t3\t111111111111\t222222222222\tgit -C /r pull --ff-only origin main\tAgent launch"

event(tool, signal) := {
	"hook_event_name": "PreToolUse",
	"tool_name": tool,
	"tool_input": {},
	"signals": {"main_sync_state": signal},
}

reasons(ev) := {d.reason | some d in guard.deny with input as ev; d.rule_id == RULE}

denied(ev) if count(reasons(ev)) > 0

test_deny_edit_when_behind if {
	rs := reasons(event("Edit", BEHIND))
	some r in rs
	contains(r, "git -C /home/banon/projects/er-mods-rs pull --ff-only origin main")
	contains(r, "55 commit(s) it lacks")
}

test_deny_each_work_tool_when_behind if {
	every tool in ["Write", "MultiEdit", "NotebookEdit", "Agent", "Task", "Bash", "edit", "agent"] {
		denied(event(tool, BEHIND))
	}
}

test_deny_unfetched_names_ref_only_sync if {
	some r in reasons(event("Bash", UNFETCHED))
	contains(r, "git -C /r fetch origin main:main")
	contains(r, "not fetched yet")
}

test_deny_diverged_does_not_offer_a_fast_forward if {
	some r in reasons(event("Agent", DIVERGED))
	contains(r, "has diverged")
	contains(r, "log --oneline origin/main..main")
	not contains(r, "pull --ff-only")
}

# The signal's failure record (`{"error", "output", ...}`) carries its output.
test_deny_reads_failure_record_output if {
	denied(event("Edit", {"output": BEHIND, "exit_code": 0}))
}

test_allow_in_sync if {
	not denied(event("Edit", ""))
}

test_allow_absent_signal if {
	not denied({"hook_event_name": "PreToolUse", "tool_name": "Edit", "tool_input": {}, "signals": {}})
}

test_allow_failed_signal if {
	not denied(event("Edit", {"error": "timed out", "exit_code": 124}))
}

test_allow_other_tools if {
	not denied(event("Read", BEHIND))
	not denied(event("Grep", BEHIND))
}

test_allow_other_events if {
	not denied({"hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_input": {}, "signals": {"main_sync_state": BEHIND}})
}

test_allow_malformed_line if {
	not denied(event("Edit", "MAINSYNC\tBEHIND\t/r"))
	not denied(event("Edit", "MAINSYNC\tCURRENT\t/r\t0\ta\tb\tc\td"))
}
