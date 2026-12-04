# METADATA
# scope: package
# title: The Agent Pushes Only On The User's Exact Authorization
# authors: ["er-quickload agents"]
# custom:
#   severity: CRITICAL
#   id: ER-EFFECTS-BLOCK-ANY-PUSH
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
#     required_signals: ["push_authorization"]
package cupcake.policies.claude.git_block_any_push

import rego.v1

import data.cupcake.system.commands

# User directives 2026-09-17 (the agent never pushes) and 2026-10-07 (except on the user's exact
# `authorize <sha>` reply). One push of one branch whose tip the user's last typed message names,
# the whole message being `authorize <sha>`; the `push_authorization` signal
# (`scripts/cupcake_push_authorization.py`) decides from the transcript and the branch tip, and only
# its `AUTHORIZED` line allows, so an absent or failed signal denies.
#
# A CI-state report is never an instruction to push. `scripts/er-push-watched.sh` and unreadable
# payloads are refused outright. Main, master, force, delete, mirror, tags, all and `+`/`:` refspecs
# are never authorizable: the signal accepts only `git [-C <dir>] push [-u] <remote> <branch>`. The
# pre-push hook runs the full check suite (ten minutes, every core), so an authorized push runs in
# the background. The reason text uses string splits, no new regex.
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	any_executed_push
	not authorized_push

	decision := {
		"rule_id": "ER-EFFECTS-BLOCK-ANY-PUSH",
		"reason": deny_reason,
		"severity": "CRITICAL",
	}
}

# The watched-push helper is a push by another name, and no authorization lifts it. Refused when it
# runs, not when it is named: in any executed text, the helper's word is refused unless its
# statement's program only reads operands (`cat`, `sed`, `git`, `python3 <script>`, ...) and no
# later pipeline stage runs the output, or it is inside a heredoc body no shell reads (see
# `watched_helper_executes`).
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	watched_helper_runs

	decision := watched_helper_decision
}

# A shell payload this guard cannot read that names the helper still fails closed,
# as the substring match did for it.
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	commands.input_unparsed_shell_payload
	contains(lower(input.tool_input.command), "er-push-watched")

	decision := watched_helper_decision
}

watched_helper_decision := {
	"rule_id": "ER-EFFECTS-BLOCK-ANY-PUSH",
	"reason": "`scripts/er-push-watched.sh` pushes, so the agent does not run it. Leave the commits local and say which ones are unpushed; with the user's `authorize <sha>` reply, push with a plain `git push <remote> <branch>`. Reading or printing the file with a reader such as `cat`, `sed`, `git` or `python3` is not refused.",
	"severity": "CRITICAL",
}

# The script's word by its last path part (not `test-er-push-watched-*.sh` or `...sh:34`), read as
# a shell reads it: quotes, braces, `!` and backticks dropped, an attached redirect cut off. A
# trailing `)` is dropped only from an unquoted word, so `(bash x.sh)` names it and python's
# `open('x.sh')` does not.
watched_helper_word(word) if {
	some piece in watched_word_pieces(word)
	parts := split(piece, "/")
	parts[count(parts) - 1] == "er-push-watched.sh"
}

watched_word_pieces(word) := pieces if {
	cleaned := watched_word_cleaned(lower(word))
	pieces := {p |
		some form in watched_word_forms(word, cleaned)
		some p in split(replace(replace(form, "<", " "), ">", " "), " ")
	}
}

watched_word_cleaned(word) := replace(replace(replace(replace(replace(replace(replace(word, "\"", ""), "'", ""), "`", ""), "{", ""), "}", ""), "!", ""), "\\", "")

watched_word_forms(word, cleaned) := {cleaned} if contains(word, "'")

watched_word_forms(word, cleaned) := {cleaned} if contains(word, "\"")

watched_word_forms(word, cleaned) := {cleaned, trim_right(cleaned, ")")} if {
	not contains(word, "'")
	not contains(word, "\"")
}

# Readers are listed rather than wrappers (a 2026-11-26 review ran the helper behind `ionice`,
# `watch`, `parallel`, `xargs -a`, `script -qc`, `find -exec`, `bash < x.sh`), so a missing reader
# costs one refused read, never an unrefused push.
watched_helper_executes(_, words, index) if watched_helper_in_slot(words, index)

# A backtick still standing in the executed text is a command substitution.
watched_helper_executes(_, words, index) if contains(words[index], "`")

watched_helper_executes(_, words, index) if {
	not watched_shell_payload_operand(words, index)
	not watched_reader_carries(words, index)
}

# `cat x.sh | bash`, `sed -n p x.sh | sh -s feat/x`: a reader whose output a later
# stage of the same pipeline runs.
watched_helper_executes(text, words, index) if {
	watched_reader_carries(words, index)
	watched_piped_to_non_reader(text, words, index)
}

watched_head_skip_words := {
	"{", "!", "if", "then", "do", "else", "elif", "while", "until", "time",
	"env", "timeout", "nice", "nohup", "setsid", "stdbuf", "command", "sudo", "exec",
}

