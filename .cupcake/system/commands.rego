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
#   * up to four heredocs are read, in order, each only with a terminator (see
#     heredoc_resolved, which keeps a heredoc body it cannot place as typed);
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

# ---------------------------------------------------------------------------
# A heredoc body is data for the command that reads it (rewritten 2026-10-16).
#
# The body of a heredoc that a non-shell command reads -- `git commit -F - <<'EOF'`,
# `cat > doc.md <<'EOF'`, `python3 - <<'PY'` -- is that command's input, not shell. It
# gets the treatment a quoted operand gets: its words stay, so a co-presence guard still
# sees a path the body names, and the characters that make a command position are blanked,
# so a commit message quoting `cargo check | grep error` is not a pipeline.
#
# The version this replaces found the body by searching for "\n" + tag. The engine turns
# every unquoted newline into a space before a policy runs (pinned by
# scripts/test-cupcake-delivered-shape.py), so in production it never found one and every
# heredoc body reached every guard as shell. Measured 2026-10-16: a commit message passed
# through `git commit -F -` whose body quoted a pipeline in backticks was refused by
# no_grep_for_build_errors. A backtick defeated it in the opa interpreter as well, because
# the blanking left backticks standing and the scan then fell back to the raw text.
#
# Two shapes arrive, and both are read:
#
#   * typed: the newline that ends the opener's line is still there (opa tests, and text
#     the engine reads as quoted). The rest of that line stays visible as shell, the body is
#     the lines after it, and it ends at the first line whose first word is the tag.
#   * delivered: that newline is gone. The body starts at the first word after the operator
#     and its redirections, and ends at the first standalone tag.
#
# Either way an early terminator is the safe mistake: it ends the data early and hands the
# remainder back to the guards as commands. A separator is written after the terminator, so
# the command on the next line keeps its command position after the engine has taken the
# newline that gave it one -- unless a `(`, `{` or backtick was opened before the operator.
# Then the next line may close that construct and go on with the outer command's operands
# (`rm -rf $(cat <<'EOF' ... EOF<newline>) <path>`), and a separator there would cut the
# verb off from its operand, which is the direction that loses a removal.
#
# What stays as typed, because reading it as data could hide something that runs:
#
#   * a heredoc a program reads: a shell, `eval`, `source`, `.` or `xargs` anywhere in the
#     command that opens it, the close of a compound command (`done <<EOF`, `} <<EOF`), or
#     a pipe, a parenthesis, a backtick or one of those words on the rest of the opener's
#     line (`cat <<'EOF' | bash`);
#   * an unquoted tag whose body holds `$(` or a backtick, which the shell runs;
#   * a heredoc with no terminator. Bash reads such a body to the end of input, so as data
#     it would hide everything after the operator; kept as typed it can only deny more;
#   * an operator inside a quoted string, where `$(...)` in a double-quoted span runs;
#   * in the delivered shape, a first word that could still be the opener's line -- a
#     separator, a substitution, a quote, an option, a redirect this cannot place, a shell or
#     wrapper word -- and a terminator behind a `;`, which is the mark
#     scripts/cupcake-hook.sh leaves on a heredoc whose opener line holds more than
#     redirections.
#
# Residue, stated rather than hidden and pinned in commands_test.rego: in the delivered shape
# the rest of the opener's line and the first line of the body are one run of words. Where
# the hook shim could not rewrite the command (more than one heredoc, `$(` outside the
# body, unbalanced quotes) and the opener's line goes on with a plain word and then a
# command -- `cat <<'EOF' notes && <command>` -- that command is read as body.
#
# Built from indexof, substring, split, trim and strings.replace_n only. The package header
# records what a regex costs here, and this runs on every Bash command.
#
# Memory is the other cost that matters, because the wasm module has a fixed ceiling and
# running out is not a refusal but every guard silent at once (see the input_* rules at the
# end of this file). Every builtin here copies what it returns, so the body is copied a
# fixed handful of times and never per step, per line or per caller: a finished reading
# returns its state unchanged, the shell read so far is carried as its own short string,
# and the input_* rules read the command once and hand the result to everything else.
# A body read as data is one long segment where it used to be many short ones, and a guard
# that walks a segment once per matching word pays for that: measured 2026-10-16, a 23 KB
# documentation heredoc naming a crate path on every line ran the module out of memory in
# no_rust_edit_without_frida_proof until that guard asked its per-segment question once.
# With that fixed, the ceiling for such a document is where it was before: 77 KB passes and
# 92 KB aborts, against the policy set on origin/main and against this one alike.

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

