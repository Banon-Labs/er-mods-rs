# METADATA
# scope: package
# title: The agent does not run check.sh
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-CHECK-SH
#   description: >-
#     Hard block on an agent Bash command that runs `scripts/check.sh`, in any
#     form, with or without `--stage`, or runs the pre-push hook by hand, which
#     runs check.sh. The pre-push hook runs it and CI runs it,
#     both on a box with no game on it, and neither needs the agent's help.
#
#     The user asked for this as a question on 2026-09-18 -- "why would I ever
#     want to run check.sh manually? And why would I want to allow you to run it
#     ever?" -- while a suite this agent had started in the background pinned
#     every core under a game this agent had also launched for them. The agent
#     answered with a `bd` memory and a refusal inside `check.sh`, and the user
#     rejected both: "If it's a rule, then you're bound by it. Since you weren't
#     bound by it, and recorded anyway, it's not a rule. Rego policies are rules."
#     A first draft of this file still exempted `--stage`; the user removed that
#     too -- "How about never run check.sh period?"
#
#     That is the whole reasoning. A memory is advisory and the next agent reads
#     it or does not. A refusal inside `check.sh` fires only once the command is
#     already running, and it is the agent's own code, which is the thing under
#     question. Only a `PreToolUse` deny stops the agent before the act.
#
#     What the agent runs instead is the specific gate its edit touched, named
#     directly and by its own path -- `cargo test -p <crate>`,
#     `cargo fmt -p <crate> -- --check`, `python3 scripts/check-<gate>.py`. Naming
#     them is the agent's work; it is the same reasoning already done to decide
#     what to edit, and `require_scoped_cargo` records at length what delegating
#     it to the build system costs.
#
#     Deliberately no override. `git_block_any_push` is the model: an escape hatch
#     an agent can type is an escape hatch an agent will type. The person who
#     wants the suite runs it themselves -- policies gate the agent's Bash tool,
#     never the user's terminal.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
package cupcake.policies.claude.no_whole_check_sh

import rego.v1

import data.cupcake.system.commands

# The executed decomposition, so `bash -c 'bash scripts/check.sh'` is seen and a commit message
# or bd body naming the command is not a run.
executed_texts := commands.input_executed_texts

# `check.sh` reached from a command slot, however it is spelled: `bash
# scripts/check.sh`, `sh ./scripts/check.sh`, an absolute path, the script invoked
# directly, or any of those behind `timeout`/`env`/an assignment.
#
# Token operations, no regex (see the header of commands.rego). `check.sh` as a whole path
# component, so `rego_compile_check.sh` and `act-check.sh` are not the suite; a bare `check.sh`
# is, after a `cd` or `env -C` into `scripts/`.
check_script_word(word) if check_script_path(word)

# A word quoted whole, `bash "scripts/check.sh"`, is the same path. Only a balanced pair is
# taken off: the raw text of `bash -c 'bash -n scripts/check.sh'` ends a word in a lone
# quote, and reading that word as the script would skip the syntax-check exemption.
check_script_word(word) if {
	count(word) > 2
	some quote in {"\"", "'"}
	startswith(word, quote)
	endswith(word, quote)
	check_script_path(substring(word, 1, count(word) - 2))
}

check_script_path(path) if path == "check.sh"

check_script_path(path) if endswith(path, "/check.sh")

# The pre-push hook, run by hand, is check.sh by another name: it runs the suite, and it sets
# ER_CHECK_PRE_PUSH=1, which lifts check.sh's agent-worktree refusal. Git runs the hook for a push,
# and only the main session may push (git_block_any_push), so that path never passes through here.
# Run as a command, `scripts/hooks/pre-push` or `.git/hooks/pre-push`, it is denied like check.sh.
check_script_path(path) if path == "hooks/pre-push"

check_script_path(path) if endswith(path, "/hooks/pre-push")

runs_check_sh if {
	some text in executed_texts
	words := commands.command_slot_words(text)
	runs_check_sh_in(words)
}

# A newline ends a statement as `;` does: `git status<newline>bash scripts/check.sh`
# ran the suite and was allowed until 2026-10-19. The words split on spaces alone are
# still judged, because the heredoc spans are read from the lines inside a word.
runs_check_sh if {
	some text in executed_texts
	words := commands.command_slot_words(replace(replace(text, "\r", "\n"), "\n", " ; "))
	runs_check_sh_in(words)
}

