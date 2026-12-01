# METADATA
# scope: package
# description: Helper functions for secure command analysis
package cupcake.system.commands

import rego.v1

# Prefer token operations to `regex.*` in rules that run per word: on 2026-09-14 a regex in a
# rule crashed the opa wasm runtime and silenced every policy at once, and `regex.replace` does
# not work there at all (`scripts/check-cupcake-wasm-builtins.py`).

# Harnesses disagree on the case of `tool_name` (Claude Code sends `Bash`, other callers `bash`),
# so a rule comparing the raw string guards one spelling: on 2026-09-14 `git push origin main` was
# denied under `Bash` and allowed under `bash`. Every policy asks tool identity through these, with
# `lower` and `==` only. Routing cannot live here: `required_tools` matches case-sensitively and an
# unrouted policy gets no signals, so every policy lists both spellings in its routing block.
tool_name(event) := lower(object.get(event, "tool_name", ""))

# True when the event's tool is `wanted`, whatever case either is written in.
is_tool(event, wanted) if {
	tool_name(event) == lower(wanted)
}

# The same test against a set or array of acceptable tool names.
is_any_tool(event, wanted) if {
	some candidate in wanted
	tool_name(event) == lower(candidate)
}

# The verb as a whole word anywhere in the command, so extra whitespace cannot hide it.
has_verb(command, verb) if {
	pattern := concat("", ["(^|\\s)", verb, "(\\s|$)"])
	regex.match(pattern, command)
}

# One combined regex.match rather than one per verb, which works around a wasm regex-cache
# defect measured 2026-09-16.
has_dangerous_verb(command, verb_set) if {
	pattern := concat("", ["(^|\\s)(", verb_alternation(verb_set), ")(\\s|$)"])
	regex.match(pattern, command)
}

has_any_command_verb(command, verb_set) if {
	pattern := concat("", [
		command_position_prefix_pattern, path_prefix_pattern,
		"(", verb_alternation(verb_set), ")",
		`([ \t\n;&|(){}]|$)`,
	])
	regex.match(pattern, command)
}

verb_alternation(verb_set) := concat("|", [v | some v in verb_set])

# ---------------------------------------------------------------------------
# Command position
#
# A program name only runs in command position: at the start of the text or after a
# separator, behind wrapper words and assignments. has_verb is for flags and operands.
# The engine's `whitespace_normalization` turns every newline into a space (measured
# 2026-08-31 with `cupcake eval --debug-files`), so a heredoc body arrives welded onto
# its reader, `cat > src/lib.rs <<'EOF' /// Install the detour ... EOF`, and the prose
# "Install" must not read as `install(1)`.
#
# Wrappers are followed: `sudo rm`, `env FOO=1 rm`, `xargs -0 rm`, `TMPDIR=/x rm`.
# A verb inside a quoted wrapper payload (`bash -c "rm -rf /"`) is not seen here; read
# commands.executed_texts for that.
#
# A separator, then assignments, option tokens and wrapper words. The second alternative
# lets a wrapper carry up to four tokens of its own (`sudo -u root rm`, `xargs -I{} rm`),
# since an option's argument has no shape.
command_position_prefix_pattern := `(^|[;&|(){}\n])[ \t]*(([A-Za-z_][A-Za-z0-9_]*=[^ \t]*|-{1,2}[A-Za-z0-9][^ \t]*|sudo|doas|env|command|nohup|time|exec|xargs|then|else|do)[ \t]+|(sudo|doas|env|command|nohup|time|exec|xargs)[ \t]+([^ \t;&|(){}]+[ \t]+){1,4})*`

# An optional path prefix before a program name (`/bin/`, `./`, `../scripts/`). It must
# end in `/`, so a word that merely ends in the verb (`confirm` for `rm`) cannot match.
# Shared with shell_name_pattern.
path_prefix_pattern := `([^ \t;&|()'"]*/)?`

# The word is the program a shell would run, bare or by path (`/bin/rm -rf x`). The path
# prefix still has to start at a real anchor, so a slash inside an operand cannot make a
# match (negative cases in commands_test.rego).
has_command_verb(command, verb) if {
	pattern := concat("", [command_position_prefix_pattern, path_prefix_pattern, verb, `([ \t\n;&|(){}]|$)`])
	regex.match(pattern, command)
}

# ---------------------------------------------------------------------------
# Shell segments
#
# A guard that tests a verb and an operand over the whole command asks whether both are
# present, not whether they are in the same command:
# `rm -rf <dir> && cp shim <hooks dir>/` is not a removal of a hook. These split it.
#
# Input contract: text from scan_text / executed_texts, never the raw command. The
# split is on separator characters, and those blank the ones inside quoted spans; a
# quoted `;` split here would separate a verb from its operand, which fails open.
#
# Two granularities, because a pipe shares a data stream: `echo <hook> | xargs rm -f`
# deletes the file across stages. A guard with a small, specific verb set reads
# shell_statements (pipelines whole) and over-denies a little; one with a broad
# predicate reads shell_segments and accepts the xargs gap.
#
# `$(...)` is not split on: joined to its host, `echo $(rm -rf <path>)` denies.

# `||` and `&&` are consumed whole first, so neither leaves a stray `|`.
shell_statements(cmd) := out if {
	no_or := replace(cmd, "||", "\n")
	no_and := replace(no_or, "&&", "\n")
	replaced := replace(replace(no_and, ";", "\n"), "&", "\n")
	out := {statement |
		some raw in split(replaced, "\n")
		statement := trim_space(raw)
		statement != ""
	}
}

# Statements further cut at each data pipe.
shell_segments(cmd) := out if {
	out := {segment |
		some statement in shell_statements(cmd)
		some raw in split(statement, "|")
		segment := trim_space(raw)
		segment != ""
	}
}

creates_symlink(command) if {
	has_verb(command, "ln")
	contains(command, "-s")
}

# Source or target (TOB-EQTY-LAB-CUPCAKE-4): `ln -s .cupcake foo` and `ln -s foo .cupcake`.
symlink_involves_path(command, protected_path) if {
	creates_symlink(command)
	contains(command, protected_path)
}

has_output_redirect(command) if {
	redirect_patterns := [
		`\s>\s`, # stdout redirect
		`\s>>\s`, # stdout append
		`\s\|\s`, # pipe
		`(^|\s)tee(\s|$)`, # tee command
	]
	some pattern in redirect_patterns
	regex.match(pattern, command)
}

# ---------------------------------------------------------------------------
# Executed-text decomposition
#
# Matching on position in the raw string is wrong both ways: in `bash -c 'git push
# origin main'` the verb follows a quote and is missed, and a memory body or commit
# message that quotes a command on its own line is denied though nothing runs.
#
#   executed_texts(command)
#       every shell text the command hands to a shell: the command with quoted operand
#       spans anchor-neutralised (contents kept, `\n ; & | ( )` blanked), plus each
#       shell-wrapper payload (`bash -c '<payload>'`) decomposed the same way.
#   executed_unquoted_texts(command)
#       the same with quoted spans deleted, for substring tests such as `--flag`.
#   unparsed_shell_payload(command)
#       a wrapper whose payload could not be decomposed; callers fail closed.
#
# The live engine turns unquoted newlines into spaces (measured 2026-08-26); quoted ones
# survive. Nothing here depends on an unquoted newline.
#
# Limits, all fail-closed (the raw text is kept): a substitution outside single quotes,
# unbalanced quotes, a heredoc past the fourth or one with no terminator (heredoc_resolved
# keeps it as typed), and wrapper nesting past three levels.
# ---------------------------------------------------------------------------

# Escaped quotes are removed first so they cannot desynchronise quote-index parity.
escaped_quotes_stripped(text) := replace(replace(text, `\"`, ""), `\'`, "")

quote_parity_ok(text) if {
	count(split(text, `"`)) % 2 == 1
	count(split(text, "'")) % 2 == 1
}

