# METADATA
# scope: package
# description: Helper functions for secure command analysis
package cupcake.system.commands

import rego.v1

# ---------------------------------------------------------------------------
# Tool identity (2026-09-14)
#
# The harness picks the capitalisation of `tool_name`, and harnesses disagree:
# Claude Code sends `Bash`, other callers send `bash`. A rule that compares the
# raw string therefore guards exactly one spelling and lets the other walk
# past. Measured through the live engine on 2026-09-14: `git push origin main`
# came back deny under `Bash` and `{}` -- a plain allow -- under `bash`, from a
# rulebook whose whole purpose is to refuse that command. A guard that fails
# open is the worst shape in this rulebook, because it stays silent while
# protecting nothing.
#
# So tool identity is asked once, here, and every policy asks it through these
# three. `lower` and `==` only, no regex: a regex inside a cupcake rule can trap
# the wasm runtime, and a trapped evaluation returns an empty decision set,
# which silences every policy at once -- the same failure class this helper
# exists to close (bd
# a-regex-in-a-rego-rule-can-crash-opa-wasm-and-silence-every-policy-2026-09-14).
#
# Routing is the other half of the same question and cannot live here: the
# engine matches each policy's `required_tools` metadata case-sensitively, and a
# policy that does not route also does not get its `required_signals` gathered
# (measured -- five signals under `Bash`, "No signals required" under `bash`).
# So every policy lists both spellings in its own routing block as well.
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

# Check if command contains a specific verb with proper word boundary anchoring
# This prevents bypass via extra whitespace: "git  commit" or "  git commit"
has_verb(command, verb) if {
	pattern := concat("", ["(^|\\s)", verb, "(\\s|$)"])
	regex.match(pattern, command)
}

# Check if command contains ANY of the dangerous verbs from a set, in ONE combined
# regex.match call rather than one per verb (2026-09-16, bd
# cupcake-wasm-regex-cache-reuse-oob-2026-09-16): see the deny-root-delete-after-heredoc-terminator
# fix for the measured WASM regex-cache defect this collapse works around.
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
# COMMAND POSITION (2026-08-31, bd protected-paths-parent-heredoc-prose-verb)
#
# has_verb answers "does this word appear anywhere in the text", which is the
# right question for a flag or an operand and the WRONG one for a program name.
# A word only runs when it stands in COMMAND POSITION: at the start of the text,
# or after a shell separator, optionally behind wrapper words and assignments.
#
# The distinction is not academic. The cupcake engine's `whitespace_normalization`
# enrichment replaces EVERY newline in a Bash command with a space before any
# policy runs (measured 2026-08-31 from `cupcake eval --debug-files`), so a
# heredoc body arrives welded onto the command that reads it:
#
#     cat > src/lib.rs <<'EOF' /// Install the detour ... EOF
#
# Under has_verb the prose word "Install" in a Rust doc comment is a destructive
# `install(1)`, and the `///` is a path operand. Under has_command_verb it is what
# it looks like: a word in the middle of an argument. Nothing that actually runs
# is lost, because a program a shell executes is in command position BY
# DEFINITION -- that is what command position means.
#
# WRAPPERS ARE FOLLOWED, so tightening cannot lose a real invocation: `sudo rm`,
# `env FOO=1 rm`, `nohup rm`, `xargs -0 rm`, `TMPDIR=/x rm` and option tokens in
# between all still resolve to the verb behind them.
#
# NOT COVERED, deliberately, because has_verb does not cover it either and this
# is not the change that closes it: a verb inside a quoted wrapper payload
# (`bash -c "rm -rf /"`). has_verb's own `(^|\s)` anchor never matched `"rm`, so
# both before and after this rule that shape is invisible here; callers that need
# it should read commands.executed_texts, which decomposes the payload into a
# text of its own where the verb IS in position 0.
# A separator, then any run of things that stand BEFORE a program without being
# one: assignments, option tokens, and wrapper words.  The second alternative
# lets a wrapper carry up to four arbitrary tokens of its own (`sudo -u root rm`,
# `xargs -I{} rm`), which option-shaped matching alone cannot reach because an
# option's ARGUMENT looks like nothing in particular.  Both alternatives only ever
# make the verb test match MORE commands, never fewer.
command_position_prefix_pattern := `(^|[;&|(){}\n])[ \t]*(([A-Za-z_][A-Za-z0-9_]*=[^ \t]*|-{1,2}[A-Za-z0-9][^ \t]*|sudo|doas|env|command|nohup|time|exec|xargs|then|else|do)[ \t]+|(sudo|doas|env|command|nohup|time|exec|xargs)[ \t]+([^ \t;&|(){}]+[ \t]+){1,4})*`

# An optional path COMPONENT PREFIX immediately before a program name --
# `/bin/`, `/usr/bin/`, `./`, `../scripts/`. REQUIRES a trailing slash (the `?`
# makes the whole group optional, not the slash inside it), which is what stops
# a longer word that merely ENDS in the verb (`confirm` for `rm`, `xmv` for
# `mv`) from matching: the group can only consume characters that are
# immediately followed by a literal `/`, so a verb-shaped suffix with no
# preceding slash falls through to the zero-width alternative and then must
# match the verb starting exactly at the anchor. Shared with shell_name_pattern
# below rather than re-spelled, so the two callers cannot drift apart.
path_prefix_pattern := `([^ \t;&|()'"]*/)?`

# has_command_verb answers "is this word the program a shell would run", which
# command_position_prefix_pattern alone gets right for a BARE verb (`rm -rf x`)
# but not for one invoked by absolute or relative PATH (`/bin/rm -rf x`,
# `./rm -rf x`) -- measured 2026-08-31: a leading path component is none of the
# anchor's separator characters, and the character immediately before the verb
# is `/`, so the anchor never lined up and `/bin/rm -rf .cupcake` /
# `/usr/bin/rm -rf .cupcake` were allowed outright by every guard that reads
# this function. NOT a regression: has_verb's `(^|\s)verb(\s|$)` boundary missed
# it identically, so this predates both the command-position work and the
# segmentation work that came before it -- it was simply never covered. Splicing
# path_prefix_pattern in between the command-position prefix and the verb closes
# it: the prefix must still resolve back to a real anchor (string start, a
# separator, or consumed wrapper words), so a slash deep inside an unrelated
# operand still cannot manufacture a match (see commands_test.rego for the
# negative cases this reasoning predicts).
has_command_verb(command, verb) if {
	pattern := concat("", [command_position_prefix_pattern, path_prefix_pattern, verb, `([ \t\n;&|(){}]|$)`])
	regex.match(pattern, command)
}

