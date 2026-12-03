# METADATA
# scope: package
# title: Refuse a pull request title CI will reject
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-PR-TITLE-CONVENTIONAL
#   description: >-
#     Refuse `gh pr create` / `gh pr edit` whose --title is not a Conventional
#     Commits subject. The `pr-title` job runs
#     scripts/conventional-commit-subject.py against the PR title and fails the
#     check suite; nothing local said so until the red X arrived.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
package cupcake.policies.claude.gh_pr_title_conventional

import rego.v1

import data.cupcake.system.commands

# The PR title as the `pr-title` CI job checks it (`scripts/conventional-commit-subject.py`, the
# authority; `scripts/hooks/commit-msg` checks commit subjects). A subset: the type list and the
# `<type>[(scope)][!]: <description>` shape; length, punctuation and mood stay with the checker.

command := object.get(input.tool_input, "command", "")

# A loose pre-filter so the tokenizer runs only on commands mentioning `gh pr create`/`edit`.
gh_pr_title_command if {
	regex.match(`(^|[[:space:];|&('"\x60/])gh[[:space:]]+pr[[:space:]]+(create|edit)([[:space:];|&)'"\x60]|$)`, command)
}

# The title must belong to the `gh pr create`/`edit` invocation itself: the words after
# `gh pr <verb>` to the end of that simple command, not another program's `--title`
# (`kitty-user-command.py --title ...`). Split into quote-aware shell words, each quoted word
# unquoted and split again, since `gh pr create` handed on as a quoted argument (`bash -c '...'`,
# the kitty helper's `-- '...'`) still runs. Three levels are read.

# One shell word (quoted, escaped and bare runs glued, as in `--title="a b"`) or one control
# operator. A backslash-newline is an escaped character, so a continuation is no separator.
token_pattern := `(?:"(?:[^"\\]|\\[\s\S])*"|'[^']*'|\\[\s\S]|[^\s;|&()<>"'\\\x60])+|&&|\|\||[;|&()\x60\n]`

# The pieces of one word, for unquoting it.
piece_pattern := `"(?:[^"\\]|\\[\s\S])*"|'[^']*'|\\[\s\S]|[^"'\\]+`

operator_tokens := {"&&", "||", ";", "|", "&", "(", ")", "`", "\n"}

# Not `regex.find_n`, which Cupcake's wasm runtime lacks (`scripts/check-cupcake-wasm-builtins.py`).
# No capture groups, so element 0 is the whole match.
tokens(text) := [m[0] | some m in regex.find_all_string_submatch_n(token_pattern, text, -1)]

# What the shell hands the program for this word.
word_value(word) := concat("", [piece_literal(m[0]) | some m in regex.find_all_string_submatch_n(piece_pattern, word, -1)])