# The characters that mark a command position, blanked inside a quoted operand. Quotes
# inside the span are blanked too: an apostrophe in `"it's ..."` would otherwise break
# the next phase's single-quote parity.
blanked_anchors(text) := out if {
	no_newline := replace(replace(text, "\n", " "), "\r", " ")
	no_sep := replace(replace(replace(no_newline, ";", " "), "&", " "), "|", " ")
	no_paren := replace(replace(no_sep, "(", " "), ")", " ")
	out := replace(replace(no_paren, "'", " "), `"`, " ")
}

odd_span_blanked(index, text) := text if {
	index % 2 == 0
}

# A backtick in a quoted span is blanked here and not in blanked_anchors, which heredoc bodies
# share: a backtick in an unquoted heredoc body still runs, so it must stay visible to
# substitution_free. A quoted span only reaches this point once substitution_free has proved
# every backtick in the text sits inside single quotes.
odd_span_blanked(index, text) := replace(blanked_anchors(text), "`", " ") if {
	index % 2 == 1
}

# The shell names, one alternation shared by the four patterns below: sh, bash, zsh, ksh,
# dash, ash, fish, csh, tcsh. A shell missing here is a bypass of every guard reading
# executed_texts. The path prefix admits `/bin/bash` but not `mycsh`.
shell_name_pattern := concat("", [path_prefix_pattern, `(ba|z|k|da|a|fi|c|tc)?sh`])

# A shell wrapper whose program is the next argument: `bash -c`, `bash -lc`,
# `/bin/bash --norc -c`, `eval`, also behind `command`, `env VAR=x` or `xargs -I{}`.
# Matches the text before a quote, so it is anchored at its end. Absent on purpose:
# `python3 -c` (Python, not shell) and `ssh host '...'` (runs on another machine).
shell_payload_prefix_pattern := concat("", [`(?i)(^|[ \t;&|(])(command[ \t]+)?(env([ \t]+[a-z_][a-z0-9_]*=[^ \t]*)+[ \t]+)?(`, shell_name_pattern, `([ \t]+-{1,2}[a-z][a-z0-9-]*)*[ \t]+-[a-z]*c[a-z]*|eval)[ \t]*$`])

# The same wrapper followed by a payload that is not quoted (`bash -c $CMD`).
shell_payload_unparsed_pattern := concat("", [`(?i)(^|[ \t;&|(])(command[ \t]+)?(env([ \t]+[a-z_][a-z0-9_]*=[^ \t]*)+[ \t]+)?(`, shell_name_pattern, `([ \t]+-{1,2}[a-z][a-z0-9-]*)*[ \t]+-[a-z]*c[a-z]*|eval)[ \t]*[^ \t'"]`])

# A wrapper token anywhere, used only to decide whether unbalanced quotes are
# worth failing closed over.
shell_wrapper_anywhere_pattern := concat("", [`(?i)(^|[ \t;&|(])(`, shell_name_pattern, `([ \t]+-{1,2}[a-z][a-z0-9-]*)*[ \t]+-[a-z]*c[a-z]*|eval)([ \t]|$)`])

# Quoted payloads of a shell wrapper, one nesting level. A quoted span (odd split index)
# is a payload when the text before it ends in a wrapper and its opening quote is not
# inside a span of the other style, so `git commit -m "... bash -c 'git push'"` is a
# message, not a payload. Counting the other style rather than scrubbing it keeps
# `bash -c 'git push origin "main"'` whole.
shell_payloads(text) := payloads if {
	stripped := escaped_quotes_stripped(text)
	single := split(stripped, "'")
	double := split(stripped, `"`)
	payloads := {p |
		some i
		single[i]
		i % 2 == 1
		regex.match(shell_payload_prefix_pattern, single[i - 1])
		outside_other_quote_style(array.slice(single, 0, i), "'", `"`)
		p := single[i]
	} | {p |
		some j
		double[j]
		j % 2 == 1
		regex.match(shell_payload_prefix_pattern, double[j - 1])
		outside_other_quote_style(array.slice(double, 0, j), `"`, "'")
		p := double[j]
	}
}

# An even number of the other quote before the opening one makes it a real shell quote.
outside_other_quote_style(prefix_parts, own_quote, other_quote) if {
	prefix := concat(own_quote, prefix_parts)
	count(split(prefix, other_quote)) % 2 == 1
}

# Three levels. Literal quoting reaches two without escapes (`bash -c 'bash -c "..."'`);
# a fourth would need escaped quotes, which are stripped before the split.
shell_payloads_deep(text) := deep if {
	level1 := shell_payloads(text)
	level2 := {p |
		some q in level1
		some p in shell_payloads(q)
	}
	level3 := {p |
		some q in level2
		some p in shell_payloads(q)
	}
	deep := (level1 | level2) | level3
}

# ---------------------------------------------------------------------------
# A heredoc body is data for the command that reads it
#
# The body of a heredoc a non-shell command reads (`git commit -F - <<'EOF'`,
# `cat > doc.md <<'EOF'`, `python3 - <<'PY'`) is treated like a quoted operand: its words
# stay and the characters that make a command position are blanked.
#
# Two shapes arrive. Typed: the newline ending the opener's line is still there (opa tests,
# text the engine reads as quoted); the body is the lines after it, up to the first line
# whose first word is the tag. Delivered: the engine has turned that newline into a space
# (scripts/test-cupcake-delivered-shape.py); the body starts at the first word after the
# operator and its redirections, and ends at the first standalone tag. An early terminator
# is the safe mistake. A separator is written after the terminator so the next line keeps
# its command position, unless a `(`, `{` or backtick was opened before the operator
# (`rm -rf $(cat <<'EOF' ... EOF<newline>) <path>`), where it would cut a verb from its
# operand.
#
# Kept as typed, since reading it as data could hide something that runs: a heredoc a
# program reads (a shell, `eval`, `source`, `.` or `xargs` in the opening command, the close
# of a compound command, or a pipe, parenthesis, backtick or reader word on the rest of the
# opener's line); an unquoted tag whose body holds `$(` or a backtick; a heredoc with no
# terminator; an operator inside a quoted string; and, in the delivered shape, a first word
# that could still be the opener's line, or a terminator behind the `;` scripts/cupcake-hook.sh
# leaves on an opener line holding more than redirections.
#
# Residue, pinned in commands_test.rego: in the delivered shape the rest of the opener's
# line and the body's first line are one run of words, so where the hook shim could not
# rewrite the command, `cat <<'EOF' notes && <command>` reads that command as body.
#
# No regex here, and the body is copied a fixed handful of times, never per step, line or
# caller: running the wasm module out of memory silences every guard at once (see the
# input_* rules at the end of this file).

# Up to four heredocs, in order. A heredoc that cannot be read stops the reading, and the
# text from its operator on stays as typed.
heredoc_resolved(text) := concat("", [done[0], done[1]]) if {
	done := heredoc_step(heredoc_step(heredoc_step(heredoc_step(["", text, false, ""]))))
}

# `[read, unread, finished, shell]`: the text already resolved, the text still to read,
# whether reading has stopped, and the shell text read so far without the bodies.
heredoc_step(state) := state if {
	state[2]
} else := [concat("", [state[0], step[0]]), step[1], false, concat("", [state[3], step[2]])] if {
	step := heredoc_first(state[3], state[1])
} else := [state[0], state[1], true, state[3]]

# `[read, unread, shell]` for the first operator in `text`. A here-string (`<<<`) has no
# body: step past it.
heredoc_first(_, text) := [prefix, substring(text, i + 3, -1), prefix] if {
	i := indexof(text, "<<")
	i >= 0
	substring(text, i + 2, 1) == "<"
	prefix := substring(text, 0, i + 3)
}

