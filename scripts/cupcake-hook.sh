#!/usr/bin/env bash
# Run a cupcake hook evaluation, surviving harness permission modes cupcake does not know yet.
#
# Four bugs this exists to fix. The first two were observed live on 2026-08-24 with
# cupcake 0.5.2, the third was measured against the same binary on 2026-08-26, and the
# fourth on 2026-08-31:
#
# 1. New permission modes are fatal. Claude Code grew an `auto` permission mode; cupcake
#    deserializes `permission_mode` into a closed enum and exits 1 on anything outside
#    {default, plan, acceptEdits, bypassPermissions}:
#
#        Error: unknown variant `auto`, expected one of `default`, `plan`, ...
#
#    That is not a Stop-hook problem, it is every hook -- PreToolUse and PostToolUse included --
#    so every guard in .cupcake/policies went inert for a whole session while the suite stayed
#    green. This repo has been here before (see the check.sh comment about every guard being
#    partly or wholly inert until 2026-08-22), which is exactly why the mode is normalised here
#    rather than waited on: an unrecognised mode must degrade to "evaluate anyway", never to
#    "evaluate nothing".
#
# 2. The default log level is `info`. Unset, cupcake writes ~60 info lines to stderr on every
#    single hook -- policy-by-policy parse chatter, WASM compilation, signal gathering. The
#    user's own global config already passes `--log-level error`; the repo's hooks did not.
#
# 3. The engine ERASES UNQUOTED NEWLINES, so line 2 of a Bash command has no separator in
#    front of it. Measured, not inferred: `cupcake eval` replaces UNQUOTED newlines with
#    spaces before any policy runs, while newlines inside quotes survive. Every git guard
#    anchors command position on `(^|[;&|(\n])`, so
#
#        echo hi
#        git push origin main
#
#    arrived as `echo hi git push origin main` and was allowed in production, while the very
#    same text denies under `opa test`. No pattern in any .rego file can reach this: the
#    separator is gone before evaluation. This script is the last place that sees the raw
#    text, so it restores the boundary here, rewriting each unquoted newline to `; `.
#
#    `;` is the right character on three independent counts: it is in the anchor class of
#    every git guard (`[;&|(\n]`, and `[;&|]\s*|\n` in the fresh-origin-main guard); the
#    Elden Ring launch guard already normalises `\n` to `;` itself before scanning; and the
#    engine measurement above shows `echo hi;<newline>git push origin main` denying, so the
#    character demonstrably survives the collapse the newline does not. The trailing space
#    matters too -- commands.has_verb anchors on `(^|\s)verb(\s|$)`, which `;git` would miss.
#
#    What counts as quoted is not this script'S own opinion. It is the same rule
#    .cupcake/system/commands.rego uses (escaped quotes stripped, split on the quote char,
#    odd indices are quoted, double-quoted-outer tried first and single-quoted-outer as the
#    fallback), transcribed below and mirrored deliberately. A newline inside a quoted span
#    is left alone: a `bd remember` body, a commit message or a doc that merely quotes a
#    guarded command must stay allowed, and turning those into `;` would manufacture exactly
#    the false positive the executed-text decomposition removed. Where this shim and the policies
#    disagree about what is quoted, one of them is wrong; keeping them the same rule is the
#    point.
#
# 4. `--global-config` wants a directory, and the wrong shape is silent. This file used to
#    pass `--global-config <repo>/.cupcake/rulebook.yml` -- a file. cupcake 0.5.2's own
#    `--help` calls the argument a "global configuration file path", so the shape has to be
#    measured rather than read: the engine rejects anything that is not a directory, and then
#    carries on regardless.
#
#        DEBUG Failed to discover global config: Global config path must be a directory: ...
#        DEBUG No global configuration found - using project config only
#
#    Both lines are DEBUG and this hook runs at `--log-level error` (bug 2), so the degrade
#    was invisible: the hook loaded no global policies for its whole life while reporting
#    success. Measured on 2026-08-31, same event both ways: with the file path
#    `gh pr ready 999` returned `{}` (allow); with the directory it denies. The global set is
#    not inert -- its builtins are all disabled, but ~/.config/cupcake/policies/claude carries
#    two live policies (github_pr_draft_guard, github_attribution_guard) this hook never saw.
#    Nothing was lost in practice only because the user's ~/.claude/settings.json registers a
#    second cupcake hook that does load them; that is a property of this machine, not of this
#    file.
#
#    What the engine wants is the global config root directory -- the one holding
#    rulebook.yml, policies/<harness>/ and signals/ -- which it otherwise discovers itself at
#    ${XDG_CONFIG_HOME:-$HOME/.config}/cupcake. Both branches of that expression were measured
#    against 0.5.2, as were its two rejection modes ("must be a directory", "does not exist").
#    In both rejection modes it goes project-only and does not fall back to discovery, so a
#    bad override loads strictly less than no override -- which is why the failure path below
#    drops the override instead of forwarding it.
#
#    Fail loud, not closed. The precondition is checked here, before the engine runs, and a
#    failure is announced twice: a banner on stderr, and a `systemMessage` merged into the
#    hook's JSON stdout, which Claude Code shows to the user on every hook it fires. It
#    deliberately does not block. This hook sits in front of every tool call, so exiting
#    non-zero on a bad config path would stop all work including the work needed to repair it;
#    and since cupcake signals a deny through stdout JSON at exit 0, changing the exit code
#    risks the harness discarding a real deny verdict -- the same fail-open as bug 1. Shouting
#    on every call is the point, and it stops the moment the path is right.
#
#    Residue, stated rather than hidden: this checks the two structural preconditions that
#    make loading possible -- the root is a directory, and the harness policy directory exists
#    under it -- not that any policy actually compiled. cupcake reports that only at
#    INFO/DEBUG, which bug 2 suppresses on purpose. A global root whose policies/claude is
#    present but empty still contributes nothing and still reports success here.
#
# 6. A cupcake that cannot run is invisible to the agent. The engine exits 1 with an empty
#    stdout when it cannot start -- a full /tmp on 2026-10-16 -- and Claude Code shows a hook's
#    non-0, non-2 exit to the user alone. Every guard was off and the agent was not told.
#    run_cupcake now answers such a run through the channel each event delivers to the agent;
#    scripts/lib/cupcake-non-verdict.sh holds the rule.
#
# stdin is passed through untouched, and so are a verdict's stdout and exit code: cupcake denies
# through JSON on stdout at exit 0, so swallowing it would disable the guards as thoroughly as
# bug 1. Only a run that produced no verdict (bugs 5 and 6) is replaced.
set -uo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
CUPCAKE_BIN="${CUPCAKE_BIN:-cupcake}"

