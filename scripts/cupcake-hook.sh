#!/usr/bin/env bash
# Run a cupcake hook evaluation, surviving harness permission modes cupcake does not know yet.
#
# Measured against cupcake 0.5.2 (2026-08-24 to 2026-10-16):
#
# 1. cupcake exits 1 on a `permission_mode` outside {default, plan, acceptEdits,
#    bypassPermissions} (`unknown variant `auto``), on every hook. Unknown modes become `default`.
#
# 2. The default log level writes ~60 info lines per hook; this runs at `--log-level error`.
#
# 3. `cupcake eval` turns unquoted newlines into spaces before any policy runs, so
#    `echo hi<newline>git push origin main` arrived as one command and was allowed (the same text
#    denies under `opa test`). Each unquoted newline is rewritten to `; ` here: `;` is in every
#    git guard's anchor class and survives the collapse, and the space keeps
#    commands.has_verb's `(^|\s)verb` anchor. What counts as quoted is
#    .cupcake/system/commands.rego's rule, mirrored below, so a newline inside a quoted span or a
#    data heredoc stays a newline.
#
# 4. `--global-config` must be the global config root directory (rulebook.yml, policies/<harness>/,
#    signals/), not a file. A bad value is reported only at DEBUG, goes project-only and does not
#    fall back to discovery, so the failure path below drops the override. A problem is announced
#    on stderr and as a `systemMessage` merged into the hook's stdout, and never blocks: this
#    hook fronts every tool call, and cupcake's deny is JSON at exit 0. Only the root and its
#    policies/claude directory are checked, not that any policy compiled.
#
# 5. The WASM module runs out of memory on a long command (see CUPCAKE_WASM_MAX_MEMORY).
#
# 6. A cupcake that cannot start exits 1 with empty stdout, which Claude Code shows only to the
#    user. run_cupcake answers it through a channel the agent receives
#    (scripts/lib/cupcake-non-verdict.sh).
#
# stdin, and a verdict's stdout and exit code, pass through untouched. Only a run that produced
# no verdict (5 and 6) is replaced.
set -uo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
CUPCAKE_BIN="${CUPCAKE_BIN:-cupcake}"

# Every tool call runs this evaluation, so cap it: idle I/O and a cap on Go's threads, but no lowered
# priority, which starves a guard past the harness's timeout (see `cpu_courtesy_hook`). A missing
# library leaves the hook as it was.
if [ -r "$repo_root/scripts/lib/cpu-courtesy.sh" ]; then
	# shellcheck source=lib/cpu-courtesy.sh
	# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
	. "$repo_root/scripts/lib/cpu-courtesy.sh" && cpu_courtesy_hook
fi

