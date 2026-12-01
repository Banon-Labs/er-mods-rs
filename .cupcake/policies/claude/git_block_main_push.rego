# METADATA
# scope: package
# title: Block Direct Pushes to Main
# authors: ["er-quickload agents"]
# custom:
#   severity: CRITICAL
#   id: ER-EFFECTS-BLOCK-MAIN-PUSH
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
#     required_signals: ["current_branch", "worktree_branches"]
package cupcake.policies.claude.git_block_main_push

import rego.v1

import data.cupcake.system.commands

# Agents must not push directly to main. With the branch signal missing a push fails closed,
# because a bare `git push` inherits the branch and refspec from git config.
#
# The current_branch signal reads the session checkout, so a push may still pass when every
# push in the command is one of:
#   * `git -C <registered non-main worktree> push`;
#   * `git push -u|--set-upstream <remote> <non-main branch>`
#     (pushes_target_only_explicit_nonmain_branches; despite its name it parses no refspec);
#   * `git push <remote> <src>:<dst>`, both sides non-empty, `dst` not main;
#   * a deletion (`--delete`/`-d`, or `:<ref>`), parsed in tokens (see the note below).
# push_targets_main denies explicit main destinations regardless of any exception.
#
# Every pattern runs over commands.executed_texts, so `bash -c 'git push origin main'` is seen
# and a quoted mention is not. The deny and every exception count pushes across all executed
# texts at once, so one unrecognised push anywhere, a wrapper included, still denies.
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	any_executed_push
	blocked_push_context

	decision := {
		"rule_id": "ER-EFFECTS-BLOCK-MAIN-PUSH",
		"reason": "Do not push directly to main. Push a feature/tooling branch and let main update through the review/merge path.",
		"severity": "CRITICAL",
	}
}

# Fail closed on a wrapper this guard cannot read (`bash -c $CMD`, `eval $CMD`), when the
# command names both `git` and `push`. A payload naming neither is beyond any text policy.
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	opaque_push_payload

	decision := {
		"rule_id": "ER-EFFECTS-BLOCK-MAIN-PUSH",
		"reason": "This command wraps a shell payload the guard cannot read (an unquoted or substituted `-c`/`eval` argument) while naming git and push, so it cannot be shown not to push to main. Run the git command directly, or put the payload in a quoted argument.",
		"severity": "CRITICAL",
	}
}

executed_texts := commands.input_executed_texts

any_executed_push if {
	some text in executed_texts
	is_git_push(lower(text))
}

# Plain substrings: `bash -c $GIT_PUSH_CMD` has no standalone `git` or `push` word.
opaque_push_payload if {
	commands.input_unparsed_shell_payload
	lowered := lower(input.tool_input.command)
	contains(lowered, "git")
	contains(lowered, "push")
}

blocked_push_context if {
	current_branch == "main"
	not pushes_target_only_nonmain_worktrees
	not pushes_target_only_explicit_nonmain_branches
	not pushes_target_only_explicit_nonmain_refspecs
	not pushes_target_only_deletions
}

blocked_push_context if {
	current_branch == ""
	not pushes_target_only_nonmain_worktrees
	not pushes_target_only_explicit_nonmain_branches
	not pushes_target_only_explicit_nonmain_refspecs
	not pushes_target_only_deletions
}

blocked_push_context if {
	some text in executed_texts
	push_targets_main(lower(text))
}

# Match a real git push invocation, including common global-option forms such
# as `git -C <repo> push`.
git_push_command_pattern := `(^|[;&|(
])\s*(command\s+)?git([ \t]+((-c|--git-dir|--work-tree|--namespace|--config-env)(=|[ \t]+)("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+)|--(bare|no-pager|paginate|literal-pathspecs|no-replace-objects|exec-path)(=("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+))?))*[ \t]+push([ \t;&|)\n]|$)`

is_git_push(cmd) if {
	regex.match(git_push_command_pattern, cmd)
}

