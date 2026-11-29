# METADATA
# scope: package
# title: A build's exit code is the verdict; grepping its output for "error" is not
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-GREP-FOR-BUILD-ERRORS
#   description: >-
#     Hard block on piping a BUILD/TEST/CHECK command into a pattern matcher in order to decide
#     whether it succeeded. The tool already answers that question exactly, once, at the end: its
#     EXIT CODE. A grep over its output is a strictly worse oracle -- it is a guess at which strings
#     a failure prints -- and unlike the exit code it can be wrong in the direction that matters,
#     reporting success for a build that failed.
#
#     MEASURED 2026-09-03, and this is the whole reason the policy exists. `cargo check -p
#     er-quickload` was run as `... 2>&1 | grep -E 'error' -A6 | head -20` followed by `echo "---
#     clean ---"`. The build had FAILED with E0603 (a private module path), but the matcher's window
#     did not surface it, "--- clean ---" printed, and the failure was reported to the user as a
#     successful build. The DLL on disk stayed at the previous link for another twenty minutes of
#     work built on top of it. The user's response is the rule: "When you run something that reports
#     error codes, why would you grep it for errors? It has an error code. It only returns one at
#     the end." There was no defensible answer, so the behaviour is prevented rather than
#     remembered -- an advisory note would only fire if it were recalled at the right moment, and
#     this one would not have been.
#
#     WHAT IS BLOCKED: a build-ish command (a compiling/verdict cargo subcommand -- build, check,
#     clippy, test, bench, doc, run, nextest, rustc, miri, fix, fmt, install, the built-in aliases
#     b/c/t/r/d, `cargo xwin ...` -- or rustc, opa, make, ninja, cmake, go, npm/pnpm/yarn, pytest,
#     tsc, or one of this repo's own build scripts) piped into grep/rg/egrep/fgrep/ag/ack.
#     WHAT IS NOT: piping into head/tail/sed/awk/wc/jq/sort/uniq/cut/tr/less/python, which shape or
#     excerpt output rather than adjudicating it; grep ANYWHERE else, including over a build LOG FILE
#     already on disk, which is reading evidence after the exit code has already been believed; a
#     build word that is only an argument or pattern of another program (`pgrep -f 'cargo|rustc' |
#     grep -v pgrep`, `ps aux | grep cargo`); informational cargo (`cargo tree | grep serde`); and
#     any pipeline whose matcher is not deciding pass/fail because the exit code was captured first.
#
#     THE HAPPY PATH is simply to run the command and let a non-zero exit speak, then read the tail
#     for the message -- `cmd; echo "exit=$?"`, or `cmd || tail -40 build.log`. For a background
#     build, note that the harness's task exit code describes the WRAPPER, not the build: read the
#     log file the build wrote, or its provenance record.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash"]
package cupcake.policies.claude.no_grep_for_build_errors

import rego.v1

import data.cupcake.system.commands

# Commands whose exit code IS the verdict. `scripts/...` covers this repo's own build wrappers
# (er-build-dlls.sh, check.sh, check-rust-build.sh, ...), which are `set -e` and propagate.
#
# The verb only in command position: at the start, after a separator (`;` `&` `|` `(` backtick,
# newline, `$(`), or opening a `-c '...'` script, behind `VAR=value` assignments and launchers
# (`timeout 28`, `env`, `bash`, `python3`, `uv run`, shell keywords like `if`/`!`/`do`, `npx`), so
# a script named as a grep argument is not run.
#
# A `scripts/` wrapper needs `build`, `check` or `test` as the first or last word of its name
# (`check.sh`, `test-cupcake-policies.py`), or is `er-build-dlls.sh` by name: in the middle,
# `build` here means a character build (`er-builds-*.py`, `decode-build-link.py`).
build_launchers := "(([[:alpha:]_][[:alnum:]_]*=[^[:space:]]*|sudo|doas|env|time|nice|exec|command|xargs|bash|sh|python3?|uv[[:space:]]+run|npx|bunx|timeout[[:space:]]+[0-9.]+[smhd]?|if|elif|while|until|do|then|else|!|\\{)[[:space:]]+)*"