# `[separator, rest]`. The separator takes the place of the line break after the terminator,
# so the blanks and the newline in front of the next command go with it -- a newline left
# there would weld that command's first word onto the separator for `command_slot_words`,
# which splits on spaces. Nothing is written when the shell before the operator leaves a
# `(`, `{` or backtick open, or when the terminator is already followed by a separator of its
# own (`EOF; next`, `EOF && next`, `EOF)`): the hook shim writes `; ` for that newline, and a
# second separator would only make an empty statement. `opened` holds no body, so it stays
# short.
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

# The operator is shell, not text inside a quoted string: the quotes before it balance,
# or the last double quote before it opened a span in which a `$(` is still open. The
# second is `git commit -m "$(cat <<'EOF' ... EOF<newline>)"`, where the body is input to
# `cat`. A `$(` closed again before the operator (`"x $(date) <<'EOF' ..."`) leaves the
# operator as text inside the quotes, and that is refused.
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

# One shell text with its quoted operand spans anchor-neutralised, read from the
# text with its data heredoc bodies already resolved. When command substitution
# or unbalanced quotes make the parity read meaningless, the quoted spans are left
# as typed, except the single-quoted spans beside a substitution, which
# substitution_single_quotes_blanked below still neutralises. Double-quoted-outer
# is tried first because it is the commoner shell idiom; single-quoted-outer is the
# fallback, which is what reads `echo 'don"t' ; ...` correctly. Neither can open a
# hole: each still requires its own balanced parity, and a text that satisfies
# neither keeps its quoted spans.
#
# The fallback keeps the resolved heredoc bodies rather than the raw text. A body
# is data whatever the rest of the line is quoted like -- heredoc_resolved refuses
# an operator that stands inside a quote -- so a `$(` elsewhere on the line is no
# reason to read a commit message as shell again.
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
# a backtick in it still runs. (A data body heredoc_resolved has read no longer carries
# either, so this exclusion only bites on a body it kept as typed.)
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
#
# The heredoc reading the three of them share is a rule of its own for the same
# reason (2026-10-16): it copies a long body a handful of times, and doing that once
# per event rather than once per rule is the difference on a large document heredoc.
input_command_resolved := command_resolved(input.tool_input.command)

input_executed_texts := executed_texts_resolved(input_command_resolved)

input_executed_unquoted_texts := executed_unquoted_texts_resolved(input_command_resolved)

input_unparsed_shell_payload if {
	unparsed_resolved_payload(input_command_resolved)
}

# ---------------------------------------------------------------------------
# A heredoc body no shell reads is prose (2026-09-22, moved here 2026-10-02)
#
# Written first in `no_whole_check_sh` and moved here when `require_scoped_cargo`
# needed the same answer: a commit message written through `git commit -F - <<'EOF'`
# that names `cargo build` was refused by it as a build.
#
# When this was written the shared decomposition's heredoc reading never fired in
# production: it located the body by looking for `"\n"` plus the tag, and the engine has
# replaced every unquoted newline with a space before a policy runs. The body arrived
# welded onto the command that reads it, with its own `;`, `&`, `|` and `(` still
# standing as command positions, so a pull-request body written with
# `cat > <file> <<'EOF' ... EOF` handed a command-slot guard a command slot per
# parenthesis. Measured 2026-09-22 on the real denial: the whole body below became one
# line, and the word after the `(` was read as a program.
#
#     test-check-sh-accumulates.py   PASS   (check.sh changed)
#
# heredoc_resolved now reads the delivered shape too (2026-10-16),
# so in most commands the body reaching this has no command positions left. These spans
# stay as the second line of defence for the bodies heredoc_resolved keeps as typed --
# more than four heredocs, an operator inside a quote, an opener line it will not guess
# at -- and the narrowing is still read per policy (callers pass the spans to
# `index_inside`), so it changes what a command-slot guard sees and nothing else.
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
