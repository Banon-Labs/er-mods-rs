# OPA unit tests for no_unwatched_pr_ci. Run with:
#   opa test .cupcake/policies/claude/no_unwatched_pr_ci.rego \
#     .cupcake/tests/no_unwatched_pr_ci_test.rego
package cupcake.policies.claude.no_unwatched_pr_ci_test

import rego.v1

import data.cupcake.policies.claude.no_unwatched_pr_ci as guard

pr := "UNWATCHEDPRCI:PR #725 (https://github.com/Banon-Labs/er-mods-rs/pull/725, head refactor/test-kits): nothing has watched its checks since it was opened => run with run_in_background: true `gh pr checks 725 --watch --repo Banon-Labs/er-mods-rs`, then `python3 scripts/kitty-tail-task.py --split --title 'CI: PR #725' --file <its output file>`"

stop_event(sig) := {
	"hook_event_name": "Stop",
	"signals": {"last_assistant_unwatched_pr_ci": sig},
}

rule_ids(halts) := {d.rule_id | some d in halts}

test_halt_on_tagged_signal if {
	halts := guard.halt with input as stop_event(pr)
	"ER-EFFECTS-NO-UNWATCHED-PR-CI" in rule_ids(halts)
}

test_reason_names_pr_watcher_and_split if {
	halts := guard.halt with input as stop_event(pr)
	some d in halts
	contains(d.reason, "https://github.com/Banon-Labs/er-mods-rs/pull/725")
	contains(d.reason, "gh pr checks 725 --watch --repo Banon-Labs/er-mods-rs")
	contains(d.reason, "kitty-tail-task.py --split --title 'CI: PR #725'")
	contains(d.reason, "run_in_background: true")
	contains(d.reason, "merged or closed")
}

test_halt_on_object_signal if {
	halts := guard.halt with input as {
		"hook_event_name": "Stop",
		"signals": {"last_assistant_unwatched_pr_ci": {"output": pr, "exit_code": 0}},
	}
	"ER-EFFECTS-NO-UNWATCHED-PR-CI" in rule_ids(halts)
}

test_no_halt_on_empty_signal if {
	halts := guard.halt with input as stop_event("")
	count(halts) == 0
}

test_no_halt_on_bare_tag if {
	halts := guard.halt with input as stop_event("UNWATCHEDPRCI:  ")
	count(halts) == 0
}

test_no_halt_on_untagged_signal if {
	halts := guard.halt with input as stop_event("PR #725 is open")
	count(halts) == 0
}

test_no_halt_on_non_stop_event if {
	halts := guard.halt with input as {
		"hook_event_name": "PreToolUse",
		"signals": {"last_assistant_unwatched_pr_ci": pr},
	}
	count(halts) == 0
}