# A `(` opens a subshell or process substitution only where a command could start; glued to a word
# or a `^` it is text (`"^(scripts/check|crates)/"`).
subshell_opener := "(^|[;&|(`\\n[:space:]!<>])\\("

build_command_position := concat("", ["(^|[;&|`\\n]|", subshell_opener, "|\\$\\(|-c[[:space:]]+['\"])[[:space:]]*", build_launchers])

# `cargo` only with a verdict subcommand later in the stage (not `cargo tree | grep serde`), the
# aliases included (`c`, `b`, `t`, `r`, `d`); `cargo xwin build` has `build` as a later word.
cargo_verdict_pattern := "cargo([[:space:]]+[^;&|[:space:]]+)*[[:space:]]+(build|check|clippy|test|bench|doc|run|nextest|rustc|miri|fix|fmt|install|b|c|t|r|d)"

# The verb itself, without its command position in front or the word boundary behind it, so the
# compound-command patterns further down can place it inside an opener and a closer of their own.
build_verb_core := concat("", [
	"(/?([[:alnum:]_.-]+/)*)?(",
	cargo_verdict_pattern,
	"|rustc|opa|make|ninja|cmake|go|npm|pnpm|yarn|pytest|tsc|scripts/([[:alnum:]_.-]+/)*((build|check|test)([-_.][[:alnum:]_.-]*)?|[[:alnum:]_.-]*[-_](build|check|test)(\\.[[:alnum:]]+)?|er-build-dlls\\.sh))",
])

build_verb_pattern := concat("", [build_command_position, build_verb_core, "($|[^[:alnum:]_-])"])

# Matchers that decide; head/tail/sed/awk/wc/jq/python only excerpt. The optional `&` is bash's
# `|&`. The optional `;` is a pipe continued onto the next line, which the hook shim delivers as
# `|; ` (a `;` right after a pipe is otherwise a syntax error).
pipe_pattern := `\|&?[[:space:]]*;?[[:space:]]*`

adjudicating_matcher_pattern := concat("", [pipe_pattern, "(/?([[:alnum:]_.-]+/)*)?(grep|egrep|fgrep|rg|ag|ack)($|[[:space:]])"])

# The verb and the matcher in the same pipeline, verb first; plumbing between them counts
# (`cargo build 2>&1 | tee log | grep error`), a grep in a sibling command does not.
#
# Between them, a run of tokens none of which ends a pipeline: an ordinary character (not `;` `&`
# `|`, newline or backslash), a backslash escape (a continuation included), an inner pipe (`|` or
# `|&`, whitespace, then a non-separator, so `||` is not two pipes), and `2>&1`, `>&2`, `&>log`.
# A separator inside quotes can only end it early and lose a match.
#
# One `regex.match` per executed text: `regex.split`/`regex.replace` are not implemented by
# Cupcake's wasm runtime (`scripts/check-cupcake-wasm-builtins.py`).
#
# A command substitution among the build's arguments is one opaque token (`$(...)` or `(...)` up
# to three levels, or a backtick pair), so `check-comment-caps.py $(git diff | grep -E ...)` is
# not a grep over the gate. A `)` is ordinary, so `echo $(cargo build 2>&1) | grep error` denies;
# its backtick spelling has its own pattern below.
substitution_group := `\(([^()]|\(([^()]|\([^()]*\))*\))*\)`

backtick_group := "`[^`]*`"

pipeline_body_pattern := concat("", [
	"([^;&|\\n\\\\(`]|\\\\(.|\\n)|",
	pipe_pattern, "([^;&|[:space:](`]|", substitution_group, "|", backtick_group, ")",
	"|[<>]&|&>|", substitution_group, "|", backtick_group, ")*",
])

build_then_matcher_pattern := concat("", [build_verb_pattern, pipeline_body_pattern, adjudicating_matcher_pattern])

# A build first inside backticks, whose closing backtick hands its output to the outer command:
# ``echo `cargo build 2>&1` | grep error``. The body above cannot cross that backtick, because it
# has no way to tell a closing one from an opening one.
build_in_backticks_then_matcher_pattern := concat("", [
	"`[[:space:]]*", build_launchers, build_verb_core,
	"([^[:alnum:]_`-]", pipeline_body_pattern, ")?`",
	pipeline_body_pattern, adjudicating_matcher_pattern,
])