# Main-target forms we block even from a feature branch:
#   git push origin main
#   git push origin HEAD:main
#   git push origin HEAD:heads/main
#   git push origin feature:refs/heads/main
#   git -C repo push origin refs/heads/main
#
# A destination not starting with `refs/` resolves against the remote's refs, `refs/<dst>`
# among them, so `heads/main` reaches `refs/heads/main`. Verified against real repositories:
# `HEAD:heads/main` updated main, `HEAD:refs/main` was refused, `HEAD:Main` made a new branch.
push_targets_main(cmd) if {
	regex.match(git_push_main_target_pattern, cmd)
}

# `(` is in the anchor class, as in is_git_push, so `echo "$(git push origin main)"` is a main
# push. Quoted spans are anchor-neutralised first, so quoted prose does not match.
git_push_main_target_pattern := `(?m)(^|[;&|(]\s*|\n)\s*(command\s+)?git(\s+((-c|--git-dir|--work-tree|--namespace|--config-env)(=|\s+)("[^"\n]*"|'[^'\n]*'|[^\s;&|()]+)|--(bare|no-pager|paginate|literal-pathspecs|no-replace-objects|exec-path)(=("[^"\n]*"|'[^'\n]*'|[^\s;&|()]+))?))*\s+push(\s+[^;&|\n]*)?(\s|:)((refs/)?heads/)?main(\s|$|[;&|)\n])`

current_branch := branch if {
	branch := trim(input.signals.current_branch, " \t\r\n")
} else := branch if {
	branch := trim(input.signals.current_branch.output, " \t\r\n")
} else := "" if {
	true
}

# --- Worktree-target exception helpers ---------------------------------------

# Case-insensitive find-all twin of git_push_command_pattern, applied to the
# RAW (unlowered) command so worktree path capitalization survives extraction.
git_push_findall_pattern := `(?i)(^|[;&|(\n])\s*(command\s+)?git([ \t]+((-c|--git-dir|--work-tree|--namespace|--config-env)(=|[ \t]+)("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+)|--(bare|no-pager|paginate|literal-pathspecs|no-replace-objects|exec-path)(=("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+))?))*[ \t]+push([ \t;&|)\n]|$)`

# Strict single-target form the exception recognizes: `git -C <path> push`.
# Group 2 captures the path token (optionally quoted).
git_c_push_extract_pattern := `(?i)(^|[;&|(\n])\s*(?:command\s+)?git[ \t]+-C[ \t]+("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+)[ \t]+push(?:[ \t;&|)\n]|$)`

# Every push invocation across all executed texts, `bash -c` payloads included.
extracted(pattern) := [m |
	some text in executed_texts
	matches := regex.find_all_string_submatch_n(pattern, text, -1)
	some m in matches
]

general_pushes := extracted(git_push_findall_pattern)

# Every push invocation in the command must be the strict `git -C <path> push`
# form and every extracted path must be a registered worktree on a non-main
# branch. Explicit main refspecs are still denied by push_targets_main.
pushes_target_only_nonmain_worktrees if {
	strict := extracted(git_c_push_extract_pattern)
	count(general_pushes) > 0
	count(strict) == count(general_pushes)
	every m in strict {
		worktree_target_ok(m[2])
	}
}

worktree_target_ok(token) if {
	path := trim_right(trim(token, "\"'"), "/")
	branch := worktree_branch(path)
	branch != "main"
	branch != ""
}

# Resolve a worktree path to its branch from `git worktree list --porcelain`
# output. Detached worktrees have no `branch ` line and resolve to nothing
# (fail closed).
worktree_branch(path) := branch if {
	lines := split(worktree_branches_signal, "\n")
	some i, j
	lines[i] == concat("", ["worktree ", path])
	j > i
	startswith(lines[j], "branch refs/heads/")
	not worktree_entry_between(lines, i, j)
	branch := trim_space(trim_prefix(lines[j], "branch refs/heads/"))
}

worktree_entry_between(lines, i, j) if {
	some k
	k > i
	k < j
	startswith(lines[k], "worktree ")
}