# Cap what this takes: every tool call runs this evaluation, and the `opa build` inside it took most
# of the machine while the user played (2026-10-16). Idle I/O and a cap on Go's threads, but no
# lowered priority, which starves a guard past the harness's timeout; see `cpu_courtesy_hook`.
# Best effort, like the rest of the courtesy: a missing library leaves the hook as it was.
if [ -r "$repo_root/scripts/lib/cpu-courtesy.sh" ]; then
	# shellcheck source=lib/cpu-courtesy.sh
	# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
	. "$repo_root/scripts/lib/cpu-courtesy.sh" && cpu_courtesy_hook
fi

# The whole normalisation, as one program so the hook still costs a single python start.
# `--normalize-only` runs it and stops, which is how scripts/test-cupcake-hook-shim.py gets
# at the real code for its span cases instead of a second transcription that could drift.
NORMALIZER=$(cat <<'PYSRC'
import json
import re
import sys

# Modes cupcake 0.5.2 accepts. Anything else is rewritten to `default`, which is the least
# privileged of them -- a mode we cannot interpret must never be treated as more permissive
# than the one the user is actually in.
KNOWN_MODES = {"default", "plan", "acceptEdits", "bypassPermissions"}

# The characters commands.rego blanks inside a quoted span (its blanked_anchors). Kept
# identical so this shim and the policies read the same text the same way.
ANCHORS = set("\n\r;&|()'\"")

# Substitution characters, blanked in a data heredoc's body (not its opener line) before
# the substitution refusal below reads the text.
BODY_SUBSTITUTION = set("`$")

# commands.rego's heredoc_reader_word: a word that reads a heredoc body as a program. The
# shells by name or by path, the three words that read a program without being a shell,
# and xargs, which turns each body line into a command's arguments.
HEREDOC_SHELLS = {"sh", "bash", "zsh", "ksh", "dash", "ash", "fish", "csh", "tcsh"}
HEREDOC_READERS = HEREDOC_SHELLS | {"eval", "source", ".", "xargs", "parallel"}
HEREDOC_READER_PATHS = tuple("/" + name for name in HEREDOC_SHELLS | {"xargs"})
# commands.rego's heredoc_command_breaks: where the command that opens a heredoc begins.
COMMAND_BREAK = re.compile(r"[;&|(`\r\n]")
# commands.rego's heredoc_word_wrapping: what comes off a word before it is compared.
WORD_WRAPPING = str.maketrans("", "", "'\"(){}")
# The spellings of a heredoc tag this reads: `EOF`, `'EOF'`, `"EOF"` and `\EOF`, with an
# optional `-` (commands.rego's heredoc_operator). Group 1 is the quote that makes the body
# literal -- `'`, `"` or the backslash of `<<\EOF` -- and is None for a bare tag; group 2 is
# the tag.
HEREDOC_TAG = re.compile(r"""^-?[ \t]*(["']|\\)?([A-Za-z_][A-Za-z0-9_]*)["']?""")

UNRESOLVABLE = "unresolvable"
SHELL_READ = "shell"
NO_HEREDOC = None


def heredoc_reader_word(word):
    """commands.rego's heredoc_reader_word."""
    return word in HEREDOC_READERS or word.endswith(HEREDOC_READER_PATHS)


def opener_reads_program(before):
    """commands.rego's heredoc_opener_reads_program: a reader anywhere in the opener command,
    or a heredoc on the close of a compound command (`done <<EOF`, `} <<EOF`).

    `bash -s x <<EOF` and `sudo sh <<EOF` hand the body to a shell as surely as `bash <<EOF`
    does. The pattern this replaced matched only a shell standing directly before `<<`, so
    those two kept their newlines as data and the engine welded their lines into arguments.
    """
    unredirected = before.replace(">&", "> ").replace("<&", "< ").replace("&>", " >")
    opener = COMMAND_BREAK.split(unredirected)[-1]
    words = [word.translate(WORD_WRAPPING) for word in opener.replace("\t", " ").split(" ")]
    if any(heredoc_reader_word(word) for word in words):
        return True
    named = [word for word in words if word]
    if named and named[0] in {"done", "fi", "esac"}:
        return True
    return opener.lstrip(" \t").startswith((")", "}"))


def is_redirect(token):
    if token.startswith("<<"):
        return False
    if token.startswith((">", "<", "&>")):
        return True
    return len(token) > 1 and token[0].isdigit() and token[1] in "<>"


def redirect_only(line):
    """True when the rest of the opener's line holds nothing but redirections."""
    tokens = line.split()
    i = 0
    while i < len(tokens):
        if not is_redirect(tokens[i]):
            return False
        if tokens[i][-1] in "<>|&":
            i += 1  # the target is the next word
            if i >= len(tokens):
                return False
        i += 1
    return True


def heredoc_region(text):
    """Which slice of TEXT is a heredoc body that a non-shell command reads.

    HEREDOC DECISION (deliberate, and the direction matters):

      * a body a NON-SHELL command reads -- `python3 - <<'EOF'`, `cat > doc.md <<EOF`,
        `git commit -F - <<'EOF'` -- is DATA, and is treated exactly like a quoted span:
        its newlines are left as newlines. This repo's agents write those constantly, and
        one containing a line-anchored `git push origin main` is documentation, not a push.
        The engine then collapses those newlines to spaces, and commands.rego's
        heredoc_resolved reads that delivered shape: the body starts at the first word
        after the operator and its redirections, and ends at the first standalone tag.

      * a body a SHELL reads -- `bash <<EOF`, `bash -s x <<EOF`, `xargs ... <<EOF` -- is a
        PROGRAM, and its newlines become separators like any other command text.
        commands.rego refuses to blank those bodies for the same reason.

      * a body whose opener line holds anything besides redirections after the tag --
        `cat <<'EOF' | bash`, `cat <<'EOF' notes && <command>`, `<<'EOF' > log; tail log`
        -- is read as a program too. After the engine has collapsed the newlines, the rest
        of that line and the first line of the body are one run of words that commands.rego
        cannot split. Turning the body's newlines into `; ` is what tells it: it refuses a
        terminator behind a `;`, and the line's commands, and the body's, stay in command
        position.

      * a backtick or a `$(` in a data body does not stop the caller's scan, and the third
        element of the result says where the body begins (the line after the opener) so
        the opener's own line is still checked. Until 2026-10-16 a backtick there made the
        caller give up, so the newline after the terminator was never turned into `; `
        and a statement behind it -- a push, a build piped into grep -- arrived with no
        command position (measured through this shim and through `cupcake eval`). The
        body of a quoted tag (`<<'EOF'`, `<<"EOF"`, `<<\\EOF`) is literal; a bare tag's
        expands, and commands.rego keeps that one as typed. Here the two are the same on
        purpose: this function only decides which newlines become `; `, and finding the
        terminator can only add one.

    Returns (start, end, body_start) for a data body, SHELL_READ, UNRESOLVABLE, or
    NO_HEREDOC.
    """
    parts = text.split("<<")
    if len(parts) == 1:
        return NO_HEREDOC
    if len(parts) != 2:
        # More than one heredoc. commands.rego reads up to four in order; this stops instead
        # (see the UNRESOLVABLE note in rewrite_command), because the bodies it can no longer
        # locate are usually documentation.
        return UNRESOLVABLE
    before, after = parts
    if opener_reads_program(before):
        return SHELL_READ
    matched = HEREDOC_TAG.match(after)
    if not matched:
        # `<<<` here-strings, `$((x << 2))`, `<<$VAR`: there is no multi-line body here at
        # all, so there is nothing to protect and the quote scan can carry on. This is the
        # one UNRESOLVABLE-shaped case where carrying on cannot put a heredoc body at risk.
        return NO_HEREDOC
    tag = matched.group(2)
    if not redirect_only(after[matched.end():].split("\n", 1)[0]):
        return SHELL_READ
    terminator = "\n" + tag
    if after.count(terminator) == 0:
        # No line starts with the tag, so the heredoc is never closed. Bash reads such a body
        # to the end of input, which makes every later line data -- and reading it that way
        # here would hide every one of them. Its newlines become separators instead: the
        # direction that can only deny more. commands.rego keeps an unterminated body as
        # typed for the same reason.
        return SHELL_READ
    if after.count(terminator) != 1:
        # A terminator that appears more than once (a line of the body starting with the
        # tag). This stops rather than guess where the body ends; commands.rego takes the
        # first standalone tag in the collapsed text, which can only end the body sooner.
        return UNRESOLVABLE
    # The opener's line holds only redirections (checked above), so a shell on it, or a pipe
    # into one, has already made this a program.
    opener_end = after.index("\n")
    start = len(before) + 2
    end = start + after.index(terminator) + 1  # through the newline that closes the body
    body_start = start + opener_end + 1
    return (start, end, body_start)


def mask_escaped_quotes(work):
    """commands.rego DELETES `\\"` then `\\'` before reading quote parity.

    Deleting and masking are the same thing for a parity read, and masking keeps every
    index aligned with the original command, which is what lets the mask be applied back.
    """
    for quote in ('"', "'"):
        i = 0
        while i < len(work) - 1:
            if work[i] == "\\" and work[i + 1] == quote:
                work[i] = "\x00"
                work[i + 1] = "\x00"
                i += 2
            else:
                i += 1


def blank_spans(work, outer, inner):
    """commands.rego's blank_spans: outer quote style first, then inner in what survives.

    Returns a per-index "this is inside a quoted span" mask, or None when either parity
    read is meaningless -- an unmatched quote means the split-index trick says nothing.
    """
    mask = [False] * len(work)
    for quote in (outer, inner):
        positions = [i for i, char in enumerate(work) if char == quote]
        if len(positions) % 2:
            return None
        for pair in range(0, len(positions), 2):
            for i in range(positions[pair] + 1, positions[pair + 1]):
                mask[i] = True
                if work[i] in ANCHORS:
                    work[i] = " "
    return mask


def continues_line(text, index):
    """A newline preceded by an ODD number of backslashes is a line continuation.

    It JOINS two lines; it is not a command boundary, so it must not become `;`. Left as a
    newline, the engine collapses it to the space the join already meant.
    """
    backslashes = 0
    i = index - 1
    while i >= 0 and text[i] == "\\":
        backslashes += 1
        i -= 1
    return backslashes % 2 == 1


def rewrite_command(command):
    """UNQUOTED newlines to `; `. None means "cannot decompose this" -- see the caller.

    Note what this can and cannot do: it only ever ADDS a separator, never removes text, so
    it can only make a guard fire on MORE commands. The failure it must avoid is the other
    direction -- inventing a command boundary inside quoted prose.
    """
    if "\n" not in command:
        return command

    work = list(command)
    quoted = [False] * len(work)

    region = heredoc_region(command)
    if region == UNRESOLVABLE:
        # Known residue, and deliberately the safe direction here. A multi-line heredoc body
        # this cannot locate (two heredocs, a terminator that never appears) leaves the whole
        # command untouched: the engine collapses those newlines, and inventing a boundary
        # inside a documentation heredoc is the failure this must avoid. commands.rego's
        # heredoc_resolved reads up to four heredocs in the collapsed text and writes a
        # separator after each terminator, so a command on the line after one is still in
        # command position for every guard that reads the shared decomposition.
        return None
    if isinstance(region, tuple):
        start, end, body_start = region
        for i in range(start, end):
            quoted[i] = True
            if work[i] in ANCHORS:
                work[i] = " "
        # The body's own substitutions do not stop the scan. The opener's own line is not
        # part of the body, so a `$(` or backtick there still does.
        for i in range(body_start, end):
            if work[i] in BODY_SUBSTITUTION:
                work[i] = " "
    # NO_HEREDOC and SHELL_READ both fall through with nothing marked: there is either no
    # body, or the body is a program whose line breaks are boundaries like any other.

    # commands.rego refuses to read quote spans once command substitution is present,
    # because substitution inside double quotes really does execute. Same refusal here, and
    # for the same reason -- disagreeing with the policies about what is quoted is worse
    # than leaving this shape alone. It is checked after the heredoc blanking, so a `$(` in
    # a documentation heredoc does not disqualify the whole command (its `(` is gone, and
    # under a quoted tag its backticks are too).
    resolved = "".join(work)
    if "$(" in resolved or "`" in resolved:
        return None

    mask_escaped_quotes(work)

    # Double-quoted-outer first, single-quoted-outer as the fallback; commands.rego's order,
    # because the fallback is what reads `echo 'don"t' ; ...` correctly.
    spans = blank_spans(list(work), '"', "'")
    if spans is None:
        spans = blank_spans(list(work), "'", '"')
    if spans is None:
        # Unbalanced quotes: the parity read is meaningless, so nothing here knows what is
        # quoted. Pass it through rather than guess. Same residue note as the heredoc case.
        return None
    for i, is_quoted in enumerate(spans):
        if is_quoted:
            quoted[i] = True

    out = []
    for i, char in enumerate(command):
        if char == "\n" and not quoted[i] and not continues_line(command, i):
            out.append("; ")
        else:
            out.append(char)
    return "".join(out)


def normalize(payload):
    if not isinstance(payload, dict):
        return payload
    if payload.get("permission_mode") not in KNOWN_MODES and "permission_mode" in payload:
        payload["permission_mode"] = "default"
    tool_input = payload.get("tool_input")
    if isinstance(tool_input, dict) and isinstance(tool_input.get("command"), str):
        rewritten = rewrite_command(tool_input["command"])
        if rewritten is not None:
            tool_input["command"] = rewritten
    return payload


raw = sys.stdin.read()
try:
    parsed = json.loads(raw)
except (ValueError, TypeError):
    # Not JSON we understand: hand it over untouched and let cupcake be the one to complain.
    sys.stdout.write(raw)
    sys.exit(0)
try:
    sys.stdout.write(json.dumps(normalize(parsed)))
except Exception:  # a normaliser bug must not take every guard down with it
    sys.stdout.write(raw)
PYSRC
)

