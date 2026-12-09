# METADATA
# scope: package
# title: Git Block No-Verify - Builtin Policy
# authors: ["Cupcake Builtins"]
# custom:
#   severity: HIGH
#   id: BUILTIN-GIT-BLOCK-NO-VERIFY
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
package cupcake.policies.builtins.git_block_no_verify

import rego.v1

import data.cupcake.system.commands

# The executed texts (so `bash -c 'git commit --no-verify -m x'` is seen) plus the raw command,
# so nothing this vendored builtin denied stops being denied. Its unanchored
# `contains(cmd, "--no-verify")` still fires on text that only names the flag.
no_verify_scan_texts := commands.input_executed_texts | {input.tool_input.command}

# Block git commands that bypass verification hooks
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")

	# Every text this command actually executes, plus the raw command itself
	some text in no_verify_scan_texts
	command := lower(text)

	# Check if it's a git command with --no-verify flag
	contains_git_no_verify(command)

	decision := {
		"rule_id": "BUILTIN-GIT-BLOCK-NO-VERIFY",
		"reason": "Git operations with --no-verify are not permitted. Commit hooks must run for code quality and security checks.",
		"severity": "HIGH",
	}
}

# Check if command contains git with --no-verify flag
# Uses helper library to prevent spacing bypass (TOB-EQTY-LAB-CUPCAKE-3)
contains_git_no_verify(cmd) if {
	# Check for git commit with --no-verify
	commands.has_verb(cmd, "git")
	commands.has_verb(cmd, "commit")
	contains(cmd, "--no-verify")
}

contains_git_no_verify(cmd) if {
	# `-n` only inside the git-commit segment, so `git commit -h | sed -n` is not a no-verify.
	some segment in commands.shell_segments(cmd)
	contains(segment, "commit")
	words := [word | some word in split(replace(segment, "\t", " "), " "); word != ""]
	some flag in commit_arguments(words)
	short_no_verify_flag(flag)
}

# The arguments of `git commit` run to the end of its segment or to a heredoc opener, after which
# comes the message body (stdin, not arguments), so "pass -n to tail" in a message is not the flag.
# `-n` is `--no-verify` for `commit` only (`--dry-run` for push, `--no-stat` for merge and rebase).
# Words, not a regex, to keep regex call sites out of every Bash evaluation.
commit_arguments(words) := array.slice(words, commit + 1, end) if {
	git := git_word_index(words)
	commit := git_subcommand_index(words, git)
	words[commit] == "commit"
	ends := [i | some i, word in words; i > commit; startswith(word, "<<")]
	end := min(array.concat(ends, [count(words)]))
}

# `git` in command position: every word before it is a wrapper (`env X=1`, `sudo`, `(`).
git_word_index(words) := index if {
	indexes := [i |
		some i, word in array.slice(words, 0, 16)
		trim_left(word, "(") in {"git", "/usr/bin/git", "/bin/git"}
	]
	count(indexes) > 0
	index := min(indexes)
	count([j |
		some j, _ in words
		j < index
		not commands.command_slot_wrapper_at(words, j)
	]) == 0
}

# The first word after `git` that is neither an option nor the argument of one. The command is
# lowercased by the caller, so `-C <dir>` arrives as `-c <dir>`.
git_subcommand_index(words, git) := min(indexes) if {
	indexes := [j |
		some j, word in words
		j > git
		not startswith(word, "-")
		not words[j - 1] in {"-c", "--git-dir", "--work-tree", "--namespace", "--config-env", "--attr-source", "--exec-path", "--super-prefix", "--list-cmds"}
	]
	count(indexes) > 0
}

# `-n`, or a cluster of single-letter flags carrying it: `-qn`, `-nm`.
short_no_verify_flag(word) if {
	startswith(word, "-")
	not startswith(word, "--")
	letters := substring(trim_right(word, ")"), 1, count(word))
	contains(letters, "n")
	count([c | some c in split(letters, ""); not contains("abcdefghijklmnopqrstuvwxyz", c)]) == 0
}

contains_git_no_verify(cmd) if {
	# Check for git push with --no-verify
	commands.has_verb(cmd, "git")
	commands.has_verb(cmd, "push")
	contains(cmd, "--no-verify")
}

contains_git_no_verify(cmd) if {
	# Check for git merge with --no-verify
	commands.has_verb(cmd, "git")
	commands.has_verb(cmd, "merge")
	contains(cmd, "--no-verify")
}

# Also block attempts to disable hooks via config
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")

	some text in no_verify_scan_texts
	command := lower(text)

	# Check if trying to disable hooks via git config
	contains_hook_disable(command)

	decision := {
		"rule_id": "BUILTIN-GIT-BLOCK-NO-VERIFY",
		"reason": "Disabling git hooks is not permitted. Hooks are required for code quality and security.",
		"severity": "HIGH",
	}
}