worktree_branches_signal := out if {
	out := input.signals.worktree_branches
	is_string(out)
} else := out if {
	out := input.signals.worktree_branches.output
} else := "" if {
	true
}

# --- Explicit non-main destination exception ---------------------------------

# Only the explicit-upstream form; other option arrangements fail closed.
git_push_explicit_branch_extract_pattern := `(?i)(^|[;&|(\n])\s*(?:command\s+)?git\s+push\s+(?:-u|--set-upstream)\s+("[^"\n]*"|'[^'\n]*'|[^\s;&|()\n]+)\s+("[^"\n]*"|'[^'\n]*'|[^\s;&|()\n]+)(?:\s|$|[;&|)\n])`

# Every push in the command has the explicit non-main form above.
pushes_target_only_explicit_nonmain_branches if {
	explicit := extracted(git_push_explicit_branch_extract_pattern)
	count(general_pushes) > 0
	count(explicit) == count(general_pushes)
	every m in explicit {
		explicit_nonmain_destination(m[3])
	}
}

explicit_nonmain_destination(token) if {
	destination := trim(token, "\"'")
	destination != ""
	not startswith(destination, "-")
}

# --- Explicit <src>:<dst> refspec exception ----------------------------------

# Strict `git push <remote> <src>:<dst>`, nothing else; group 2 is the remote, group 3 the
# refspec. The remote cannot start with `-`, so any option (`--force`, `--delete`, `-u`)
# fails the match: an option changes what the refspec means. The refspec must be the last
# token, so `git push origin a:b c:d` fails. Deletions are a separate parser at the end of
# this file, since a deletion operand is a destination, not half of a pair.
git_push_refspec_extract_pattern := `(?i)(^|[;&|(\n])\s*(?:command\s+)?git[ \t]+push[ \t]+("[^"\n]*"|'[^'\n]*'|[^-\s;&|()\n][^\s;&|()\n]*)[ \t]+("[^"\n]*"|'[^'\n]*'|[^\s;&|()\n]+)[ \t]*(?:[;&|)\n]|$)`

# Every push is the strict form with a non-main destination; one unrecognized push makes the
# counts differ.
pushes_target_only_explicit_nonmain_refspecs if {
	refspecs := extracted(git_push_refspec_extract_pattern)
	count(general_pushes) > 0
	count(refspecs) == count(general_pushes)
	every m in refspecs {
		refspec_nonmain_destination(m[3])
	}
}

# Main whenever the last path component is `main`, wider than git's resolution on purpose
# (`refs/heads/split/main` falls back to the deny too).
refspec_main_destination_pattern := `(?i)(^|/)main$`

refspec_nonmain_destination(token) if {
	spec := trim(token, "\"'")
	parts := split(spec, ":")
	count(parts) == 2
	source := parts[0]
	destination := parts[1]

	# Both sides present; `:dst` is a deletion, read by `pushes_target_only_deletions`.
	source != ""
	destination != ""
	not startswith(source, "-")
	not startswith(destination, "-")
	not regex.match(refspec_main_destination_pattern, destination)
}

# --- Deletion exception -----------------------------------------
#
# Written in tokens with no new regex: a regex in a cupcake rule once trapped the wasm runtime
# in OPA's regex cache (`out of bounds memory access`, 2026-09-14), and a crashed evaluation
# returns `{}`, silencing every policy; `opa test` links RE2 natively and never shows it. The
# count reuses `general_pushes`.
#
# The spellings it reads, and nothing else:
#
#     git push <remote> --delete <ref> [<ref>...]      (and -d, and the option
#     git push --delete <remote> <ref> [<ref>...]       before the remote)
#     git push <remote> :<ref> [:<ref>...]             (empty source side)
#
# The first non-option operand is the repository and every later one a destination to delete.
# Everything else denies: a global option, any option but `--delete`/`-d`, no ref to delete, a
# colon on a `--delete` operand, a URL-like remote, or a deletion mixed with another push.