# ---------------------------------------------------------------------------
# SHELL SEGMENTS (2026-08-31)
#
# Moved here from guard_layer_destructive_guard.rego, which had the only copy.
# The move is the point: a SECOND segmenter written for the next policy that
# needs one is a divergence bug waiting to happen, and the next policy that
# needed one arrived the same day.
#
# WHAT PROBLEM IT SOLVES. A guard that ANDs a verb test with an operand test over
# the WHOLE command string is asking whether the two tokens are CO-PRESENT, not
# whether they belong to the same command. That is not the question any of these
# rules means to ask, and it fires on commands where the two never meet:
#
#     rm -rf <some unrelated dir> && mkdir -p <hooks dir> && cp shim <hooks dir>/
#
# -- a removal aimed at one path, and a hooks directory named in a DIFFERENT
# statement, read as removing a hook. Measured live twice on 2026-08-31, the
# second time on the bug report about the first, because the report quoted both
# tokens. Evaluating the predicate PER SEGMENT is what closes it.
#
# THE INPUT CONTRACT, and it is load-bearing: callers must pass text that has
# been through scan_text / executed_texts, never the raw command. This splits on
# separator CHARACTERS, so a `;` inside a quoted operand would split a segment a
# shell would keep whole -- and splitting the wrong place separates a verb from
# its operand, which is the fail-OPEN direction. executed_texts blanks the
# anchors inside quoted spans before this ever sees them, so under that contract
# a quoted separator is already a space. Both callers satisfy it.
#
# TWO GRANULARITIES, because `|` is not the same kind of boundary as the others.
# `;`, `&&`, `||`, `&` and a newline separate commands that share nothing. A PIPE
# separates commands that share a data stream -- which is exactly how a removal
# gets its operand from somewhere else in the line:
#
#     echo <hooks dir>/pre-commit | xargs rm -f
#
# The path is in one stage and the verb in the next, and the file is deleted all
# the same. So a co-presence guard whose verb set is small and specific should
# read shell_statements (pipelines kept whole) and accept the narrow over-denial
# that comes with it; a guard whose predicate is broad should read shell_segments
# and accept the narrow gap instead. The destructive guard is the broad case --
# at statement granularity `git diff .cupcake | grep -c restore` would be denied
# by its `git (checkout|restore|clean)` arm, which is a worse trade than the
# xargs gap. That choice is per policy; the SPLITTING is not, and lives here once.
#
# NOT SPLIT ON, deliberately: command substitution. `$(...)` really does open a
# new command context, but leaving it joined to its host errs toward treating
# `echo $(rm -rf <path>)` as one command that both removes and names the path --
# a DENY, the safe direction. Splitting it would be the direction that loses a
# real removal, so the honest gap here costs precision, never coverage.

# Statement boundaries only. `||` and `&&` are consumed WHOLE before the single
# characters, so that neither leaves a stray `|` behind to be read as a pipe.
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

# Statements further cut at each data pipe. Set-equal to the original single-pass
# `|`/`&`/`;` replacement this was factored out of.
shell_segments(cmd) := out if {
	out := {segment |
		some statement in shell_statements(cmd)
		some raw in split(statement, "|")
		segment := trim_space(raw)
		segment != ""
	}
}

# Detect symlink creation commands
# Matches: ln -s, ln -sf, ln -s -f, etc.
creates_symlink(command) if {
	has_verb(command, "ln")
	contains(command, "-s")
}

# Check if symlink command involves a protected path
# IMPORTANT: Checks BOTH source and target (addresses TOB-EQTY-LAB-CUPCAKE-4)
# Blocks: ln -s .cupcake foo AND ln -s foo .cupcake
symlink_involves_path(command, protected_path) if {
	creates_symlink(command)
	contains(command, protected_path)
}

# Detect output redirection operators that could bypass file protection
# Matches: >, >>, |, tee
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
# EXECUTED-TEXT DECOMPOSITION (2026-08-26)
#
# A guard that anchors its command pattern on `(^|[;&|(\n])` is asking about
# LEXICAL POSITION in the raw command string. That is not the question it means
# to ask, and it is wrong in BOTH directions at once:
#
#   bash -c 'git push origin main'    the character before the verb is a quote,
#                                     which is not in that class, so the guard
#                                     sees nothing -- and the command RUNS.
#                                     AGENTS.md actively tells agents to wrap
#                                     commands this way for fish, so the bypass
#                                     form is one this repo recommends.
#
#   bd remember --key k "...          a newline IS in that class, so a memory
#   <the very command being guarded>  body, a commit message or a doc that
#   ..."                              merely QUOTES the command is denied --
#                                     and nothing was ever going to run.
#
# Widening the class alone makes the second failure worse while only partly
# fixing the first. The fix is to stop matching on position in the raw string
# and start matching on EXECUTED TEXT:
#
#   executed_texts(command)
#       the set of shell texts this command actually hands to a shell. Element
#       one is the command itself with quoted OPERAND spans anchor-neutralised
#       (their contents kept, so `git -C "/path with space" push` still parses,
#       but `\n ; & | ( )` inside them turned to spaces so quoted prose has no
#       command position). The remaining elements are the payloads of shell
#       wrappers -- `bash -c '<payload>'` and friends -- each decomposed the
#       same way, so a payload's own separators keep working while a payload's
#       own quoted prose does not.
#
#   executed_unquoted_texts(command)
#       the same set with quoted spans DELETED rather than neutralised, for
#       unanchored substring tests (`contains(cmd, "--flag")`) that must not
#       fire on a flag named inside quoted prose.
#
#   unparsed_shell_payload(command)
#       true when a shell wrapper is present whose payload could NOT be
#       decomposed, so callers can fail closed instead of treating the guard's
#       blindness as an allow.
#
# MEASURED ENGINE BEHAVIOUR (2026-08-26). `cupcake eval` replaces UNQUOTED
# newlines with spaces before policy evaluation, while newlines inside quotes
# survive. So a two-line command's second line arrives with no separator in
# front of it and is invisible to every anchored pattern -- in the live engine
# only; `opa test` sees the raw text. That is an engine-input problem, not one a
# pattern here can reach, and it is filed separately. Everything below behaves
# identically under both because it never depends on an unquoted newline.
#
# LIMITS, all deliberate and all fail-closed (they keep the RAW text, which is
# what the guards matched before this existed, so they can only deny more):
#   * command substitution -- `$(...)` or a backtick anywhere in a text leaves
#     that text un-neutralised, because substitution inside double quotes really
#     does execute;
#   * unbalanced quotes leave the text un-neutralised, because the quote-index
#     parity this relies on is meaningless once a quote is unmatched;
#   * exactly one heredoc is understood, and only with a resolvable terminator;
#   * wrapper nesting is followed three levels deep (see shell_payloads_deep).
# ---------------------------------------------------------------------------

# Escaped quotes are removed first so that quote-index parity below cannot be
# desynchronised by `\"` / `\'`. Same shape as the launch guard's scrub.
escaped_quotes_stripped(text) := replace(replace(text, `\"`, ""), `\'`, "")

quote_parity_ok(text) if {
	count(split(text, `"`)) % 2 == 1
	count(split(text, "'")) % 2 == 1
}