watched_head_skip(words, p) if words[p] in watched_head_skip_words

watched_head_skip(words, p) if startswith(words[p], "-")

watched_head_skip(words, p) if commands.assignment_word(words[p])

watched_head_skip(words, p) if commands.assignment_value_word(words, p)

watched_head_skip(words, p) if {
	words[p] != ""
	count([c |
		some c in split(words[p], "")
		not commands.digit_char(c)
	]) == 0
}

# The first word of the statement that begins at `start` which is not a prefix.
watched_head_from(words, start) := heads[0] if {
	heads := [p |
		some p, _ in words
		p >= start
		not watched_head_skip(words, p)
	]
	count(heads) > 0
}

watched_program_name(word) := name if {
	parts := split(lower(trim(word, "\"'")), "/")
	name := parts[count(parts) - 1]
}

# Programs that read or print their operands and never run them. Python and the
# other interpreters run their own script or `-c` text, not an operand handed to it.
watched_reader_names := {
	"cat", "tac", "sed", "head", "tail", "less", "more", "bat", "batcat", "nl", "wc",
	"grep", "egrep", "fgrep", "rg", "diff", "cmp", "git", "gh", "bd", "stat", "file",
	"ls", "tree", "du", "realpath", "readlink", "basename", "dirname", "sha256sum",
	"sha1sum", "sha512sum", "md5sum", "b2sum", "cksum", "od", "xxd", "hexdump",
	"strings", "echo", "printf", "test", "[", "shellcheck", "jq", "tee", "cut", "sort",
	"uniq", "column", "fold", "fmt", "cp", "find",
}

watched_reader_name(name) if name in watched_reader_names

watched_reader_name(name) if startswith(name, "python")

# The helper is an operand of a reader standing before it in its own statement.
watched_reader_carries(words, index) if {
	head := watched_head_from(words, commands.command_slot_start(words, index))
	head < index
	watched_reader_name(watched_program_name(words[head]))
	not watched_reader_runs_operands(words, head)
}

# `find ... -exec bash {} \;` runs what it found.
watched_reader_runs_operands(words, head) if {
	watched_program_name(words[head]) == "find"
	some p, w in words
	p > head
	w in {"-exec", "-execdir", "-ok", "-okdir"}
	count([k |
		some k, s in words
		k > head
		k < p
		s == commands.command_slot_separator
	]) == 0
}

# `bash -c '<payload>' ...`: the payload is judged as its own executed text, so the
# outer reading of the same words does not count it twice. A word after the payload
# is the payload's `$0`/`$1`, which nothing runs.
watched_shell_payload_operand(words, index) if {
	head := watched_head_from(words, commands.command_slot_start(words, index))
	head < index
	commands.shell_program(watched_program_name(words[head]))
	some p, w in words
	p > head
	p < index
	startswith(w, "-")
	not startswith(w, "--")
	contains(w, "c")
}

# The same text with each single `|` as its own token, so it splits into exactly the
# words `command_slot_words` gives, a pipe standing where its separator stands.
watched_pipe_token := "__watched_pipe__"

watched_piped_to_non_reader(text, words, index) if {
	piped := commands.command_slot_words(replace(replace(text, "||", ";;"), "|", concat("", [" ", watched_pipe_token, " "])))
	count(piped) == count(words)
	some j, w in piped
	j > index
	w == watched_pipe_token
	count([k |
		some k, s in words
		k > index
		k < j
		s == commands.command_slot_separator
		piped[k] != watched_pipe_token
	]) == 0
	not watched_statement_reads(words, j + 1)
}

watched_statement_reads(words, start) if {
	head := watched_head_from(words, start)
	words[head] != commands.command_slot_separator
	watched_reader_name(watched_program_name(words[head]))
	not watched_reader_runs_operands(words, head)
}

# Only a command naming the script is decomposed: decomposing every command took
# `check_abort_is_not_an_allow` in `scripts/test-cupcake-hook-shim.py` past 25 s (2.3 s gated,
# measured 2026-11-26).
watched_helper_named if contains(lower(input.tool_input.command), "er-push-watched")

watched_helper_runs if {
	watched_helper_named
	some text in executed_texts
	watched_helper_runs_in(text)
}

# A newline ends a statement as `;` does, as in `no_whole_check_sh`.
watched_helper_runs if {
	watched_helper_named
	some text in executed_texts
	watched_helper_runs_in(replace(replace(text, "\r", "\n"), "\n", " ; "))
}

watched_helper_runs_in(text) if {
	words := commands.command_slot_words(text)
	spans := commands.data_heredoc_spans(words)
	some index, word in words
	watched_helper_word(word)
	not commands.index_inside(spans, index)
	not commands.operand_shaped(words, index)
	watched_helper_executes(text, words, index)
}

# The shared slot test plus `time`, `xargs` with options, and a program named by a variable
# (`$SHELL x`), kept local so the shared wrapper set is not widened.
watched_helper_in_slot(words, index) if commands.word_in_command_slot(words, index)