# Every push invocation this parser can see, as a segment of an executed text.
push_segments := [segment |
	some text in executed_texts
	some segment in commands.shell_segments(text)
	segment_is_push(segment)
]

# Every push is a deletion of provably non-main destinations. A push this parser does not
# recognise is still counted by `general_pushes`, so the counts disagree and it fails closed.
pushes_target_only_deletions if {
	count(general_pushes) > 0
	count(push_segments) == count(general_pushes)
	every segment in push_segments {
		segment_deletes_only_nonmain_refs(segment)
	}
}

segment_deletes_only_nonmain_refs(segment) if {
	delete_option_form_ok(segment)
}

segment_deletes_only_nonmain_refs(segment) if {
	empty_source_refspec_form_ok(segment)
}

# `git push <remote> --delete <ref>...`, the option on either side of the remote. Exactly one
# delete option, no other options, and at least two operands (`--delete origin` deletes nothing).
delete_option_form_ok(segment) if {
	operands := push_operands(segment)
	count([word | some word in operands; delete_option(word)]) == 1
	rest := [word | some word in operands; not delete_option(word)]
	count(rest) >= 2
	every word in rest {
		not option_word(word)
	}
	not contains(bare(rest[0]), ":")
	every word in array.slice(rest, 1, count(rest)) {
		deletion_destination_ok(word)
	}
}

# `git push <remote> :<ref>`; an operand with no colon is an ordinary push and fails here.
empty_source_refspec_form_ok(segment) if {
	operands := push_operands(segment)
	count([word | some word in operands; delete_option(word)]) == 0
	count(operands) >= 2
	every word in operands {
		not option_word(word)
	}
	not contains(bare(operands[0]), ":")
	every word in array.slice(operands, 1, count(operands)) {
		empty_source_destination_ok(word)
	}
}

empty_source_destination_ok(token) if {
	spec := bare(token)
	startswith(spec, ":")
	parts := split(spec, ":")
	count(parts) == 2
	deletion_destination_ok(parts[1])
}

# A destination a deletion may name: no path component `main` (wider than git on purpose) and
# not `head` (a remote's `HEAD` usually resolves to main). Also refused: empty, an option, a `+`,
# a second colon, and pattern characters, since a wildcard expands against refs this guard
# cannot enumerate.
deletion_destination_ok(token) if {
	destination := bare(token)
	destination != ""
	not startswith(destination, "-")
	not startswith(destination, "+")
	every character in [":", "*", "?", "[", "\\", "^", "~"] {
		not contains(destination, character)
	}
	every component in split(lower(destination), "/") {
		component != ""
		component != "main"
		component != "head"
		component != "@"
	}
}

# --- Token helpers ------------------------------------------------------------

# `executed_texts` keeps a quoted operand's quotes.
bare(token) := trim(token, "\"'")

delete_option(word) if {
	bare(word) in {"--delete", "-d"}
}

option_word(word) if {
	startswith(bare(word), "-")
}

# The shape `general_pushes` also counts: `git push` heading the segment, optionally behind
# `command`. Looser would count a `bash -c` wrapper twice; tighter would leave a push uncounted.
segment_is_push(segment) if {
	words := push_words(segment)
	words[0] == "git"
	words[1] == "push"
}

push_operands(segment) := array.slice(words, 2, count(words)) if {
	words := push_words(segment)
	words[0] == "git"
	words[1] == "push"
}

push_words(segment) := words if {
	words := segment_words(segment)
	words[0] != "command"
}

push_words(segment) := array.slice(words, 1, count(words)) if {
	words := segment_words(segment)
	words[0] == "command"
}

segment_words(segment) := [word |
	some word in split(spaced_segment(segment), " ")
	word != ""
]

# Parentheses become spaces so a subshell reads as the command inside it, and
# tabs so a tab-separated operand is still its own word.
spaced_segment(segment) := replace(replace(replace(replace(segment, "\t", " "), "\r", " "), "(", " "), ")", " ")