# ---------------------------------------------------------------------------
# core.hooksPath set to /dev/null, as one assignment: only these may stand between key and value,
# so `git config core.hooksPath scripts/hooks && git config --get core.hooksPath >/dev/null`
# (installing hooks) is allowed:
#   * space/tab (collapsed to one by the engine);
#   * `=`, for `git -c core.hooksPath=/dev/null <cmd>`;
#   * quotes, which scan_text leaves in place;
#   * backslash + newline, a continued line the engine delivers as `\ `.
# A `git` word is required (also `/usr/bin/git`, not `legit`) so prose naming the setting passes.
hooks_path_dev_null_pattern := `core\.hookspath[ \t\r\n\\'"]*=?[ \t\r\n\\'"]*/dev/null`

git_invocation_pattern := `(^|[ \t;&|(){}])([^ \t;&|(){}'"]*/)?git([ \t]|$)`

contains_hook_disable(cmd) if {
	regex.match(git_invocation_pattern, cmd)

	# Lowercased: every caller passes `lower(text)`, so the shipped
	# `core.hooksPath` spelling could never match and this rule was dead.
	regex.match(hooks_path_dev_null_pattern, cmd)
}

# The GIT_CONFIG_* environment form keeps key and value in separate assignments:
#
#     GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=/dev/null git commit
#
# The index must match on both sides. No `git` word is required; the variable names say git.
git_config_env_key_pattern := `git_config_key_([0-9]+)[ \t]*=[ \t]*['"]*core\.hookspath`

git_config_env_value_pattern := `git_config_value_([0-9]+)[ \t]*=[ \t]*['"]*/dev/null`

contains_hook_disable(cmd) if {
	some key_match in regex.find_all_string_submatch_n(git_config_env_key_pattern, cmd, -1)
	some value_match in regex.find_all_string_submatch_n(git_config_env_value_pattern, cmd, -1)
	key_match[1] == value_match[1]
}

# ---------------------------------------------------------------------------
# Hook removal: the verb and the hook directory must be in the same command, so
# `rm -rf <dir> && cp shim <hooks dir>/pre-push` (installing a hook) is allowed.
#
#   * Per statement, not per segment: `echo <hooks dir>/pre-commit | xargs rm -f` deletes a hook
#     across a pipe. The cost, `rm -rf /tmp/x | tee <hooks dir>/log`, is a narrow over-denial
#     affordable because the verb sets are tiny (see "Shell segments" in commands.rego);
#   * over commands.executed_texts, so wrapper payloads are split on their own;
#   * the verb from the statement with quotes removed, in command position;
#   * the path from the raw statement, so `rm -rf "$repo/.git/hooks"` is caught.
#
# The verb set is {rm, unlink, trash} + mv + chmod; `rmdir`/`shred` were never in it.
hooks_dir := ".git/hooks"

hook_scan_statements := {statement |
	some text in commands.input_executed_texts
	some statement in commands.shell_statements(lower(text))
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")

	some statement in hook_scan_statements
	hook_removal_statement(statement)

	decision := {
		"rule_id": "BUILTIN-GIT-BLOCK-NO-VERIFY",
		"reason": "Disabling git hooks is not permitted. Hooks are required for code quality and security.",
		"severity": "HIGH",
	}
}

# Removing hook files.
hook_removal_statement(statement) if {
	contains(statement, hooks_dir)
	some verb in {"rm", "unlink", "trash"}
	commands.has_command_verb(commands.quotes_removed(statement), verb)
}

# Moving/renaming the directory to disable it.
hook_removal_statement(statement) if {
	contains(statement, hooks_dir)
	commands.has_command_verb(commands.quotes_removed(statement), "mv")
}

# chmod to non-executable.
hook_removal_statement(statement) if {
	contains(statement, hooks_dir)
	commands.has_command_verb(commands.quotes_removed(statement), "chmod")
	regex.match(`-x|-[0-9]*0[0-9]*`, statement) # Removing execute permission
}

# `find <hooks dir> -exec rm {}` puts the verb after an option, out of command position, so it is
# matched here with `-delete`. Only a removal, so `find .git/hooks -type f -exec ls -l {} +` passes.
find_removal_pattern := `(^|[ \t])(-delete([ \t]|$)|-(exec|execdir|ok)[ \t]+(rm|unlink|trash|shred)([ \t]|$))`

hook_removal_statement(statement) if {
	contains(statement, hooks_dir)
	unquoted := commands.quotes_removed(statement)
	commands.has_command_verb(unquoted, "find")
	regex.match(find_removal_pattern, unquoted)
}