if [ "${1:-}" = "--normalize-only" ]; then
	python3 -c "$NORMALIZER"
	exit $?
fi

# The raw event is held so a normaliser failure can still be evaluated. Feeding cupcake an
# empty payload would fail the hook open, which is the one outcome this file exists to prevent.
raw_event=$(cat)
normalized=$(printf '%s' "$raw_event" | python3 -c "$NORMALIZER")
normalize_rc=$?
if [ "$normalize_rc" -ne 0 ] || [ -z "$normalized" ]; then
	normalized=$raw_event
fi

# The global policy set lives outside the repo. Resolve it the way cupcake 0.5.2 resolves it
# when given no override (measured, both branches of the expression), so the value passed below
# is the one discovery would have found anyway, and CUPCAKE_GLOBAL_CONFIG can still point a
# test or another machine somewhere else.
cupcake_global_root="${CUPCAKE_GLOBAL_CONFIG:-${XDG_CONFIG_HOME:-$HOME/.config}/cupcake}"

global_problem=""
if [ ! -d "$cupcake_global_root" ]; then
	global_problem="global config root is not a directory: $cupcake_global_root"
elif [ ! -d "$cupcake_global_root/policies/claude" ]; then
	# No harness policy directory means no global policy can load -- builtins live under
	# policies/<harness>/builtins/ too -- so this is a guaranteed-inert config, not a style note.
	global_problem="global config has no claude policies: $cupcake_global_root/policies/claude"
