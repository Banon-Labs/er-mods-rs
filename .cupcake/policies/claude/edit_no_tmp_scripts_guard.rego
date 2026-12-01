# METADATA
# scope: package
# title: No Authoring Scripts Into /tmp
# description: Author scripts/source in the repo (scripts/, scripts/ghidra/), not /tmp; /tmp is for artifacts only.
# custom:
#   severity: MEDIUM
#   id: ER-EFFECTS-NO-TMP-SCRIPTS-GUARD
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Write", "Edit", "MultiEdit", "NotebookEdit", "Bash", "write", "edit", "multiedit", "notebookedit", "bash"]
package cupcake.policies.claude.edit_no_tmp_scripts_guard

import rego.v1

import data.cupcake.system.commands

# Script extensions, which belong in the repo and are refused in /tmp whoever wrote the bytes.
# Data (.tsv, .log, .json, .bin, .txt, .csv ...) is fine in /tmp.
script_exts := {
	".py", ".sh", ".bash", ".rs", ".java", ".rego", ".js", ".ts", ".tsx", ".jsx",
	".go", ".rb", ".pl", ".lua", ".ps1",
}

# C and C++ are judged by who wrote the bytes, since Ghidra's decompiler writes C too and a dump
# is data. Refused in /tmp when the agent typed bytes that are not decompiler output: a Write or
# Edit, or a heredoc, `echo` or `printf` in Bash. A program's stdout, a download or a copy is not.
c_exts := {".c", ".cc", ".cpp", ".h", ".hpp"}

# Names nobody types by hand (`uVar1`, `local_28`, `param_1`, `FUN_1406832a0`, `undefined4`) and
# Ghidra's `/* WARNING: ... */`; it never writes a preprocessor directive. Substring tests, not a
# regex: cupcake 0.5.2's wasm regex cache corrupts once too many distinct regexes are in play.
decompiler_markers := {"/* WARNING: ", "Var1", "local_", "param_1", "FUN_", "DAT_", "LAB_", "undefined4", "undefined8"}

preprocessor_directives := {"#include", "#define", "#pragma", "#if"}

tool_input := object.get(input, "tool_input", {})
file_path := object.get(tool_input, "file_path", object.get(tool_input, "path", ""))
command := object.get(tool_input, "command", "")
lower_tool_name := commands.tool_name(input)
hook_cwd := object.get(input, "cwd", "")

# The text a Write, Edit, MultiEdit or NotebookEdit puts into the file.
authored_text := concat("\n", array.concat(
	[t |
		some key in ["content", "new_string", "new_source"]
		t := object.get(tool_input, key, "")
		is_string(t)
	],
	[t |
		some e in object.get(tool_input, "edits", [])
		is_object(e)
		t := object.get(e, "new_string", "")
		is_string(t)
	],
))

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	authoring_tool
	in_tmp(file_path)
	tool_authors_script

	decision := tmp_script_decision(file_path)
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	bash_tool
	not versioned_blob_extraction
	some path in tmp_written_script_paths

	decision := tmp_script_decision(path)
}

tmp_script_decision(path) := decision if {

	decision := {
		"rule_id": "ER-EFFECTS-NO-TMP-SCRIPTS-GUARD",
		"severity": "MEDIUM",
		"reason": concat("", [
			"🧁 Cupcake paused authoring a script into /tmp: ",
			path,
			"\n\nWhy this policy exists: /tmp is volatile (lost on reboot) and unversioned. Scripts authored there cannot be reviewed, reused across sessions, or shared with other agents. GhidraScripts repeatedly ended up stranded in /tmp/ghidra_scripts/.",
			"\n\nHappy path: author the script under the repo -- general helpers in `scripts/`, Ghidra postScripts in `scripts/ghidra/` -- and have IT write its data ARTIFACTS to /tmp or the session scratchpad if needed. (Data files like .tsv/.log/.json/.bin to /tmp are allowed, and so is C a decompiler wrote -- a program's output redirected into a .c file, or Ghidra's text with no `#include`; only source/scripts are blocked.)",
		]),
	}
}