# Characters a command pattern uses to recognise a COMMAND POSITION. Blanking
# them inside a quoted operand is what stops prose from looking like a command,
# while every other character is preserved so quoted operands still parse.
#
# Quote characters are blanked too, and that is not cosmetic: a quote INSIDE a
# quoted span is literal text, and leaving it in desynchronises the next phase's
# quote-index parity. Without this, `bd remember --key k "it's about ...<newline>
# git push origin main"` fails the single-quote parity check on one apostrophe,
# falls back to the raw text, and is denied for a memory body again.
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

# The shell NAMES this decomposition recognises, as one alternation so the four
# patterns below cannot drift apart. `(ba|z|k|da|a|fi|c|tc)?sh` covers sh, bash,
# zsh, ksh, dash, ash, fish, csh and tcsh.
#
# fish/csh/tcsh were ADDED 2026-08-31 and were a real hole, not tidiness: this
# repo's AGENTS.md tells agents to wrap commands for fish, and `fish -c 'git push
# origin main'` decomposed to NOTHING before -- measured, along with `csh -c` and
# `tcsh -c`, while every other name on the list decomposed correctly. A name that
# is not on this list is not a hypothetical gap; it is a working bypass of every
# guard that reads executed_texts.
#
# The leading path_prefix_pattern is what admits `/bin/bash`, and it REQUIRES a
# trailing slash, so a longer word that merely ends in one of these names (`mycsh`,
# `wifish`) cannot match: the alternation has to consume the token whole from its
# boundary. Shared with has_command_verb above (2026-08-31) rather than re-spelled,
# so the two cannot drift apart.
shell_name_pattern := concat("", [path_prefix_pattern, `(ba|z|k|da|a|fi|c|tc)?sh`])

# A shell wrapper whose program text is the NEXT argument: `bash -c`, `sh -c`,
# `zsh -c`, `ksh -c`, `dash -c`, `fish -c`, `bash -lc`, `/bin/bash --norc -c`,
# `eval`, and the same reached through `command` / `env VAR=x` /
# `xargs -I{} bash -c`. The pattern matches the text that PRECEDES a quote, so it
# is anchored at its end.
# `python3 -c` is deliberately absent: its argument is Python, not shell.
#
# `ssh host '...'` is deliberately absent too, and that is a decision rather than
# an oversight: its payload runs on ANOTHER machine, so reading it as an executed
# text would have the protected-paths rules reason about this host's `/etc` from a
# program that cannot touch it. Nothing here can see a remote filesystem; claiming
# otherwise would be a guard that is wrong on purpose.
shell_payload_prefix_pattern := concat("", [`(?i)(^|[ \t;&|(])(command[ \t]+)?(env([ \t]+[a-z_][a-z0-9_]*=[^ \t]*)+[ \t]+)?(`, shell_name_pattern, `([ \t]+-{1,2}[a-z][a-z0-9-]*)*[ \t]+-[a-z]*c[a-z]*|eval)[ \t]*$`])

# The same wrapper, followed by something that is NOT a quote -- i.e. a payload
# this decomposition cannot read (`bash -c $CMD`, `bash -c git\ push`).
shell_payload_unparsed_pattern := concat("", [`(?i)(^|[ \t;&|(])(command[ \t]+)?(env([ \t]+[a-z_][a-z0-9_]*=[^ \t]*)+[ \t]+)?(`, shell_name_pattern, `([ \t]+-{1,2}[a-z][a-z0-9-]*)*[ \t]+-[a-z]*c[a-z]*|eval)[ \t]*[^ \t'"]`])

# A wrapper token anywhere, used only to decide whether unbalanced quotes are
# worth failing closed over.
shell_wrapper_anywhere_pattern := concat("", [`(?i)(^|[ \t;&|(])(`, shell_name_pattern, `([ \t]+-{1,2}[a-z][a-z0-9-]*)*[ \t]+-[a-z]*c[a-z]*|eval)([ \t]|$)`])

# A heredoc whose READER is a shell: its body is a program, not data.
shell_heredoc_reader_pattern := concat("", [`(?i)(^|[ \t;&|(])(command[ \t]+)?(`, shell_name_pattern, `|eval|source|\.)([ \t]+-{1,2}[a-z][a-z0-9-]*)*[ \t]*$`])

# Quoted payload of a shell wrapper, one nesting level. Odd split indices are
# quoted spans; a span counts as a payload only when the text immediately before
# its opening quote is a wrapper awaiting its program AND that opening quote is
# not itself inside a span of the OTHER quote style.
#
# That second condition is what keeps a commit message describing this very fix
# from being read as an executed payload:
#
#   git commit -m "the bypass form was bash -c 'git push origin main'"
#
# Splitting on `'` alone finds a span whose preceding text ends in `bash -c `, so
# without the nesting check the message body becomes an executed text and the
# commit is denied -- the same false positive in a new costume. The check counts
# quotes of the other style before the opening quote: an ODD count means the
# quote is inside such a span and is literal text, not a shell quote.
#
# Doing it this way rather than by scrubbing the other style first also keeps the
# payload whole: `bash -c 'git push origin "main"'` yields the full payload
# rather than one with its double-quoted operand cut out of the middle.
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

# The text before the opening quote, reassembled from the split, must contain an
# EVEN number of the other quote character (split count odd) for that opening
# quote to be a real shell quote rather than literal text inside another span.
outside_other_quote_style(prefix_parts, own_quote, other_quote) if {
	prefix := concat(own_quote, prefix_parts)
	count(split(prefix, other_quote)) % 2 == 1
}

# THREE levels of nesting. Two is the deepest that literal quoting reaches
# without escapes (`bash -c 'bash -c "..."'`), so the third exists purely as
# headroom; a fourth would need escaped quotes, which are stripped before the
# split and so cannot form a payload at all. A wrapper deeper than this is
# reported by unparsed_shell_payload rather than silently ignored.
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

# Heredoc bodies are DATA for the command reading them, so their contents get
# the same treatment as a quoted operand -- unless a shell is what reads them,
# in which case the body stays raw (fail closed) and its separators keep working.
#
# The body starts on the line after the opener. The rest of the opener's own line is
# code -- `git commit -F - <<'EOF' > log 2>&1; tail -n 12 log` -- and until 2026-10-15
# it was blanked with the body, so its separators vanished. Measured that day: the
# `tail -n` above was read as `git commit -n` by `git_block_no_verify`, and by the same
# cut a `; git push origin main` on the opener line lost its command position for every
# guard. A shell named on the opener line (`cat <<'EOF' | bash`) reads the body as a
# program, so that body stays raw as well.
#
# A quoted tag (`<<'EOF'`, `<<"EOF"`, `<<\EOF`) makes the body literal: nothing in it
# expands, so a backtick or a `$(` there is prose, and it is blanked with the anchors.
# Until 2026-10-16 it was not, so `scannable` gave up on the whole text and a commit
# message quoting `echo $(cargo build 2>&1) | grep error` was refused as a build piped
# into grep. An unquoted tag's body does expand, so one carrying `$(` or a backtick is
# left unread and the text stays raw.
heredoc_body_blanked(text) := out if {
	parts := split(text, "<<")
	count(parts) == 2
	not regex.match(shell_heredoc_reader_pattern, parts[0])
	opener := heredoc_opener(parts[1])
	out := heredoc_body_by_lines(parts[0], parts[1], opener)
}