# One python start per hook. `--normalize-only` runs only this, for
# scripts/test-cupcake-hook-shim.py.
NORMALIZER=$(cat <<'PYSRC'
import json
import re
import sys

# Modes cupcake 0.5.2 accepts. Anything else becomes `default`, the least privileged.
KNOWN_MODES = {"default", "plan", "acceptEdits", "bypassPermissions"}

# commands.rego's blanked_anchors.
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

      * A body a non-shell command reads (`python3 - <<'EOF'`, `cat > doc.md <<EOF`) is data,
        treated like a quoted span. The engine collapses its newlines to spaces, and
        commands.rego's heredoc_resolved finds the body in that shape.
      * A body a shell reads (`bash <<EOF`, `bash -s x <<EOF`, `xargs ... <<EOF`) is a
        program; its newlines become separators.
      * So is a body whose opener line holds anything but redirections after the tag
        (`cat <<'EOF' | bash`): collapsed, that line and the body's first line could not be
        told apart.
      * A backtick or `$(` in a data body does not stop the caller's scan; `body_start` lets the
        opener's own line still be checked. Quoted and bare tags are treated alike here, since
        this only decides which newlines become `; `.

    Returns (start, end, body_start) for a data body, SHELL_READ, UNRESOLVABLE, or
    NO_HEREDOC.
    """
    parts = text.split("<<")
    if len(parts) == 1:
        return NO_HEREDOC
    if len(parts) != 2:
        # More than one heredoc: commands.rego reads up to four, this stops (see the
        # UNRESOLVABLE note in rewrite_command).
        return UNRESOLVABLE
    before, after = parts
    if opener_reads_program(before):
        return SHELL_READ
    matched = HEREDOC_TAG.match(after)
    if not matched:
        # `<<<` here-strings, `$((x << 2))`, `<<$VAR`: no multi-line body, as in commands.rego.
        return NO_HEREDOC
    tag = matched.group(2)
    if not redirect_only(after[matched.end():].split("\n", 1)[0]):
        return SHELL_READ
    terminator = "\n" + tag
    if after.count(terminator) == 0:
        # Never closed: bash would read every later line as data, so its newlines become
        # separators instead, which can only deny more. commands.rego keeps it as typed.
        return SHELL_READ
    if after.count(terminator) != 1:
        # A terminator that appears more than once; do not guess where the body ends.
        return UNRESOLVABLE
    opener_end = after.index("\n")
    start = len(before) + 2
    end = start + after.index(terminator) + 1  # through the newline that closes the body
    body_start = start + opener_end + 1
    return (start, end, body_start)


def mask_escaped_quotes(work):
    """commands.rego deletes `\\"` then `\\'` before reading quote parity. Masking is the same
    for parity and keeps indices aligned with the original command."""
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
    Returns a per-index "inside a quoted span" mask, or None on an unmatched quote."""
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
    """A newline after an odd number of backslashes is a line continuation, not a boundary."""
    backslashes = 0
    i = index - 1
    while i >= 0 and text[i] == "\\":
        backslashes += 1
        i -= 1
    return backslashes % 2 == 1


def rewrite_command(command):
    """Unquoted newlines to `; `, or None when the command cannot be decomposed. It only adds
    separators; the failure to avoid is a boundary invented inside quoted prose."""
    if "\n" not in command:
        return command

    work = list(command)
    quoted = [False] * len(work)

    region = heredoc_region(command)
    if region == UNRESOLVABLE:
        # An unlocatable heredoc body leaves the command untouched rather than invent a boundary
        # inside a documentation heredoc. commands.rego's heredoc_resolved still reads up to four
        # heredocs and puts a separator after each terminator.
        return None
    if isinstance(region, tuple):
        start, end, body_start = region
        for i in range(start, end):
            quoted[i] = True
            if work[i] in ANCHORS:
                work[i] = " "
        # Substitutions in the body do not stop the scan; on the opener's line they still do.
        for i in range(body_start, end):
            if work[i] in BODY_SUBSTITUTION:
                work[i] = " "
    # NO_HEREDOC and SHELL_READ fall through with nothing marked.

    # As in commands.rego, no quote spans are read once command substitution is present
    # (it executes inside double quotes). Checked after heredoc blanking.
    resolved = "".join(work)
    if "$(" in resolved or "`" in resolved:
        return None

    mask_escaped_quotes(work)

    # commands.rego's order; the fallback reads `echo 'don"t' ; ...` correctly.
    spans = blank_spans(list(work), '"', "'")
    if spans is None:
        spans = blank_spans(list(work), "'", '"')
    if spans is None:
        # Unbalanced quotes: pass through rather than guess.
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

# Held so a normalizer failure still evaluates the raw event; an empty payload fails open.
raw_event=$(cat)
normalized=$(printf '%s' "$raw_event" | python3 -c "$NORMALIZER")
normalize_rc=$?
if [ "$normalize_rc" -ne 0 ] || [ -z "$normalized" ]; then
	normalized=$raw_event
fi

# cupcake 0.5.2's own discovery rule (measured); CUPCAKE_GLOBAL_CONFIG overrides it.
cupcake_global_root="${CUPCAKE_GLOBAL_CONFIG:-${XDG_CONFIG_HOME:-$HOME/.config}/cupcake}"

global_problem=""
if [ ! -d "$cupcake_global_root" ]; then
	global_problem="global config root is not a directory: $cupcake_global_root"
elif [ ! -d "$cupcake_global_root/policies/claude" ]; then
	# Builtins live under policies/<harness>/ too, so nothing global can load.
	global_problem="global config has no claude policies: $cupcake_global_root/policies/claude"
fi

# Bug 5: a WASM out-of-memory evaluation returns `{}` at exit 0, every policy silent.
# `--wasm-max-memory` defaults to 10MB; the ceiling is 100MB. Measured 2026-09-22 (cupcake 0.5.2,
# bisecting a `cat > doc.md <<'EOF'` write): the first abort is 11,103 bytes at the default and
# 127,735 at the ceiling.
CUPCAKE_WASM_MAX_MEMORY="${CUPCAKE_WASM_MAX_MEMORY:-100MB}"

# The engine's stderr when the wasm module traps; either line means stdout is not a verdict.
evaluation_aborted() {
	grep -qE 'OPA policy aborted execution|Policy evaluation failed' "$1"
}

# No `"` or `\` in it, so it needs no JSON escaping.
abort_notice="cupcake could not evaluate this event: the policy engine's WASM module ran out of memory and returned no verdict. This is not an allow -- every guard was silent. Shorten the command: write a long document with the Write tool rather than a heredoc, and split a long \`--description\`/\`-m\` body into a file the command references. CUPCAKE_WASM_MAX_MEMORY is already at the engine's 100MB ceiling; bd er-effects-rs-xktj has the measurements."

# Without the library a non-verdict passes through unchanged.
if [ -r "$repo_root/scripts/lib/cupcake-non-verdict.sh" ]; then
	# shellcheck source=lib/cupcake-non-verdict.sh
	# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
	. "$repo_root/scripts/lib/cupcake-non-verdict.sh"
fi

# A policy file that does not compile refuses every tool call, so only the user can run the fix.
# Hands the agent the unlock command from scripts/cupcake_engine_unlock.py; on Stop the closing
# message must be that command alone (user directive 2026-10-19), and `stop_hook_active` does not
# release it. Returns 1 (caller falls back to cupcake_non_verdict) when the command cannot go into
# the JSON as-is or the library is missing.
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
	# `$?`, not PIPESTATUS: the pipeline runs in a command substitution, whose status is
	# cupcake's.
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
	# A verdict, a deny included, is exit 0 with JSON (measured 2026-10-16). Exit 2 is Claude
	# Code's blocking channel and passes through. Anything else means no policy ran.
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

# Without python3 the stderr banner is the only channel; the verdict goes through untouched.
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
    # The verdict matters more than the warning: pass it through byte for byte.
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

# The bad override is dropped, not forwarded (bug 4).
run_cupcake | python3 -c "$ANNOUNCER" "$warning"
exit "${PIPESTATUS[0]}"