tool_authors_script if is_script_path(file_path)

tool_authors_script if {
	is_c_path(file_path)
	not decompiler_output(authored_text)
}

authoring_tool if lower_tool_name == "write"

authoring_tool if lower_tool_name == "edit"

authoring_tool if lower_tool_name == "multiedit"

authoring_tool if lower_tool_name == "notebookedit"

authoring_tool if endswith(lower_tool_name, ".write")

authoring_tool if endswith(lower_tool_name, ".edit")

bash_tool if lower_tool_name == "bash"

bash_tool if lower_tool_name == "ctx_execute"

bash_tool if endswith(lower_tool_name, ".bash")

bash_tool if contains(lower_tool_name, "ctx_execute")

in_tmp(path) if {
	startswith(path, "/tmp/")
	not in_current_repo(path)
}

in_current_repo(path) if {
	hook_cwd != ""
	hook_cwd != "/"
	path == hook_cwd
}

in_current_repo(path) if {
	hook_cwd != ""
	hook_cwd != "/"
	startswith(path, concat("", [hook_cwd, "/"]))
}

is_script_path(path) if {
	some ext in script_exts
	endswith(path, ext)
}

is_c_path(path) if {
	some ext in c_exts
	endswith(path, ext)
}

decompiler_output(text) if {
	some marker in decompiler_markers
	contains(text, marker)
	not has_preprocessor_directive(text)
}

has_preprocessor_directive(text) if {
	some directive in preprocessor_directives
	contains(text, directive)
}

# Write indicators, each binding a real write operator to the path it writes (group 1). The edit
# tools always author the file they name; Bash may only read or copy out of /tmp, and an
# interpreter's name says nothing about direction. Command words are anchored both sides, so
# "bun" inside "planner-bundle" cannot arm the rule.
#
# Group 1 is any path. A relative one is resolved against the directory at that simple command
# (base_dir). It may not start with `=` (`x >= y.py`) or `-` (`wget -O -`), never holds a
# parenthesis (`(cd x && echo > a.py)`), and may open with a quote, which it leaves out. A
# `$NAME/` path is resolved by `resolve` below.
write_indicator_patterns := [
	# Shell redirection INTO the path: `> /tmp/x.py`, `>> /tmp/x.py`, `2>/tmp/x.py`, `&>/tmp/x.py`,
	# `>| /tmp/x.py`. This is also what covers a heredoc / `echo` / `printf` redirected into it.
	`>>?\|?\s*["']?([^\s"'\\;&|<>()=-][^\s"'\\;&|<>()]*)`,

	# `| tee /tmp/x.sh`, `tee -a /tmp/x.sh`.
	`(?:^|[\s;&|(])tee(?:\s+-{1,2}[^\s]+)*\s+["']?([^\s"'\\;&|<>()=-][^\s"'\\;&|<>()]*)`,

	# Download output flags of a curl or wget in the same simple command (`python3 -O x.py` runs a
	# script). Longest flag first, so `--output` does not stop short of `--output-document`.
	`(?:^|[\s(])(?:curl|wget)\s(?:[^|]*?\s)?(?:--output-document|--output|-o|-O)[=\s]*["']?([^\s"'\\;&|<>()=-][^\s"'\\;&|<>()]*)`,

	# Copy/move/install DESTINATION. The path must be the LAST argument of its command
	# segment, which is what separates `cp a /tmp/x.py` (writes into /tmp) from
	# `cp /tmp/x.py a` and `cp -f /tmp/planner/*.js target/` (both read OUT of /tmp).
	`(?m)(?:^|[\s;&|(])(?:cp|mv|install|rsync|scp|ln)\s+(?:[^\s;&|<>]+\s+)+?["']?([^\s"'\\;&|<>()=-][^\s"'\\;&|<>()]*)["']?\s*(?:$|[;&|)])`,

	# In-language writes inside a heredoc / -c snippet: `open('/tmp/x.py', 'w')`. The mode must be
	# the second positional argument and must contain w/a/x, so a READ -- `open('/tmp/a.js')`, or
	# `open('/tmp/a.js', encoding='utf-8')` -- does not match.
	`open\(\s*['"]([^'"]+)['"]\s*,\s*['"][^'"]*[wax][^'"]*['"]`,

	# `Path('/tmp/x.py').write_text(...)` / `.write_bytes(...)`.
	`['"]([^'"]+)['"]\s*\)\s*\.\s*write`,
]

