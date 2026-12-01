# METADATA
# scope: package
# title: Block Manual pgrep in Agent Bash Commands (WSL false-negative guard)
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-BLOCK-MANUAL-PGREP
#   description: >-
#     Hard block on agent-invoked `pgrep` inside Bash tool commands. On this WSL2 +
#     native-Windows-Steam box, `pgrep -x steam` (and pgrep for the game/EAC
#     processes, which are also Windows processes) is a FALSE NEGATIVE: those
#     processes are only visible via tasklist.exe, so pgrep reports "down" while
#     they are up. That false negative once blocked an entire overnight runtime
#     session. There is NO escape hatch for anything that could EXECUTE pgrep:
#     the only sanctioned pgrep lives INSIDE the committed helper
#     `scripts/steam-running.sh` (a file on disk, not an agent Bash command, so
#     it is never intercepted here). Steam checks must go through that helper;
#     any other process check must use tasklist.exe / a WSL-aware path. The
#     narrow non-executing exemptions cover TEXT positions only: a single,
#     non-chained bd issue-tracker command whose pgrep token sits entirely
#     inside quoted text (bd only records text), and a single git commit whose
#     token sits in the recorded MESSAGE (2026-08-12).
#     The guard applies only where its premise can hold: it stands down when the
#     host_platform signal positively reports native Linux, where pgrep sees
#     Steam, Proton and every other process directly (2026-09-26). WSL, and any
#     host the signal cannot classify, keep the full block.
#     See bd steam-detection-wsl-false-negative-2026-07-18.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
#     required_signals: ["host_platform"]
package cupcake.policies.claude.block_manual_pgrep

import rego.v1

import data.cupcake.system.commands

command := object.get(input.tool_input, "command", "")

# ---------------------------------------------------------------------------
# Where the premise holds
#
# On WSL2 with a Windows Steam install, Steam and the game run as Windows processes pgrep cannot
# see. On native Linux it can, so the block stands down only on a positive `native` from
# `.cupcake/signals/host_platform.sh` (kernel release and WSL runtime markers). `wsl`, `unknown`,
# a mistyped override, an absent key (`opa test` supplies none) and a failure record keep it.
# ---------------------------------------------------------------------------

host_platform_signal := object.get(object.get(input, "signals", {}), "host_platform", "")

host_is_native_linux if host_platform_signal == "native"

# For the deny reason, so a block explains which verdict it acted on. Always
# defined: a deny whose reason concat reached an undefined value would silently
# never fire, which is the fail-open this section exists to rule out.
host_platform_label := host_platform_signal if {
	is_string(host_platform_signal)
	host_platform_signal != ""
} else := "unavailable"

# A `pgrep` token after a separator, whitespace, backtick or quote, optionally path-prefixed,
# with no identifier character either side (`mypgrep` does not match). Quotes are delimiters and
# the raw command is scanned, so `bash -c 'pgrep ...'` and `subprocess.run(['pgrep', ...])` are
# caught; the only exemptions are the text-only bd and git commit shapes below. The sanctioned
# pgrep lives inside scripts/steam-running.sh.
pgrep_token_pattern := "(^|[[:space:];|&('\"`])/?([[:alnum:]_.-]+/)*pgrep($|[^[:alnum:]_])"

manual_pgrep_detected if {
	regex.match(pgrep_token_pattern, command)
	not pgrep_quoted_text_mention_only
}

# ---------------------------------------------------------------------------
# bd text exemption (as bash_elden_ring_launch_guard's bd_text_command): bd only records text.
# One unchained bd invocation (any home spelling) with a text-recording subcommand; no separator,
# subshell, redirect or backtick outside quotes; no `$(` or backtick anywhere; and no pgrep token
# outside quotes. A chained batch of bd calls is not one invocation.
# ---------------------------------------------------------------------------

pgrep_quoted_text_mention_only if {
	bd_text_command
	not regex.match(pgrep_token_pattern, pgrep_unquoted_command)
}

pgrep_quoted_text_mention_only if {
	git_commit_text_command
	not regex.match(pgrep_token_pattern, pgrep_commit_executable_region)
}

bd_text_command if {
	commands.is_tool(input, "Bash")
	regex.match(`^[[:space:]]*((\$HOME|\$\{HOME\}|~|/home/[[:alnum:]._-]+|/root|/Users/[[:alnum:]._-]+)/\.local/bin/)?bd[[:space:]]+(create|update|comment|comments|remember|close)([[:space:]]|$)`, command)
	not regex.match(`[;|&()<>\x60\n\r]`, pgrep_unquoted_command)
	not contains(command, "$(")
	not contains(command, "`")
}

# Text outside quoted spans, read only by the exemptions; detection scans the raw command.
pgrep_escapes_stripped := replace(replace(command, `\"`, ""), `\'`, "")

pgrep_double_parts := split(pgrep_escapes_stripped, `"`)

pgrep_outside_double := concat(" ", [pgrep_double_parts[idx] |
	some idx
	pgrep_double_parts[idx]
	idx % 2 == 0
])

pgrep_single_parts := split(pgrep_outside_double, "'")

pgrep_unquoted_command := concat(" ", [pgrep_single_parts[idx] |
	some idx
	pgrep_single_parts[idx]
	idx % 2 == 0
])

