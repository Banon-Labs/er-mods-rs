# OPA unit tests for no_force_remove_dirty_worktree. Run with:
#   opa test .cupcake/system/commands.rego \
#            .cupcake/policies/claude/no_force_remove_dirty_worktree.rego \
#            .cupcake/tests/no_force_remove_dirty_worktree_test.rego
package cupcake.policies.claude.no_force_remove_dirty_worktree_test

import rego.v1

import data.cupcake.policies.claude.no_force_remove_dirty_worktree as guard

dirty := concat("", [
	"WTDIRTY\t/home/banon/projects/er-mods-rs/.worktrees/roar-build\t2\n",
	"  ?? target-out.json\n",
	"  target/roar-build/ranking.json (ignored)\n",
])

event(cmd, sig) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd, "timeout": 30000, "description": "test case"},
	"signals": {"worktree_remove_dirty": sig},
}

denied(cmd) if {
	denials := guard.deny with input as event(cmd, dirty)
	"ER-EFFECTS-NO-FORCE-REMOVE-DIRTY-WORKTREE" in {d.rule_id | some d in denials}
}

allowed(cmd, sig) if {
	denials := guard.deny with input as event(cmd, sig)
	count(denials) == 0
}

# The 2026-12-03 command, verbatim.
test_deny_the_incident_command if {
	denied("git worktree remove --force .worktrees/roar-build")
}

test_deny_short_flag if {
	denied("git worktree remove -f .worktrees/roar-build")
}

test_deny_doubled_short_flag if {
	denied("git worktree remove -ff .worktrees/roar-build")
}

test_deny_abbreviated_long_flag if {
	denied("git worktree remove --forc .worktrees/roar-build")
}

test_deny_flag_after_the_path if {
	denied("git worktree remove .worktrees/roar-build --force")
}

test_deny_git_dash_c if {
	denied("git -C /home/banon/projects/er-mods-rs worktree remove -f /home/banon/projects/er-mods-rs/.worktrees/roar-build")
}

test_deny_absolute_git_path if {
	denied("/usr/bin/git worktree remove --force .worktrees/roar-build")
}

test_deny_chained if {
	denied("git status --short | grep -v '^??'; git worktree remove --force .worktrees/roar-build && git branch -D roar-build")
}

test_deny_after_cd if {
	denied("cd /home/banon/projects/er-mods-rs && git worktree remove -f .worktrees/roar-build")
}

test_deny_on_a_second_line if {
	denied("git status --short\ngit worktree remove --force .worktrees/roar-build")
}

test_deny_inside_bash_c if {
	denied("bash -c 'git -C /repo worktree remove -f .worktrees/roar-build'")
}

test_deny_behind_wrappers if {
	denied("env GIT_TRACE=1 timeout 10 git worktree remove -f .worktrees/roar-build")
}

test_reason_names_the_files_and_the_remedies if {
	denials := guard.deny with input as event("git worktree remove --force .worktrees/roar-build", dirty)
	some d in denials
	contains(d.reason, "?? target-out.json")
	contains(d.reason, "target/roar-build/ranking.json (ignored)")
	contains(d.reason, ".worktrees/roar-build\t2")
	contains(d.reason, "without `--force`")
	contains(d.reason, "2026-12-03")
}

test_deny_on_object_signal if {
	denials := guard.deny with input as event("git worktree remove -f x", {"output": dirty, "exit_code": 0})
	count(denials) == 1
}

test_allow_clean_tree if {
	allowed("git worktree remove --force .worktrees/roar-build", "")
}

test_allow_when_unchecked if {
	allowed("git worktree remove --force /tmp/plain", "WTUNCHECKED\t/tmp/plain\tgit exited 128: fatal: not a git repository")
}

test_allow_without_signal if {
	denials := guard.deny with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Bash",
		"tool_input": {"command": "git worktree remove --force x"},
	}
	count(denials) == 0
}

# Without --force git refuses a dirty worktree itself.
test_allow_unforced_removal if {
	allowed("git worktree remove .worktrees/roar-build", dirty)
}

test_allow_other_worktree_subcommands if {
	allowed("git worktree prune -f", dirty)
	allowed("git worktree add -f .worktrees/a main", dirty)
}

test_allow_mention_in_a_commit_message if {
	allowed("git commit -m 'git worktree remove --force .worktrees/roar-build'", dirty)
}

test_deny_after_global_options_with_values if {
	denied("git -c core.fsmonitor=false --no-pager -C /repo worktree remove --force x")
}

test_allow_mention_in_an_echo if {
	allowed("echo git worktree remove -f x", dirty)
}

test_allow_mention_in_a_search_pattern if {
	allowed("rg 'worktree remove --force' scripts", dirty)
}

test_allow_other_tools if {
	denials := guard.deny with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"tool_input": {"command": "git worktree remove --force x"},
		"signals": {"worktree_remove_dirty": dirty},
	}
	count(denials) == 0
}