fi

# Bug 5: the engine's WASM module runs out of linear memory on an ordinary long command,
# and an evaluation that runs out of memory is not a refusal -- it is `{}` at exit 0, which
# is every policy in the rulebook silent at once.
#
# `--wasm-max-memory` defaults to 10MB and the engine's ceiling is 100MB. Measured
# 2026-09-22 against cupcake 0.5.2 and this policy set, bisecting the length of a
# `cat > doc.md <<'EOF' ... EOF` artifact write: the first command that aborts is 11,103
# bytes at the default, and 127,735 bytes at the ceiling. Ten kilobytes is an ordinary
# handoff document, a `bd create --description`, a long commit message; a hundred and
# thirty-five is not a command anyone writes. One investigation recorded four of
# these aborts in one child session, each one classified by the agent that hit it as a
# guard blocking artifact writes, when what had actually happened is that every guard
# stopped answering.
CUPCAKE_WASM_MAX_MEMORY="${CUPCAKE_WASM_MAX_MEMORY:-100MB}"

# What the engine prints to stderr when the wasm module traps. Both lines are checked
# because the first is the abort and the second is the failure it becomes; either alone
# is enough to know the verdict on stdout is not a verdict.
evaluation_aborted() {
	grep -qE 'OPA policy aborted execution|Policy evaluation failed' "$1"
}