# Simple commands: split at unquoted `;`, `&&`, `||` and newlines (a single `|` or `&` stays). An
# unpaired quote is ordinary, so a `don't` cannot hide text. Leading `(` and `{` are trimmed, so a
# subshell's `cd` is still a `cd`.
segment_pattern := `(?:'[^']*'|"(?:[^"\\]|\\.)*"|[^'";&|\n]|\|[^|]|&[^&]|['"])+`

segments := [s |
	some m in regex.find_all_string_submatch_n(segment_pattern, command, -1)
	s := trim_space(trim_left(m[0], " \t&|({"))
]

# What a simple command is, read from its start, in one anchored pattern per piece:
#   group 1, 2: `cd`/`pushd`/`popd` and the rest of its words;
#   group 3:    `echo`/`printf`, which write text the agent typed;
#   group 4:    a heredoc or here-string operator outside quotes, also text the agent typed.
head_pattern := `^(?:(cd|pushd|popd)(?:[ \t]+(.*))?$|(echo|printf)[ \t]|(?:[^'"<]|'[^']*'|"(?:[^"\\]|\\.)*"|<[^<])*(<<))`

heads := [regex.find_all_string_submatch_n(head_pattern, s, 1) | some s in segments]

is_cd(i) if {
	some m in heads[i]
	m[1] != ""
}

# The literal directory a `cd`/`pushd` names: one word, no option but `-L`/`-P`/`--`, nothing
# expanded. Anything else leaves the directory unknown, and a relative write there is not judged.
cd_path(i) := p if {
	some m in heads[i]
	m[1] in {"cd", "pushd"}
	words := [w | some w in split(trim_space(m[2]), " "); w != ""]
	not "-" in words
	targets := [w | some w in words; not startswith(w, "-")]
	count(targets) == 1
	p := trim(targets[0], `"'`)
	plain_path(p)
}

plain_path(p) if {
	p != ""
	not startswith(p, "~")
	not startswith(p, "-")
	not contains(p, "$")
	not contains(p, "`")
	not contains(p, "..")
	not contains(p, "://")
}

relative_cd(i) if {
	p := cd_path(i)
	not startswith(p, "/")
}

# A `cd` to an absolute or unknown directory replaces the shell's directory outright; a
# relative one moves within it.
resetting_cd(i) if {
	is_cd(i)
	not relative_cd(i)
}

resets_before(i) := {j | some j, _ in segments; j < i; resetting_cd(j)}

relative_steps(from, to) := [p |
	some j, _ in segments
	j > from
	j < to
	relative_cd(j)
	p := trim_right(trim_prefix(cd_path(j), "./"), "/")
	p != "."
]

# The directory the shell is in when simple command i runs: the hook's cwd, or the last
# absolute `cd` before it, followed by every relative `cd` after that.
base_dir(i) := concat("/", array.concat([trim_right(hook_cwd, "/")], relative_steps(-1, i))) if {
	count(resets_before(i)) == 0
	hook_cwd != ""
}

base_dir(i) := concat("/", array.concat([trim_right(cd_path(r), "/")], relative_steps(r, i))) if {
	resets := resets_before(i)
	count(resets) > 0
	r := max(resets)
	startswith(cd_path(r), "/")
}

resolve(_, token) := token if startswith(token, "/")