heredoc_body_by_lines(before, after_marker, opener) := out if {
	segments := split(after_marker, concat("", ["\n", opener.tag]))
	count(segments) == 2
	lines := split(segments[0], "\n")
	opener_line := lines[0]
	not opener_line_feeds_a_shell(opener_line)
	body := concat("\n", array.slice(lines, 1, count(lines)))
	heredoc_body_readable(opener, body)
	out := concat("", [
		before, "<<", opener_line, " ",
		literal_body_blanked(opener, blanked_anchors(body)), " ", opener.tag, segments[1],
	])
}

opener_line_feeds_a_shell(opener) if {
	some word in command_slot_words(opener)
	heredoc_shell_name(word)
}

# The opener of a heredoc, read from the text after `<<`: the whole opener token, the
# quote that makes the body literal (empty for a bare tag), and the tag. One regex per
# text, the same one `heredoc_tag` used to run. No copy of the text after the token is
# taken here: on a long body every copy is linear memory the wasm module never frees
# within an evaluation, which is how a long command runs it out.
heredoc_opener(after_marker) := opener if {
	matched := regex.find_all_string_submatch_n(`^-?[ \t]*(["']|\\)?([A-Za-z_][A-Za-z0-9_]*)["']?`, after_marker, 1)
	m := matched[0]
	opener := {"full": m[0], "quote": m[1], "tag": m[2]}
}

heredoc_tag(after_marker) := heredoc_opener(after_marker).tag

heredoc_body_readable(opener, _) if opener.quote != ""

heredoc_body_readable(opener, body) if {
	opener.quote == ""
	not carries_substitution(body)
}

literal_body_blanked(opener, body) := body if opener.quote == ""

literal_body_blanked(opener, body) := replace(replace(body, "`", " "), "$", " ") if opener.quote != ""

# ---------------------------------------------------------------------------
# A literal heredoc body as the engine delivers it (2026-10-16)
#
# `heredoc_body_by_lines` finds the body by the newline in front of its terminator, and
# the engine has turned that newline into a space by the time a policy runs (measured
# with `--debug-files`; `scripts/test-cupcake-delivered-shape.py` keeps the measurement).
# So in production the body arrives welded between the opener and the terminator:
#
#     git commit -F - <<'EOF' fix: quote `echo $(cargo build 2>&1) | grep error` EOF
#
# Here the body is found by its terminator word instead: the first word after the opener
# that is the tag standing alone, or the tag followed by the `;` the hook shim writes for
# the newline after it. Where the opener's own line ends cannot be recovered, so this
# blanks only what made the text unreadable -- backticks, `$`, parentheses, quotes -- and
# keeps `;`, `&` and `|`, so a separator on the opener line (`<<'EOF' ; git push origin
# main`) still opens a command.
#
# It reads only a quoted tag's body that carries a substitution, which is the one shape
# that otherwise drops the whole text back to raw. Everything else is left exactly as it
# was. Because the substitution characters on the opener line would be blanked as well,
# the text in front of the first one must hold none of `;`, `&`, `|`, `<`, `>` and at
# least two words: a redirect target or a statement after the opener keeps the text raw.
# The residue, stated: two or more plain operands after the opener on its own line and
# then a substitution (`cat <<'EOF' a b $(cmd)`) are read as body.
#
# The order of the steps is the memory budget. The cheap refusals -- tag quoted, a
# substitution present, the text in front of it prose -- read only the opener's
# neighbourhood, so a long document that fails them costs nothing more. Only then is the
# text split, and on the terminator marker rather than into words, so the split makes a
# handful of pieces rather than one string per word.
heredoc_body_by_terminator(before, after_marker, opener) := out if {
	opener.quote != ""
	start := count(opener.full)
	first := first_substitution_index(after_marker)
	first > start
	heredoc_body_prefix_is_prose(substring(after_marker, start, first - start))
	marker := concat("", [" ", opener.tag])
	pieces := split(replace(after_marker, "\n", " "), marker)
	closes := [k |
		some k, piece in pieces
		k > 0
		terminator_follows(piece)
	]
	count(closes) > 0
	tag_at := count(concat(marker, array.slice(pieces, 0, min(closes)))) + 1
	tag_at > first
	after_tag := substring(after_marker, tag_at + count(opener.tag), -1)
	out := concat("", [
		before, "<<", opener.full, welded_body_blanked(substring(after_marker, start, tag_at - start)),
		opener.tag, terminator_separator(after_tag), after_tag,
	])
}

# What may follow a terminator word in the delivered text: nothing, the space before the
# next line, or the separator the hook shim wrote for that newline.
terminator_follows(piece) if piece == ""

terminator_follows(piece) if substring(piece, 0, 1) in {" ", ";", "&", "|", ")"}

# A terminator stands alone on its line, so whatever follows it starts a new command. The
# hook shim writes that boundary as `; `; a text that reaches the engine without the shim
# has lost it with the newline, so it is put back here.
terminator_separator(after_tag) := "" if after_tag == ""

terminator_separator(after_tag) := "" if substring(after_tag, 0, 1) in {";", "&", "|", ")"}

terminator_separator(after_tag) := " ;" if {
	after_tag != ""
	not substring(after_tag, 0, 1) in {";", "&", "|", ")"}
}

first_substitution_index(text) := min([i |
	some i in [indexof(text, "$("), indexof(text, "`")]
	i >= 0
])

heredoc_body_prefix_is_prose(prefix) if {
	count([c |
		some c in [";", "&", "|", "<", ">"]
		contains(prefix, c)
	]) == 0
	count([word |
		some word in split(replace(prefix, "\n", " "), " ")
		word != ""
	]) >= 2
}

welded_body_blanked(body) := out if {
	no_sub := replace(replace(body, "`", " "), "$", " ")
	no_paren := replace(replace(no_sub, "(", " "), ")", " ")
	no_quote := replace(replace(no_paren, "'", " "), `"`, " ")
	out := replace(replace(no_quote, "\n", " "), "\r", " ")
}

heredoc_resolved(text) := out if {
	parts := split(text, "<<")
	count(parts) == 2
	not regex.match(shell_heredoc_reader_pattern, parts[0])
	opener := heredoc_opener(parts[1])
	out := heredoc_body_read(parts[0], parts[1], opener)
} else := text

heredoc_body_read(before, after_marker, opener) := out if {
	out := heredoc_body_by_lines(before, after_marker, opener)
} else := out if {
	out := heredoc_body_by_terminator(before, after_marker, opener)
}

# Blank the OUTER quote style's spans first, then the INNER style's spans in what
# survives. Parity is checked per phase, and the second phase's parity is read
# AFTER the first has blanked the outer spans' contents -- which is why a lone
# apostrophe inside a double-quoted body (`"it's about ..."`) no longer makes the
# whole text unparseable and drop back to its raw form.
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

