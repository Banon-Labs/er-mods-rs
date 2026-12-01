# OPA unit tests for the guard-layer destructive-operation rule.
#
# Run with:
#   opa test .cupcake/system/commands.rego \
#            .cupcake/policies/claude/guard_layer_destructive_guard.rego \
#            .cupcake/tests/guard_layer_destructive_guard_test.rego
#
# (`opa test .cupcake/` picks it up with everything else.)
#
# Dangerous commands are assembled from tokens, or a heredoc writing this file would itself be
# denied by the rule it tests.
package cupcake.policies.claude.guard_layer_destructive_guard_test

import rego.v1

import data.cupcake.policies.claude.guard_layer_destructive_guard as guard

cup := concat("", [".", "cupcake"])

hooks := concat("", [".git/", "hooks"])

rm_rf := concat(" ", ["rm", "-rf"])

repo := "/home/banon/projects/er-mods-rs"

bash_event(command) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": command, "timeout": 30000, "description": "test case"},
}

rule_ids(decisions) := {d.rule_id | some d in decisions}

denied(event) if {
	decisions := guard.halt with input as event
	"CLAUDE-GUARD-LAYER-DESTRUCTIVE" in rule_ids(decisions)
}

denied_bash(command) if {
	denied(bash_event(command))
}

# ---------------------------------------------------------------------------
# DENY: the guard layer is removed, relocated or reverted by a shell command
# ---------------------------------------------------------------------------

test_deny_bare_recursive_delete if {
	denied_bash(concat(" ", [rm_rf, cup]))
}

test_deny_delete_of_a_subdirectory if {
	denied_bash(concat(" ", [rm_rf, concat("", [cup, "/policies/claude"])]))
}

test_deny_delete_by_absolute_path if {
	denied_bash(concat(" ", [rm_rf, concat("/", [repo, cup])]))
}

# The verb reached by absolute or relative path (`/bin/rm`, `./rm`).
test_deny_verb_invoked_by_bin_absolute_path if {
	denied_bash(concat(" ", [concat("", ["/bin/", "rm"]), "-rf", cup]))
}

test_deny_verb_invoked_by_usr_bin_absolute_path if {
	denied_bash(concat(" ", [concat("", ["/usr/bin/", "rm"]), "-rf", cup]))
}

test_deny_verb_invoked_by_dot_slash_relative_path if {
	denied_bash(concat(" ", [concat("", ["./", "rm"]), "-rf", cup]))
}

# The trailing-slash requirement on the path-prefix group is what keeps a word
# merely ENDING in the verb, reached through an unrelated path, from matching.
test_allow_path_prefixed_word_merely_ending_in_verb if {
	not denied_bash(concat(" ", ["scripts/confirm", cup]))
}

# The wrapper form AGENTS.md actively recommends for fish. `has_verb`'s own
# `(^|\s)` anchor cannot see past the opening quote, so this is only reachable
# through commands.executed_texts.
test_deny_inside_a_bash_wrapper_payload if {
	denied_bash(concat("", ["bash -c '", concat(" ", [rm_rf, cup]), "'"]))
}

test_deny_inside_a_fish_wrapper_payload if {
	denied_bash(concat("", ["fish -c \"", concat(" ", [rm_rf, cup]), "\""]))
}

test_deny_moved_aside if {
	denied_bash(concat(" ", ["mv", cup, concat("", [cup, ".off"])]))
}

# Every member of destructive_verbs has a case. `rmdir` earned one the hard way:
# a mutation control that DELETED it from the set left the whole suite green,
# which meant the set had a member nothing was asserting.
test_deny_rmdir_of_the_hooks_directory if {
	denied_bash(concat(" ", ["rmdir", hooks]))
}

test_deny_shred_of_the_rulebook if {
	denied_bash(concat(" ", ["shred", concat("", [cup, "/rulebook.yml"])]))
}

test_deny_truncate_of_a_policy if {
	denied_bash(concat(" ", [
		"truncate", "-s", "0",
		concat("", [cup, "/policies/claude/git_block_main_push.rego"]),
	]))
}

# Discarding uncommitted guard work is destruction in a different spelling, and
# AGENTS.md already forbids these verbs in prose. This is that made executable.
test_deny_git_checkout_revert if {
	denied_bash(concat(" ", ["git", "checkout", "--", cup]))
}