# ---------------------------------------------------------------------------
# git commit message exemption (as bash_elden_ring_launch_guard's git_commit_text_command): git
# records the message. Three forms, each also requiring no token in the executable region:
#   * plain: no heredoc, `$(` or backtick; `git [-C <path>] add|commit ...` joined by `&&`;
#   * `-m "$(cat <<'TAG' ... TAG )"`: one `$(`, a `cat` of one quoted-tag heredoc, and the
#     command ending at the terminator plus `)"`;
#   * `-F -`: one quoted-tag heredoc after git add/commit ending in `-F -`, the terminator last.
# ---------------------------------------------------------------------------

git_commit_text_command if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	not contains(command, "<<")
	regex.match(git_commit_only_pattern, pgrep_unquoted_command)
}

git_commit_text_command if {
	commands.is_tool(input, "Bash")
	not contains(command, "`")
	count(split(command, "$(")) == 2
	count(pgrep_heredoc_parts) == 2
	regex.match(`^(git( -C [^[:space:];|&()<>]+)? add [^;|&()<>]*&& )?git( -C [^[:space:];|&()<>]+)? commit [^;|&()<>]*"\$\(cat $`, pgrep_heredoc_parts[0])
	terminator_parts := split(pgrep_norm_command, concat("", [" ", pgrep_heredoc_tag]))
	count(terminator_parts) == 2
	terminator_parts[1] == ` )"`
}

git_commit_text_command if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	count(pgrep_heredoc_parts) == 2

	# `git -C <path>` is the documented form for worktree-scoped work.
	regex.match(`^(git( -C [^[:space:];|&()<>]+)? add [^;|&()<>]*&& )?git( -C [^[:space:];|&()<>]+)? commit [^;|&()<>]*-F - $`, pgrep_heredoc_parts[0])
	terminator_parts := split(pgrep_norm_command, concat("", [" ", pgrep_heredoc_tag]))
	count(terminator_parts) == 2
	terminator_parts[1] == ""
}

git_commit_only_pattern := `^[[:space:]]*git([[:space:]]+-C[[:space:]]+[^[:space:];|&()<>]+)?[[:space:]]+(add|commit)[^;|&()<>\n\r]*(&&[[:space:]]*git([[:space:]]+-C[[:space:]]+[^[:space:];|&()<>]+)?[[:space:]]+(add|commit)[^;|&()<>\n\r]*)*$`

# What the shell can execute in a git commit command: the text before `<<` for the heredoc forms,
# the quote-scrubbed command for the plain form. The default contains the token, so an undefined
# region grants no exemption (`not <undefined>` is true).
default pgrep_commit_executable_region := " pgrep "

pgrep_commit_executable_region := pgrep_heredoc_parts[0] if {
	count(pgrep_heredoc_parts) == 2
}

pgrep_commit_executable_region := pgrep_unquoted_command if {
	count(pgrep_heredoc_parts) == 1
}

# Whitespace normalized so the shapes read the same under `opa test` and the live engine; the
# wasm host lacks `regex.replace`, `regex.find_all_string_submatch_n` and `sprintf`.
pgrep_norm_command := concat(" ", [word |
	some word in split(replace(replace(replace(command, "\t", " "), "\r", " "), "\n", " "), " ")
	word != ""
])

pgrep_heredoc_parts := split(pgrep_norm_command, "<<")

# A quoted heredoc tag, so the body is literal. `^-? ?$` before the first quote keeps a later
# stray quote from passing as the tag delimiter.
pgrep_heredoc_tag := tag if {
	quote_parts := split(pgrep_heredoc_parts[1], "'")
	count(quote_parts) >= 3
	regex.match(`^-? ?$`, quote_parts[0])
	tag := quote_parts[1]
	regex.match(`^[A-Za-z_][A-Za-z0-9_]*$`, tag)
}

pgrep_heredoc_tag := tag if {
	quote_parts := split(pgrep_heredoc_parts[1], `"`)
	count(quote_parts) >= 3
	regex.match(`^-? ?$`, quote_parts[0])
	tag := quote_parts[1]
	regex.match(`^[A-Za-z_][A-Za-z0-9_]*$`, tag)
}

block_reason := "🧁 Cupcake blocked a manual pgrep. This host was not confirmed as native Linux by .cupcake/signals/host_platform.sh (on native Linux pgrep sees every process and is allowed), so the WSL rule applies. On a WSL2 + native-Windows-Steam box manual pgrep is blocked because it FALSE-NEGATIVES: Steam runs as the Windows process steam.exe (and the game/EAC processes are Windows processes too), visible only via tasklist.exe, so `pgrep -x steam` reports 'down' while Steam is UP. That false negative once blocked an entire overnight runtime session. For a Steam check run `bash scripts/steam-running.sh` (the committed WSL-aware helper). For any OTHER process use tasklist.exe or a WSL-aware check, never raw pgrep. This guard has NO escape hatch for anything that could execute pgrep: the only sanctioned pgrep lives INSIDE scripts/steam-running.sh itself. (Narrow text exemptions: a single non-chained bd issue-tracker command may MENTION the token inside quoted text, and a single git commit may mention it in the recorded MESSAGE -- `-m \"...\"`, `-m \"$(cat <<'TAG' ... TAG )\"`, or `-F -` with a quoted-tag heredoc. Chained batches, `bash -c` wrappers, command substitution and anything after the heredoc terminator do not qualify -- run those invocations one at a time.) See bd steam-detection-wsl-false-negative-2026-07-18."

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	manual_pgrep_detected
	not host_is_native_linux

	decision := {
		"rule_id": "ER-EFFECTS-BLOCK-MANUAL-PGREP",
		"severity": "HIGH",
		"reason": concat("", [block_reason, "\n\nhost_platform signal: ", host_platform_label, "\n\nSource: ", command]),
	}
}