# The cause carried by the reply that replaces a non-verdict; cupcake_non_verdict adds what
# it means for the event at hand. No `"` or `\` anywhere in it, so it needs no JSON escaping.
abort_notice="cupcake could not evaluate this event: the policy engine's WASM module ran out of memory and returned no verdict. This is not an allow -- every guard was silent. Shorten the command: write a long document with the Write tool rather than a heredoc, and split a long \`--description\`/\`-m\` body into a file the command references. CUPCAKE_WASM_MAX_MEMORY is already at the engine's 100MB ceiling; bd er-effects-rs-xktj has the measurements."

# A cupcake run with no verdict is answered in a form the agent receives, not the exit status
# Claude Code only shows the user. Without the library the old pass-through stands, which is
# no worse than before it existed.
if [ -r "$repo_root/scripts/lib/cupcake-non-verdict.sh" ]; then
	# shellcheck source=lib/cupcake-non-verdict.sh
	# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
	. "$repo_root/scripts/lib/cupcake-non-verdict.sh"
fi

# A policy file that does not compile (2026-10-19): every tool call is refused, so the agent cannot
# run the fix and the user has to. scripts/cupcake_engine_unlock.py names the one command that
# restores the broken files; this reply hands it to the agent, and on Stop it holds the turn open
# until the closing message is that command and nothing else -- user directive the same day: "don't
# emit any text except for the command you want me to run. Without any other text at all around the
# message". Unlike the plain non-verdict, the Stop block does not let `stop_hook_active` through:
# the agent can always satisfy it, and a prose-wrapped command is the failure this exists for.
# Returns 1 (the caller falls back to cupcake_non_verdict) when the command cannot go into the JSON
# as-is, or when the library is missing.
cupcake_unlock_reply() {
	local rc=$1 cause=$2 unlock=$3 name="" notice
	declare -F cupcake_non_verdict >/dev/null || return 1
	case $unlock in *'"'* | *'\'*) return 1 ;; esac
	if [[ $raw_event =~ \"hook_event_name\"[[:space:]]*:[[:space:]]*\"([A-Za-z]+)\" ]]; then
		name=${BASH_REMATCH[1]}
	fi
	notice="$(cupcake_engine_failure_notice "$rc" "$cause") A policy file does not compile, so every tool call is refused and you cannot fix it yourself: the user has to run the unlock command. The unlock command is: $unlock -- Your closing message must be exactly that command and nothing else: no words before or after it, no explanation, no heading. The Stop hook refuses any other closing message while the engine is broken."
	case $name in
	Stop | SubagentStop)
		if printf '%s' "$raw_event" | python3 "$repo_root/scripts/cupcake_engine_unlock.py" stop-ok "$unlock" 2>/dev/null; then
			printf '{"systemMessage": "cupcake-hook: the policy engine is broken; run the command above to unlock it."}'
		else
			printf '{"systemMessage": "cupcake-hook: %s", "decision": "block", "reason": "cupcake-hook: %s"}' \
				"$notice" "$notice"
		fi
		;;
	*)
		cupcake_non_verdict "$raw_event" "$notice"
		;;
	esac
	return 0
}