resolve(i, token) := concat("/", [base_dir(i), trim_prefix(token, "./")]) if {
	not startswith(token, "/")
	plain_path(token)
}

# A path through a variable the command binds to a literal (`S=/tmp/x; cat > $S/repro.sh`). One
# shape is resolved; any other stays unresolved and allowed:
#   * the path opens `$NAME/` or `${NAME}/` with no other `$`;
#   * the last earlier simple command binding NAME (a word NAME, `NAME=`, `NAME+=`, `NAME[`) is an
#     assignment statement, `export` or `readonly` allowed in front;
#   * the value is a literal, optionally in one pair of quotes.
# A relative value resolves from the write's directory. The last binding wins
# (`S=scripts; S=/tmp/w; > $S/x.py` is `/tmp/w/x.py`). Residue: `S=$(mktemp -d)` is not resolved.
resolve(i, token) := path if {
	reference := commands.variable_reference(token)
	not contains(reference[1], "$")
	value := bound_value(i, reference[0])
	joined := concat("/", [trim_right(value, "/"), reference[1]])
	path := resolved_value_path(i, joined)
}

# A variable naming the whole file (`F=/tmp/probe.sh && printf ... > $F`), under the same rules;
# the extension is judged on the bound value (tmp_written_script_paths).
resolve(i, token) := path if {
	name := whole_variable_name(token)
	value := bound_value(i, name)
	path := resolved_value_path(i, value)
}

# NAME for a token that is exactly `$NAME` or `${NAME}`, undefined otherwise. Token arithmetic,
# not a regex, for the WASM regex cache reason at decompiler_markers; the name test is the one
# commands.assignment_word applies to the NAME of `NAME=`.
whole_variable_name(token) := name if {
	startswith(token, "${")
	endswith(token, "}")
	name := substring(token, 2, count(token) - 3)
	commands.assignment_word(concat("", [name, "="]))
}

whole_variable_name(token) := name if {
	startswith(token, "$")
	not startswith(token, "${")
	name := substring(token, 1, -1)
	commands.assignment_word(concat("", [name, "="]))
}

resolved_value_path(_, joined) := joined if startswith(joined, "/")

resolved_value_path(i, joined) := concat("/", [base_dir(i), trim_prefix(joined, "./")]) if {
	not startswith(joined, "/")
	plain_path(joined)
}

# The literal NAME holds at simple command i: a directory for `$NAME/rest`, a whole path for
# `$NAME`.
bound_value(i, name) := value if {
	bindings := [j |
		some j in variable_bindings[name]
		j < i
	]
	count(bindings) > 0
	values := [v |
		some word in statement_assignments(segments[max(bindings)])
		startswith(word, concat("", [name, "="]))
		v := literal_or_quoted(substring(word, count(name) + 1, -1))
	]
	count(values) == 1
	value := values[0]
}

segment_words(segment) := [w |
	some w in split(replace(segment, "\t", " "), " ")
	w != ""
]

segment_binds(segment, name) if {
	# A substring test before the split, which every simple command before the write pays.
	contains(segment, name)
	some word in segment_words(segment)
	binds_name(word, name)
}

binds_name(word, name) if word == name

binds_name(word, name) if startswith(word, concat("", [name, "="]))

binds_name(word, name) if startswith(word, concat("", [name, "+="]))

binds_name(word, name) if startswith(word, concat("", [name, "["]))

# The words of an assignment statement after an `export` or `readonly`, or undefined when a
# word of it is not an assignment.
statement_assignments(segment) := assignments if {
	words := segment_words(segment)
	count(words) > 0
	assignments := array.slice(words, declaration_words(words[0]), count(words))
	count(assignments) > 0
	count([w |
		some w in assignments
		not commands.assignment_word(w)
	]) == 0
}

declaration_words(first) := 1 if first in {"export", "readonly"}

declaration_words(first) := 0 if not first in {"export", "readonly"}

literal_or_quoted(value) := value if commands.literal_shell_value(value)

