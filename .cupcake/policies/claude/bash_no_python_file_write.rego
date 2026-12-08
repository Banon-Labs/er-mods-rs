# METADATA
# scope: package
# title: Block Python File Writes From Bash (use Edit/Write instead)
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-BASH-NO-PYTHON-FILE-WRITE
#   description: >-
#     Hard block on editing files by running a python program from the Bash tool.
#     The shape this exists to stop is a long `python3 - <<'PY' ... open(path,
#     'w').write(s) ... PY` heredoc that rewrites a source file: the edit never
#     appears as a reviewable diff in the transcript, a single bad `replace`
#     silently no-ops or corrupts the file, and one call can burn many minutes
#     composing a program whose only job was an edit the Edit tool makes in one
#     step. User directive 2026-09-16, after ~25 minutes of one file being
#     rewritten this way: "We NEED a hook to stop you from using python to write
#     massive files."
#     Use the Edit tool for a change to an existing file and the Write tool for a
#     new one. Both are diffed, both fail loudly when the anchor does not match,
#     and neither costs a turn to compose.
#     Shell redirection is NOT blocked -- `cmd > file` and a plain heredoc into a
#     file are visible in the command itself. Only python doing the writing is.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
#     required_signals: ["python_script_writes"]
package cupcake.policies.claude.bash_no_python_file_write

import rego.v1

import data.cupcake.system.commands

command := object.get(input.tool_input, "command", "")

# The texts this command actually hands to a shell, quoted operand spans and heredoc
# bodies anchor-neutralised, so command position survives and quoted prose has none.
executed_texts := commands.input_executed_texts

# A python interpreter in command position, so `bd remember "... python3 x.py ..."` is a
# quotation. The `..` test belongs to the script path, not the command.
python_word(word) if startswith(word, "python")

python_word(word) if contains(word, "/python")

# Exec launchers in front of python are followed (`chrt --idle 0 python3 x.py`); see
# "Exec launchers" in `.cupcake/system/commands.rego`.
python_invocation(words, index) if {
	python_word(words[index])
	commands.launched_word_in_command_slot(words, index)
}

invokes_python if {
	some text in executed_texts
	words := commands.command_slot_words(text)
	some index, _ in words
	python_invocation(words, index)
}

# The ways python mutates a file. `open(...)` is matched on its write mode, so a read stays
# allowed; `write_text`/`write_bytes` carry the mode in the name, and `shutil.copy`/`move`
# name none. The mode alphabet is exactly `rwxab+t`, at most four long, so
# `errors='replace'` is not read as mode `r`.
write_mode_pattern := `open\([^)]*['"][wxa][rwxab+t]{0,3}['"]`

# `r+`, and the two spellings that put the binary flag on either side of it
# (`rb+`, `r+b`). Update mode reads as well as writes, so it belongs here.
read_plus_pattern := `open\([^)]*['"]r[bt]*\+[bt]*['"]`

write_pattern contains pattern if {
	some pattern in [
		write_mode_pattern,
		read_plus_pattern,
		`open\([^)]*mode[[:space:]]*=[[:space:]]*['"][wxa][rwxab+t]{0,3}['"]`,
		`\.write_text\(`,
		`\.write_bytes\(`,
		`\.writelines\(`,
		`shutil\.(copy|copy2|copyfile|move)\(`,
		`os\.(remove|unlink|rename|replace|truncate)\(`,
	]
}

writes_a_file if {
	some pattern in write_pattern
	regex.match(pattern, command)
}

python_file_write_detected if {
	invokes_python
	writes_a_file
	not runs_only_admitted_scripts
}

# A `.py` file run by python carries its writes inside the file, where this command line
# cannot see them, and each Bash call is judged alone: a scratch script written by one call
# and run by the next would pass. So an unadmitted script operand is refused. A `-c` or stdin
# `-` elsewhere withholds the exemption but does not stop this check. A heredoc ends it: its
# body of prose would otherwise be read as commands.
python_file_write_detected if {
	invokes_python
	not contains(command, "<<")
	some text in executed_texts
	not every_script_operand_is_admitted(text)
}