heredoc_first(shell_so_far, text) := [read, after[1], shell] if {
	i := indexof(text, "<<")
	i >= 0
	substring(text, i + 2, 1) != "<"
	before := substring(text, 0, i)
	heredoc_operator_outside_quotes(escaped_quotes_stripped(before))
	not heredoc_opener_reads_program(before)
	op := heredoc_operator(substring(text, i + 2, 128))
	opener_end := (i + 2) + op.length
	layout := heredoc_layout(substring(text, opener_end, -1), op)
	heredoc_body_inert(layout.body, op)
	opener := substring(text, 0, opener_end)
	shell := concat("", [opener, layout.visible, " ", op.tag])
	after := heredoc_after_terminator(concat("", [shell_so_far, shell]), layout.rest)
	read := concat("", [
		opener,
		layout.visible,
		" ",
		strings.replace_n(heredoc_body_anchors, layout.body),
		" ",
		op.tag,
		after[0],
	])
}

# Everything that can make a command position, plus the redirect characters, because in a
# body none of them is shell.
heredoc_body_anchors := {
	";": " ", "&": " ", "|": " ", "(": " ", ")": " ", "{": " ", "}": " ", "<": " ",
	">": " ", "'": " ", `"`: " ", "`": " ", "\n": " ", "\r": " ",
}

# `[separator, rest]`. The separator replaces the line break after the terminator, blanks and
# newline included, so `command_slot_words` does not weld the next word onto it. None is
# written when the shell before the operator leaves a `(`, `{` or backtick open, or when the
# terminator already has a separator of its own (`EOF; next`, `EOF)`). `opened` holds no body.
heredoc_after_terminator(opened, rest) := ["", rest] if {
	some c in {";", "&", "|", ")"}
	startswith(trim_left(rest, " \t"), c)
} else := [" ; ", trimmed] if {
	count(split(opened, "(")) <= count(split(opened, ")"))
	count(split(opened, "{")) <= count(split(opened, "}"))
	count(split(opened, "`")) % 2 == 1
	trimmed := trim_left(rest, " \t\r\n")
	trimmed != ""
} else := ["", rest]

# The operator is shell, not text inside a quoted string: the quotes before it balance, or
# the last double quote before it opened a span with a `$(` still open
# (`git commit -m "$(cat <<'EOF' ... EOF<newline>)"`). `"x $(date) <<'EOF' ..."` is refused.
heredoc_operator_outside_quotes(before) if quote_parity_ok(before)

heredoc_operator_outside_quotes(before) if {
	count(split(before, "'")) % 2 == 1
	doubles := split(before, `"`)
	count(doubles) % 2 == 0
	inside := doubles[count(doubles) - 1]
	contains(inside, "$(")
	count(split(inside, "(")) > count(split(inside, ")"))
}

heredoc_body_inert(_, op) if op.quoted

heredoc_body_inert(body, op) if {
	not op.quoted
	not contains(body, "$(")
	not contains(body, "`")
}

# The command the operator belongs to: the text after the last separator before it. A
# shell or `xargs` among its words reads the body as a program, wherever it stands --
# `bash -s x <<EOF`, `sudo sh <<EOF`, `xargs -I{} sh -c '{}' <<EOF`, `(bash) <<EOF`.
heredoc_opener_reads_program(before) if {
	some word in heredoc_opener_words(before)
	heredoc_reader_word(word)
}

# A heredoc on the close of a compound command feeds the whole compound: `done <<EOF`,
# `} <<EOF`, `fi <<EOF`. What the loop or group does with each line is shell this does not
# follow, so the body stays as typed.
heredoc_opener_reads_program(before) if {
	words := [word | some word in heredoc_opener_words(before); word != ""]
	words[0] in {"done", "fi", "esac"}
}

heredoc_opener_reads_program(before) if {
	opener := heredoc_opener_text(before)
	some close in {")", "}"}
	startswith(trim_left(opener, " \t"), close)
}

heredoc_opener_text(before) := opener if {
	unredirected := replace(replace(replace(before, ">&", "> "), "<&", "< "), "&>", " >")
	commands_before := split(strings.replace_n(heredoc_command_breaks, unredirected), "\n")
	opener := commands_before[count(commands_before) - 1]
}

# Quotes, parentheses and braces come off each word, so `"bash"` and `(bash)` are read as
# `bash` and `-I{}` as `-I`.
heredoc_opener_words(before) := [strings.replace_n(heredoc_word_wrapping, word) |
	some word in split(replace(heredoc_opener_text(before), "\t", " "), " ")
]

heredoc_word_wrapping := {"'": "", `"`: "", "(": "", ")": "", "{": "", "}": ""}

# `(` and a backtick open a command; `)`, `{` and `}` do not end one here, so `-I{}` stays a
# word and a `)` or `}` that closes a group is still seen before the operator.
heredoc_command_breaks := {";": "\n", "&": "\n", "|": "\n", "(": "\n", "`": "\n", "\r": "\n"}

heredoc_reader_word(word) if heredoc_shell_name(word)

heredoc_reader_word(word) if word in {"xargs", "parallel"}

heredoc_reader_word(word) if endswith(word, "/xargs")

# The operator after `<<`: an optional `-`, blanks, then the tag, quoted (`'EOF'`, `"EOF"`,
# `\EOF`) or bare. A quoted tag makes the body literal. `length` is how many characters
# after `<<` the operator takes. `after` is a bounded head of the text, never all of it.
heredoc_operator(after) := {"tag": tag, "quoted": true, "length": lead + count(tag) + 2} if {
	lead := heredoc_operator_lead(after)
	head := substring(after, lead, 64)
	some quote in {"'", `"`}
	startswith(head, quote)
	close := indexof(substring(head, 1, -1), quote)
	close > 0
	tag := substring(head, 1, close)
	count([c |
		some c in split(tag, "")
		not contains(heredoc_quoted_tag_chars, c)
	]) == 0
}