# One shell text with its quoted operand spans anchor-neutralised. Undefined
# (so callers fall back to the raw text) when command substitution or unbalanced
# quotes make the parity read meaningless. Double-quoted-outer is tried first
# because it is the commoner shell idiom; single-quoted-outer is the fallback,
# which is what reads `echo 'don"t' ; ...` correctly. Neither can open a hole:
# each still requires its own balanced parity, and a text that satisfies neither
# keeps its raw form.
#
# `scannable` runs once and both orders read its result: it carries the heredoc read, and
# calling it per order doubled that work on every text that fails the first order.
operands_blanked(text) := out if {
	resolved := scannable(text)
	out := spans_blanked_either_order(resolved)
}

spans_blanked_either_order(resolved) := out if {
	out := blank_spans(resolved, `"`, "'")
} else := out if {
	out := blank_spans(resolved, "'", `"`)
}

scannable(text) := stripped if {
	resolved := heredoc_resolved(text)
	substitution_free(resolved)
	stripped := escaped_quotes_stripped(resolved)
}

# No command substitution the shell would run. A text with no backtick and no `$(` at
# all passes as before. A text with either passes only when every one of them sits
# inside a single-quoted span, where the shell reads it as a literal character.
#
# Until 2026-10-19 any backtick anywhere sent the whole text back to its raw form, so
# a `bd comments add <id> '... `mid hooks: 3/3 ARMED` ... companions; scripts/frida/
# npc-summons-tag-check.js ...' 2>&1 | grep -v hint` kept the `;` inside its quoted
# body, the `scripts/*-check.js` after it took command position, and
# no_grep_for_build_errors denied a comment as a build piped into grep. Markdown
# backticks in quoted prose are the common case, not the exotic one.
#
# The test is one left-to-right tokenisation in a single regex, not a quote-parity
# split, because parity is fooled by an apostrophe inside double quotes pairing with a
# real quote later and would call an unquoted backtick quoted. Tokens: an ordinary
# character, a backslash escape, a `$` not opening `(`, a whole single-quoted span, or
# a whole double-quoted span (optionally `$"..."`) containing no backtick and no `$(`.
# Anything else, `$'...'` included, fails to match and keeps the raw text. A heredoc
# is excluded outright: inside an unquoted heredoc body a single quote is literal and
# a backtick in it still runs.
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

scan_text(text) := out if {
	out := operands_blanked(text)
} else := out if {
	out := substitution_single_quotes_blanked(text)
} else := text

# ---------------------------------------------------------------------------
# SINGLE QUOTES BESIDE A SUBSTITUTION (2026-10-15)
#
# `scannable` above gives up on any text carrying `$(` or a backtick outside single quotes, which
# is right for the substitution itself -- it runs -- and wrong for the single-quoted spans beside
# it, which nothing inside can escape. Giving up kept the whole text raw, so a regex in single
# quotes stood in command position.
# Measured 2026-10-15: `F=$(git diff --name-only | grep -E '\.(go|rs)$' | grep -v vendor)` was
# refused by `no_grep_for_build_errors` as a build piped into grep, because the `(` in front of
# `go` was read as a subshell and `go` as the Go toolchain.
#
# So such a text keeps everything raw except the single-quoted spans, whose anchors are blanked as
# they are everywhere else. Double-quoted spans stay raw, substitutions included. The reading is a
# left-to-right lexer done without a loop: every `'` is taken as a delimiter, and that is accepted
# only when no `'` falls inside a double-quoted span. The count of `"` outside single quotes must
# be even before every opening `'`, and since that holds at each one in turn, it is the same as
# every stretch between single-quoted spans holding an even number of `"` -- a linear check. A `'`
# inside double quotes is literal in bash unless a substitution inside them reopens quoting, and
# this cannot tell those apart, so either one leaves the text raw.
#
# Everything this cannot read leaves the text raw, which is what it was before:
#   * a heredoc, whose body may be literal or expanded and whose apostrophes are prose;
#   * `\'` once `\\` is set aside, because inside single quotes the backslash is literal and the
#     quote closes the span, so deleting the pair the way `escaped_quotes_stripped` does would move
#     every span after it;
#   * an unbalanced quote of either style;
#   * a word that opens a comment outside single quotes, because an apostrophe in a comment is not
#     a quote and the newline that ends the comment is a space by the time a policy sees it.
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

# Inside a single-quoted span nothing needs checking.
single_quote_reading_holds(i, _) if i % 2 == 1