# ---------------------------------------------------------------------------
# Committed-script exemption.
#
# `python3 scripts/<name>.py ...` runs a reviewed, re-runnable file. The exemption is for the
# invocation only: a heredoc, a `-c` program or a `-` stdin program anywhere in the command
# disqualifies it.
# ---------------------------------------------------------------------------

# The `.py` path a python invocation is handed: the first word after it that is not a flag,
# read as tokens. `command_slot_words` splits off an abutting separator
# (`python3 /tmp/x.py; echo`), but keeps a closing subshell paren and quotes on the word, so
# both are trimmed before the suffix test (`(python3 /tmp/x.py)`, `python3 "/tmp/x.py"`).
#
# Only the words up to the first non-option after python are read: trying every later word
# was quadratic, and a 3.7 KB chain of launched statements aborted the 100MB wasm module
# (measured 2026-11-19 with `cupcake eval --wasm-max-memory 100MB`).
script_operand(words, index) := operand if {
	python_invocation(words, index)
	j := first_non_option_after(words, index)
	some raw in array.slice(words, index + 1, j + 1)
	operand := unquoted(trim_right(raw, ")"))
	endswith(operand, ".py")
}

# The first word after `index` not starting with `-`, or the last word; the next few words
# are read first.
first_non_option_after(words, index) := index + 1 + min(near) if {
	near := [k |
		some k, word in array.slice(words, index + 1, index + 9)
		not startswith(word, "-")
	]
	count(near) > 0
}

first_non_option_after(words, index) := j if {
	count([k |
		some k, word in array.slice(words, index + 1, index + 9)
		not startswith(word, "-")
	]) == 0
	far := [p |
		some p, word in words
		p > index + 8
		not startswith(word, "-")
	]
	j := min(array.concat(far, [count(words) - 1]))
}

runs_a_python_script_file if {
	not contains(command, "<<")
	not regex.match(`(^|[[:space:]])-c($|[[:space:]])`, command)
	not regex.match(python_token_pattern_followed_by_stdin, command)
	some text in executed_texts
	words := commands.command_slot_words(text)
	some index, _ in words
	script_operand(words, index) != ""
}

# A file under this repo's `scripts/` tree, repo-relative or through this repo's absolute
# path. Not another absolute path, not `~/...`, and no `..` escape.
committed_script_path(path) if repo_relative_script_path(trim_prefix(path, "./"))

repo_relative_script_path(path) if {
	startswith(path, "scripts/")
	not contains(path, "..")
}

# The same file in a local worktree checkout, relative to the repo root:
# `.worktrees/<name>/scripts/<file>.py`. The name is one component, neither empty nor `.`;
# `..` anywhere refuses; below the name the bare `scripts/` test applies.
committed_script_path(path) if {
	not contains(path, "..")
	segments := split(trim_prefix(path, "./"), "/")
	count(segments) > 3
	segments[0] == ".worktrees"
	segments[1] != ""
	segments[1] != "."
	repo_relative_script_path(concat("/", array.slice(segments, 2, count(segments))))
}

# This repo's absolute spelling of the same file, so a command handed to the user (whose shell
# is elsewhere) is admitted too. `er-mods-rs` must be a whole path component: the scratchpad
# `/tmp/claude-1000/-home-banon-projects-er-mods-rs/` ends in the repo name without being it.
#
# Between `er-mods-rs` and `scripts` only checkout hops may stand: `.worktrees/<name>` and
# `.claude/worktrees/<name>`, nested as `git worktree list` shows them. So
# `er-mods-rs/target/scratch/scripts/patch.py` is not committed.
committed_script_path(path) if {
	startswith(path, "/")
	not contains(path, "..")
	segments := split(path, "/")
	some repo_index
	segments[repo_index] == "er-mods-rs"
	some scripts_index
	scripts_index > repo_index
	segments[scripts_index] == "scripts"
	scripts_index < count(segments) - 1
	checkout_hops(array.slice(segments, repo_index + 1, scripts_index))
}

