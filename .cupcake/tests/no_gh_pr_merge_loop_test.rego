# OPA unit tests for no_gh_pr_merge_loop. Run with:
#   opa test .cupcake/system/commands.rego \
#            .cupcake/policies/claude/no_gh_pr_merge_loop.rego \
#     .cupcake/tests/no_gh_pr_merge_loop_test.rego
package cupcake.policies.claude.no_gh_pr_merge_loop_test

import rego.v1

import data.cupcake.policies.claude.no_gh_pr_merge_loop as guard

RULE := "ER-EFFECTS-NO-GH-PR-MERGE-LOOP"

bash_event(cmd) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd},
}

denied(cmd) if {
	some d in guard.deny with input as bash_event(cmd)
	d.rule_id == RULE
}

# --- the case this exists for -------------------------------------------------

# The shape of the loop that retried a conflicting PR for hours.
incident := concat("\n", [
	"while true; do",
	"  for pr in 801 802 803; do",
	`    st=$(gh pr view $pr --json state -q .state)`,
	`    [ "$st" = MERGED ] && continue`,
	`    if gh pr checks $pr >/dev/null 2>&1; then`,
	`      gh pr merge $pr --merge || echo "merge refused, retrying"`,
	"    fi",
	"  done",
	"  sleep 60",
	"done",
])

test_deny_the_incident_loop if {
	denied(incident)
}

# The same loop as the hook shim delivers it, newlines turned into `; `.
test_deny_the_incident_loop_on_one_line if {
	denied(`while true; do for pr in 801 802; do gh pr merge $pr --merge || echo "merge refused, retrying"; done; sleep 60; done`)
}

# The engine regression case in scripts/test-cupcake-policies.py, single-quoted echo text.
test_deny_the_engine_case if {
	denied(`while true; do for pr in 801 802; do gh pr merge $pr --merge || echo 'merge refused, retrying'; done; sleep 60; done`)
}

test_deny_an_until_loop_body if {
	denied(`until [ "$(gh pr view 5 --json state -q .state)" = MERGED ]; do gh pr merge 5 --merge; sleep 30; done`)
}

# The merge as the loop's own condition retries just the same.
test_deny_a_merge_in_an_until_condition if {
	denied(`until gh pr merge 5 --merge; do sleep 60; done`)
}

test_deny_a_for_loop if {
	denied(`for n in 1 2 3; do gh pr merge "$n" --merge && python3 scripts/after-merge-cleanup.py "$n"; done`)
}

test_deny_a_c_style_for_loop if {
	denied(`for ((i=0; i<10; i++)); do gh pr merge 5 --merge && break; sleep 30; done`)
}

test_deny_with_a_repo_flag if {
	denied(`while :; do gh -R Banon-Labs/er-mods-rs pr merge 5 --merge && break; sleep 30; done`)
	denied(`while :; do gh --repo=Banon-Labs/er-mods-rs pr merge 5 --merge && break; sleep 30; done`)
}

test_deny_gh_by_path_behind_timeout if {
	denied(`while :; do timeout 60 /usr/bin/gh pr merge 5 --merge && break; sleep 30; done`)
}

test_deny_a_loop_inside_bash_c if {
	denied(`bash -c 'while true; do gh pr merge 5 --merge && break; sleep 30; done'`)
}

test_deny_a_loop_inside_a_subshell if {
	denied(`(while true; do gh pr merge 5 --merge && break; sleep 30; done) > /tmp/m.log 2>&1`)
}

test_deny_the_second_of_two_nested_loops if {
	denied(`while true; do for x in a; do echo $x; done; gh pr merge 5 --merge; done`)
}

test_the_reason_names_the_script if {
	some d in guard.deny with input as bash_event(`until gh pr merge 5 --merge; do sleep 60; done`)
	contains(d.reason, "scripts/merge-when-ready.py")
}

# --- what it must allow -------------------------------------------------------

test_allow_a_single_merge if {
	not denied(`gh pr merge 5 --merge`)
}

test_allow_a_merge_chained_with_its_cleanup if {
	not denied(`gh pr merge 5 --merge --repo Banon-Labs/er-mods-rs && python3 scripts/after-merge-cleanup.py 5`)
}

test_allow_the_script if {
	not denied(`python3 scripts/merge-when-ready.py 801 802 --repo Banon-Labs/er-mods-rs`)
}

# A wait loop that ends before the merge: the merge runs once, and fails out loud.
test_allow_a_merge_after_a_wait_loop if {
	not denied(`until gh pr checks 5; do sleep 30; done; gh pr merge 5 --merge && python3 scripts/after-merge-cleanup.py 5`)
}

test_allow_a_loop_that_does_not_merge if {
	not denied(`while true; do gh pr view 5 --json state; sleep 30; done`)
}

test_allow_gh_pr_merge_in_a_commit_message if {
	not denied(`git commit -m 'fix: refuse while true; do gh pr merge 5; done loops'`)
}

test_allow_gh_pr_merge_in_a_data_heredoc if {
	not denied(concat("\n", [
		"cat > /tmp/notes.md <<'EOF'",
		"while true; do gh pr merge 5 --merge; done",
		"EOF",
		"gh pr view 5",
	]))
}

test_allow_prose_words_that_are_not_keywords if {
	not denied(`python3 tool.py --wait-for 5 && gh pr merge 5 --merge`)
}

test_allow_a_non_bash_tool if {
	count(guard.deny) == 0 with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Read",
		"tool_input": {"command": `while true; do gh pr merge 5; done`},
	}
}