test_deny_git_restore_with_dash_c if {
	denied_bash(concat(" ", ["git", "-C", repo, "restore", concat("", [cup, "/policies"])]))
}

test_deny_git_clean if {
	denied_bash(concat(" ", ["git", "clean", "-fdx", cup]))
}

test_deny_find_delete if {
	denied_bash(concat(" ", ["find", cup, "-name", "'*.rego'", "-delete"]))
}

test_deny_symlink_swap if {
	denied_bash(concat(" ", ["ln", "-sfn", "/tmp/empty", cup]))
}

test_deny_behind_a_sudo_wrapper if {
	denied_bash(concat(" ", ["sudo", rm_rf, cup]))
}

# The separator makes this a second STATEMENT, which is what the hook shim
# manufactures out of a multi-line command.
test_deny_as_a_later_statement if {
	denied_bash(concat(" ", ["echo hi &&", rm_rf, cup]))
}

# Quoting a path is ordinary spelling, not evasion. These are the reason the path
# test reads the RAW segment while the verb test reads only the unquoted part.
test_deny_double_quoted_path_operand if {
	denied_bash(concat("", [rm_rf, " \"", cup, "\""]))
}

test_deny_single_quoted_path_operand if {
	denied_bash(concat("", [rm_rf, " '", cup, "'"]))
}

test_deny_quoted_path_behind_a_variable if {
	denied_bash(concat("", [rm_rf, " \"$repo/", cup, "\""]))
}

test_deny_git_hooks_directory_delete if {
	denied_bash(concat(" ", [rm_rf, hooks]))
}

test_deny_git_hooks_file_delete_by_absolute_path if {
	denied_bash(concat(" ", ["rm", "-f", concat("/", [repo, hooks, "pre-commit"])]))
}

# ---------------------------------------------------------------------------
# Allow: what maintaining this layer requires (the rulebook_security_guardrails builtin would
# deny the first four; see .cupcake/rulebook.yml).
# ---------------------------------------------------------------------------

test_allow_running_the_policy_suite if {
	not denied_bash(concat(" ", ["opa", "test", concat("", [cup, "/"])]))
}

test_allow_committing_a_policy_change if {
	not denied_bash(concat(" ", [
		"git", "commit", "-F", "/tmp/msg.txt", "--",
		concat("", [cup, "/rulebook.yml"]),
	]))
}

test_allow_reading_a_policy_with_an_inline_script if {
	not denied_bash(concat("", [
		"python3 -c \"print(open('", cup, "/rulebook.yml').read())\"",
	]))
}

# An inline python set literal naming a verb beside a policy path: `{` survives quoted-span
# blanking and is an anchor.
test_allow_inline_python_naming_a_verb_and_a_policy_path if {
	not denied_bash(concat("", [
		"python3 -c \"s={'", "rm", "'}; open('",
		cup, "/policies/claude/x.rego')\"",
	]))
}

# The same shape with a dict literal, which is how the verb ends up beside the
# path with only a colon between them.
test_allow_inline_python_dict_pairing_a_verb_with_a_policy_path if {
	not denied_bash(concat("", [
		"python3 -c \"d={'", "mv", "': '", cup, "/rulebook.yml'}\"",
	]))
}

test_allow_grepping_the_policy_tree if {
	not denied_bash(concat(" ", ["grep", "-rn", "halt", concat("", [cup, "/policies"])]))
}

# `git mv` is the supported rename: `git` is not one of the wrapper words
# has_command_verb steps over, so the `mv` behind it is not in command position.
test_allow_git_mv_rename if {
	not denied_bash(concat(" ", [
		"git", "mv",
		concat("", [cup, "/policies/claude/a.rego"]),
		concat("", [cup, "/policies/claude/b.rego"]),
	]))
}

# Segment isolation: a destructive verb in one statement must not borrow a path
# operand from another.
test_allow_unrelated_delete_beside_a_policy_read if {
	not denied_bash(concat(" ", [
		"rm", "-f", "/tmp/scratch.json", "&&",
		"opa", "test", concat("", [cup, "/"]),
	]))
}