# Outside one, the stretch must close every double quote it opens, so the next `'` is not inside
# one, and must not open a comment.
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
quotes_removed(text) := out if {
	stripped := escaped_quotes_stripped(heredoc_resolved(text))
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

# Public. A backslash-newline line continuation joined into the space it means
# (2026-10-02). A newline behind an odd number of backslashes is not a command
# boundary: the shell deletes both characters and reads one line. Every segmenter
# here, and every policy that turns a newline into ` ; `, would otherwise cut the
# command in two at it. `cargo xwin build --release \<newline> -p er-quickload` was
# denied as an unscoped cargo by exactly that cut, because the `-p` landed in a
# statement of its own. `scripts/cupcake-hook.sh` already leaves a continuation
# newline alone (`continues_line`); this is the same parity rule on the policy side.
#
# Parity without a regex: escaped backslash pairs are parked first, so what remains
# in front of a newline is at most one backslash, and that one is a continuation.
# `replace` works left to right without overlap, which is the pairing a shell
# applies too. `regex.replace` is avoided because it does not work in the wasm
# runtime (`scripts/check-cupcake-wasm-builtins.py`).
continuations_joined(text) := out if {
	parked := replace(text, `\\`, escaped_backslash_marker)
	joined := replace(replace(parked, "\\\r\n", " "), "\\\n", " ")
	out := replace(joined, escaped_backslash_marker, `\\`)
}

escaped_backslash_marker := "__cupcake_escaped_backslash__"

# PUBLIC. Every shell text this command executes, quoted operands neutralised.
executed_texts(raw) := texts if {
	command := continuations_joined(raw)
	payloads := shell_payloads_deep(command)
	texts := {scan_text(command)} | {t |
		some p in payloads
		t := scan_text(p)
	}
}

# PUBLIC. The same set with quoted spans removed, for substring/flag tests.
executed_unquoted_texts(raw) := texts if {
	command := continuations_joined(raw)
	payloads := shell_payloads_deep(command)
	texts := {quotes_removed(command)} | {t |
		some p in payloads
		t := quotes_removed(p)
	}
}

# PUBLIC. A shell wrapper is present whose payload could not be decomposed.
# Callers must treat this as "I cannot see what runs", never as an allow.
unparsed_shell_payload(command) if {
	regex.match(shell_payload_unparsed_pattern, quotes_removed(command))
}

unparsed_shell_payload(command) if {
	not quote_parity_ok(escaped_quotes_stripped(command))
	regex.match(shell_wrapper_anywhere_pattern, command)
}

# ---------------------------------------------------------------------------
# COMMAND SLOT, AS TOKENS (2026-09-22)
#
# `has_command_verb` above answers the same question with a regex, and it is the
# right tool when the program name is a fixed word. It is the wrong one when the
# name is a PATH the caller has to recognise by suffix -- `scripts/er-teardown.py`,
# `./scripts/check.sh`, `/usr/bin/python3` -- because the pattern then has to carry
# the path shape as well as the anchor, and this package's own header records what
# a regex costs here: on 2026-09-14 one crashed every policy at once.
#
# So the same decision is available as token arithmetic. `no_whole_check_sh` wrote
# it first and the next two policies that needed it were about to transcribe it,
# which is the divergence bug the segmenter note above already warns about. It
# lives here now and that file reads it like everyone else.
#
# THE INPUT CONTRACT is the one shell_segments states: pass text that has been
# through scan_text / executed_texts, never the raw command. Those blank the
# anchors inside quoted spans, which is what makes a separator in a commit message
# or a `bd remember` body stop looking like a separator.

# A word that cannot be the separator it looks like, because the anchors inside
# quoted spans are already neutralised by the time this splits. Kept as a distinct
# token rather than collapsed to a space so command position survives the split.
command_slot_separator := "__cupcake_command_slot_sep__"

# Spaces either side, so a separator written tight against its neighbours
# (`a;b`, `x&&y`) still splits into three words rather than one.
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

# Words that may stand between a command slot and the thing it runs without the
# thing stopping being a command: the shells, the exec wrappers, their flags and
# numeric arguments, and leading `VAR=value` assignments.
#
# The set is closed on purpose and short. Anything outside it -- `git`, `cat`,
# `python3`, `bd` -- means the words after it are that command's OPERANDS, which
# is the whole of how a commit message naming a guarded script stays allowed.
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

# Shell keywords that stand in front of a command without being one. The same three are
# already in `command_position_prefix_pattern` above, and the loop body is where they
# matter: `for c in ...; do sed -i ... crates/$c/src/config.rs; done` splits into a
# statement whose first word is `do`, and reading `do` as the program hides the `sed`
# behind it. That exact loop rewrote four crate sources past the Frida gate on 2026-09-21.
command_slot_wrapper(word) if word in {"do", "then", "else"}

# The rest of the words the shell reads before a command without running them: the
# conditions of `if`, `elif`, `while` and `until`, a brace group's `{`, and the negation
# `!`. Measured 2026-11-19 against `no_whole_check_sh`: `if bash scripts/check.sh; then :;
# fi`, `while ...`, `until ...`, `elif ...`, `{ bash scripts/check.sh; }` and
# `! bash scripts/check.sh` each ran the suite and were allowed, because the keyword was
# read as the program. `require_scoped_cargo`, `cap_parallel_fanout` and
# `no_lint_before_commit` carried `{` and `!` as local extras for the same reason.
command_slot_wrapper(word) if word in {"if", "elif", "while", "until", "{", "!"}

# Interpreters stand aside the same way shells do. The program a shell runs for
# `python3 scripts/er-teardown.py` really is `python3`, but the thing every guard
# in this rulebook needs to recognise is the SCRIPT it was handed -- no policy
# has ever cared that the interpreter was involved. `startswith` carries the
# versioned spellings (`python3.12`) and the `/`-form carries the absolute ones
# (`/usr/bin/python3`).
command_slot_wrapper(word) if startswith(word, "python")

command_slot_wrapper(word) if contains(word, "/python")

command_slot_wrapper(word) if word in {"perl", "ruby", "node", "uvx", "pwsh"}

command_slot_wrapper(word) if startswith(word, "-")

# `timeout 30`, `nice -n 5`. Spelled as a digit test rather than `regex.match`
# on `^[0-9]+$`: the header of this package records a regex in a rule crashing
# every policy at once, and a rule that runs once per word of every command is
# the last place to spend one.
command_slot_wrapper(word) if {
	word != ""
	count([c |
		some c in split(word, "")
		not digit_char(c)
	]) == 0
}

digit_char(c) if c in {"0", "1", "2", "3", "4", "5", "6", "7", "8", "9"}

# `VAR=value`, which is a prefix to a command rather than a command. The test is the
# shell's own: the text before the first `=` is a name (`[A-Za-z_][A-Za-z0-9_]*`), and
# the value after it is anything, a path included.
#
# This used to be "contains `=` and no `/`", and the `/` half refused every
# path-valued assignment. Measured 2026-10-14: `teardown_must_relaunch` denied
# `er-teardown.py ...; ME3_PROFILE=/tmp/x/p.me3 /home/banon/Elden/launch.sh -o` as a
# teardown that does not relaunch, because `ME3_PROFILE=/tmp/...` stood in the slot and
# the launcher behind it was read as an operand. The same word hid the program behind it
# from every deny-on-match guard, so those got stricter, measured the same day against
# the previous rule: `FOO=/x python3 scripts/er-teardown.py; cargo build`,
# `CARGO_TARGET_DIR=/tmp/t cargo build`, `PYTHONPATH=/x python3 -c "open('f','w')..."`
# and `TMPDIR=/tmp/x bash scripts/check.sh` were each allowed before and are denied now.
#
# The `/` test was there so `--out=/some/path` would not count as an assignment. The name
# test keeps that (`--out` is not a name, and the `-` rule above already reads it as an
# option), and a path that merely contains `=` (`dir/a=b`) is still read as the program.
#
# `P=/tmp/x.patch bash scripts/check.sh` runs the script too, and was allowed until
# 2026-10-19 through the same `/` test.
command_slot_wrapper(word) if assignment_word(word)

# PUBLIC. The same test under the name the frida-proof policy reads; both branches of
# the 2026-10 history wrote it, and one body serves both.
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

# PUBLIC. A shell assignment, `NAME=value`: the name is letters, digits and underscores
# and does not start with a digit. Token arithmetic, not a regex, for the reason in this
# package's header.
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

# The quote an assignment opens and leaves open in its own word: `X="--a` opens `"`,
# whose value runs on into the next words until one ends with that quote. Word
# splitting here is on spaces, so `X="--exclude=scripts/check.sh --exclude=x"` reaches
# the slot test as several words, and before 2026-10-19 the first of them was judged as
# the program of its statement.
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
# word inside an assignment's quoted value. `git apply --exclude=scripts/check.sh` was
# refused as a run of the suite on 2026-10-19 through the last of these.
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

# Wrapper-ness that needs the word BEFORE it to decide. `uv run --with frida
# python3 x.py` is the shape AGENTS.md asks for by name, and no per-word rule can
# read it: `run` on its own is `cargo run` and `npm run`, whose next word is a
# target rather than a program, and `frida` is the value of a flag rather than a
# word with a shape. Both are wrappers here only because of what precedes them.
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

# A shell's options stand in front of its script the way its `-` flags already do, in the
# two shapes the per-word rule cannot read: a `+` option, which switches a flag off
# (`bash +x x`), and the value of an option that takes one (`bash -o pipefail x`,
# `bash -euo pipefail x`, `bash -O extglob x`, `bash --rcfile /dev/null x`). Measured
# 2026-10-13 against `no_whole_check_sh`: each of those spellings ran `scripts/check.sh` and
# was allowed, because the option's value was read as the program and the script as its
# operand.
#
# Only behind a shell earlier in the same command, so `python3 -O x.py` keeps its meaning:
# there `-O` takes no value and `x.py` is what runs.
command_slot_wrapper_at(words, i) if {
	startswith(words[i], "+")
	shell_earlier_in_command(words, i)
}

command_slot_wrapper_at(words, i) if {
	i > 0
	shell_valued_option(words[i - 1])
	shell_earlier_in_command(words, i - 1)
}

# The value of an option GNU `env` reads from the next word stands aside with the option:
# `env --help` lists `-a, --argv0=ARG`, `-C, --chdir=DIR` and `-u, --unset=NAME`. Measured
# 2026-11-11 against `no_whole_check_sh`: `env -C scripts ./check.sh` runs the suite, and
# was allowed because the directory was read as the program and the script as its operand.
#
# Only when `env` is the program the option belongs to: every word between them is an
# option, an option's value or an assignment, so `env git -C dir x` keeps `x` an operand of
# `git`. `-S` is left out on purpose; its value is a command line, not a word to step over.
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
# The same shells `heredoc_shell_name` lists, without the three words that read a program
# without being one.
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
# EXEC LAUNCHERS (2026-11-19)
#
# Programs that run the command after their own options: `chrt --idle 0 python3 x.py`,
# `ionice -c 3 x`, `taskset -c 0-3 x`, `timeout 30s x`, `systemd-run --user --scope x`.
# `word_in_command_slot` knows a short closed set of wrappers and reads every word outside
# it as the program, so behind any of these the real program was an operand. Measured
# 2026-11-19 with `opa eval` against `bash_no_python_file_write`: `python3 /tmp/x/patch.py`
# is denied, and each of these ran the same uncommitted script allowed --
# `chrt --idle 0 python3 ...`, `ionice -c 3 ...`, `ionice -c idle ...`,
# `taskset -c 0-3 ...`, `taskset 0x3 ...`, `timeout 30s ...`, `timeout -s KILL 30 ...`,
# `systemd-run --user --scope ...`, `stdbuf -o L ...`, `time ...`, `/usr/bin/time -v ...`,
# and `python3 scripts/er-mechanics-resume.py --log l -- python3 ...`. The first was
# found running in an agent session: a scratch script whose importlib location was not a
# literal ran because a `chrt --idle 0` stood in front of it.
#
# `launched_word_in_command_slot` is `word_in_command_slot` with these followed too. Every
# guard that asks whether a program it names is the one a statement runs reads it
# (2026-11-19: `no_whole_check_sh`, `require_scoped_cargo`, `cap_parallel_fanout`,
# `no_lint_before_commit`, `me3_launch_needs_windows_binaries_dir`,
# `require_jobs_er_builds_pvp`, `teardown_must_relaunch`, `bash_no_python_file_write`);
# measured that day, each of the first seven allowed its program behind `chrt --idle 0` or
# `taskset -c 0-3`. The narrower predicate stays public for the tests that pin it.
#
# A launcher word stands aside, and so does each of these after it in its statement:
#
#   * the value of one of its options that takes the next word (`ionice -c idle`,
#     `timeout -s KILL`, `systemd-run -u job`), from each tool's `--help` on this machine
#     (util-linux chrt/ionice/taskset/flock/prlimit, GNU coreutils timeout/nice/stdbuf,
#     systemd-run, numactl, strace, sudo; xargs as `cap_parallel_fanout` lists it);
#   * the first word that is neither an option nor an option's value, for the tools with
#     one positional before the command: timeout's DURATION (`30s`), chrt's priority,
#     taskset's mask or list (`0x3`, `0-3`), flock's lock file. chrt's priority is
#     optional, so `chrt -i python3 x.py` reads `python3` as the priority; that only
#     marks it a wrapper, and the slot test of the word itself looks at the words BEFORE it.
#   * everything from a launcher that hands the rest of its line on after `--` up to that
#     `--`: a python script (`scripts/er-mechanics-resume.py`, `er-weapon-build.py
#     --supervise`, both `argparse.REMAINDER`), `py-spy`, `perf`, `valgrind`, `ltrace`.
#     Only up to the first `--`, so the program after it is still read as the program.
#
# Residue: `py-spy record python3 x.py` without `--`, `flock l -c "..."` and other
# launchers not listed here are still read as the program.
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

# The launcher a word names, by itself or as a path (`/usr/bin/time`). A word that opens or
# closes a quote without being wholly quoted is part of a quoted argument: in
# `bash x.sh "timeout 3 python3 /tmp/x.py"` the word `"timeout` is text handed to x.sh, and
# reading it as a launcher put the quoted `python3` in a command slot (measured 2026-11-19).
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

# A leading backslash skips an alias and runs the same program (`\time xargs -P 16 ...`);
# `cap_parallel_fanout`'s own copy of this test stepped over it before it moved here.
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

# Cost. These rules run inside the per-event wasm module, whose memory ends the evaluation
# when it runs out, and an aborted evaluation refuses the call with every guard silent. The
# first version of this block asked every word of the command about every launcher in it,
# cubic in the command's length, and a 1.3 KB command (one `bash x.sh "..." "..."` statement
# whose quoted arguments named `chrt`, `timeout` and `python3` many times) aborted the live
# hook at its 100MB ceiling (measured 2026-11-19 with `cupcake eval --wasm-max-memory 100MB`
# on a copy of `.cupcake`, against an unchanged copy that answered). So:
#
#   * only the statement's words before the asked-about word are read (`prefix`);
#   * the launcher, `--` and dash-dash-launcher positions are listed once per question and
#     handed to the per-word rules, which are only asked about the words that are not
#     wrappers already (`plain`);
#   * a word is only ever owned by the NEAREST launcher before it, so each word costs one
#     span check at most; and
#   * the first plain word -- the statement's program, as `word_in_command_slot` reads it --
#     is asked first, and the rest only when a launcher owns it. A python word quoted as an
#     argument (`bd remember "... python3 x.py"`) fails there, on `bd`.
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
	# `prefix` rather than `words`: every rule of `command_slot_wrapper_at` looks back only
	# within the statement (`command_slot_start`, `words[i - 1]`), and `prefix` is the
	# statement, so the answers are the same while each `command_slot_start` inside reads
	# the statement instead of the whole command.
	#
	# The statement's first few words are read before all of them: when the first plain word
	# among them is not a launcher and follows none, the word at `index` is an operand, and the
	# rest of the statement is never asked about. A statement whose quoted arguments name a
	# guarded program many times (`bash x.sh "chrt -i 0 bash scripts/check.sh" ...`) asks this
	# once per mention, and each asking listed every word of it: 40 mentions in 1.5 KB aborted
	# the 100MB wasm module once seven more guards read this predicate (measured 2026-11-19 with
	# `cupcake eval --wasm-max-memory 100MB`).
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
	# The statement's program, as `word_in_command_slot` reads it, is a launcher or follows
	# one among the wrappers before it. Checked over those few words before anything is listed:
	# a 1.7 KB `bash x.sh "..." "..."` whose quoted words named launchers aborted the wasm
	# module here when the lists were built first (measured 2026-11-19).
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
# THIS EVENT'S DECOMPOSITION, COMPUTED ONCE (2026-09-22)
#
# Nine policies called `executed_texts(input.tool_input.command)` with the same
# argument, and the compiled wasm module re-ran the decomposition for each one:
# several copies of the command per call plus the split arrays behind them. On a
# 10 KB command that exhausted the module's linear memory and `opa_malloc`
# aborted the evaluation -- which in the production hook is not a refusal, it is
# `{}` at exit 0, every policy in the rulebook silent at once.
#
# Measured 2026-09-22 by bisecting the length of a `cat > doc.md <<'EOF' ... EOF`
# artifact write until it aborts, against a copy of this policy set with only this
# change applied:
#
#   per-policy call, 10MB (the engine default)    10,355 bytes
#   read as a rule,  10MB                         15,931 bytes
#   per-policy call, 100MB (the engine ceiling)  118,705 bytes
#   read as a rule,  100MB                       180,095 bytes
#
# A rule is a virtual document, evaluated once per query and cached, so reading
# these instead of calling the function collapses the work to a single pass.
# Left undefined when the command key is absent, exactly as the direct call was,
# so no caller's definedness changes.
#
# This is the smaller of the two levers and it is the one that survives an engine
# upgrade. The larger is `--wasm-max-memory 100MB` in `scripts/cupcake-hook.sh`,
# which multiplies whatever this achieves by about eleven.
input_executed_texts := executed_texts(input.tool_input.command)

input_executed_unquoted_texts := executed_unquoted_texts(input.tool_input.command)

input_unparsed_shell_payload if {
	unparsed_shell_payload(input.tool_input.command)
}

# ---------------------------------------------------------------------------
# A heredoc body no shell reads is prose (2026-09-22, moved here 2026-10-02)
#
# Written first in `no_whole_check_sh` and moved here when `require_scoped_cargo`
# needed the same answer: a commit message written through `git commit -F - <<'EOF'`
# that names `cargo build` was refused by it as a build.
#
# `heredoc_body_blanked` above already means to neutralise a heredoc body that a
# non-shell command reads, and in the opa interpreter it does. In production it never
# fires: it locates the body by looking for `"\n"` plus the tag, and the engine has
# replaced every unquoted newline with a space before a policy runs. That is recorded
# as dead logic and measured by `scripts/test-cupcake-delivered-shape.py`, so the body
# arrives welded onto the command that reads it, with its own `;`, `&`, `|` and `(`
# still standing as command positions.
#
# So a pull-request body written with `cat > <file> <<'EOF' ... EOF` hands a
# command-slot guard a command slot per parenthesis. Measured 2026-09-22 on the real
# denial: the whole body below became one line, and the word after the `(` was read
# as a program.
#
#     test-check-sh-accumulates.py   PASS   (check.sh changed)
#
# The narrowing is read per policy (callers pass the spans to `index_inside`) rather
# than applied inside the shared decomposition on purpose -- neutralising every data
# heredoc for every policy would change what the destructive and protected-path guards
# see, which is not a command-slot guard's to decide.
#
# The condition is not "written to a file", which was the first draft and was wrong in
# the same direction as the bug: `git commit -F - <<'EOF'` carries no redirect, and the
# commit message adding this was refused by it. What matters is whether a shell is fed
# the body. Two tests, and both are about the opener alone:
#
#   * nothing in the command that opens the heredoc may be a shell, so `bash <<'EOF'`
#     keeps its body as a program;
#   * no shell may be reachable across the rest of the opener's line -- the tokens that
#     can still stand there once the newline is gone are separators, redirects, file
#     descriptors and a line continuation. That is what keeps `cat <<'EOF' | bash`,
#     `cat <<'EOF' \ | bash`, `tee f <<'EOF' | bash` and
#     `cat > f <<'EOF' ; bash scripts/check.sh ; EOF` denied, while a body that merely
#     opens with a markdown table is prose: its first word is not a token a shell line
#     can hold, so the scan stops there.
#
# An invocation after the terminator is outside the body and is denied as before.
#
# Residue, stated rather than hidden, and pinned by tests rather than described. The
# first word carrying the tag closes the span, so a body line that repeats it ends the
# exemption early; and a body whose first line is itself a shell invocation behind a
# separator (`; bash <path>`) cannot be told from a statement on the opener's own line.
# Both of those deny, which is the direction a guard errs in.
#
# Computed once per text, before the caller's match iterates, and that placement is the
# whole performance story. A body the exemption covers produces no match at all, so the
# engine cannot stop early -- it tries every word -- and a span test written per
# candidate scans the word list again each time. Measured on a 32 KB body naming the
# script 400 times: per candidate, 17.7s and the wasm module out of memory; as a set
# computed once, well under a second. The out-of-memory path is a refusal, so the cost
# was not merely slow, it denied.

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

# `command_slot_words` splits on spaces, so a newline that survived enrichment glues
# its neighbours into one word. That happens whenever `scan_text` falls back to the raw
# command -- a backtick in a markdown body is enough -- and the terminator of the
# measured case arrived as the single word `call.\nEOF\ntimeout`. Reading a word as
# its lines is what finds it. Only the heredoc span is read this way: the match itself
# keeps the shared tokenisation, so nothing that is denied today stops being denied
# because a newline was split.
word_lines(word) := split(replace(word, "\r", "\n"), "\n")

# The tag of a word that opens a heredoc: `<<EOF`, `<<-EOF`, `<<'EOF'`, `<<"EOF"`.
# Token operations rather than a regex, for the reason the header of this package
# records. A word this cannot read whole (`<<'EOF'$`, a bare `<<` from `x << 2`)
# yields a tag no terminator word can carry, so the body is never located and the deny
# stands.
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

# The shells `shell_name_pattern` recognises, as names rather than as a regex: sh,
# bash, zsh, ksh, dash, ash, fish, csh, tcsh, and the three words that read a body as
# a program without being one of them.
heredoc_shell_name(word) if word in {"sh", "bash", "zsh", "ksh", "dash", "ash", "fish", "csh", "tcsh", "eval", "source", "."}

heredoc_shell_name(word) if {
	some name in {"/sh", "/bash", "/zsh", "/ksh", "/dash", "/ash", "/fish", "/csh", "/tcsh"}
	endswith(word, name)
}