# `hops` is nothing, or `.worktrees/<name>` / `.claude/worktrees/<name>` repeated: each
# component is a hop's opening word, the `worktrees` after `.claude`, or a checkout name
# right after `worktrees`/`.worktrees`, and the last one is a name.
checkout_hops(hops) if count(hops) == 0

checkout_hops(hops) if {
	count(hops) > 0
	checkout_name_at(hops, count(hops) - 1)
	count([p |
		some p, _ in hops
		not checkout_hop_word(hops, p)
	]) == 0
}

checkout_hop_word(hops, p) if hops[p] == ".worktrees"

checkout_hop_word(hops, p) if {
	hops[p] == ".claude"
	hops[p + 1] == "worktrees"
}

checkout_hop_word(hops, p) if {
	hops[p] == "worktrees"
	hops[p - 1] == ".claude"
}

checkout_hop_word(hops, p) if checkout_name_at(hops, p)

checkout_name_at(hops, p) if {
	p > 0
	hops[p - 1] in {".worktrees", "worktrees"}
	not hops[p] in {"", "."}
}

runs_only_admitted_scripts if {
	runs_a_python_script_file
	every text in executed_texts {
		every_script_operand_is_admitted(text)
	}
}

# Every `.py` this command hands to python is admitted, not just some.
every_script_operand_is_admitted(text) if {
	words := commands.command_slot_words(text)
	count([index |
		some index, _ in words
		path := script_operand(words, index)
		not script_operand_admitted(words, index, path)
	]) == 0
}

script_operand_admitted(_, _, path) if committed_script_path(path)

script_operand_admitted(words, index, path) if committed_script_path(variable_resolved(words, index, path))

script_operand_admitted(_, _, path) if vetted_read_only(path)

script_operand_admitted(_, _, path) if committed_guard_test(path)

# ---------------------------------------------------------------------------
# A committed script reached through a variable: `W=.worktrees; python3 $W/<name>/scripts/x.py`.
# The expansion still has to pass `committed_script_path`.
#
# One shape, fail-closed otherwise: the operand begins `$NAME/` or `${NAME}/` with no other `$`;
# `NAME` is bound exactly once, before the python invocation, by a statement of only
# `NAME=value` words, to a literal value. Any other binding word (`read W`, `for W in`, `W+=`,
# `W[...]`, a second `W=`, or `W=` as a command prefix) leaves it unresolved. Residue: word
# splitting after an `IFS` rebind is not modelled.
# ---------------------------------------------------------------------------

# `commands.variable_reference` and `commands.literal_shell_value` were written here first and
# moved to the shared package on 2026-11-19, when `edit_no_tmp_scripts_guard` needed them too.
variable_resolved(words, index, path) := concat("/", [trim_right(value, "/"), rest]) if {
	reference := commands.variable_reference(path)
	rest := reference[1]
	not contains(rest, "$")
	value := bound_literal(words, index, reference[0])
}

bound_literal(words, index, name) := value if {
	shell_name(name)
	prefix := concat("", [name, "="])
	bindings := [position |
		some position, word in words
		binds_name(word, name)
	]
	count(bindings) == 1
	position := bindings[0]
	position < index
	startswith(words[position], prefix)
	assignment_statement(words, position)
	value := substring(words[position], count(prefix), count(words[position]) - count(prefix))
	commands.literal_shell_value(value)
}

binds_name(word, name) if word == name

binds_name(word, name) if startswith(word, concat("", [name, "="]))

binds_name(word, name) if startswith(word, concat("", [name, "+="]))

binds_name(word, name) if startswith(word, concat("", [name, "["]))

# Every word of the statement holding `position` is an assignment, and a separator ends it.
assignment_statement(words, position) if {
	start := commands.command_slot_start(words, position)
	ends := [i |
		some i, word in words
		i > position
		word == commands.command_slot_separator
	]
	count(ends) > 0
	end := min(ends)
	count([i |
		some i, word in words
		i >= start
		i < end
		not assignment_word(word)
	]) == 0
}