piece_literal(p) := out if {
	startswith(p, `"`)
	out := double_quoted_literal(substring(p, 1, count(p) - 2))
} else := out if {
	startswith(p, "'")
	out := substring(p, 1, count(p) - 2)
} else := out if {
	startswith(p, `\`)
	out := substring(p, 1, -1)
} else := p

# Inside double quotes a backslash escapes only `"`, `\`, `$` and the backtick. Escaped
# backslash pairs are parked first so `\\"` is not read as an escaped quote. `regex.replace` is
# not used because the WASM runtime does not implement it.
double_quoted_literal(s) := out if {
	parked := replace(s, `\\`, backslash_marker)
	unescaped := replace(replace(replace(parked, `\"`, `"`), `\$`, "$"), "\\`", "`")
	out := replace(unescaped, backslash_marker, `\`)
}

backslash_marker := "__gh_pr_title_escaped_backslash__"

# Memory is the constraint: the wasm heap is bounded (10 MB default, 100 MB under
# `scripts/cupcake-hook.sh`) and an allocation that does not fit refuses the command. Each text is
# tokenized once, and a word unquoted only as a nesting candidate or a title value; `gh`, `pr`,
# `create` and `--title` are compared as typed.

# Token lists of quoted words that could hold a `gh pr` command, picked by substring first. An
# argument of `gh pr create`/`edit` itself (a `--body` quoting a command) is data.
nested_token_lists(lists) := {tokens(word_value(word)) |
	some toks in lists
	some k, word in toks
	nesting_candidate(word)
	not inside_gh_arguments(toks, k)
}

# The `[start, end)` index ranges of the arguments of every `gh pr create` / `gh pr edit` in
# `toks`: the words after `gh pr <verb>` up to the end of that simple command.
gh_segments(toks) := {[i + 3, segment_end(toks, i + 3)] |
	some i
	gh_word(toks[i])
	toks[i + 1] == "pr"
	toks[i + 2] in {"create", "edit"}
}

inside_gh_arguments(toks, k) if {
	some seg in gh_segments(toks)
	k >= seg[0]
	k < seg[1]
}

nesting_candidate(word) if {
	contains(word, "gh")
	contains(word, "pr")
	contains(word, "create")
	quoted_or_escaped(word)
}

nesting_candidate(word) if {
	contains(word, "gh")
	contains(word, "pr")
	contains(word, "edit")
	quoted_or_escaped(word)
}

quoted_or_escaped(word) if contains(word, `"`)

quoted_or_escaped(word) if contains(word, "'")

quoted_or_escaped(word) if contains(word, `\`)

# Heredoc bodies are cut out before tokenizing, or an apostrophe in a body (`didn't`) opens a
# quoted word that runs into the title. Cut: from a `<<WORD`/`<<'WORD'`/`<<"WORD"`/`<<-WORD`/
# `<< WORD` opener through the tag of the first line commands.heredoc_terminator_line takes for
# its terminator, the `<<` included; what follows the tag on that line is kept. That helper also
# takes `WORD;`, which is how the terminator arrives once scripts/cupcake-hook.sh has turned the
# newline after it into `; ` (2026-12-02: a body with `user's` in it was not cut, its apostrophe
# opened a quote that ran to the title's own, and the title was read as `feat`).
#
# The engine turns only the newlines it thinks unquoted into spaces (measured with `cupcake eval`):
#
#     cat > /tmp/x.md <<'EOF' ## Summary The shader didn't start off ...\nEOF\ncd ...
#
# so the command is split on spaces and each word read as its lines, as
# commands.data_heredoc_spans does; the terminator is found as a word or as a line inside one.
#
# Residue, judging more: an opener with no terminator removes nothing; a body a shell reads
# (`bash <<'EOF'`) is kept; `cat <<'EOF' | bash` is not recognised; a body line starting with the
# tag and a boundary (`EOF`, `EOF;`, `EOF)`) ends the body early; `<<<` is no opener. Three heredocs are cut. No new regex.
lines_of(word) := split(replace(word, "\r", "\n"), "\n")

# The tag a word opens a heredoc with, read from the text after its first `<<`. Empty when the
# tag is the next word (`<< 'EOF'`).
opener_tag_text(word) := tag_text(lines_of(substring(word, indexof(word, "<<") + 2, -1))[0]) if {
	contains(word, "<<")
	not contains(word, "<<<")
}

tag_text(s) := trim_prefix(trim_prefix(replace(replace(s, "'", ""), `"`, ""), "-"), `\`)

# `[open, tag word, tag]` for a word that opens a heredoc no shell reads.
heredoc_opener(words, o) := [o, o, tag] if {
	tag := opener_tag_text(words[o])
	tag != ""
	not shell_reads(words, o)
} else := [o, o + 1, tag] if {
	opener_tag_text(words[o]) == ""
	o + 1 < count(words)
	tag := tag_text(lines_of(words[o + 1])[0])
	tag != ""
	not shell_reads(words, o)
}

# A shell among the words of the simple command that opens the heredoc.
shell_reads(words, o) if {
	starts := [s | some i, w in words; i < o; separator_word(w); s := i + 1]
	start := max(array.concat(starts, [0]))
	some i, w in words
	i >= start
	i < o
	commands.heredoc_shell_name(w)
}

separator_word(w) if contains(w, ";")

separator_word(w) if contains(w, "&")

separator_word(w) if contains(w, "|")

separator_word(w) if contains(w, "(")

separator_word(w) if contains(w, "\n")

# Line `li` of word `c` comes after the tag word's own first line.
past_opener(c, _, e) if c > e

past_opener(c, li, e) if {
	c == e
	li > 0
}

heredoc_cut(text) := out if {
	contains(text, "<<")
	words := split(text, " ")
	openers := [o | some o, w in words; contains(w, "<<")]
	count(openers) > 0
	opener := heredoc_opener(words, min(openers))
	e := opener[1]
	tag := opener[2]
	closes := [c |
		some c, w in words
		c >= e
		some li, l in lines_of(w)
		past_opener(c, li, e)
		commands.heredoc_terminator_line(l, tag)
	]
	count(closes) > 0
	c := min(closes)
	close_lines := lines_of(words[c])
	li := min([i | some i, l in close_lines; past_opener(c, i, e); commands.heredoc_terminator_line(l, tag)])
	head := array.concat(array.slice(words, 0, e), [lines_of(words[e])[0]])
	after_tag := array.concat(
		[trim_prefix(trim_left(close_lines[li], " \t"), tag)],
		array.slice(close_lines, li + 1, count(close_lines)),
	)
	out := concat("", [
		replace(concat(" ", head), "<<", " "),
		"\n",
		concat("\n", after_tag),
		" ",
		concat(" ", array.slice(words, c + 1, count(words))),
	])
}

heredoc_cut_or_same(text) := out if {
	out := heredoc_cut(text)
} else := text

unheredoc_command := heredoc_cut_or_same(heredoc_cut_or_same(heredoc_cut_or_same(command)))

token_lists0 := {tokens(unheredoc_command)}

token_lists1 := nested_token_lists(token_lists0)

token_lists2 := nested_token_lists(token_lists1)

token_lists3 := nested_token_lists(token_lists2)

token_lists := ((token_lists0 | token_lists1) | token_lists2) | token_lists3

gh_word(w) if w == "gh"

gh_word(w) if endswith(w, "/gh")

# Index just past the last word of the simple command that starts at `start`.
segment_end(toks, start) := min({k | some k; toks[k]; k >= start; toks[k] in operator_tokens} | {count(toks)})

# The title a word at `j` sets, if it is a title flag with its value inside the segment.
title_at(toks, j, end) := word_value(toks[j + 1]) if {
	toks[j] in {"--title", "-t"}
	j + 1 < end
}

title_at(toks, j, _) := substring(word_value(toks[j]), 8, -1) if startswith(toks[j], "--title=")

title_at(toks, j, _) := substring(word_value(toks[j]), 3, -1) if startswith(toks[j], "-t=")

title_flag(w) if w in {"--title", "-t"}

title_flag(w) if startswith(w, "--title=")

title_flag(w) if startswith(w, "-t=")

# One title per `gh pr create` / `gh pr edit` invocation: the last title flag in it, which is
# the one gh keeps when the flag is repeated.
titles contains title if {
	some toks in token_lists
	some seg in gh_segments(toks)
	flags := {j | some j; toks[j]; j >= seg[0]; j < seg[1]; title_flag(toks[j])}
	count(flags) > 0
	title := title_at(toks, max(flags), seg[1])
}

# The Conventional Commits shape the CI job requires, and the same type list its error message
# prints. `!` marks a breaking change and is allowed between the scope and the colon.
conventional(subject) if {
	regex.match(`^(feat|fix|chore|docs|style|refactor|perf|test|build|ci|revert)(\([^)\n]+\))?!?: .+`, subject)
}

offending_titles contains t if {
	gh_pr_title_command
	some t in titles
	not conventional(t)
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	some subject in offending_titles

	decision := {
		"rule_id": "ER-EFFECTS-PR-TITLE-CONVENTIONAL",
		"severity": "HIGH",
		"reason": concat("", [
			"This pull request title is not a Conventional Commits subject, and CI's `pr-title` job ",
			"runs scripts/conventional-commit-subject.py against it -- so the check suite goes red ",
			"about five seconds after the PR is opened. Expected `<type>[(scope)][!]: ",
			"<description>` where the type is one of feat, fix, chore, docs, style, refactor, perf, ",
			"test, build, ci, revert. The type is what Release Please reads to pick the next ",
			"version: feat -> minor, fix -> patch, ! -> major.\n\n  title : ",
			subject,
			"\n\nRun `python3 scripts/conventional-commit-subject.py --subject \"<title>\"` to see ",
			"the authoritative verdict.",
		]),
	}
}
