# OPA unit tests for git_block_main_commit.
# Run with:
#   opa test .cupcake/system/commands.rego \
#     .cupcake/policies/claude/git_block_main_commit.rego \
#     .cupcake/tests/git_block_main_commit_test.rego
package cupcake.policies.claude.git_block_main_commit_test

import rego.v1

import data.cupcake.policies.claude.git_block_main_commit as guard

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

test_deny_git_commit_on_main_string_signal if {
	denials := guard.deny with input as bash_event("git commit -m 'bad'", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_commit_on_main_object_signal if {
	denials := guard.deny with input as bash_event_object_signal("git commit --allow-empty -m bad", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_on_main if {
	denials := guard.deny with input as bash_event("git -C \"$repo\" commit -m bad", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_add_then_commit_on_main if {
	denials := guard.deny with input as bash_event("git add . && git commit -m bad", "main")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_dash_c_commit_on_main if {
	denials := guard.deny with input as bash_event("git -C /tmp/repo commit -m bad", "main")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_allow_git_branch_reset_with_commit_prose_on_main if {
	cmd := concat("\n", [
		"repo=/home/banon/projects/fromsoftware-rs",
		"archive_branch=archive/local-inputblocker-injected-key-20260617",
		"old_head=$(git -C \"$repo\" rev-parse HEAD)",
		"# Preserve the old commit under a named local branch before resetting main.",
		"git -C \"$repo\" branch \"$archive_branch\" \"$old_head\"",
		"git -C \"$repo\" reset --hard origin/main",
		"printf 'archive_commit=%s\\n' \"$old_head\"",
	])
	denials := guard.deny with input as bash_event(cmd, "main")
	count(denials) == 0
}

test_deny_git_commit_when_branch_signal_missing if {
	denials := guard.deny with input as bash_event_no_branch_signal("git commit -m 'bad'")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_when_branch_signal_missing if {
	denials := guard.deny with input as bash_event_no_branch_signal("git -C /tmp/repo commit -m 'bad'")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_commit_when_branch_signal_empty if {
	denials := guard.deny with input as bash_event("git commit -m 'bad'", "\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_allow_git_commit_on_feature_branch if {
	denials := guard.deny with input as bash_event("git commit -m 'ok'", "feature/title-fadein-gfx-flash\n")
	count(denials) == 0
}

test_allow_non_commit_git_on_main if {
	denials := guard.deny with input as bash_event("git status --short && git log --oneline -3", "main\n")
	count(denials) == 0
}

test_allow_commit_word_without_git_on_main if {
	denials := guard.deny with input as bash_event("echo commit", "main\n")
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
	"worktree /home/banon/projects/er-mods-rs/.worktrees/detached-probe",
	"HEAD 2222222222222222222222222222222222222222",
	"detached",
	"",
])

test_allow_git_c_commit_nonmain_worktree_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate commit -m ok",
		"main\n", worktree_fixture,
	)
	count(denials) == 0
}

test_allow_git_c_commit_quoted_worktree_path_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C \"/home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate\" commit -F - <<'EOF'\nsummary line\n\nbody text\nEOF",
		"main\n", worktree_fixture,
	)
	count(denials) == 0
}

test_deny_git_c_commit_main_worktree_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs commit -m bad",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_unregistered_path_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /tmp/not-a-worktree commit -m bad",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_detached_worktree_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/detached-probe commit -m bad",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_chained_with_bare_commit_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate commit -m ok && git commit -m sneak",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_variable_path_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C \"$repo\" commit -m bad",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_without_worktree_signal_from_main_session if {
	denials := guard.deny with input as bash_event(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate commit -m bad",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

# --- Another repository's worktrees (2026-12-01) -------------------------------
#
# The worktree_branches signal appends `git -C <target> worktree list --porcelain`
# for each target, so the listing holds this checkout's blocks followed by the
# target repository's. On 2026-12-01 a commit into a worktree of
# /home/banon/.config/cupcake was denied from this repo on main, because only this
# checkout's listing reached the guard.

multi_repo_worktree_fixture := concat("\n", [
	"worktree /home/banon/projects/er-mods-rs",
	"HEAD 0000000000000000000000000000000000000000",
	"branch refs/heads/main",
	"",
	"worktree /home/banon/.config/cupcake",
	"HEAD 3333333333333333333333333333333333333333",
	"branch refs/heads/main",
	"",
	"worktree /home/banon/.cache/claude-work/s/cupcake-stuck-progress",
	"HEAD 4444444444444444444444444444444444444444",
	"branch refs/heads/fix/stuck-subagent-progress",
	"",
	"worktree /home/banon/.cache/claude-work/s/cupcake-detached",
	"HEAD 5555555555555555555555555555555555555555",
	"detached",
	"",
])

test_allow_git_c_commit_other_repo_nonmain_worktree_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/.cache/claude-work/s/cupcake-stuck-progress commit -F /tmp/msg.txt",
		"main\n", multi_repo_worktree_fixture,
	)
	count(denials) == 0
}

test_deny_git_c_commit_other_repo_main_worktree_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/.config/cupcake commit -m bad",
		"main\n", multi_repo_worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_other_repo_detached_worktree_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/.cache/claude-work/s/cupcake-detached commit -m bad",
		"main\n", multi_repo_worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_non_worktree_path_with_multi_repo_listing if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/.cache/claude-work/s commit -m bad",
		"main\n", multi_repo_worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

# --- Worktrees in the middle of a rebase (2026-12-03) ---------------------------
#
# Session 9853a628: `git -C .../.worktrees/pr-dllmain-steam-deadlock commit -F ...`
# from a session on main was denied while that worktree was mid-rebase, because
# porcelain prints `detached` for it. The worktree_branches signal adds a
# `rebasing refs/heads/<branch>` line from the worktree's head-name file.

rebasing_worktree_fixture := concat("\n", [
	"worktree /home/banon/projects/er-mods-rs",
	"HEAD 0000000000000000000000000000000000000000",
	"branch refs/heads/main",
	"",
	"worktree /home/banon/projects/er-mods-rs/.worktrees/pr-dllmain-steam-deadlock",
	"HEAD 6666666666666666666666666666666666666666",
	"detached",
	"rebasing refs/heads/pr/dllmain-steam-deadlock",
	"",
	"worktree /home/banon/projects/er-mods-rs/.worktrees/rebasing-main",
	"HEAD 7777777777777777777777777777777777777777",
	"detached",
	"rebasing refs/heads/main",
	"",
	"worktree /home/banon/projects/er-mods-rs/.worktrees/detached-probe",
	"HEAD 2222222222222222222222222222222222222222",
	"detached",
	"",
	"worktree /home/banon/projects/er-mods-rs/.worktrees/forged-both",
	"HEAD 8888888888888888888888888888888888888888",
	"branch refs/heads/main",
	"rebasing refs/heads/feature/x",
	"",
	"worktree /home/banon/projects/er-mods-rs/.worktrees/next-block-rebasing",
	"HEAD 9999999999999999999999999999999999999999",
	"detached",
	"",
	"worktree /home/banon/projects/er-mods-rs/.worktrees/after",
	"HEAD aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
	"detached",
	"rebasing refs/heads/feature/after",
	"",
])

test_allow_git_c_commit_into_worktree_rebasing_a_feature_branch_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/pr-dllmain-steam-deadlock commit -F /tmp/msg.txt",
		"main\n", rebasing_worktree_fixture,
	)
	count(denials) == 0
}

test_deny_git_c_commit_into_worktree_rebasing_main_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/rebasing-main commit -m bad",
		"main\n", rebasing_worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_git_c_commit_into_detached_worktree_with_no_rebase_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/detached-probe commit -m bad",
		"main\n", rebasing_worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

# A block naming main as its branch is judged by that line, whatever else it holds.
test_deny_git_c_commit_into_main_worktree_that_also_claims_a_rebase if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/forged-both commit -m bad",
		"main\n", rebasing_worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

# A later block's `rebasing` line does not belong to the detached block before it.
test_deny_git_c_commit_borrowing_the_next_blocks_rebase_line if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/next-block-rebasing commit -m bad",
		"main\n", rebasing_worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

# The push guard reads `branch` lines alone: a rebasing worktree is no exception there.
test_rebasing_line_is_not_a_branch_line if {
	not guard.worktree_branch("/home/banon/projects/er-mods-rs/.worktrees/pr-dllmain-steam-deadlock") with input as bash_event_with_worktrees(
		"git status", "main\n", rebasing_worktree_fixture,
	)
}

# The session checkout mid-rebase: the current_branch signal names the branch being rebased.
test_allow_bare_commit_when_current_branch_names_the_rebased_feature_branch if {
	denials := guard.deny with input as bash_event("git commit -F /tmp/msg.txt", "pr/dllmain-steam-deadlock")
	count(denials) == 0
}

test_allow_git_archive_reset_script_with_commit_comments_on_main if {
	cmd := `set -euo pipefail
repo=/home/banon/projects/fromsoftware-rs
archive_branch=archive/local-inputblocker-injected-key-20260617
old_head=$(git -C "$repo" rev-parse HEAD)
# Preserve the old commit under a named local branch before resetting main.
if git -C "$repo" show-ref --verify --quiet "refs/heads/$archive_branch"; then
  existing=$(git -C "$repo" rev-parse "$archive_branch")
  if [ "$existing" != "$old_head" ]; then
    echo "archive branch exists at different commit: $archive_branch $existing" >&2
    exit 1
  fi
else
  git -C "$repo" branch "$archive_branch" "$old_head"
fi
git -C "$repo" reset --hard origin/main
printf 'archive_branch=%s\n' "$archive_branch"
printf 'archive_commit=%s\n' "$old_head"
printf '\nstatus\n'
git -C "$repo" status --short --branch
printf '\nremotes\n'
git -C "$repo" remote -v
printf '\nrecent refs\n'
git -C "$repo" log --oneline --decorate --max-count=6 --graph --all --simplify-by-decoration`
	denials := guard.deny with input as bash_event(cmd, "main\n")
	count(denials) == 0
}

test_allow_git_operations_with_commit_variable_names_on_main if {
	cmd := "commit_hash=$(git rev-parse HEAD); git reset --hard origin/main; printf 'archive_commit=%s\\n' \"$commit_hash\""
	denials := guard.deny with input as bash_event(cmd, "main\n")
	count(denials) == 0
}

# --- Shell-wrapper payloads (2026-08-26) ---------------
#
# This guard shared ER-EFFECTS-BLOCK-MAIN-PUSH's anchor construction and so
# shared its hole: every case below produced ZERO denials before the
# executed-text decomposition, because the character before the verb is a quote.

test_deny_single_quoted_bash_c_commit_on_main if {
	denials := guard.deny with input as bash_event("bash -c 'git commit -m bad'", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_double_quoted_sh_c_commit_on_main if {
	denials := guard.deny with input as bash_event(`sh -c "git commit -m bad"`, "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_login_shell_flag_commit_on_main if {
	denials := guard.deny with input as bash_event("bash -lc 'git commit -m bad'", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_zsh_c_commit_when_branch_signal_missing if {
	denials := guard.deny with input as bash_event_no_branch_signal(`zsh -c "git commit -m bad"`)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_eval_commit_on_main if {
	denials := guard.deny with input as bash_event(`eval "git commit -m bad"`, "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_deny_nested_wrapper_commit_on_main if {
	denials := guard.deny with input as bash_event(`bash -c 'bash -c "git commit -m bad"'`, "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_allow_wrapped_commit_on_feature_branch if {
	denials := guard.deny with input as bash_event("bash -c 'git commit -m ok'", "feature/x\n")
	count(denials) == 0
}

# The worktree exception may not vouch for a command that also hides a bare
# commit in a wrapper.
test_deny_worktree_commit_chained_with_wrapped_commit if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate commit -m ok && bash -c 'git commit -m bad'",
		"main\n", worktree_fixture,
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

# ... and it still works THROUGH a wrapper.
test_allow_wrapped_worktree_commit_from_main_session if {
	denials := guard.deny with input as bash_event_with_worktrees(
		"bash -c 'git -C /home/banon/projects/er-mods-rs/.worktrees/portrait-stats-crate commit -m ok'",
		"main\n", worktree_fixture,
	)
	count(denials) == 0
}

# --- Unreadable payloads fail closed ------------------------------------------

test_deny_unquoted_wrapper_payload_naming_git_and_commit_on_main if {
	denials := guard.deny with input as bash_event("bash -c $GIT_COMMIT_CMD", "main\n")
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}

test_allow_unquoted_wrapper_payload_naming_git_and_commit_on_feature if {
	denials := guard.deny with input as bash_event("bash -c $GIT_COMMIT_CMD", "feature/x\n")
	count(denials) == 0
}

test_allow_unquoted_wrapper_payload_unrelated_to_git_on_main if {
	denials := guard.deny with input as bash_event("bash -c $BUILD_CMD", "main\n")
	count(denials) == 0
}

# --- Quoted TEXT is not an executed payload -----------------------------------

test_allow_quoted_prose_naming_a_commit_on_main if {
	denials := guard.deny with input as bash_event(`echo "then run git commit -m x"`, "main\n")
	count(denials) == 0
}

test_allow_bd_memory_body_quoting_a_commit_on_main if {
	denials := guard.deny with input as bash_event(
		"$HOME/.local/bin/bd remember --key k \"before\ngit commit -m x\nafter\"",
		"main\n",
	)
	count(denials) == 0
}

test_allow_heredoc_documenting_a_commit_on_main if {
	denials := guard.deny with input as bash_event(
		"cat > docs/guards.md <<'EOF'\ngit commit -m x\nEOF",
		"main\n",
	)
	count(denials) == 0
}

# A heredoc a SHELL reads is a program, not data.
test_deny_shell_read_heredoc_commit_on_main if {
	denials := guard.deny with input as bash_event(
		"bash <<'EOF'\ngit commit -m bad\nEOF",
		"main\n",
	)
	"ER-EFFECTS-BLOCK-MAIN-COMMIT" in rule_ids(denials)
}