heredoc_operator(after) := {"tag": tag, "quoted": true, "length": lead + count(tag) + 1} if {
	lead := heredoc_operator_lead(after)
	startswith(substring(after, lead, 1), `\`)
	tag := heredoc_leading_word(substring(after, lead + 1, 64))
	heredoc_tag_ends(substring(after, (lead + 1) + count(tag), 1))
}

heredoc_operator(after) := {"tag": tag, "quoted": false, "length": lead + count(tag)} if {
	lead := heredoc_operator_lead(after)
	first := substring(after, lead, 1)
	first != ""
	contains(heredoc_tag_start_chars, first)
	tag := heredoc_leading_word(substring(after, lead, 64))
	heredoc_tag_ends(substring(after, lead + count(tag), 1))
}

heredoc_operator_lead(after) := count(after) - count(trim_left(trim_prefix(after, "-"), " \t"))

heredoc_tag_start_chars := "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_"

heredoc_tag_chars := concat("", [heredoc_tag_start_chars, "0123456789"])

heredoc_quoted_tag_chars := concat("", [heredoc_tag_chars, "-."])

# The run of tag characters a bounded head starts with. A tag cut by the bound is followed
# by another tag character, so `heredoc_tag_ends` refuses it rather than read half a tag.
heredoc_leading_word(head) := substring(head, 0, end) if {
	chars := split(head, "")
	end := min(array.concat(
		[k |
			some k, c in chars
			not contains(heredoc_tag_chars, c)
		],
		[count(chars)],
	))
	end > 0
}

# A bare tag ends at a blank, a separator, a redirect or the end of the text. A quote, `$`
# or `\` straight after it (`<<E"OF"`, `<<$X`) is a spelling this does not read.
heredoc_tag_ends(next) if next == ""

heredoc_tag_ends(next) if {
	next != ""
	not contains(heredoc_tag_chars, next)
	not next in {"'", `"`, "$", `\`}
}

# The typed shape: the opener's line ends at a newline, and nothing on it is quoted, so the
# engine cannot have kept that newline while collapsing the ones before it.
heredoc_typed_shape(after_tag) if {
	newline := indexof(after_tag, "\n")
	newline >= 0
	line := substring(after_tag, 0, newline)
	not contains(line, "'")
	not contains(line, `"`)
}

heredoc_layout(after_tag, op) := {"visible": line, "body": body, "rest": rest} if {
	heredoc_typed_shape(after_tag)
	newline := indexof(after_tag, "\n")
	line := substring(after_tag, 0, newline)
	not heredoc_line_feeds_program(line)
	lines := split(substring(after_tag, newline + 1, -1), "\n")
	closes := [k |
		some k, candidate in lines
		heredoc_terminator_line(candidate, op.tag)
	]
	count(closes) > 0
	close := min(closes)
	body := concat("\n", array.slice(lines, 0, close))
	rest := concat("\n", array.concat(
		[trim_prefix(trim_left(lines[close], " \t"), op.tag)],
		array.slice(lines, close + 1, count(lines)),
	))
}

# The opener's redirections are read from a bounded head of the text, and the body is cut
# from the full text once, at the length they took.
heredoc_layout(after_tag, op) := {"visible": visible, "body": body, "rest": rest} if {
	not heredoc_typed_shape(after_tag)
	head := substring(after_tag, 0, 512)
	start_head := heredoc_skip_redirect(heredoc_skip_redirect(head))
	consumed := count(head) - count(start_head)
	visible := substring(head, 0, consumed)
	quote_parity_ok(escaped_quotes_stripped(visible))
	first := heredoc_first_token(trim_left(start_head, " \t\r\n"))
	first != ""
	not heredoc_continues_opener(first)
	parts := split(substring(after_tag, consumed, -1), op.tag)
	closes := [k |
		some k, part in parts
		k < count(parts) - 1
		heredoc_word_ends_before(part)
		heredoc_word_follows(parts, k + 1)
	]
	count(closes) > 0
	close := min(closes)
	not heredoc_behind_a_separator(parts[close])
	body := concat(op.tag, array.slice(parts, 0, close + 1))
	rest := concat(op.tag, array.slice(parts, close + 1, count(parts)))
}

# The text before a terminator ends in `;` and blanks: the hook shim's mark of a body it
# turned into separate commands.
heredoc_behind_a_separator(part) if {
	length := count(part)
	tail := substring(part, max([0, length - 16]), -1)
	endswith(trim_right(tail, " \t\r\n"), ";")
}

# The rest of a typed opener line hands the body to a program: a pipe, a substitution or
# process substitution, or a shell word (`<<'EOF' bash`, where the redirect comes first).
heredoc_line_feeds_program(line) if {
	some c in {"|", "(", ")", "`"}
	contains(line, c)
}

heredoc_line_feeds_program(line) if {
	some word in split(strings.replace_n({";": " ", "&": " ", "\t": " "}, line), " ")
	heredoc_reader_word(word)
}

# A line whose first word is the tag. Looser than bash, which wants the tag alone on its
# line, and looser is the safe side: it can only end the body sooner.
heredoc_terminator_line(line, tag) if {
	trimmed := trim_left(line, " \t")
	startswith(trimmed, tag)
	after := trim_prefix(trimmed, tag)
	heredoc_tag_boundary(after)
}

heredoc_tag_boundary(after) if after == ""

heredoc_tag_boundary(after) if {
	some c in {" ", "\t", "\r", "\n", ";", ")", "&", "|"}
	startswith(after, c)
}

heredoc_word_ends_before(part) if {
	some c in {" ", "\t", "\r", "\n"}
	endswith(part, c)
}

heredoc_word_follows(parts, next) if {
	next == count(parts) - 1
	parts[next] == ""
}

heredoc_word_follows(parts, next) if {
	parts[next] != ""
	heredoc_tag_boundary(parts[next])
}

# One redirection on the opener's line, with its target when it is a separate word: `>
# out.md`, `2>&1`, `>>log`. Anything else leaves the text as it was.
heredoc_skip_redirect(text) := substring(trimmed, count(token), -1) if {
	trimmed := trim_left(text, " \t\r\n")
	token := heredoc_first_token(trimmed)
	heredoc_redirect_token(token)
	not heredoc_redirect_wants_target(token)
} else := substring(target_text, count(target), -1) if {
	trimmed := trim_left(text, " \t\r\n")
	token := heredoc_first_token(trimmed)
	heredoc_redirect_token(token)
	heredoc_redirect_wants_target(token)
	target_text := trim_left(substring(trimmed, count(token), -1), " \t")
	target := heredoc_first_token(target_text)
	target != ""
	not heredoc_target_runs_something(target)
} else := text

# A quoted target (`> "$out"`) is a target; one opening with a separator or a substitution
# is not, and stops the reading. A quoted substitution stays in the visible text, where
# the `$(` it carries keeps the whole text from being read as quoted spans.
heredoc_target_runs_something(word) if {
	some c in {";", "&", "|", "(", ")", "`", "<", ">"}
	startswith(word, c)
}

heredoc_target_runs_something(word) if startswith(word, "$(")

heredoc_first_token(text) := split(split(split(split(substring(text, 0, 256), " ")[0], "\t")[0], "\n")[0], "\r")[0]

heredoc_redirect_token(token) if {
	some prefix in {">", "<", "&>"}
	startswith(token, prefix)
	not startswith(token, "<<")
}

heredoc_redirect_token(token) if {
	first := substring(token, 0, 1)
	first != ""
	contains("0123456789", first)
	some prefix in {">", "<"}
	startswith(substring(token, 1, -1), prefix)
}

heredoc_redirect_wants_target(token) if {
	some c in {">", "<", "|", "&"}
	endswith(token, c)
}

# A first word after the operator that may still be the opener's line rather than the
# body. Only the delivered shape asks, because only there are the two one run of words.
heredoc_continues_opener(word) if {
	some c in {";", "&", "|", "(", ")", "`", "'", `"`, `\`, "<", ">"}
	startswith(word, c)
}

heredoc_continues_opener(word) if startswith(word, "$(")

heredoc_continues_opener(word) if heredoc_reader_word(word)

heredoc_continues_opener(word) if word in {"sudo", "doas", "env", "exec", "command", "nohup", "time", "timeout", "nice", "setsid", "stdbuf"}

# `-x` and `--name` are options; a lone `-` (a markdown bullet) and `---` (a rule) are not.
heredoc_continues_opener(word) if {
	startswith(word, "-")
	contains(heredoc_tag_chars, substring(word, 1, 1))
	substring(word, 1, 1) != ""
}

heredoc_continues_opener(word) if {
	startswith(word, "--")
	contains(heredoc_tag_chars, substring(word, 2, 1))
	substring(word, 2, 1) != ""
}

# Blank the outer style's spans, then the inner style's in what survives, checking parity
# per phase, so an apostrophe inside `"it's ..."` does not unbalance the second phase.
blank_spans(text, outer, inner) := out if {
	first := split(text, outer)
	count(first) % 2 == 1
	phase_one := concat(outer, [span |
		some i
		part := first[i]
		span := odd_span_blanked(i, part)
	])
	second := split(phase_one, inner)
	count(second) % 2 == 1
	out := concat(inner, [span |
		some j
		part := second[j]
		span := odd_span_blanked(j, part)
	])
}

# One shell text, its data heredoc bodies already resolved, with its quoted operand spans
# anchor-neutralised. On a substitution or unbalanced quotes the spans stay as typed, except
# single-quoted ones beside a substitution (substitution_single_quotes_blanked), and the
# resolved bodies are kept. Double-quoted-outer first, single-quoted-outer for
# `echo 'don"t' ; ...`.
scan_resolved(resolved) := out if {
	substitution_free(resolved)
	out := spans_blanked_either_order(escaped_quotes_stripped(resolved))
} else := out if {
	out := substitution_single_quotes_blanked(resolved)
} else := resolved

scan_text(text) := scan_resolved(heredoc_resolved(text))

spans_blanked_either_order(stripped) := out if {
	out := blank_spans(stripped, `"`, "'")
} else := out if {
	out := blank_spans(stripped, "'", `"`)
}

# No substitution the shell would run: no backtick or `$(` at all, or each one inside a
# single-quoted span (markdown backticks in quoted prose are common).
#
# One left-to-right tokenisation in a single regex, not a parity split, which an
# apostrophe inside double quotes fools. Tokens: an ordinary character, a backslash
# escape, a `$` not opening `(`, a single-quoted span, or a double-quoted span
# (optionally `$"..."`) with no backtick or `$(`. Anything else, `$'...'` included,
# keeps the raw text. A heredoc kept as typed is excluded: in an unquoted body a
# backtick runs.
substitution_free(text) if {
	not contains(text, "$(")
	not contains(text, "`")
}

substitution_free(text) if {
	not contains(text, "<<")
	regex.match(substitution_only_in_single_quotes_pattern, text)
}

substitution_only_in_single_quotes_pattern := concat("", [
	`^(`,
	"[^'\"\\\\`$]",
	`|\\(.|\n)`,
	"|\\$([^('\"\\\\`]|$)",
	`|'[^']*'`,
	"|\\$?\"([^\"\\\\`$]|\\\\(.|\\n)|\\$([^(\"\\\\`]|$))*\"",
	`)*$`,
])

# ---------------------------------------------------------------------------
# Single quotes beside a substitution
#
# A text `scan_resolved` cannot read as quoted spans still has single-quoted spans nothing can escape, so
# their anchors are blanked and the rest stays raw: in
# `F=$(git diff --name-only | grep -E '\.(go|rs)$')` the `(go` is not a subshell
# running the Go toolchain.
#
# Every `'` is a delimiter, accepted only when each stretch between single-quoted spans
# holds an even number of `"` (a linear check). Left raw: a heredoc; `\'` once `\\` is
# set aside (inside single quotes the backslash is literal); an unbalanced quote; and a
# comment opened outside single quotes, whose apostrophes are not quotes.
substitution_single_quotes_blanked(text) := out if {
	carries_substitution(text)
	not contains(text, "<<")
	parked := replace(text, `\\`, escaped_backslash_marker)
	not contains(parked, `\'`)
	parts := split(replace(parked, `\"`, ""), "'")
	count(parts) > 1
	count(parts) % 2 == 1
	every i, part in parts {
		single_quote_reading_holds(i, part)
	}
	blanked := concat("'", [span |
		some i, part in parts
		span := odd_span_blanked(i, part)
	])
	out := replace(blanked, escaped_backslash_marker, `\\`)
}

carries_substitution(text) if contains(text, "$(")

carries_substitution(text) if contains(text, "`")

single_quote_reading_holds(i, _) if i % 2 == 1

# Outside a span: every double quote closed, and no comment opened.
single_quote_reading_holds(i, part) if {
	i % 2 == 0
	count(split(part, `"`)) % 2 == 1
	not opens_comment(i, part)
}

opens_comment(0, part) if startswith(part, "#")

opens_comment(_, part) if {
	some lead in [" #", "\t#", "\n#", ";#", "&#", "|#", "(#"]
	contains(part, lead)
}

# Quoted spans DELETED rather than neutralised, for unanchored substring tests.
#
# Heredocs are not read here. The policies pass a statement or a segment of an
# executed text, whose data bodies are resolved already; reading such a piece again
# would cost a full copy of a long body per piece, and could read as data a heredoc
# the whole command kept as typed, because a piece no longer carries the context
# that refused it. Text that has not been through the decomposition is resolved by
# the caller (see executed_unquoted_texts).
quotes_removed(resolved) := out if {
	stripped := escaped_quotes_stripped(resolved)
	double := split(stripped, `"`)
	outside_double := concat(" ", [part |
		some i
		part := double[i]
		i % 2 == 0
	])
	single := split(outside_double, "'")
	out := concat(" ", [part |
		some j
		part := single[j]
		j % 2 == 0
	])
}

# Public. A backslash-newline continuation joined into one line, as the shell reads it
# and as `continues_line` in `scripts/cupcake-hook.sh` does, so a `-p` on the next line
# stays in its statement. Escaped backslash pairs are parked first, so at most one
# backslash remains before a newline; `replace` pairs left to right, as a shell does.
continuations_joined(text) := out if {
	parked := replace(text, `\\`, escaped_backslash_marker)
	joined := replace(replace(parked, "\\\r\n", " "), "\\\n", " ")
	out := replace(joined, escaped_backslash_marker, `\\`)
}

escaped_backslash_marker := "__cupcake_escaped_backslash__"

# PUBLIC. Every shell text this command executes, quoted operands neutralised.
#
# Wrapper payloads are looked for in the resolved text, so a `bash -c '...'` that a
# commit message merely quotes is not a payload: its quotes went with the rest of the
# body. A heredoc a shell reads is never resolved, so its payloads are still found.
executed_texts(raw) := executed_texts_resolved(command_resolved(raw))

executed_texts_resolved(resolved) := texts if {
	payloads := shell_payloads_deep(resolved)
	texts := {scan_resolved(resolved)} | {t |
		some p in payloads
		t := scan_text(p)
	}
}

# The command with its line continuations joined and its data heredoc bodies read.
command_resolved(raw) := heredoc_resolved(continuations_joined(raw))

# PUBLIC. The same set with quoted spans removed, for substring/flag tests.
executed_unquoted_texts(raw) := executed_unquoted_texts_resolved(command_resolved(raw))

executed_unquoted_texts_resolved(resolved) := texts if {
	payloads := shell_payloads_deep(resolved)
	texts := {quotes_removed(resolved)} | {t |
		some p in payloads
		t := quotes_removed(heredoc_resolved(p))
	}
}

# PUBLIC. A shell wrapper is present whose payload could not be decomposed.
# Callers must treat this as "I cannot see what runs", never as an allow.
#
# Read from the resolved text, so an apostrophe in a commit message body does not
# unbalance the quotes of the command that carries it.
unparsed_shell_payload(command) if unparsed_resolved_payload(command_resolved(command))

unparsed_resolved_payload(resolved) if {
	regex.match(shell_payload_unparsed_pattern, quotes_removed(resolved))
}

unparsed_resolved_payload(resolved) if {
	not quote_parity_ok(escaped_quotes_stripped(resolved))
	regex.match(shell_wrapper_anywhere_pattern, resolved)
}

# ---------------------------------------------------------------------------
# Command slot, as tokens
#
# has_command_verb as token arithmetic, for a program the caller recognises by path
# suffix (`scripts/er-teardown.py`, `./scripts/check.sh`, `/usr/bin/python3`), where a
# regex would have to carry the path shape too. Input contract: as for shell_segments.

# A separator kept as a word of its own, so command position survives the split.
command_slot_separator := "__cupcake_command_slot_sep__"

# Spaces either side, so `a;b` still splits into three words.
command_slot_marker := " __cupcake_command_slot_sep__ "

# PUBLIC. One executed text as words, with every command separator standing as a
# word of its own.
command_slot_words(text) := [word |
	marked := replace(
		replace(
			replace(replace(text, ";", command_slot_marker), "&", command_slot_marker),
			"|", command_slot_marker,
		),
		"(", command_slot_marker,
	)
	some word in split(marked, " ")
	word != ""
]

# Words that may stand before the program in a command slot: shells, exec wrappers,
# their flags and numeric arguments, and `VAR=value`. Closed on purpose: after any
# other word (`git`, `cat`, `bd`) the rest are operands, which is how a commit message
# naming a guarded script stays allowed.
command_slot_wrapper(word) if endswith(word, "bash")

command_slot_wrapper(word) if endswith(word, "sh")

command_slot_wrapper(word) if endswith(word, "zsh")

command_slot_wrapper(word) if endswith(word, "env")

command_slot_wrapper("command")

command_slot_wrapper("timeout")

command_slot_wrapper("nice")

command_slot_wrapper("nohup")

command_slot_wrapper("setsid")

command_slot_wrapper("stdbuf")

command_slot_wrapper("exec")

command_slot_wrapper("sudo")

command_slot_wrapper("uv")

# Shell keywords before a command: `for ...; do sed -i ...; done` has a statement whose
# first word is `do`, and the `sed` behind it is the program.
command_slot_wrapper(word) if word in {"do", "then", "else"}

# Conditions of `if`/`elif`/`while`/`until`, a brace group's `{`, and `!`: each of
# `if bash scripts/check.sh; then :; fi` and `! bash scripts/check.sh` runs the script.
command_slot_wrapper(word) if word in {"if", "elif", "while", "until", "{", "!"}

# Interpreters stand aside like shells: guards recognise the script, not `python3`.
# `startswith` covers `python3.12`, the `/` form `/usr/bin/python3`.
command_slot_wrapper(word) if startswith(word, "python")

command_slot_wrapper(word) if contains(word, "/python")

command_slot_wrapper(word) if word in {"perl", "ruby", "node", "uvx", "pwsh"}

command_slot_wrapper(word) if startswith(word, "-")

# `timeout 30`, `nice -n 5`. A digit test, not a regex, for the reason in the header.
command_slot_wrapper(word) if {
	word != ""
	count([c |
		some c in split(word, "")
		not digit_char(c)
	]) == 0
}

digit_char(c) if c in {"0", "1", "2", "3", "4", "5", "6", "7", "8", "9"}

# `VAR=value` before a command, with any value, a path included
# (`ME3_PROFILE=/tmp/x/p.me3 launch.sh`). `--out=/x` is not a name, and `dir/a=b` is
# still read as the program.
command_slot_wrapper(word) if assignment_word(word)

# PUBLIC. The same test under the name the frida-proof policy reads.
shell_assignment_word(word) if assignment_word(word)

# PUBLIC. The characters of a shell name, for policies that cut a name out of a longer word.
shell_name_chars := "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_"

# `source x` and `. x` run `x` in the current shell.
command_slot_wrapper(word) if word in {"source", "."}

# PUBLIC. `[NAME, rest]` for a path that opens with a variable and a slash: `$NAME/rest` or
# `${NAME}/rest`. Undefined for any other path. `bash_no_python_file_write` resolves a script
# path through it and `edit_no_tmp_scripts_guard` a write target, each against the one literal
# its command binds NAME to; the binding rules stay with each guard, because one reads words
# and the other reads simple commands.
variable_reference(path) := [name, rest] if {
	startswith(path, "${")
	close := indexof(path, "}/")
	close > 2
	name := substring(path, 2, close - 2)
	rest := substring(path, close + 2, (count(path) - close) - 2)
}

variable_reference(path) := [name, rest] if {
	startswith(path, "$")
	not startswith(path, "${")
	slash := indexof(path, "/")
	slash > 1
	name := substring(path, 1, slash - 1)
	rest := substring(path, slash + 1, (count(path) - slash) - 1)
}

# PUBLIC. A value the shell hands over as written: no expansion, quoting, glob or escape
# character in it.
literal_shell_value(value) if {
	value != ""
	count([c |
		some c in ["$", "`", "\\", "'", `"`, "~", "*", "?", "[", "(", ")", "<", ">", "\t", "\n", "\r"]
		contains(value, c)
	]) == 0
}

# PUBLIC. `NAME=value`: letters, digits and underscores, not starting with a digit.
assignment_word(word) if {
	contains(word, "=")
	name := split(word, "=")[0]
	name != ""
	count([c |
		some c in split(name, "")
		not identifier_char(c)
	]) == 0
	not digit_char(substring(name, 0, 1))
}

identifier_char(c) if digit_char(c)

identifier_char("_")

# A fixed letter set rather than a case comparison: `upper` has no probe in
# scripts/check-cupcake-wasm-builtins.py, and an unprobed builtin can return undefined
# under the engine's wasm runtime and silence the rule.
identifier_char(c) if contains("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ", c)

# The quote an assignment leaves open in its own word: `X="--a b"` splits on spaces into
# several words, and the value runs on until one ends with that quote.
open_assignment_quote(word) := q if {
	assignment_word(word)
	value := substring(word, indexof(word, "=") + 1, -1)
	some q in {"\"", "'"}
	startswith(value, q)
	count(split(value, q)) == 2
}

# PUBLIC. The word at `i` is part of the quoted value of an assignment earlier in the
# same command, so it is data, never a program.
assignment_value_word(words, i) if {
	start := command_slot_start(words, i)
	some j, opener in words
	j >= start
	j < i
	q := open_assignment_quote(opener)
	count([k |
		some k, w in words
		k > j
		k < i
		endswith(w, q)
	]) == 0
}

# PUBLIC. A word that cannot be the program of its command whatever stands before it:
# an option (`--exclude=scripts/check.sh`), an assignment (`X=scripts/check.sh`), or a
# word inside an assignment's quoted value.
operand_shaped(words, i) if startswith(trim_left(words[i], "\"'"), "-")

operand_shaped(words, i) if assignment_word(trim_left(words[i], "\"'"))

operand_shaped(words, i) if assignment_value_word(words, i)

# The index just past the nearest separator before `index`, or 0 when there is
# none: where the command containing `index` begins.
command_slot_start(words, index) := start if {
	befores := [position |
		some position, word in words
		position < index
		word == command_slot_separator
	]
	start := max(array.concat(befores, [-1])) + 1
}

# Wrappers decided by the word before: `uv run --with frida python3 x.py`. `run` alone is
# `cargo run`, and `frida` is a flag's value.
command_slot_wrapper_at(words, i) if {
	command_slot_wrapper(words[i])
}

# The rest of a quoted assignment value stands aside with the assignment it belongs to:
# `X="a b" bash scripts/check.sh` still runs the script.
command_slot_wrapper_at(words, i) if assignment_value_word(words, i)

command_slot_wrapper_at(words, i) if {
	words[i] == "run"
	words[i - 1] == "uv"
}

command_slot_wrapper_at(words, i) if {
	words[i - 1] == "--with"
}

# A shell's `+` options (`bash +x x`) and the values of its valued options
# (`bash -o pipefail x`, `-euo pipefail`, `-O extglob`, `--rcfile /dev/null`). Only behind
# a shell, so in `python3 -O x.py` the script is still what runs.
command_slot_wrapper_at(words, i) if {
	startswith(words[i], "+")
	shell_earlier_in_command(words, i)
}

command_slot_wrapper_at(words, i) if {
	i > 0
	shell_valued_option(words[i - 1])
	shell_earlier_in_command(words, i - 1)
}

# The value of a GNU `env` option that takes the next word (`env --help`: `-a`, `-C`,
# `-u`), as in `env -C scripts ./check.sh`. Only when `env` owns the option, so in
# `env git -C dir x` the `x` is git's operand. `-S` is left out: its value is a command line.
command_slot_wrapper_at(words, i) if {
	i > 1
	words[i - 1] in env_valued_options
	start := command_slot_start(words, i)
	some j, word in words
	j >= start
	j < i - 1
	env_program(word)
	count([k |
		some k, _ in words
		k > j
		k < i - 1
		not env_own_word(words, k)
	]) == 0
}

env_valued_options := {"-a", "--argv0", "-C", "--chdir", "-u", "--unset"}

env_program(word) if {
	parts := split(word, "/")
	parts[count(parts) - 1] == "env"
}

env_own_word(words, k) if startswith(words[k], "-")

env_own_word(words, k) if assignment_word(words[k])

env_own_word(words, k) if words[k - 1] in env_valued_options

# `-o name` and `-O name`, alone or ending a short cluster (`-euo name`), their `+` forms,
# and the two long options that name a file.
shell_valued_option(word) if {
	some prefix in {"-", "+"}
	startswith(word, prefix)
	not startswith(word, "--")
	some suffix in {"o", "O"}
	endswith(word, suffix)
}

shell_valued_option(word) if word in {"--rcfile", "--init-file"}

shell_earlier_in_command(words, i) if {
	start := command_slot_start(words, i)
	some j, word in words
	j >= start
	j < i
	shell_program(word)
}

# PUBLIC. A word naming a shell program, by itself or as a path: `bash`, `/usr/bin/bash`.
shell_program(word) if {
	parts := split(word, "/")
	parts[count(parts) - 1] in {"sh", "bash", "zsh", "ksh", "mksh", "dash", "ash", "fish", "csh", "tcsh"}
}

# PUBLIC. True when every word from the start of this command up to `index` is a
# wrapper, which is what makes the word at `index` the thing being run.
word_in_command_slot(words, index) if {
	start := command_slot_start(words, index)
	count([position |
		some position, _ in words
		position >= start
		position < index
		not command_slot_wrapper_at(words, position)
	]) == 0
}

# ---------------------------------------------------------------------------
# Exec launchers
#
# Programs that run the command after their own options: `chrt --idle 0 python3 x.py`,
# `ionice -c 3 x`, `taskset -c 0-3 x`, `timeout 30s x`, `systemd-run --user --scope x`.
# `launched_word_in_command_slot` is `word_in_command_slot` with these followed, and is
# what a guard asking "is this the program the statement runs" reads; the narrower
# predicate stays public for its tests.
#
# After a launcher word, these stand aside too:
#
#   * the value of one of its options that takes the next word (`ionice -c idle`,
#     `timeout -s KILL`), from each tool's `--help` on this machine (util-linux, GNU
#     coreutils, systemd-run, numactl, strace, sudo; xargs as `cap_parallel_fanout` lists);
#   * for timeout, chrt, taskset and flock, the one positional before the command
#     (`30s`, a priority, `0x3`, a lock file). chrt's priority is optional, so in
#     `chrt -i python3 x.py` `python3` is marked a wrapper, which changes nothing for it;
#   * for a launcher that passes on what follows `--` (a python script with
#     `argparse.REMAINDER`, `py-spy`, `perf`, `valgrind`, `ltrace`), every word up to the
#     first `--`.
#
# Residue: `py-spy record python3 x.py` without `--`, `flock l -c "..."`, and launchers
# not listed are read as the program.
# ---------------------------------------------------------------------------

exec_launcher_valued_options := {
	"env": {"-a", "--argv0", "-C", "--chdir", "-u", "--unset"},
	"timeout": {"-s", "--signal", "-k", "--kill-after"},
	"nice": {"-n", "--adjustment"},
	"stdbuf": {"-i", "-o", "-e", "--input", "--output", "--error"},
	"chrt": {"-T", "--sched-runtime", "-P", "--sched-period", "-D", "--sched-deadline"},
	"ionice": {"-c", "--class", "-n", "--classdata"},
	"taskset": set(),
	"flock": {"-w", "--timeout", "--wait", "-E", "--conflict-exit-code", "--start", "--length"},
	"systemd-run": {
		"-H", "--host", "-M", "--machine", "-C", "--capsule", "-u", "--unit", "-p",
		"--property", "--description", "--slice", "--expand-environment", "--service-type",
		"--uid", "--gid", "--nice", "--working-directory", "--root-directory", "-E", "--setenv",
		"--output", "--json", "--job-mode", "--background", "--path-property",
		"--socket-property", "--timer-property", "--on-active", "--on-boot", "--on-startup",
		"--on-unit-active", "--on-unit-inactive", "--on-calendar",
	},
	"time": {"-o", "--output", "-f", "--format"},
	"numactl": {
		"-i", "--interleave", "-w", "--weighted-interleave", "-p", "--preferred", "-P",
		"--preferred-many", "-C", "--physcpubind", "-N", "--cpunodebind", "-m", "--membind",
	},
	"prlimit": {"-o", "--output"},
	"strace": {
		"-e", "-E", "--env", "-u", "--user", "-I", "--interruptible", "-P", "--trace-path",
		"-a", "--columns", "-o", "--output", "-s", "--string-limit", "-X",
		"--const-print-style", "-O", "--summary-syscall-overhead", "-S", "--summary-sort-by",
		"-U", "--summary-columns", "-b",
	},
	"sudo": {
		"-u", "--user", "-g", "--group", "-C", "--close-from", "-D", "--chdir", "-h", "--host",
		"-p", "--prompt", "-R", "--chroot", "-T", "--command-timeout", "-U", "--other-user",
	},
	"doas": {"-u", "-C"},
	"setsid": set(),
	"nohup": set(),
	"xargs": {
		"-a", "-d", "-E", "-I", "-L", "-n", "-P", "-s", "--arg-file", "--delimiter",
		"--max-args", "--max-chars", "--max-procs", "--process-slot-var",
	},
}

exec_launchers_with_positional := {"timeout", "chrt", "taskset", "flock"}

dash_dash_launcher_names := {"py-spy", "perf", "valgrind", "ltrace"}

# The launcher a word names, by itself or as a path (`/usr/bin/time`). A word that opens
# or closes a quote without being wholly quoted (`"timeout` in `bash x.sh "timeout 3 ..."`)
# is part of an argument, not a launcher.
exec_launcher_name(word) := name if {
	parts := split(launcher_spelling(word), "/")
	name := parts[count(parts) - 1]
	_ := exec_launcher_valued_options[name]
}

dash_dash_launcher(word) if {
	parts := split(launcher_spelling(word), "/")
	parts[count(parts) - 1] in dash_dash_launcher_names
}

dash_dash_launcher(word) if endswith(launcher_spelling(word), ".py")

# A leading backslash skips an alias and runs the same program (`\time xargs -P 16 ...`).
launcher_spelling(word) := trim_left(word, "\\") if {
	not contains(word, "\"")
	not contains(word, "'")
}

launcher_spelling(word) := substring(word, 1, count(word) - 2) if {
	count(word) > 2
	some q in {"\"", "'"}
	startswith(word, q)
	endswith(word, q)
	not contains(substring(word, 1, count(word) - 2), q)
}

# Every word strictly between the launcher at `j` and `end` is the launcher's own: an option,
# an assignment (`env A=1`, `sudo A=1`), or the value of the option before it.
launcher_own_span(words, name, j, end) if {
	count([k |
		some k, word in words
		k > j
		k < end
		not launcher_own_word(words, name, k, word)
	]) == 0
}

launcher_own_word(_, _, _, word) if startswith(word, "-")

launcher_own_word(_, _, _, word) if assignment_word(word)

launcher_own_word(words, name, k, _) if words[k - 1] in exec_launcher_valued_options[name]

# Cost: a wasm evaluation that runs out of memory refuses the call with every guard
# silent, and asking every word about every launcher (cubic) aborted the hook at 100MB on
# a 1.3 KB command (measured 2026-11-19 with `cupcake eval --wasm-max-memory 100MB`). So:
#
#   * only the statement's words before the asked-about word are read (`prefix`);
#   * launcher, `--` and dash-dash-launcher positions are listed once and handed down,
#     and only words that are not wrappers already (`plain`) are asked;
#   * a word is owned only by the nearest launcher before it (one span check); and
#   * the statement's first plain word is asked first, the rest only when a launcher
#     owns it, so `bd remember "... python3 x.py"` stops at `bd`.
#
# `launchers` and `dd_starts` index `prefix`; `dashes` lists the positions of `--` in it.
launcher_prefix_word(prefix, _, _, _, i) if exec_launcher_name(prefix[i])

launcher_prefix_word(prefix, launchers, _, _, i) if {
	i > 1
	startswith(prefix[i - 1], "-")
	j := max([l |
		some l in launchers
		l < i - 1
	])
	name := exec_launcher_name(prefix[j])
	prefix[i - 1] in exec_launcher_valued_options[name]
	launcher_own_span(prefix, name, j, i - 1)
}

launcher_prefix_word(prefix, launchers, _, _, i) if {
	not startswith(prefix[i], "-")
	j := max([l |
		some l in launchers
		l < i
	])
	name := exec_launcher_name(prefix[j])
	name in exec_launchers_with_positional
	launcher_own_span(prefix, name, j, i)
}

# From the nearest dash-dash launcher at or before `i` to the first `--` after it.
launcher_prefix_word(_, _, dd_starts, dashes, i) if {
	j := max([s |
		some s in dd_starts
		s <= i
	])
	max(array.concat([d | some d in dashes; d < i], [-1])) < j
	max(dashes) >= i
}

launcher_or_dash_dash(word) if exec_launcher_name(word)

launcher_or_dash_dash(word) if dash_dash_launcher(word)

# PUBLIC. `word_in_command_slot`, with the exec launchers above followed as well.
launched_word_in_command_slot(words, index) if {
	start := command_slot_start(words, index)
	prefix := array.slice(words, start, index)
	# `command_slot_wrapper_at` looks back only within the statement, so `prefix` gives the
	# same answers more cheaply. The first few words are read first: when their first plain
	# word is not a launcher and follows none, the word at `index` is an operand and the rest
	# is never listed (40 quoted mentions in 1.5 KB aborted the 100MB module otherwise,
	# measured 2026-11-19).
	lead_plain := [p |
		some p, _ in array.slice(prefix, 0, launcher_lead_words)
		not command_slot_wrapper_at(prefix, p)
	]
	lead_may_launch(prefix, lead_plain)
	plain := [p |
		some p, _ in prefix
		not command_slot_wrapper_at(prefix, p)
	]
	plain_words_stand_aside(prefix, plain)
}

launcher_lead_words := 8

# Every one of the first words is a wrapper, so the first plain word is further on.
lead_may_launch(_, lead_plain) if count(lead_plain) == 0

lead_may_launch(prefix, lead_plain) if {
	count(lead_plain) > 0
	count([w |
		some w in array.slice(prefix, 0, min(lead_plain) + 1)
		launcher_or_dash_dash(w)
	]) > 0
}

plain_words_stand_aside(_, plain) if count(plain) == 0

plain_words_stand_aside(prefix, plain) if {
	count(plain) > 0
	# The statement's program is a launcher or follows one; checked before any list is
	# built, which aborted the wasm module on a 1.7 KB command otherwise (2026-11-19).
	count([w |
		some w in array.slice(prefix, 0, min(plain) + 1)
		launcher_or_dash_dash(w)
	]) > 0
	launchers := [j |
		some j, word in prefix
		exec_launcher_name(word)
	]
	dd_starts := [j |
		some j, word in prefix
		dash_dash_launcher(word)
	]
	dashes := [k |
		some k, word in prefix
		word == "--"
	]
	launcher_prefix_word(prefix, launchers, dd_starts, dashes, min(plain))
	count([p |
		some p in plain
		not launcher_prefix_word(prefix, launchers, dd_starts, dashes, p)
	]) == 0
}

# ---------------------------------------------------------------------------
# This event's decomposition, computed once
#
# Policies read these rules rather than calling executed_texts themselves: a rule is
# evaluated once per query and cached, and per-policy calls exhausted the wasm module's
# memory, which `opa_malloc` aborts as `{}` at exit 0 with every policy silent. Longest
# heredoc write before abort, measured 2026-09-22:
#
#   per-policy call, 10MB (the engine default)    10,355 bytes
#   read as a rule,  10MB                         15,931 bytes
#   per-policy call, 100MB (the engine ceiling)  118,705 bytes
#   read as a rule,  100MB                       180,095 bytes
#
# `scripts/cupcake-hook.sh` passes `--wasm-max-memory 100MB`. Undefined when the
# command key is absent. The heredoc reading the three share is a rule of its own, so a
# long body is copied once per event rather than once per rule.
input_command_resolved := command_resolved(input.tool_input.command)

input_executed_texts := executed_texts_resolved(input_command_resolved)

input_executed_unquoted_texts := executed_unquoted_texts_resolved(input_command_resolved)

input_unparsed_shell_payload if {
	unparsed_resolved_payload(input_command_resolved)
}

# ---------------------------------------------------------------------------
# A heredoc body no shell reads is prose
#
# For command-slot guards, the second line of defence for the bodies heredoc_resolved
# keeps as typed (more than four heredocs, an operator inside a quote, an opener line it
# will not guess at), whose `;`, `&`, `|` and `(` would each offer a command slot. Read per
# policy through `index_inside`, not in the shared decomposition, so the destructive and
# protected-path guards see what they did.
#
# The test is whether a shell is fed the body, not whether it is written to a file
# (`git commit -F - <<'EOF'` has no redirect):
#
#   * no word of the opening command is a shell (`bash <<'EOF'` stays a program);
#   * no shell is reachable across the rest of the opener's line, which can hold only
#     separators, redirects, descriptors and a continuation. That keeps
#     `cat <<'EOF' | bash`, `tee f <<'EOF' | bash` and `cat > f <<'EOF' ; bash x ; EOF`
#     denied, while a body opening with a markdown table stops the scan at its first word.
#
# Residue, pinned by tests, both denying: a body line repeating the tag ends the span
# early, and a body whose first line is `; bash <path>` reads as the opener's line.
#
# Computed once per text, before the caller's match iterates: a per-candidate span test
# on a 32 KB body naming the script 400 times took 17.7s and ran wasm out of memory.

# PUBLIC. `[open, close]` word-index pairs of every heredoc body no shell reads, over
# `command_slot_words` output.
data_heredoc_spans(words) := {[open, close] |
	some open, word in words
	tag := heredoc_open_tag(word)
	data_heredoc_opener(words, open)
	closes := [i |
		some i, w in words
		i > open
		tag in word_lines(w)
	]
	count(closes) > 0
	close := min(closes)
}

# PUBLIC. The word at `index` lies strictly inside one of `spans`.
index_inside(spans, index) if {
	some span in spans
	span[0] < index
	index < span[1]
}

# A newline that survived enrichment (when `scan_text` keeps the raw text) glues words,
# e.g. `call.\nEOF\ntimeout`; only the heredoc span reads a word as its lines.
word_lines(word) := split(replace(word, "\r", "\n"), "\n")

# The tag of a word that opens a heredoc: `<<EOF`, `<<-EOF`, `<<'EOF'`, `<<"EOF"`. A word
# this cannot read whole (`<<'EOF'$`, `x << 2`) yields a tag no terminator carries, so
# the deny stands.
heredoc_open_tag(word) := tag if {
	startswith(word, "<<")
	not startswith(word, "<<<")
	parts := split(word, "<<")
	count(parts) == 2
	unquoted := replace(replace(replace(word_lines(parts[1])[0], "'", ""), `"`, ""), `\`, "")
	tag := trim_prefix(unquoted, "-")
	tag != ""
}

# The words of the command that opens the heredoc, from its command slot to the opener.
heredoc_opener_command(words, open) := [w |
	some i, w in words
	i >= command_slot_start(words, open)
	i < open
]

data_heredoc_opener(words, open) if {
	count([w |
		some w in heredoc_opener_command(words, open)
		heredoc_shell_name(w)
	]) == 0
	not shell_on_the_opener_line(words, open)
}

# A shell reached from the opener across nothing but tokens a command line can still
# hold. The scan stops at the first word that is none of those, which in a data heredoc
# is the first word of the body.
shell_on_the_opener_line(words, open) if {
	some i, w in words
	i > open
	heredoc_shell_name(w)
	count([j |
		some j, x in words
		j > open
		j < i
		not opener_line_word(x)
	]) == 0
}

# `|`, `;`, `&` as the decomposition spells them; `>file`, `2>`, `<&-` and their kin;
# a file descriptor number; and the backslash that joins the opener's line to the next.
opener_line_word(word) if word == command_slot_separator

opener_line_word(word) if word == "\\"

opener_line_word(word) if contains(word, ">")

opener_line_word(word) if startswith(word, "<")

opener_line_word(word) if {
	word != ""
	count([c |
		some c in split(word, "")
		not digit_char(c)
	]) == 0
}

# The shells of `shell_name_pattern` as names, plus `eval`, `source` and `.`.
heredoc_shell_name(word) if word in {"sh", "bash", "zsh", "ksh", "dash", "ash", "fish", "csh", "tcsh", "eval", "source", "."}

heredoc_shell_name(word) if {
	some name in {"/sh", "/bash", "/zsh", "/ksh", "/dash", "/ash", "/fish", "/csh", "/tcsh"}
	endswith(word, name)
}