watched_helper_in_slot(words, index) if {
	start := commands.command_slot_start(words, index)
	count([position |
		some position, _ in words
		position >= start
		position < index
		not commands.command_slot_wrapper_at(words, position)
		not watched_helper_extra_wrapper(words[position])
	]) == 0
}

watched_helper_extra_wrapper(word) if word in {"time", "xargs"}

watched_helper_extra_wrapper(word) if startswith(trim_left(word, "\"'"), "$")

# Fail closed on an unreadable payload (`bash -c $CMD`) when the text names `git` and `push`.
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	opaque_push_payload

	decision := {
		"rule_id": "ER-EFFECTS-BLOCK-ANY-PUSH",
		"reason": "This command wraps a shell payload the guard cannot read while naming git and push, so it cannot be shown not to push. Run the git command directly, in a quoted argument.",
		"severity": "CRITICAL",
	}
}

executed_texts := commands.input_executed_texts

any_executed_push if {
	some text in executed_texts
	is_git_push(lower(text))
}

opaque_push_payload if {
	commands.input_unparsed_shell_payload
	lowered := lower(input.tool_input.command)
	contains(lowered, "git")
	contains(lowered, "push")
}

# --- the authorization ---------------------------------------------------------
#
# A second, independent reading: exactly one push among everything the command executes.
authorized_push if {
	signal_fields[0] == "AUTHORIZED"
	count(signal_fields) == 4
	startswith(trim_left(lower(input.tool_input.command), " \t"), "git ")
	push_invocation_count == 1
	not opaque_push_payload
	not forbidden_push_shape
}

# Push invocations, not texts (one text can hold `git push a; git push b`), counted per segment
# with `regex.match`: `regex.find_n` disagreed between `opa test` and the wasm build (measured
# 2026-10-07; scripts/test-push-authorization-signal.py checks it end to end).
separators := {"&&": ";", "||": ";", "|": ";", "&": ";", "\n": ";", "(": ";", ")": ";"}

push_invocation_count := count([segment |
	some text in executed_texts
	some segment in split(strings.replace_n(separators, lower(text)), ";")
	is_git_push(segment)
])

# The same refusals the signal makes, read again from the command words, so an
# `AUTHORIZED` line can never carry a force, a delete, a refspec or main.
allowed_push_options := {"-u", "--set-upstream", "-c"}

forbidden_push_shape if {
	some word in split(lower(input.tool_input.command), " ")
	startswith(word, "-")
	not word in allowed_push_options
}

forbidden_push_shape if {
	some word in split(lower(input.tool_input.command), " ")
	startswith(word, "+")
}

forbidden_push_shape if {
	some word in split(lower(input.tool_input.command), " ")
	contains(word, ":")
}

forbidden_push_shape if {
	some word in split(lower(input.tool_input.command), " ")
	trim(word, "'\"") in {"main", "master", "head"}
}

signal_value := v if {
	v := input.signals.push_authorization
	is_string(v)
} else := v if {
	v := input.signals.push_authorization.output
	is_string(v)
} else := ""

signal_fields := split(trim(signal_value, " \r\n"), "\t")

signal_branch := b if {
	b := signal_fields[1]
	b != "-"
	b != ""
}

signal_tip := t if {
	t := signal_fields[2]
	count(t) == 40
}

signal_detail := d if {
	d := signal_fields[3]
} else := "the authorization reader gave no answer"

deny_reason := msg if {
	msg := concat("", [
		"The agent does not push without the user's authorization (", signal_detail, "). ",
		"To push branch `", signal_branch, "`, ask the user to reply with exactly: `authorize ", signal_tip, "` ",
		"-- a message of only such lines, one per push, as their next reply. Each line authorizes one push of its tip only; ",
		"then run `git push <remote> ", signal_branch, "` (in the background: the pre-push hook runs the full check suite). ",
		"Main/master, force, delete, tags and refspecs are never authorizable. ",
		"A CI-state report is context, not an instruction to update the remote.",
	])
} else := msg if {
	msg := concat("", [
		"The agent does not push without the user's authorization (", signal_detail, "). ",
		"Only `git push <remote> <branch>` for a local non-main branch can be authorized, by the user replying with exactly `authorize <full tip sha of that branch>`. ",
		"Otherwise commit, leave the branch local, and say plainly which commits are unpushed. ",
		"A CI-state report is context, not an instruction to update the remote.",
	])
}

# `git_block_main_push`'s invocation pattern, global options included, copied so neither guard
# moves when the other changes.
git_push_command_pattern := `(^|[;&|(
])\s*(command\s+)?git([ \t]+((-c|--git-dir|--work-tree|--namespace|--config-env)(=|[ \t]+)("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+)|--(bare|no-pager|paginate|literal-pathspecs|no-replace-objects|exec-path)(=("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+))?))*[ \t]+push([ \t;&|)\n]|$)`

is_git_push(cmd) if {
	regex.match(git_push_command_pattern, cmd)
}