assignment_word(word) if {
	equals := indexof(word, "=")
	equals > 0
	shell_name(substring(word, 0, equals))
}

shell_name(name) if {
	name != ""
	characters := split(name, "")
	not digit(characters[0])
	count([c |
		some c in characters
		not name_character(c)
	]) == 0
}

name_character(c) if contains("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789", c)

digit(c) if contains("0123456789", c)

# ---------------------------------------------------------------------------
# A scratch script that only reads. `.cupcake/signals/python_script_writes.sh` (judgement in
# `scripts/cupcake_python_script_writes.py`) reads each script the command names and prints
# `READONLY <operand>` when nothing in it writes; only that exact line admits the operand.
# Anything else (`WRITES`, `UNKNOWN`, no output, a timeout, a failure record, `opa test`)
# keeps the refusal. Quotes are removed before comparing, as `command_slot_words` keeps them.
# ---------------------------------------------------------------------------

python_script_writes_signal := s if {
	s := input.signals.python_script_writes
	is_string(s)
} else := s if {
	s := input.signals.python_script_writes.output
	is_string(s)
} else := ""

vetted_read_only_operands contains operand if {
	some line in split(python_script_writes_signal, "\n")
	trimmed := trim(line, " \t\r")
	startswith(trimmed, "READONLY ")
	operand := trim_prefix(trimmed, "READONLY ")
	operand != ""
}

unquoted(word) := trim(word, "\"'")

vetted_read_only(path) if unquoted(path) in vetted_read_only_operands

# ---------------------------------------------------------------------------
# A committed test suite of the user's guard repos, as reviewed as this repo's `scripts/`. The
# signal prints `GUARDTEST <operand>` for a `.py` directly in a guard repo's test directory
# (`~/.config/cupcake/tests`, or the same in a `git worktree add` checkout sharing its
# `--git-common-dir`) that exists in that checkout's HEAD. Only that exact line admits it.
# ---------------------------------------------------------------------------

guard_test_operands contains operand if {
	some line in split(python_script_writes_signal, "\n")
	trimmed := trim(line, " \t\r")
	startswith(trimmed, "GUARDTEST ")
	operand := trim_prefix(trimmed, "GUARDTEST ")
	operand != ""
}

committed_guard_test(path) if unquoted(path) in guard_test_operands

# ---------------------------------------------------------------------------
# A python program run by name (on PATH, `./x`, or `python3 ~/.local/bin/x` with no `.py`).
# The signal resolves each word as the shell would and prints
#
#   EXEC-<verdict> TAB <word> TAB <real path> TAB <why>
#
# for a python program the current user could have written. In a command slot, WRITES or
# UNKNOWN is refused unless the word or its real path is a committed script by the tests
# above; READONLY and GUARDTEST pass. This half fails open: with no signal output a bare name
# cannot be known to be python.
# ---------------------------------------------------------------------------

exec_verdicts contains verdict if {
	some line in split(python_script_writes_signal, "\n")
	parts := split(trim_right(line, "\r"), "\t")
	count(parts) >= 3
	startswith(parts[0], "EXEC-")
	verdict := {
		"kind": parts[0],
		"word": parts[1],
		"path": parts[2],
		"why": concat(" ", array.slice(parts, 3, count(parts))),
	}
}

flagged_exec contains verdict if {
	some verdict in exec_verdicts
	verdict.kind in {"EXEC-WRITES", "EXEC-UNKNOWN"}
}

flagged_exec_words := {verdict.word | some verdict in flagged_exec}

exec_admitted(_, _, word, _) if committed_script_path(word)

exec_admitted(_, _, _, path) if committed_script_path(path)

exec_admitted(words, index, word, _) if committed_script_path(variable_resolved(words, index, word))

python_exec_detected contains verdict if {
	count(flagged_exec_words) > 0
	some text in executed_texts
	words := commands.command_slot_words(text)
	some index, raw in words
	word := unquoted(trim_right(raw, ")"))
	word in flagged_exec_words
	commands.launched_word_in_command_slot(words, index)
	some verdict in flagged_exec
	verdict.word == word
	not exec_admitted(words, index, word, verdict.path)
}