runs_check_sh_in(words) if {
	spans := commands.data_heredoc_spans(words)
	some index, word in words
	check_script_word(word)

	# Before the command-slot test rather than after it: the slot test walks back
	# through the word list, and a body that names the script on every line would pay
	# for that walk once per mention.
	not commands.index_inside(spans, index)
	not commands.operand_shaped(words, index)

	# `launched_`, so `chrt --idle 0 bash scripts/check.sh` counts; see "Exec launchers" in
	# `.cupcake/system/commands.rego`.
	commands.launched_word_in_command_slot(words, index)
	not read_without_executing(words, index)
}

# `bash -n` (or `-o noexec`) reads the script without executing it (`man bash`). Only when the
# shell is the nearest before the script and every word between is that shell's option, so
# `nice -n 10 bash scripts/check.sh` still denies; a `+n` or an unknown word keeps the deny. Each
# mention is judged on its own.
read_without_executing(words, index) if {
	start := commands.command_slot_start(words, index)
	shells := [position |
		some position, word in words
		position >= start
		position < index
		noexec_shell(word)
	]
	count(shells) > 0
	options := array.slice(words, max(shells) + 1, index)
	every position, _ in options {
		shell_option_word(options, position)
	}
	some position, _ in options
	noexec_option(options, position)
	not interactive_option(options)
}

# The shells whose `-n` is documented as no-exec. A path is judged by its last part, so
# `/bin/bash` and `/usr/bin/env bash` read the same as `bash`.
noexec_shell(word) if {
	parts := split(word, "/")
	parts[count(parts) - 1] in {"sh", "bash", "zsh", "ksh", "mksh", "dash", "ash"}
}

# A cluster of single-letter options, `-n` or `-xn`, as against a long `--norc`.
short_option_cluster(word) if {
	startswith(word, "-")
	not startswith(word, "--")
	word != "-"
}

# The options that take the next word as their value: `-o name` (and a cluster ending in
# it, `-eo name`), `-O shopt_name`, and the two long options that name a file.
valued_option(word) if {
	short_option_cluster(word)
	endswith(word, "o")
}

valued_option(word) if {
	short_option_cluster(word)
	endswith(word, "O")
}

valued_option(word) if word in {"--rcfile", "--init-file"}

option_value(options, position) if {
	position > 0
	valued_option(options[position - 1])
}

shell_option_word(options, position) if startswith(options[position], "-")

shell_option_word(options, position) if option_value(options, position)

noexec_option(options, position) if {
	short_option_cluster(options[position])
	contains(options[position], "n")
	not option_value(options, position)
}

# The long spelling is zsh's (`man zsh`: options "may also be specified by name in GNU long
# option style", with dashes in the name ignored). Bash's manual lists no such long option,
# so there it is an invalid option rather than a way to run the script.
noexec_option(options, position) if options[position] in {"--noexec", "--no-exec"}

noexec_option(options, position) if {
	options[position] == "noexec"
	position > 0
	short_option_cluster(options[position - 1])
	endswith(options[position - 1], "o")
}

# The same manual page says `-n` "is ignored by interactive shells", and `-i` makes one.
interactive_option(options) if {
	some position, word in options
	short_option_cluster(word)
	contains(word, "i")
	not option_value(options, position)
}

# A heredoc body no shell reads is prose (`commands.data_heredoc_spans`).

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	runs_check_sh

	decision := {
		"rule_id": "ER-EFFECTS-NO-CHECK-SH",
		"reason": "The agent does not run scripts/check.sh. The pre-push hook runs it and CI runs it, on a box with no game on it. Run the specific tests your edit touched instead, by their own path: `cargo test -p <crate>`, and `python3 scripts/check-<gate>.py --selftest` (a gate that passes on your tree can still have a broken selftest). Touching a scripts/*.py gate also means `python3 scripts/check-stages.py --selftest`, which proves every path a gate reads is declared by its stage. The lints -- `cargo clippy -p <crate> --all-targets` (the workspace denies warnings, and `cargo test` never invokes clippy), `cargo fmt -p <crate> -- --check`, `scripts/check-comment-caps.py` and `scripts/check-no-lossy-utf8.py` -- wait until the user replies `authorize commit` (user directive 2026-10-17), and a subagent never runs them. Naming them is your work, and it is seconds.",
		"severity": "HIGH",
	}
}