literal_or_quoted(value) := inner if {
	count(value) > 2
	some q in {"\"", "'"}
	startswith(value, q)
	endswith(value, q)
	inner := substring(value, 1, count(value) - 2)
	commands.literal_shell_value(inner)
}

# A heredoc, `echo` or `printf` carries bytes the agent typed. They are still decompiler output
# when they read like it, the same test the Write branch applies to its content.
agent_typed_c(i) if {
	some m in heads[i]
	m[3] != ""
	not decompiler_output(command)
}

agent_typed_c(i) if {
	some m in heads[i]
	m[4] != ""
	not decompiler_output(command)
}

tmp_written_script_paths contains path if {
	some capture in captured_targets
	i := capture[0]
	path := resolve(i, capture[1])
	in_tmp(path)
	bash_authors_script(path, i)
}

# `[i, target]` for every write target of a source file in simple command i. A rule rather than
# a body of the one above, so it is computed once and `variable_bindings` can read it.
captured_targets contains [i, m[1]] if {
	# Not regex.find_n, which Cupcake's wasm runtime does not implement (undefined, so the branch
	# never fired); regex.find_all_string_submatch_n is compiled in. m[1] is the captured path.
	some i, segment in segments
	some pattern in write_indicator_patterns
	some m in regex.find_all_string_submatch_n(pattern, segment, -1)
	# The extension first: resolving a path never changes it, and a data file is not judged.
	# A whole-variable target has no extension until it is resolved, so it is kept here and its
	# bound value is judged in tmp_written_script_paths.
	judged_target(m[1])
}

judged_target(token) if source_extension(token)

judged_target(token) if whole_variable_name(token)

# The simple commands binding each variable a target opens with, read once per name, as one
# complete object: per target, or as a partial rule keyed by name, a 4.1 KB command aborted the
# 100MB wasm module (measured 2026-11-19 with `cupcake eval --wasm-max-memory 100MB`).
variable_bindings := {name: positions |
	some name in target_variable_names
	positions := [j |
		some j, segment in segments
		segment_binds(segment, name)
	]
}

target_variable_names := {name |
	some capture in captured_targets
	name := target_variable_name(capture[1])
}

# The two shapes are disjoint: variable_reference needs a `/` after the name, and a whole
# variable's name is identifier characters only.
target_variable_name(token) := commands.variable_reference(token)[0]

target_variable_name(token) := whole_variable_name(token)

source_extension(token) if is_script_path(token)

source_extension(token) if is_c_path(token)

bash_authors_script(path, _) if is_script_path(path)

bash_authors_script(path, i) if {
	is_c_path(path)
	agent_typed_c(i)
}

# Extracting a committed file is not authoring one: the bytes are versioned already. Only as the
# whole command: `git [-C <dir>] show <rev>:<path>` or `git [-C <dir>] cat-file -p <rev>:<path>`,
# stdout sent with one `>` to a path under /tmp, optionally after one `cd <dir> && ` (the target
# then relative to it). Tokens exclude whitespace, `;&|<>`, `$`, backticks, parentheses, quotes and
# backslashes, so nothing can be chained or appended. The rev must be non-empty (`:<path>` reads the
# index, which `git add` fills) and not start with `-` (an option such as `--output=`).
versioned_blob_extraction_pattern := `^(?:cd[ \t]+[^\s;&|<>$\x60()'"\\]+[ \t]*&&[ \t]*)?git(?:[ \t]+-C[ \t]+[^\s;&|<>$\x60()'"\\]+)?[ \t]+(?:show|cat-file[ \t]+-p)[ \t]+[^\s;&|<>$\x60()'"\\:\-][^\s;&|<>$\x60()'"\\:]*:[^\s;&|<>$\x60()'"\\]+[ \t]*>[ \t]*[^\s;&|<>$\x60()'"\\]+$`

versioned_blob_extraction if regex.match(versioned_blob_extraction_pattern, trim_space(command))