# Over the shared decomposition, so a commit message, a bd body or a test script written through
# `cat > f <<'EOF'` that quotes `cargo check | grep error` is prose, not a pipeline.
greps_a_build if {
	some text in commands.input_executed_texts
	regex.match(build_then_matcher_pattern, text)
}

greps_a_build if {
	some text in commands.input_executed_texts
	regex.match(build_in_backticks_then_matcher_pattern, text)
}

# A compound command piped as a whole (`(cargo build; echo done) | grep error`, `{ ...; } 2>&1 |
# grep`, `for ...; do cargo test; done | grep FAILED`): the build must sit inside the compound whose
# closer feeds the matcher, after its opener (`(`, `{`, `if elif then else while until do in`) and
# before its closer (`)`, `}`, `done`, `fi`, `esac`). A build before the compound or after the pipe
# is not what the matcher reads.
#
# A subshell interior is `[^()]` plus one level of `$(...)`, a brace group's `[^{}]` plus one level
# of `${...}`, a keyword compound's anything (a word closer cannot be excluded by a class, so an
# unrelated `do` ... `done | grep` still denies).
greps_a_build if {
	some text in commands.input_executed_texts
	some pattern in compound_build_then_matcher_patterns
	regex.match(pattern, text)
}

subshell_char := `([^()]|\$\([^()]*\))`

brace_char := `([^{}]|\$\{[^{}]*\})`

compound_build_then_matcher_patterns := [
	# `( ... cargo build ... ) | grep`. The opener is `subshell_opener`, so neither a command
	# substitution's `$(` nor a `(` inside a word or a regex is mistaken for a subshell; the build is
	# either first inside it or behind one of the build's own command-position separators.
	concat("", [
		subshell_opener, `([[:space:]]*`, build_launchers, `|`, subshell_char, `*`, build_command_position, `)`,
		build_verb_core, `([^[:alnum:]_-]`, subshell_char, `*)?\)`,
		pipeline_body_pattern, adjudicating_matcher_pattern,
	]),
	# `{ ... cargo build ...; } | grep`. The closing `}` is only a keyword after `;`, `&` or a
	# newline.
	concat("", [
		`(^|[;&|(\n])[[:space:]]*\{([[:space:]]+`, build_launchers, `|`, brace_char, `*`, build_command_position, `)`,
		build_verb_core, `([^[:alnum:]_-]`, brace_char, `*)?[;&\n][[:space:]]*\}`,
		pipeline_body_pattern, adjudicating_matcher_pattern,
	]),
	# `for ...; do ... cargo test ...; done | grep`, and the same for `if`/`while`/`until`/`case`.
	concat("", [
		`(^|[;&|(\n[:space:]])(if|elif|then|else|while|until|do|in)([[:space:]]+`, build_launchers,
		`|([^[:alnum:]_-](.|\n)*)?`, build_command_position, `)`,
		build_verb_core, `([^[:alnum:]_-](.|\n)*)?[;&\n[:space:]](done|fi|esac)`,
		pipeline_body_pattern, adjudicating_matcher_pattern,
	]),
]

deny contains decision if {
	greps_a_build
	decision := {
		"rule_id": "ER-EFFECTS-NO-GREP-FOR-BUILD-ERRORS",
		"reason": "A build reports success or failure ONCE, at the end, as its EXIT CODE. Grepping its output for 'error' is a guess at which strings a failure prints, and it fails in the direction that matters: on 2026-09-03 `cargo check ... | grep -E 'error' -A6 | head -20` missed an E0603, printed '--- clean ---', and a FAILED build was reported as built while the previous DLL stayed on disk. Run the command and let the exit code answer -- `<cmd>; echo \"exit=$?\"`, or `<cmd> || tail -40 <log>` to read the message only when it actually failed. Piping into head/tail/sed/awk/wc/jq/python to excerpt output is fine and not blocked; so is grepping a log file that is already on disk. For a BACKGROUND build the harness's task exit code describes the wrapper, not the build -- read the build's own log or its provenance record instead.",
		"severity": "HIGH",
	}
}