run_cupcake() {
	local err_file out rc
	if declare -F cupcake_scratch_file >/dev/null; then
		err_file=$(cupcake_scratch_file) || err_file=""
	else
		err_file=$(mktemp "${TMPDIR:-/tmp}/cupcake-hook-stderr.XXXXXX" 2>/dev/null) || err_file=""
	fi
	# `rc=$?` rather than `${PIPESTATUS[1]}`: the pipeline runs inside a command
	# substitution, so it is a subshell and PIPESTATUS in this shell describes the
	# assignment itself. `$?` of it is the exit status of the substitution, which is
	# the last command of the pipeline -- cupcake -- which is the value this needs.
	out="$(printf '%s' "$normalized" | "$CUPCAKE_BIN" eval \
		--harness claude \
		--log-level error \
		--wasm-max-memory "$CUPCAKE_WASM_MAX_MEMORY" \
		--policy-dir "$repo_root/.cupcake" \
		"$@" 2>"${err_file:-/dev/null}")"
	rc=$?
	[ -n "$err_file" ] && cat "$err_file" >&2
	if ! declare -F cupcake_non_verdict >/dev/null; then
		[ -n "$err_file" ] && rm -f "$err_file"
		printf '%s' "$out"
		return "$rc"
	fi
	if [ -n "$err_file" ] && evaluation_aborted "$err_file"; then
		rm -f "$err_file"
		cupcake_non_verdict "$raw_event" "$abort_notice"
		return 0
	fi
	# A verdict is exit 0 with JSON on stdout -- a deny included, measured 2026-10-16 against
	# 0.5.2. Exit 2 is Claude Code's own blocking channel and already reaches the agent, so it
	# passes through. Anything else means the engine never ran the policies.
	if [ "$rc" -ne 0 ] && [ "$rc" -ne 2 ]; then
		local cause unlock=""
		cause=$(cupcake_failure_cause "$err_file")
		if [ -n "$err_file" ] && [ -r "$repo_root/scripts/cupcake_engine_unlock.py" ] && command -v python3 >/dev/null 2>&1; then
			unlock=$(python3 "$repo_root/scripts/cupcake_engine_unlock.py" command \
				"$repo_root" "$cupcake_global_root" "$err_file" 2>/dev/null) || unlock=""
		fi
		[ -n "$err_file" ] && rm -f "$err_file"
		if [ -n "$unlock" ] && cupcake_unlock_reply "$rc" "$cause" "$unlock"; then
			return 0
		fi
		cupcake_non_verdict "$raw_event" "$(cupcake_engine_failure_notice "$rc" "$cause")"
		return 0
	fi
	[ -n "$err_file" ] && rm -f "$err_file"
	printf '%s' "$out"
	return "$rc"
}