exec_block_reason(verdict) := concat("", [
	"🧁 Cupcake blocked a python program run by name from Bash: `", verdict.word, "` is ",
	verdict.path, ", a python program (", verdict.kind, ": ", verdict.why, "). ",
	"It gets the same reading as `python3 <file>.py`, because running a python file by its name ",
	"is the same act. Admitted: a committed script under this repo's `scripts/` or a ",
	"`.worktrees/<name>/scripts/` checkout, a test suite committed in a guard repo's tests/ ",
	"directory (`~/.config/cupcake/tests`, or `tests/` of a git worktree of that repo, in that ",
	"checkout's HEAD), and a program the ",
	"`python_script_writes` signal reads and finds no write in. To change a file use the Edit or ",
	"Write tool. To tail a background task from this repo, use the committed helper, which the ",
	"global background-task Stop guard suggests here: `python3 ",
	"/home/banon/projects/er-mods-rs/scripts/kitty-tail-task.py --split --title '<title>' --file ",
	"<task .output file>` (a split that follows the file's writer and closes itself).",
])

python_token_pattern_followed_by_stdin := "python[0-9.]*[[:space:]]+-($|[[:space:]])"

block_reason := "🧁 Cupcake blocked a python file write from Bash. Editing a file by running a python program hides the change: it never shows up as a reviewable diff, a mismatched `replace` anchor silently no-ops, and composing the program costs a turn that the edit itself does not. Use the Edit tool to change an existing file (it fails loudly when the anchor does not match) and the Write tool to create one. Reading files in python is untouched, and so is shell redirection -- `cmd > file` and a plain heredoc into a file are visible in the command itself. A committed script under this repo's `scripts/` is also allowed, by either spelling -- `python3 scripts/<name>.py` or `python3 /home/banon/projects/er-mods-rs/scripts/<name>.py` -- and so is the same file in a local checkout, `.worktrees/<name>/scripts/<file>.py`, written out or reached through a `$VAR` assigned a literal by its own statement earlier in the same command. A test suite committed in a guard repo's tests directory (`~/.config/cupcake/tests/<name>.py`, or `tests/<name>.py` in a `git worktree add` checkout of that repo) is allowed as well; the `python_script_writes` signal checks the path is in that checkout's HEAD. A new test there that is not yet in HEAD is read like any other script, because an uncommitted file in that directory could be an edit script: commit it in the guard repo first (on the user's `authorize commit`), or hand its run to the user in a split from `python3 /home/banon/projects/er-mods-rs/scripts/kitty-user-command.py --status-file <file>` and read that file. A python program run by its name or path (`kitty-tail-bg`, `./x`, `python3 ~/.local/bin/x`) gets the same reading as a script file. A script file anywhere else runs only when the `python_script_writes` signal reads it and finds no write: an absolute path (or `$VAR` assigned a literal earlier in the same command), no `open(..., 'w')`, `.write_text`, `shutil`, `subprocess`, `os.remove`-style call, and `importlib` pointed only at this repo's `scripts/`. An inline program (`-c`, `<<HEREDOC`, `python3 -`) is not. Write the absolute spelling in anything the user will read: their shell is not in the repo root and the relative form names nothing there. User directive 2026-09-16: \"We NEED a hook to stop you from using python to write massive files.\""

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	python_file_write_detected

	decision := {
		"rule_id": "ER-EFFECTS-BASH-NO-PYTHON-FILE-WRITE",
		"severity": "HIGH",
		"reason": concat("", [block_reason, "\n\nSource: ", command]),
	}
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	not python_file_write_detected
	some verdict in python_exec_detected

	decision := {
		"rule_id": "ER-EFFECTS-BASH-NO-PYTHON-FILE-WRITE",
		"severity": "HIGH",
		"reason": concat("", [exec_block_reason(verdict), "\n\nSource: ", command]),
	}
}
