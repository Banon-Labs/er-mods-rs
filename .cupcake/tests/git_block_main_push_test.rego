# OPA unit tests for git_block_main_push.
# Run with:
#   opa test .cupcake/system/commands.rego \
#     .cupcake/policies/claude/git_block_main_push.rego \
#     .cupcake/tests/git_block_main_push_test.rego
package cupcake.policies.claude.git_block_main_push_test

import rego.v1

import data.cupcake.policies.claude.git_block_main_push as guard

bash_event(cmd, branch) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd, "timeout": 30000},
	"signals": {"current_branch": branch},
}

bash_event_object_signal(cmd, branch) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd, "timeout": 30000},
	"signals": {"current_branch": {"output": branch, "exit_code": 0}},
}

bash_event_no_branch_signal(cmd) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd, "timeout": 30000},
	"signals": {},
}

rule_ids(denials) := {d.rule_id | some d in denials}

# The same event under a caller's own spelling of `tool_name`. Harnesses disagree
# -- Claude Code sends `Bash`, other callers send `bash` -- and until 2026-09-14
# this guard compared the raw string, so the lowercase spelling walked past it:
# measured through the live engine, deny under `Bash` and a plain allow under
# `bash`, from the guard whose whole job is to refuse that command.
named_tool_event(cmd, branch, tool) := {
	"hook_event_name": "PreToolUse",
	"tool_name": tool,
	"tool_input": {"command": cmd, "timeout": 30000},
	"signals": {"current_branch": branch},
}