# Quoted prose that names the command executes nothing. The leading word matters: right after
# the quote, has_verb would miss the verb too, and the test would pass without command position.
test_allow_quoted_prose_naming_the_command if {
	not denied_bash(concat("", [
		"echo \"cleanup step: ",
		concat(" ", [rm_rf, cup]),
		"\"",
	]))
}

test_allow_bd_memory_body_naming_the_command if {
	not denied_bash(concat("", [
		"$HOME/.local/bin/bd remember --key k \"the guard denies ",
		concat(" ", [rm_rf, cup]),
		" now\"",
	]))
}

# A path that merely ENDS in the same letters is a different file.
test_allow_delete_of_a_similarly_named_file if {
	not denied_bash(concat(" ", ["rm", "-f", concat("", ["notes", cup])]))
}

test_allow_delete_of_the_hook_shim if {
	not denied_bash("rm -f scripts/cupcake-hook.sh")
}

test_allow_delete_of_a_stale_agent_worktree if {
	not denied_bash(concat(" ", [rm_rf, ".claude/worktrees/agent-a0a7d0da7a1ffa8ff"]))
}

# ---------------------------------------------------------------------------
# Scratch copies: a throwaway copy of the guard tree is not the guard layer.
# ---------------------------------------------------------------------------

scratchpad := "/tmp/claude-1000/-home-banon-projects-er-mods-rs/7651b6f8/scratchpad"

test_allow_delete_of_a_scratchpad_copy if {
	not denied_bash(concat(" ", [rm_rf, concat("", [scratchpad, "/p2/", cup])]))
}

test_allow_delete_of_a_file_inside_a_scratchpad_copy if {
	not denied_bash(concat(" ", ["rm", "-f", concat("", [scratchpad, "/p2/", cup, "/policies/claude/x.rego"])]))
}

test_allow_delete_of_a_copy_under_tmp if {
	not denied_bash(concat(" ", [rm_rf, concat("", ["/tmp/x/", cup])]))
}

test_allow_delete_of_a_copy_under_var_tmp if {
	not denied_bash(concat(" ", [rm_rf, concat("", ["/var/tmp/x/", cup])]))
}

test_allow_delete_of_a_copy_under_absolute_target if {
	not denied_bash(concat(" ", [rm_rf, concat("", [repo, "/target/gh-title-scratch/", cup])]))
}

test_allow_delete_of_a_copy_under_relative_target if {
	not denied_bash(concat(" ", [rm_rf, concat("", ["target/guard-dev/", cup])]))
}

test_allow_delete_of_a_copy_under_dot_slash_target if {
	not denied_bash(concat(" ", [rm_rf, concat("", ["./target/guard-dev/", cup, "/tests"])]))
}

test_allow_delete_of_a_copy_under_project_dir_target if {
	not denied_bash(concat("", [rm_rf, " \"$CLAUDE_PROJECT_DIR/target/x/", cup, "\""]))
}

test_allow_quoted_scratch_copy if {
	not denied_bash(concat("", [rm_rf, " '/tmp/x/", cup, "'"]))
}

test_allow_find_delete_in_a_scratch_copy if {
	not denied_bash(concat(" ", ["find", concat("", ["/tmp/x/", cup]), "-name", "'*.rego'", "-delete"]))
}

test_allow_delete_of_a_scratch_hooks_copy if {
	not denied_bash(concat(" ", [rm_rf, concat("", ["/tmp/x/", hooks])]))
}

test_allow_two_scratch_copies_in_one_command if {
	not denied_bash(concat(" ", [rm_rf, concat("", ["/tmp/a/", cup]), concat("", ["target/b/", cup])]))
}

# The live layer is still the live layer when a scratch copy is beside it.
test_deny_scratch_copy_beside_the_live_tree if {
	denied_bash(concat(" ", [rm_rf, concat("", ["/tmp/a/", cup]), cup]))
}

test_deny_live_tree_named_before_a_scratch_copy if {
	denied_bash(concat(" ", [rm_rf, cup, concat("", ["/tmp/a/", cup])]))
}

test_deny_replacing_the_live_tree_from_a_scratch_copy if {
	denied_bash(concat(" ", ["mv", concat("", ["/tmp/x/", cup]), cup]))
}

# Path traversal out of a scratch root.
test_deny_traversal_out_of_relative_target if {
	denied_bash(concat(" ", [rm_rf, concat("", ["target/../", cup])]))
}

