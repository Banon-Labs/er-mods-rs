# METADATA
# scope: package
# title: A forced worktree removal does not delete files nobody looked at
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-FORCE-REMOVE-DIRTY-WORKTREE
#   description: >-
#     Measured 2026-12-03: the main session ran `git worktree remove --force .worktrees/roar-build`
#     after checking only tracked changes (`git status --short | grep -v '^??'`). `--force` is what
#     makes git delete a worktree holding untracked or modified files, so whatever untracked
#     outputs that worktree held were deleted with no record of what they were.
#
#     This denies a Bash `git ... worktree remove` with `-f`, `-ff`, `--force` or an abbreviation
#     of it, in any command position (chained, after `cd`, under `git -C <repo>`), when the
#     `worktree_remove_dirty` signal (`scripts/cupcake_worktree_remove_dirty.py`) finds the
#     worktree holding untracked or modified files (`git status --porcelain --ignored=no`), or
#     ignored files under its `target/` other than cargo's build tree and the check suite's
#     scratch, since run outputs live there and a removal deletes ignored files even without
#     `--force`. The message names the first 20.
#
#     Allowed: the path does not exist, the check cannot run, the tree is clean, a removal
#     without `--force` (git refuses a dirty tree itself), and text that only mentions the
#     command (a commit message, a grep pattern, an echo).
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
#     required_signals: ["worktree_remove_dirty"]
package cupcake.policies.claude.no_force_remove_dirty_worktree

import rego.v1

import data.cupcake.system.commands

# The executed decomposition, which follows `bash -c '...'` payloads and leaves a quoted mention
# (a commit message, a grep pattern) without a command position. Token operations, no regex, for
# the reason `me3_launch_needs_windows_binaries_dir` records (a regex crashed every wasm policy on
# 2026-09-14).
executed_texts := commands.input_executed_texts

unquoted(word) := trim(word, `"'`)

basename(word) := parts[count(parts) - 1] if {
	parts := split(unquoted(word), "/")
}

forced_removal if {
	some text in executed_texts
	forced_removal_in(commands.command_slot_words(text))
}

# A newline ends a statement as `;` does: the live engine collapses unquoted newlines to spaces,
# `opa test` does not, and a removal on the second line must still stand in a command slot.
forced_removal if {
	some text in executed_texts
	forced_removal_in(commands.command_slot_words(replace(replace(text, "\r", "\n"), "\n", " ; ")))
}

forced_removal_in(words) if {
	some index, word in words
	basename(word) == "git"
	not commands.operand_shaped(words, index)
	commands.launched_word_in_command_slot(words, index)
	args := array.slice(words, index + 1, command_end(words, index))
	w := subcommand_at(args)
	unquoted(args[w]) == "worktree"
	w + 1 < count(args)
	unquoted(args[w + 1]) == "remove"
	some force in array.slice(args, w + 2, count(args))
	force_word(unquoted(force))
}

# git's subcommand: the first word after `git` that is neither an option nor the value of a global
# option that takes one (`-C <path>`, `-c <name>=<value>`). Read by position, so the words of a
# quoted commit message (`git commit -m 'git worktree remove --force x'`) are never the subcommand.
# A value with a space in it (`-C "/a b"`) splits into two words here; the second then reads as the
# subcommand and the guard stands down, which the signal's own parser does not.
subcommand_at(args) := min(positions) if {
	positions := [k |
		some k, word in args
		not startswith(unquoted(word), "-")
		not global_option_value(args, k)
	]
	count(positions) > 0
}

global_option_value(args, k) if {
	k > 0

	# GIT_VALUE_OPTIONS in scripts/cupcake_git_globals.py, whose --selftest keeps this copy equal.
	unquoted(args[k - 1]) in {"-C", "-c", "--git-dir", "--work-tree", "--namespace", "--config-env", "--attr-source", "--exec-path", "--super-prefix", "--list-cmds"}
}

command_end(words, index) := end if {
	separators := [position |
		some position, word in words
		position > index
		word == commands.command_slot_separator
	]
	end := min(array.concat(separators, [count(words)]))
}

# `-f`, `-ff`: `worktree remove` has no other short option, so a bundle is only f's.
force_word(word) if {
	startswith(word, "-")
	not startswith(word, "--")
	count(word) >= 2
	trim_left(substring(word, 1, -1), "f") == ""
}

# `--force`, or an abbreviation git's option parser accepts (`--for`).
force_word(word) if {
	startswith(word, "--")
	count(word) >= 3
	startswith("--force", word)
}

raw := v if {
	v := input.signals.worktree_remove_dirty
	is_string(v)
} else := v if {
	v := input.signals.worktree_remove_dirty.output
	is_string(v)
} else := ""

dirty_report := trim(substring(raw, indexof(raw, "WTDIRTY\t"), -1), " \t\r\n") if {
	indexof(raw, "WTDIRTY\t") >= 0
}

block_reason := concat("", [
	"🧁 Cupcake blocked a forced `git worktree remove` of a worktree that holds files git does not have. ",
	"`--force` deletes untracked and modified files, and the removal deletes ignored files under target/ with or without it; none of them can be got back afterwards. ",
	"What it holds (WTDIRTY<TAB><worktree><TAB><count>, then the first 20; ?? untracked, M modified, (ignored) a target/ output):\n\n",
	dirty_report,
	"\n\nOn 2026-12-03 `git worktree remove --force .worktrees/roar-build` ran after a check of tracked changes only (`git status --short | grep -v '^??'`), and whatever untracked outputs that worktree held were deleted with no record of what they were. ",
	"Decide about each file first: move what is worth keeping out of the worktree, delete the rest by name, then remove the worktree. ",
	"Or remove it without `--force`, so git refuses while untracked or modified files remain.",
])

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	forced_removal
	dirty_report
	decision := {
		"rule_id": "ER-EFFECTS-NO-FORCE-REMOVE-DIRTY-WORKTREE",
		"reason": block_reason,
		"severity": "HIGH",
	}
}