test_deny_push_to_main_under_the_lowercase_tool_name if {
	denials := guard.deny with input as named_tool_event("git push origin main", "feature/no-main-push", "bash")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_push_to_main_under_the_claude_code_tool_name if {
	denials := guard.deny with input as named_tool_event("git push origin main", "feature/no-main-push", "Bash")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# Folding the case must not fold two tools together: a file-authoring event that
# merely quotes the command is not a push.
test_allow_push_text_under_a_file_authoring_tool_name if {
	denials := guard.deny with input as named_tool_event("git push origin main", "feature/no-main-push", "Write")
	count(denials) == 0
}

test_deny_bare_git_push_on_main if {
	denials := guard.deny with input as bash_event("git push", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_push_when_branch_signal_missing if {
	denials := guard.deny with input as bash_event_no_branch_signal("git push")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_push_when_branch_signal_empty if {
	denials := guard.deny with input as bash_event("git push", "\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_push_main_from_feature_branch if {
	denials := guard.deny with input as bash_event("git push origin main", "feature/no-main-push")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_c_push_main_from_feature_branch if {
	denials := guard.deny with input as bash_event("git -C /tmp/repo push origin main", "feature/no-main-push")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_push_head_to_main_from_feature_branch if {
	denials := guard.deny with input as bash_event("git push origin HEAD:main", "feature/no-main-push")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_push_ref_heads_main_from_feature_branch if {
	denials := guard.deny with input as bash_event("git push origin feature/no-main-push:refs/heads/main", "feature/no-main-push")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_object_branch_signal_on_main if {
	denials := guard.deny with input as bash_event_object_signal("git push", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_allow_git_push_feature_branch if {
	denials := guard.deny with input as bash_event("git push -u origin guard/no-direct-main-push", "guard/no-direct-main-push\n")
	count(denials) == 0
}

test_allow_git_push_head_to_feature_branch if {
	denials := guard.deny with input as bash_event("git push origin HEAD:refs/heads/guard/no-direct-main-push", "guard/no-direct-main-push\n")
	count(denials) == 0
}

# current_branch can describe the parent checkout rather than this session's
# worktree. The explicit non-main upstream destination must therefore override
# that stale main signal, including when followed by harmless status inspection.
test_allow_explicit_nonmain_upstream_when_branch_signal_stale_main if {
	denials := guard.deny with input as bash_event(
		"git push -u origin fix/title-accept-in-update && git status --short --branch",
		"main\n",
	)
	count(denials) == 0
}

test_allow_explicit_nonmain_upstream_when_branch_signal_missing if {
	denials := guard.deny with input as bash_event_no_branch_signal(
		"git push --set-upstream origin feature/no-direct-main-push",
	)
	count(denials) == 0
}

test_deny_explicit_main_upstream_when_branch_signal_stale_main if {
	denials := guard.deny with input as bash_event("git push -u origin main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_explicit_head_to_main_upstream_when_branch_signal_stale_main if {
	denials := guard.deny with input as bash_event("git push -u origin HEAD:main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_explicit_nonmain_upstream_chained_with_bare_push_when_branch_signal_stale_main if {
	denials := guard.deny with input as bash_event(
		"git push -u origin feature/no-direct-main-push && git push",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_allow_non_push_git_on_main if {
	denials := guard.deny with input as bash_event("git status --short && git log --oneline -3", "main\n")
	count(denials) == 0
}

test_allow_push_word_without_git_on_main if {
	denials := guard.deny with input as bash_event("echo push main", "main\n")
	count(denials) == 0
}

# --- Worktree-target exception ------------------------------------------------

bash_event_with_worktrees(cmd, branch, worktrees) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd, "timeout": 30000},
	"signals": {"current_branch": branch, "worktree_branches": worktrees},
}

worktree_fixture := concat("\n", [
	"worktree /home/banon/projects/er-mods-rs",
	"HEAD 0000000000000000000000000000000000000000",
	"branch refs/heads/main",
	"",
	"worktree /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate",
	"HEAD 1111111111111111111111111111111111111111",
	"branch refs/heads/feature/portrait-stats-crate",
	"",
])

test_allow_git_c_push_feature_from_nonmain_worktree_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate push -u origin feature/portrait-stats-crate",
		"main\n", worktree_fixture,
	)
	count(denials) == 0
}

test_deny_git_c_push_main_refspec_from_nonmain_worktree if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate push origin HEAD:main",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_c_push_unregistered_path_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /tmp/not-a-worktree push -u origin feature/foo",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_c_push_main_worktree_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs push -u origin feature/foo",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_git_c_push_chained_with_bare_push_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate push -u origin feature/portrait-stats-crate && git push",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# --- Explicit <src>:<dst> refspec exception (2026-08-25) ----------------------

# The verbatim command that motivated the exception: renaming an already-pushed
# remote feature branch from a session whose primary checkout sits on main.
test_allow_refspec_rename_when_branch_signal_stale_main if {
	denials := guard.deny with input as bash_event(
		"git push origin origin/refactor/drop-dead-gates:refs/heads/split/drop-dead-gates",
		"main\n",
	)
	count(denials) == 0
}

test_allow_refspec_rename_when_branch_signal_missing if {
	denials := guard.deny with input as bash_event_no_branch_signal(
		"git push origin origin/refactor/drop-dead-gates:refs/heads/split/drop-dead-gates",
	)
	count(denials) == 0
}

test_allow_refspec_rename_followed_by_status_inspection if {
	denials := guard.deny with input as bash_event(
		"git push origin origin/refactor/drop-dead-gates:refs/heads/split/drop-dead-gates && git status --short --branch",
		"main\n",
	)
	count(denials) == 0
}

test_allow_two_refspec_renames_in_one_command if {
	denials := guard.deny with input as bash_event(
		"git push origin origin/a:refs/heads/split/a && git push origin origin/b:refs/heads/split/b",
		"main\n",
	)
	count(denials) == 0
}

# Pushing main's own commits ONTO a non-main branch cannot update remote main.
test_allow_refspec_from_main_source_to_nonmain_destination if {
	denials := guard.deny with input as bash_event(
		"git push origin refs/heads/main:refs/heads/backup/main-snapshot-2026-08-25",
		"main\n",
	)
	count(denials) == 0
}

# A `+`-prefixed (force) refspec still cannot update remote main, so THIS guard
# permits it. Force pushes are the other guard's business:
# ER-EFFECTS-REQUIRE-FRESH-ORIGIN-MAIN matches `push ... +<refspec>` and demands a
# verified-fresh origin/main. Pinned here so the split of responsibility is
# deliberate rather than accidental.
test_allow_force_refspec_to_nonmain_destination if {
	denials := guard.deny with input as bash_event(
		"git push origin +origin/refactor/drop-dead-gates:refs/heads/split/drop-dead-gates",
		"main\n",
	)
	count(denials) == 0
}

# --- ... and every spelling of a main DESTINATION stays denied ----------------

test_deny_refspec_destination_bare_main if {
	denials := guard.deny with input as bash_event(
		"git push origin origin/refactor/drop-dead-gates:main",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_refspec_destination_refs_heads_main if {
	denials := guard.deny with input as bash_event(
		"git push origin origin/refactor/drop-dead-gates:refs/heads/main",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# `heads/main` resolves to refs/heads/main on the remote (verified against real
# repositories, see the policy comment) and push_targets_main now names it.
test_deny_refspec_destination_heads_main if {
	denials := guard.deny with input as bash_event(
		"git push origin origin/refactor/drop-dead-gates:heads/main",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_refspec_destination_heads_main_from_feature_branch if {
	denials := guard.deny with input as bash_event(
		"git push origin HEAD:heads/main",
		"feature/no-main-push\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# Conservative by design: a genuinely distinct branch whose last path component
# is `main` is refused rather than adjudicated.
test_deny_refspec_destination_nested_main_component if {
	denials := guard.deny with input as bash_event(
		"git push origin origin/refactor/drop-dead-gates:refs/heads/split/main",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# --- Mixed and unparsed forms fail closed -------------------------------------

test_deny_refspec_rename_chained_with_main_push if {
	denials := guard.deny with input as bash_event(
		"git push origin a:refs/heads/b && git push origin main",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# ... and the same mixture is denied from a feature branch too, where only
# push_targets_main can catch it.
test_deny_refspec_rename_chained_with_main_push_from_feature_branch if {
	denials := guard.deny with input as bash_event(
		"git push origin a:refs/heads/b && git push origin main",
		"feature/no-main-push\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_refspec_rename_chained_with_bare_push if {
	denials := guard.deny with input as bash_event(
		"git push origin a:refs/heads/b && git push",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_refspec_rename_chained_with_explicit_upstream_push if {
	denials := guard.deny with input as bash_event(
		"git push origin a:refs/heads/b && git push -u origin feature/x",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A deletion refspec is not a rename refspec, so it must not reach the rename
# parser even now that deletions have one of their own.
test_deny_deletion_refspec_reaching_the_rename_parser if {
	not guard.pushes_target_only_explicit_nonmain_refspecs with input as bash_event(
		"git push origin :refs/heads/foo",
		"main\n",
	)
}

# An option between `push` and the refspec is unparsed, so it fails closed.
test_deny_force_option_before_refspec if {
	denials := guard.deny with input as bash_event(
		"git push --force origin origin/a:refs/heads/split/a",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_refspec_with_trailing_third_operand if {
	denials := guard.deny with input as bash_event(
		"git push origin origin/a:refs/heads/split/a origin/b:refs/heads/split/b",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A source with no colon is not a refspec; it must not fall through to this
# exception (the `-u` exception owns that shape, and only with `-u`).
test_deny_two_operand_push_without_colon if {
	denials := guard.deny with input as bash_event("git push origin feature/x", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# --- Shell-wrapper payloads (2026-08-26) ---------------
#
# Every case below produced ZERO denials before the executed-text decomposition
# landed: the character in front of the verb is a quote, and a quote was not in
# the anchor class. AGENTS.md tells agents to wrap commands as `bash -c "<cmd>"`
# for fish, so this was the bypass form the repo's own guidance recommends.

test_deny_single_quoted_bash_c_push_main if {
	denials := guard.deny with input as bash_event("bash -c 'git push origin main'", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_double_quoted_sh_c_push_main if {
	denials := guard.deny with input as bash_event(`sh -c "git push origin main"`, "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_login_shell_flag_push_head_to_main if {
	denials := guard.deny with input as bash_event("bash -lc 'git push origin HEAD:main'", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_zsh_c_push_main if {
	denials := guard.deny with input as bash_event(`zsh -c "git push origin main"`, "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_ksh_c_push_main if {
	denials := guard.deny with input as bash_event("ksh -c 'git push origin main'", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_dash_c_push_main if {
	denials := guard.deny with input as bash_event("dash -c 'git push origin main'", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_absolute_shell_path_with_options_push_main if {
	denials := guard.deny with input as bash_event("/bin/bash --norc -c 'git push origin main'", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_env_prefixed_shell_push_main if {
	denials := guard.deny with input as bash_event("env FOO=1 bash -c 'git push origin main'", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_eval_push_main if {
	denials := guard.deny with input as bash_event(`eval "git push origin main"`, "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_xargs_wrapped_shell_push_main if {
	denials := guard.deny with input as bash_event("echo x | xargs -I{} bash -c 'git push origin main'", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# Two levels: the deepest literal quoting reaches without escapes.
test_deny_nested_wrapper_push_main if {
	denials := guard.deny with input as bash_event(`bash -c 'bash -c "git push origin main"'`, "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A BARE push inside a wrapper is the same fail-closed case as a bare push
# outside one: the refspec comes from git config, so the branch signal decides.
test_deny_wrapped_bare_push_on_main if {
	denials := guard.deny with input as bash_event("bash -c 'git push'", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_allow_wrapped_bare_push_on_feature_branch if {
	denials := guard.deny with input as bash_event("bash -c 'git push'", "feature/no-main-push\n")
	count(denials) == 0
}

# An exception may not vouch for a command that also hides a push in a wrapper:
# the count-match is taken across every executed text at once.
test_deny_explicit_upstream_push_chained_with_wrapped_bare_push if {
	denials := guard.deny with input as bash_event(
		"git push -u origin feature/x && bash -c 'git push'",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# ... and the exceptions still work THROUGH a wrapper, which is what makes the
# decomposition symmetric rather than merely stricter.
test_allow_wrapped_refspec_rename_when_branch_signal_stale_main if {
	denials := guard.deny with input as bash_event(
		"bash -c 'git push origin origin/a:refs/heads/split/a'",
		"main\n",
	)
	count(denials) == 0
}

test_deny_wrapped_refspec_to_main_destination if {
	denials := guard.deny with input as bash_event(
		"bash -c 'git push origin origin/a:refs/heads/main'",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_allow_wrapped_explicit_upstream_when_branch_signal_stale_main if {
	denials := guard.deny with input as bash_event(
		`sh -c "git push -u origin feature/no-direct-main-push"`,
		"main\n",
	)
	count(denials) == 0
}

# --- Unreadable payloads fail closed ------------------------------------------

test_deny_unquoted_wrapper_payload_naming_git_and_push if {
	denials := guard.deny with input as bash_event("bash -c $GIT_PUSH_CMD", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_eval_with_unquoted_payload_alongside_a_push if {
	denials := guard.deny with input as bash_event("eval $x && git push origin foo", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# An opaque wrapper that names neither git nor push is out of this guard's
# jurisdiction; answering it with a push denial would be noise, not safety.
test_allow_unquoted_wrapper_payload_unrelated_to_git if {
	denials := guard.deny with input as bash_event("bash -c $BUILD_CMD", "feature/no-main-push\n")
	count(denials) == 0
}

# --- Quoted TEXT is not an executed payload -----------------------------------
#
# The mirror-image defect, and the reason a wider anchor class was not the fix:
# `\n` IS in the class, so a memory body, a commit message or a doc that merely
# QUOTES the guarded command on its own line was denied while nothing would run.
# A guard whose own documentation cannot be written in the repo that enforces it
# is unwritable, so these are requirements, not niceties.

test_allow_bd_memory_body_quoting_the_command if {
	denials := guard.deny with input as bash_event(
		"$HOME/.local/bin/bd remember --key k \"before\ngit push origin main\nafter\"",
		"feature/no-main-push\n",
	)
	count(denials) == 0
}

test_allow_commit_message_naming_the_rule if {
	denials := guard.deny with input as bash_event(
		`git commit -m "guard: block git push origin main via wrappers"`,
		"feature/no-main-push\n",
	)
	count(denials) == 0
}

test_allow_commit_message_with_the_command_on_its_own_line if {
	denials := guard.deny with input as bash_event(
		"git commit -m \"guard: close the wrapper bypass\n\ngit push origin main was invisible\n\"",
		"feature/no-main-push\n",
	)
	count(denials) == 0
}

test_allow_heredoc_documenting_the_command if {
	denials := guard.deny with input as bash_event(
		"cat > docs/guards.md <<'EOF'\ngit push origin main\nEOF",
		"feature/no-main-push\n",
	)
	count(denials) == 0
}

test_allow_echo_of_the_command if {
	denials := guard.deny with input as bash_event(`echo "git push origin main"`, "feature/no-main-push\n")
	count(denials) == 0
}

# `python3 -c` takes a Python program, not shell: its argument is a string
# literal in another language, and treating it as shell would deny prose again.
test_allow_python_dash_c_string_literal if {
	denials := guard.deny with input as bash_event(
		`python3 -c 'print("git push origin main")'`,
		"feature/no-main-push\n",
	)
	count(denials) == 0
}

# --- Quoted operands still parse ----------------------------------------------
#
# Neutralising a quoted span means blanking its command-position characters, NOT
# deleting it: a scrub would leave `git -C  push` and take the worktree
# exception's path operand with it.
test_allow_git_c_push_with_quoted_worktree_path if {
	denials := guard.deny with input as bash_event_with_worktrees(
		`git -C "/home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate" push -u origin feature/portrait-stats-crate`,
		"main\n", worktree_fixture,
	)
	count(denials) == 0
}

# --- Fail-closed fallbacks ----------------------------------------------------
#
# Command substitution runs even inside double quotes, so a text containing `$(`
# keeps its raw form and the pre-existing anchors keep matching.
test_deny_command_substitution_running_a_push_on_main if {
	denials := guard.deny with input as bash_event(`echo "$(git push origin main)"`, "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_unbalanced_quotes_around_a_push if {
	denials := guard.deny with input as bash_event(`echo 'unclosed ; git push origin main`, "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A heredoc read by a SHELL is a program, not data, so its body keeps its
# command positions.
test_deny_shell_read_heredoc_push_main if {
	denials := guard.deny with input as bash_event(
		"bash <<'EOF'\ngit push origin main\nEOF",
		"feature/no-main-push\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# --- Deletion pushes (2026-09-14) ---------------------------------------------
#
# The exception these cover exists for a repo-wide stale-branch sweep, so the
# allowed list and the denied list are both load-bearing: an allow that should
# have denied costs a branch, and every case below was chosen to pin one or the
# other side of that line. The branch signal reads `main` throughout because that
# is the session shape the sweep runs from, and the one that used to deny.

# The verbatim command that motivated the parser.
test_allow_delete_option_nonmain_branch if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete refactor/experiments-split",
		"main\n",
	)
	count(denials) == 0
}

test_allow_delete_short_option_nonmain_branch if {
	denials := guard.deny with input as bash_event("git push origin -d refactor/experiments-split", "main\n")
	count(denials) == 0
}

test_allow_delete_option_multiple_branches if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete stale/one stale/two stale/three",
		"main\n",
	)
	count(denials) == 0
}

# git accepts the option on either side of the remote, so the parser reads the
# first non-option operand as the repository rather than trusting position.
test_allow_delete_option_before_remote if {
	denials := guard.deny with input as bash_event("git push --delete origin stale/one", "main\n")
	count(denials) == 0
}

test_allow_delete_option_fully_qualified_ref if {
	denials := guard.deny with input as bash_event("git push origin --delete refs/heads/stale/one", "main\n")
	count(denials) == 0
}

test_allow_empty_source_refspec if {
	denials := guard.deny with input as bash_event("git push origin :refs/heads/stale/one", "main\n")
	count(denials) == 0
}

test_allow_empty_source_refspec_short_form if {
	denials := guard.deny with input as bash_event("git push origin :stale/one", "main\n")
	count(denials) == 0
}

test_allow_empty_source_refspec_multiple if {
	denials := guard.deny with input as bash_event("git push origin :stale/one :stale/two", "main\n")
	count(denials) == 0
}

test_allow_two_deletions_in_one_command if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete stale/one && git push origin --delete stale/two",
		"main\n",
	)
	count(denials) == 0
}

test_allow_deletion_followed_by_status_inspection if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete stale/one && git status --short --branch",
		"main\n",
	)
	count(denials) == 0
}

test_allow_deletion_when_branch_signal_missing if {
	denials := guard.deny with input as bash_event_no_branch_signal("git push origin --delete stale/one")
	count(denials) == 0
}

test_allow_deletion_with_quoted_branch if {
	denials := guard.deny with input as bash_event(`git push origin --delete "stale/one"`, "main\n")
	count(denials) == 0
}

test_allow_wrapped_deletion if {
	denials := guard.deny with input as bash_event("bash -c 'git push origin --delete stale/one'", "main\n")
	count(denials) == 0
}

test_allow_deletion_in_subshell if {
	denials := guard.deny with input as bash_event("(git push origin --delete stale/one)", "main\n")
	count(denials) == 0
}

test_allow_deletion_piped_to_a_log if {
	denials := guard.deny with input as bash_event("git push origin --delete stale/one | tee /tmp/sweep.log", "main\n")
	count(denials) == 0
}

# Near misses on the main test. A branch is refused for having a path component
# spelled `main`, never for merely containing those four letters, so an ordinary
# branch name that happens to start or end with them still deletes.
test_allow_deletion_of_branch_named_mainline if {
	denials := guard.deny with input as bash_event("git push origin --delete mainline", "main\n")
	count(denials) == 0
}

test_allow_deletion_of_branch_named_domain if {
	denials := guard.deny with input as bash_event("git push origin --delete domain", "main\n")
	count(denials) == 0
}

test_allow_deletion_of_branch_with_main_prefixed_component if {
	denials := guard.deny with input as bash_event("git push origin --delete fix/main-menu-crash", "main\n")
	count(denials) == 0
}

# --- ... and every spelling of main stays denied ------------------------------

test_deny_delete_option_main if {
	denials := guard.deny with input as bash_event("git push origin --delete main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_delete_option_refs_heads_main if {
	denials := guard.deny with input as bash_event("git push origin --delete refs/heads/main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# `heads/main` resolves to refs/heads/main on the remote, so deleting it deletes
# main (see the push_targets_main comment for the verification).
test_deny_delete_option_heads_main if {
	denials := guard.deny with input as bash_event("git push origin --delete heads/main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_delete_short_option_main if {
	denials := guard.deny with input as bash_event("git push origin -d main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_delete_option_before_remote_main if {
	denials := guard.deny with input as bash_event("git push --delete origin main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_empty_source_refspec_main if {
	denials := guard.deny with input as bash_event("git push origin :main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_empty_source_refspec_refs_heads_main if {
	denials := guard.deny with input as bash_event("git push origin :refs/heads/main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# One main among several otherwise-deletable branches denies the whole command.
test_deny_delete_option_multiple_branches_including_main if {
	denials := guard.deny with input as bash_event("git push origin --delete stale/one main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# Conservative by design, matching the rename parser: a genuinely distinct branch
# whose last component is `main` is refused rather than adjudicated.
test_deny_delete_option_nested_main_component if {
	denials := guard.deny with input as bash_event("git push origin --delete refs/heads/split/main", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A remote's HEAD symref normally resolves to main, so deleting it is the same
# operation under another name.
test_deny_delete_option_head if {
	denials := guard.deny with input as bash_event("git push origin --delete HEAD", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_wrapped_deletion_of_main if {
	denials := guard.deny with input as bash_event("bash -c 'git push origin --delete main'", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_command_substitution_running_a_deletion_of_main if {
	denials := guard.deny with input as bash_event(`echo "$(git push origin --delete main)"`, "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# The proof that the new exception cannot override push_targets_main: that rule is
# a blocked_push_context of its own with no exception guard on it, so a main
# deletion denies from a feature branch, where nothing else in this guard would
# have stopped it.
test_deny_delete_option_main_from_feature_branch if {
	denials := guard.deny with input as bash_event("git push origin --delete main", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_empty_source_refspec_main_from_feature_branch if {
	denials := guard.deny with input as bash_event("git push origin :refs/heads/main", "feature/no-main-push\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# ... and the exception really is inapplicable there rather than merely outvoted.
test_deletion_exception_does_not_hold_for_main if {
	not guard.pushes_target_only_deletions with input as bash_event("git push origin --delete main", "main\n")
}

# --- Mixed commands fail closed -----------------------------------------------

test_deny_deletion_chained_with_bare_push if {
	denials := guard.deny with input as bash_event("git push origin --delete stale/one && git push", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_deletion_chained_with_main_push if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete stale/one && git push origin main",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A deletion plus a push that another exception would have vouched for on its own.
# The count-match is taken across the whole command, so neither exception applies.
test_deny_deletion_chained_with_explicit_upstream_push if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete stale/one && git push -u origin feature/x",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_deletion_chained_with_refspec_rename if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete stale/one && git push origin origin/a:refs/heads/split/a",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_deletion_chained_with_wrapped_bare_push if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete stale/one && bash -c 'git push'",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# Two identical deletions collapse into one segment while the pattern still counts
# two pushes, so the counts disagree and the command denies. Pinned because it is
# a fail-closed quirk rather than a judgement about the command: write the second
# deletion as its own call.
test_deny_duplicate_identical_deletions if {
	denials := guard.deny with input as bash_event(
		"git push origin --delete stale/one && git push origin --delete stale/one",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# --- Option arrangements fail closed ------------------------------------------

test_deny_force_before_deletion if {
	denials := guard.deny with input as bash_event("git push --force origin --delete stale/one", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_force_after_deletion if {
	denials := guard.deny with input as bash_event("git push origin --delete --force stale/one", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_upstream_option_with_deletion if {
	denials := guard.deny with input as bash_event("git push -u origin --delete stale/one", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_dry_run_option_with_deletion if {
	denials := guard.deny with input as bash_event("git push origin --delete stale/one --dry-run", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A bundled short option is not the `-d` this parser recognises.
test_deny_bundled_short_options_with_deletion if {
	denials := guard.deny with input as bash_event("git push origin -dv stale/one", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_repeated_delete_option if {
	denials := guard.deny with input as bash_event("git push origin --delete --delete stale/one", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A global option before `push` is a shape this parser does not read, so it is
# counted and not recognised, and the counts disagree.
test_deny_git_c_deletion if {
	denials := guard.deny with input as bash_event("git -C /tmp/repo push origin --delete stale/one", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# --- Malformed deletions fail closed ------------------------------------------

test_deny_delete_option_with_no_operand if {
	denials := guard.deny with input as bash_event("git push origin --delete", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_delete_option_with_no_remote_and_no_operand if {
	denials := guard.deny with input as bash_event("git push --delete", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_empty_source_refspec_with_empty_destination if {
	denials := guard.deny with input as bash_event("git push origin :", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A colon on a `--delete` operand is not valid git and is not guessed at.
test_deny_delete_option_with_colon_operand if {
	denials := guard.deny with input as bash_event("git push origin --delete :stale/one", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

test_deny_delete_option_with_src_dst_operand if {
	denials := guard.deny with input as bash_event("git push origin --delete stale/one:stale/two", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A wildcard is expanded against refs this guard cannot enumerate, so it cannot be
# shown to exclude main.
test_deny_delete_option_wildcard if {
	denials := guard.deny with input as bash_event(`git push origin --delete "refs/heads/*"`, "main\n")
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# A URL remote puts a colon in the slot the parser reads as the repository, which
# it refuses rather than re-deriving where the operands start.
test_deny_delete_option_with_url_remote if {
	denials := guard.deny with input as bash_event(
		"git push git@github.com:Banon-Labs/er-mods-rs.git --delete stale/one",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}

# An opaque payload naming git and push is unreadable whether or not it deletes.
test_deny_unreadable_wrapper_payload_alongside_a_deletion if {
	denials := guard.deny with input as bash_event(
		"eval $x && git push origin --delete stale/one",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-PUSH" in rule_ids(denials)
}