test_deny_traversal_out_of_absolute_target if {
	denied_bash(concat(" ", [rm_rf, concat("", [repo, "/target/x/../../", cup])]))
}

test_deny_traversal_out_of_tmp if {
	denied_bash(concat(" ", [rm_rf, concat("", ["/tmp/../", repo, "/", cup])]))
}

test_deny_variable_inside_a_scratch_root if {
	denied_bash(concat("", [rm_rf, " \"/tmp/$x/", cup, "\""]))
}

test_deny_command_substitution_before_target if {
	denied_bash(concat("", [rm_rf, " \"$(pwd)/target/", cup, "\""]))
}

test_deny_brace_expansion_in_a_scratch_root if {
	denied_bash(concat(" ", [rm_rf, concat("", ["/tmp/{..,x}/", cup])]))
}

# A `target` directory inside the live tree is not a scratch root.
test_deny_target_directory_inside_the_live_tree if {
	denied_bash(concat(" ", [rm_rf, concat("", [cup, "/target/", cup])]))
}

# The other live spellings stay denied.
test_deny_project_dir_live_tree if {
	denied_bash(concat("", [rm_rf, " \"$CLAUDE_PROJECT_DIR/", cup, "\""]))
}

test_deny_dot_slash_live_tree if {
	denied_bash(concat(" ", [rm_rf, concat("", ["./", cup])]))
}

test_deny_home_tilde_tree if {
	denied_bash(concat(" ", [rm_rf, concat("", ["~/", cup])]))
}

test_deny_home_variable_tree if {
	denied_bash(concat(" ", [rm_rf, concat("", ["$HOME/", cup])]))
}

test_deny_hidden_worktree_tree if {
	denied_bash(concat(" ", [rm_rf, concat("", [".worktrees/pr-x/", cup])]))
}

test_deny_agent_worktree_tree if {
	denied_bash(concat(" ", [rm_rf, concat("", [repo, "/.claude/worktrees/agent-a1/", cup])]))
}

test_deny_scratch_copy_inside_a_bash_wrapper_still_reads_live if {
	denied_bash(concat("", ["bash -c '", concat(" ", [rm_rf, cup]), " /tmp/x'"]))
}

test_allow_scratch_copy_inside_a_bash_wrapper if {
	not denied_bash(concat("", ["bash -c '", concat(" ", [rm_rf, concat("", ["/tmp/x/", cup])]), "'"]))
}

# Known gap: chmod is not a verb here (`chmod +x` on a new signal is ordinary).
test_allow_chmod_on_a_signal_script_known_gap if {
	not denied_bash(concat(" ", ["chmod", "+x", concat("", [cup, "/signals/new.sh"])]))
}

# Known-open bypasses, allowed on purpose: a glob that never spells the path, and a delete run
# from inside the directory. Closing either needs filesystem knowledge.
test_known_open_glob_spelling_is_not_caught if {
	not denied_bash(concat(" ", [rm_rf, ".cup*"]))
}

test_known_open_delete_from_inside_the_directory_is_not_caught if {
	not denied_bash(concat(" ", ["cd", cup, "&&", rm_rf, "."]))
}

# ---------------------------------------------------------------------------
# Routing: Bash only, PreToolUse only. Edit/Write to `.cupcake/` are allowed by design.
# ---------------------------------------------------------------------------

test_allow_write_tool_targeting_the_policy_tree if {
	decisions := guard.halt with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Write",
		"tool_input": {
			"file_path": concat("/", [repo, cup, "policies/claude/new.rego"]),
			"content": "package x",
		},
		"resolved_file_path": concat("/", [repo, cup, "policies/claude/new.rego"]),
	}
	count(decisions) == 0
}

test_allow_read_tool_targeting_the_policy_tree if {
	decisions := guard.halt with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Read",
		"tool_input": {"file_path": concat("/", [repo, cup, "rulebook.yml"])},
		"resolved_file_path": concat("/", [repo, cup, "rulebook.yml"]),
	}
	count(decisions) == 0
}

test_allow_post_tool_use_event if {
	decisions := guard.halt with input as {
		"hook_event_name": "PostToolUse",
		"tool_name": "Bash",
		"tool_input": {"command": concat(" ", [rm_rf, cup])},
	}
	count(decisions) == 0
}