if [ -z "$global_problem" ]; then
	run_cupcake --global-config "$cupcake_global_root"
	exit $?
fi

warning="cupcake global policies are NOT loaded -- $global_problem. Project policies still ran; every policy under that root is inert for this hook. Point CUPCAKE_GLOBAL_CONFIG at the global config ROOT DIRECTORY (the one holding rulebook.yml and policies/claude/), or create it."
printf 'cupcake-hook: %s\n' "$warning" >&2

# No python3 means no way to add the systemMessage, and a broken announcer would swallow the
# verdict on stdout -- which is the fail-open this file exists to prevent. The stderr banner
# above is then the only channel, and the verdict still goes through untouched.
if ! command -v python3 >/dev/null 2>&1; then
	run_cupcake
	exit $?
fi

ANNOUNCER=$(cat <<'PYSRC'
import json
import sys

message = "cupcake-hook: " + sys.argv[1]
raw = sys.stdin.read()

if not raw.strip():
    # cupcake prints nothing on some events; the warning still has to reach the user.
    sys.stdout.write(json.dumps({"systemMessage": message}))
    sys.exit(0)
try:
    parsed = json.loads(raw)
except (ValueError, TypeError):
    parsed = None
if not isinstance(parsed, dict):
    # Not an object this can extend. The verdict matters more than the warning, so the bytes
    # go through byte-for-byte and the stderr banner carries the message alone.
    sys.stdout.write(raw)
    sys.exit(0)
existing = parsed.get("systemMessage")
if isinstance(existing, str) and existing:
    parsed["systemMessage"] = message + "\n" + existing
else:
    parsed["systemMessage"] = message
sys.stdout.write(json.dumps(parsed))
PYSRC
)

# The override is dropped here rather than forwarded: a rejected --global-config does not fall
# back to discovery, so passing a known-bad value can only load less than omitting it.
run_cupcake | python3 -c "$ANNOUNCER" "$warning"
exit "${PIPESTATUS[0]}"
