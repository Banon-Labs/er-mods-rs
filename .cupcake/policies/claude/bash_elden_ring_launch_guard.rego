# METADATA
# scope: package
# title: Block Steam/EAC Elden Ring Launches and Seamless DLL Bundling
# description: Prevent agent-run executable tool payloads from launching Elden Ring through Steam/EAC or bundling Seamless Co-op's ersc.dll.
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-ELDEN-RING-LAUNCH-GUARD
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: []
package cupcake.policies.bash_elden_ring_launch_guard

import rego.v1

import data.cupcake.system.commands

command := object.get(input.tool_input, "command", "")
code := object.get(input.tool_input, "code", "")
lower_tool_name := commands.tool_name(input)

# Non-command tool fields too, so ctx_execute/run_experiment/batch payloads are covered.
other_text := concat("\n", [json.marshal(value) |
	some key, value in input.tool_input
	key != "command"
	key != "code"
])

source_text := concat("\n", [command, code, other_text])
lower_source_text := lower(source_text)

steam_launch_reason := "🧁 Cupcake blocked this Elden Ring launch command. Do not launch AppID 1245620 through Steam from agent workflows (`steam -applaunch 1245620`, `steam://run/1245620`, or `steam://rungameid/1245620`). Use only the repo-approved direct offline eldenring.exe/runtime-probe path when a deliberately authorized runtime probe is required."

start_protected_reason := "🧁 Cupcake blocked this Elden Ring EAC launcher command. Do not run `start_protected_game.exe` directly or via Proton/Wine/Steam from agent workflows. Runtime work must avoid the EAC launcher and use only approved offline/direct eldenring.exe probe paths."

ersc_bundle_reason := "🧁 Cupcake blocked this Seamless Co-op DLL bundling command. Do not copy, move, archive, stage into release artifacts, or package `ersc.dll`; Seamless Co-op is a compatibility target, not a file this repo bundles."

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	guarded_executable_tool
	steam_app_launch_detected

	decision := {
		"rule_id": "ER-EFFECTS-ELDEN-RING-LAUNCH-GUARD",
		"severity": "HIGH",
		"reason": concat("", [steam_launch_reason, "\n\nSource: ", source_text]),
	}
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	guarded_executable_tool
	start_protected_launch_detected

	decision := {
		"rule_id": "ER-EFFECTS-START-PROTECTED-LAUNCH-GUARD",
		"severity": "HIGH",
		"reason": concat("", [start_protected_reason, "\n\nSource: ", source_text]),
	}
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	guarded_executable_tool
	ersc_bundle_detected

	not ersc_user_restore_rename_command
	not ersc_reference_archive_copy_command
	not ersc_bd_text_mention_only

	decision := {
		"rule_id": "ER-EFFECTS-ERSC-DLL-BUNDLE-GUARD",
		"severity": "HIGH",
		"reason": concat("", [ersc_bundle_reason, "\n\nSource: ", source_text]),
	}
}

guarded_executable_tool if {
	commands.is_tool(input, "Bash")
}

guarded_executable_tool if {
	contains(lower_tool_name, "ctx_execute")
}

guarded_executable_tool if {
	contains(lower_tool_name, "ctx_batch_execute")
}

guarded_executable_tool if {
	commands.is_tool(input, "run_experiment")
}

guarded_executable_tool if {
	commands.is_tool(input, "tracebreakpoint")
}

steam_app_launch_detected if {
	regex.match(`(?i)(^|[[:space:];|&()])steam[[:space:]]+([^;|&()]*[[:space:]]+)*-applaunch[[:space:]]+1245620([[:space:];|&()]|$)`, scrubbed_command)
}

steam_app_launch_detected if {
	regex.match(`(?i)(^|[[:space:];|&()])(steam|xdg-open|gio|kioclient5|kioclient)[^;|&()]*steam://(run|rungameid)/1245620([/?#[:space:];|&()]|$)`, scrubbed_command)
}

steam_app_launch_detected if {
	executable_source_marker
	contains(marker_scan_text, "steam")
	contains(marker_scan_text, "-applaunch")
	contains(marker_scan_text, "1245620")
}

steam_app_launch_detected if {
	executable_source_marker
	contains(marker_scan_text, "steam://run/1245620")
}

steam_app_launch_detected if {
	executable_source_marker
	contains(marker_scan_text, "steam://rungameid/1245620")
}

start_protected_launch_detected if {
	regex.match(`(?i)(^|[[:space:];|&()])(steam|wine|wine64|proton|env|bash|sh|python|python3)[^;|&()]*start_protected_game\.exe([[:space:];|&()]|$)`, scrubbed_command)
}

start_protected_launch_detected if {
	regex.match(`(?i)(^|[;|&()][[:space:]]*)(\./|/|[[:alnum:]_.-]+/)[^[:space:];|&()]*start_protected_game\.exe([[:space:];|&()]|$)`, scrubbed_command)
}

start_protected_launch_detected if {
	executable_source_marker
	contains(marker_scan_text, "start_protected_game.exe")
	not start_protected_process_detection_only
	not launcher_named_only_as_data
}

# The bare launcher in command position (`start_protected_game.exe --offline`), not
# prose after `echo`.
start_protected_launch_detected if {
	regex.match(`(?i)(^|[;|&()][[:space:]]*)start_protected_game\.exe([[:space:];|&()]|$)`, scrubbed_command)
}

# An executor verb in command position whose operand is a quoted launcher path
# (`steam "/mnt/c/.../start_protected_game.exe"`), which `scrubbed_command` deletes with
# the quoted span. Read with only the quote characters deleted; the anchor keeps
# `echo "wine start_protected_game.exe"` prose.
start_protected_launch_detected if {
	regex.match(
		`(?i)(^|[;|&()][[:space:]]*)(steam|wine|wine64|proton|env|bash|sh|python|python3)[[:space:]][^;|&()]*start_protected_game\.exe`,
		launch_quotes_deleted,
	)
	not start_protected_process_detection_only

	# Deleting quotes lets a `(` in bd prose read as a subshell before `steam`.
	not bd_text_command
}

# Quote characters removed, not quoted spans, so a quoted operand survives; the heredoc
# payload is already trimmed off.
launch_quotes_deleted := replace(replace(launch_escapes_stripped, `"`, ""), "'", "")

# ---------------------------------------------------------------------------
# Shell after a heredoc terminator.
#
# `launch_heredoc_trimmed` drops everything from `<<` on, so a launch chained after
# the terminator is scanned here (as `command_operand_region` does in protected_paths).
# ---------------------------------------------------------------------------
launch_post_heredoc_region := region if {
	count(proc_scan_heredoc_parts) == 2
	parts := split(proc_scan_norm_command, concat("", [" ", proc_scan_heredoc_tag]))
	count(parts) == 2
	region := replace(replace(parts[1], `"`, ""), "'", "")
}

# Executor verb plus the launcher, after the terminator.
start_protected_launch_detected if {
	regex.match(
		`(?i)(^|[[:space:];|&()])(steam|wine|wine64|proton|env|bash|sh|python|python3)[[:space:]][^;|&()]*start_protected_game\.exe`,
		launch_post_heredoc_region,
	)
}

# The launcher itself, bare or path-prefixed, after the terminator.
start_protected_launch_detected if {
	regex.match(
		`(?i)(^|[[:space:];|&()])(\./|/|[[:alnum:]_.-]+/)*start_protected_game\.exe([[:space:];|&()]|$)`,
		launch_post_heredoc_region,
	)
}

# ---------------------------------------------------------------------------
# Seamless Co-op DLL bundling detection.
#
# The rule is about moving or packaging the file, not naming it, so every arm needs a
# real file-moving verb acting on the path:
#
#   (a) a copy/archive/interpreter word in command position with the path as an
#       operand, in the quote-scrubbed command;
#   (b) a redirect whose write target is the file;
#   (c) a library copy/archive call (shutil.copy2, tarfile, ...); or
#   (d) a copy/archive verb heading the statement that names the path, for quoted
#       operands (`cp 'SeamlessCoop/ersc.dll' dist/`) the scrub removes from (a).
#
# Substrings like "stage", "tar" and "rar" are never enough: they hide inside
# "target", "startup" and "library".
# ---------------------------------------------------------------------------

# (a) copy/archive command word + unquoted path operand. Whitespace must follow the
# verb, so `zipinfo` or `ddrescue` is not `zip` or `dd`.
ersc_bundle_detected if {
	regex.match(`(?i)(^|[[:space:];|&()])(cp|copy|mv|move|install|rsync|scp|ln|dd|tee|zip|unzip|tar|7z|7za|rar|unrar|cpio|gzip|xz|xcopy|robocopy)[[:space:]][^;|&()]*ersc\.dll([[:space:];|&()]|$)`, scrubbed_command)
}

# (a') interpreter word + unquoted path operand, whitespace after it so `sha256sum`
# is not `sh`. A read-only scan of the game install or a live module name is exempt.
ersc_bundle_detected if {
	regex.match(`(?i)(^|[[:space:];|&()])(python3?|bash|sh)[[:space:]][^;|&()]*ersc\.dll([[:space:];|&()]|$)`, scrubbed_command)
	not ersc_interpreter_gameinstall_scan_only
	not ersc_live_module_name_only
}

# (b) redirect whose write target is the DLL (`cat ... > profile/ersc.dll`).
# `[^-=]` in front keeps prose arrows (`SeamlessCoop -> ersc.dll`) out.
ersc_bundle_detected if {
	regex.match(`(^|[^-=])>{1,2}[[:space:]]*['"]?[^[:space:];|&()'"]*ersc\.dll`, marker_scan_text)
}

# (c) library copy/archive calls: code tokens, scanned across the whole payload.
ersc_bundle_detected if {
	contains(marker_scan_text, "ersc.dll")
	some marker in {
		"shutil.copy", "shutil.move", "copyfile", "copy2", "copytree",
		"write_bytes", "zipfile", "tarfile", "os.rename", "os.replace",
		"make_archive",
	}
	contains(marker_scan_text, marker)
}

# (d) copy/archive verb heading the statement that names the DLL.
ersc_bundle_detected if {
	some tokens in ersc_naming_statement_tokens
	tokens[0] in ersc_bundle_verbs
}

ersc_bundle_detected if {
	some tokens in ersc_naming_statement_tokens
	tokens[0] in ersc_command_wrappers
	tokens[1] in ersc_bundle_verbs
}

ersc_bundle_detected if {
	some tokens in ersc_naming_statement_tokens
	tokens[0] in ersc_command_wrappers
	tokens[1] in ersc_command_wrappers
	tokens[2] in ersc_bundle_verbs
}

ersc_bundle_verbs := {
	"cp", "copy", "mv", "move", "install", "rsync", "scp", "ln", "dd", "tee",
	"zip", "unzip", "tar", "7z", "7za", "rar", "unrar", "cpio", "gzip", "xz",
	"xcopy", "robocopy",
}

# Words that may precede the real verb without changing what the statement does.
ersc_command_wrappers := {
	"sudo", "env", "nohup", "setsid", "time", "xargs", "command",
	"subprocess.run", "subprocess.call", "subprocess.check_call",
	"subprocess.check_output", "subprocess.popen", "os.system",
}

# Separators normalized to `;` to isolate the statement naming the DLL. `$(` starts a
# fresh command (`git commit -m "$(cp SeamlessCoop/ersc.dll dist/)"`).
ersc_scan_separated := replace(replace(replace(replace(replace(replace(marker_scan_text, "$(", ";"), "\n", ";"), "\r", ";"), "|", ";"), "&", ";"), "`", ";")

ersc_scan_pieces := split(ersc_scan_separated, "ersc.dll")

# Tokens of each statement naming the DLL; quotes, brackets and commas become spaces so
# `subprocess.run(["cp", "SeamlessCoop/ersc.dll", ...])` tokenizes like a command line.
ersc_naming_statement_tokens contains tokens if {
	some idx, piece in ersc_scan_pieces
	idx < count(ersc_scan_pieces) - 1
	statements := split(piece, ";")
	statement := statements[count(statements) - 1]
	cleaned := replace(replace(replace(replace(replace(replace(statement, "\t", " "), `"`, " "), "'", " "), "(", " "), "[", " "), ",", " ")
	tokens := [token |
		some token in split(cleaned, " ")
		token != ""
	]
}

# ---------------------------------------------------------------------------
# Exemptions keyed on the destination: the guard forbids ersc.dll in me3/product release
# artifacts or repo target/ bundles. Each needs the whole command to be one invocation
# with no chaining, substitution or redirect.
#
# User restore rename: one `mv` of two quoted operands whose destination is the source
# minus the repo's `.er-quickload-staged` suffix, putting the DLL back in the game install.
#
# RE reference archive (user directive 2026-09-02): one `cp` of two quoted operands from
# an `ersc.dll` to `vendor-archive/seamless/ersc-<version>.dll`, so the build every pin in
# `build-support/prologue_build.rs` was measured against survives a Seamless update. That
# directory is gitignored and never staged or released.
#
# A `bd` memory describing the rule: one unchained `bd` invocation; bd only records text.
# ---------------------------------------------------------------------------

ersc_bd_text_mention_only if {
	commands.is_tool(input, "Bash")
	regex.match(`^[[:space:]]*((\$HOME|\$\{HOME\}|~|/home/[[:alnum:]._-]+|/root|/Users/[[:alnum:]._-]+)/\.local/bin/)?bd[[:space:]]+(create|update|comment|comments|remember|close)([[:space:]]|$)`, proc_scan_norm_command)

	# No shell control outside quotes (test_deny_bd_home_var_chained_ersc_copy). The
	# quote-scrubbed text is read so a `;` inside the memory prose does not count.
	not regex.match(`[;|&()<>\x60\n\r]`, scrubbed_command)
	not contains(command, "$(")
	not contains(command, "`")
}

ersc_reference_archive_copy_command if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	quote_parts := split(ersc_restore_quote_normalized, "'")
	count(quote_parts) == 5
	regex.match(`^cp( -{1,2}[a-zA-Z-]+)* $`, quote_parts[0])
	quote_parts[2] == " "
	quote_parts[4] == ""
	regex.match(`/ersc\.dll$`, quote_parts[1])
	regex.match(`(^|/)vendor-archive/seamless/ersc-[0-9]+(\.[0-9]+)*\.dll$`, quote_parts[3])
}

ersc_user_restore_rename_command if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	quote_parts := split(ersc_restore_quote_normalized, "'")
	count(quote_parts) == 5
	regex.match(`^mv( -{1,2}[a-zA-Z-]+)* $`, quote_parts[0])
	quote_parts[2] == " "
	quote_parts[4] == ""
	regex.match(`/ersc\.dll\.er-quickload-staged$`, quote_parts[1])
	concat("", [quote_parts[3], ".er-quickload-staged"]) == quote_parts[1]
}

# `"` folded to `'` so one split handles both styles; trickier quoting fails the
# five-part shape and stays denied.
ersc_restore_quote_normalized := replace(proc_scan_norm_command, `"`, "'")

# ---------------------------------------------------------------------------
# Read-only interpreter scan of the game-installed DLL
# (`python3 scripts/pe_export_dump.py /mnt/c/.../SeamlessCoop/ersc.dll`): a game-install
# source and no destination. Requires a single command headed by a bare interpreter;
# every `ersc.dll` the tail of an absolute `/mnt/<drive>/...` path ending the operand; no
# token that is a file-moving verb; and no repo destination marker (`target/`, `dist/`,
# `.me3`, ...). Arms (b), (c) and (d) still deny independently.
# ---------------------------------------------------------------------------

ersc_interpreter_gameinstall_scan_only if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	not regex.match(`[;|&()<>\n\r]`, scrubbed_command)
	regex.match(`^[[:space:]]*(/usr/bin/)?(python3?|bash|sh)[[:space:]]`, command)
	ersc_scan_operands_all_gameinstall
	not ersc_scan_mover_token
	not ersc_scan_repo_destination_marker
}

# The `.er-quickload-staged` sibling suffix is accepted as well.
ersc_scan_operands_all_gameinstall if {
	pieces := split(lower(scrubbed_command), "ersc.dll")
	n := count(pieces)
	n > 1
	prefix_ok := count([idx |
		some idx, piece in pieces
		idx < n - 1
		regex.match(`(^|[[:space:]])/mnt/[a-z0-9]+/(\\ |[^[:space:]])*$`, piece)
	])
	prefix_ok == n - 1
	suffix_ok := count([idx |
		some idx, piece in pieces
		idx > 0
		regex.match(`^(\.er-quickload-staged)?([[:space:]]|$)`, piece)
	])
	suffix_ok == n - 1
}

# Whole tokens, so `python3 run.py cp /mnt/...` keeps the guard on and a word merely
# containing a verb does not.
ersc_scan_mover_token if {
	normalized := replace(replace(replace(scrubbed_command, "\t", " "), "\r", " "), "\n", " ")
	some token in split(lower(normalized), " ")
	token in ersc_bundle_verbs
}

ersc_scan_repo_destination_marker if {
	some marker in {"target/", "dist/", "build/", "out/", "release/", "releases/", ".me3", "me3/"}
	contains(lower(command), marker)
}

# ---------------------------------------------------------------------------
# Exemption: naming a live process module, not a file
# (`uv run --with frida python3 <script> --module ersc.dll`). The runtime-unpacked image
# is the only view of the ~40 functions Themida encrypts on disk. Every occurrence must
# be a bare name, in a single unchained invocation, with the mover-token and
# repo-destination checks still applied.
# ---------------------------------------------------------------------------

ersc_live_module_name_only if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	not regex.match(`[;|&()<>\n\r]`, scrubbed_command)
	regex.match(`^[[:space:]]*(/usr/bin/)?(uv|python3?|bash|sh)[[:space:]]`, command)
	ersc_scan_operands_all_bare_module_names
	not ersc_scan_mover_token
	not ersc_scan_repo_destination_marker
}

# A bare name follows whitespace or `=` (`--module=ersc.dll`), never a path separator.
ersc_scan_operands_all_bare_module_names if {
	pieces := split(lower(scrubbed_command), "ersc.dll")
	n := count(pieces)
	n > 1
	prefix_ok := count([idx |
		some idx, piece in pieces
		idx < n - 1
		regex.match(`([[:space:]]|=)$`, piece)
	])
	prefix_ok == n - 1
	suffix_ok := count([idx |
		some idx, piece in pieces
		idx > 0
		regex.match(`^([[:space:]]|$)`, piece)
	])
	suffix_ok == n - 1
}

executable_source_marker if {
	some marker in {"subprocess", "popen", "exec", "system(", "os.system", "spawn", "command::new", "process::command", "shell", "bash", "python", "ctx_execute", "run_experiment"}
	contains(lower_source_text, marker)
}

# Quoted spans and heredoc bodies scrubbed for direct matching, so
# `echo 'do not run steam -applaunch 1245620'` is not blocked. The raw source is still
# scanned when an executable-code marker is present.
launch_heredoc_trimmed := split(command, "<<")[0]

launch_escapes_stripped := replace(replace(launch_heredoc_trimmed, `\"`, ""), `\'`, "")

launch_double_parts := split(launch_escapes_stripped, `"`)

launch_outside_double := concat(" ", [launch_double_parts[idx] |
	some idx
	launch_double_parts[idx]
	idx % 2 == 0
])

launch_single_parts := split(launch_outside_double, "'")

scrubbed_command := concat(" ", [launch_single_parts[idx] |
	some idx
	launch_single_parts[idx]
	idx % 2 == 0
])

# ---------------------------------------------------------------------------
# bd text exemption for the substring fallbacks: bd only records text. A single Bash
# invocation of bd (any home spelling, optionally quoted) with a text-recording
# subcommand; no separator, subshell, redirect or backtick outside quotes; and no `$(`
# or backtick anywhere, since a substitution inside double quotes still runs.
# ---------------------------------------------------------------------------

bd_text_command if {
	commands.is_tool(input, "Bash")
	regex.match(`^[[:space:]]*["']?((\$HOME|\$\{HOME\}|~|/home/[[:alnum:]._-]+|/root|/Users/[[:alnum:]._-]+)/\.local/bin/)?bd["']?[[:space:]]+(create|update|comment|comments|remember|close)([[:space:]]|$)`, command)
	not regex.match(`[;|&()<>\x60\n\r]`, scrubbed_command)
	not contains(command, "$(")
	not contains(command, "`")
}

# Text the substring fallbacks scan: the quote-scrubbed command for a text-only command
# (bd, gh --body-file, git commit), the raw payload otherwise.
marker_scan_text := lower(scrubbed_command) if {
	bd_text_command
}

gh_text_body_command if {
	commands.is_tool(input, "Bash")
	regex.match(`(?is)(^|[[:space:];|&()])gh[[:space:]]+(pr[[:space:]]+(create|comment)|issue[[:space:]]+comment)([[:space:]]|.|\n)*--body-file([[:space:]]|=)`, command)
}

marker_scan_text := lower(scrubbed_command) if {
	gh_text_body_command
}

# A command of only git add/commit invocations records a message. Plain form: no heredoc,
# `$(` or backtick, segments joined by `&&`, and no smuggled mover or launcher token.
git_commit_text_command if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	not contains(command, "<<")
	regex.match(`^[[:space:]]*git[[:space:]]+(add|commit)[^;|&()<>\n\r]*(&&[[:space:]]*git[[:space:]]+(add|commit)[^;|&()<>\n\r]*)*$`, scrubbed_command)
	not git_commit_smuggled_word
}

# Heredoc form: exactly one `-m "$(cat <<'TAG'`, and the command ends at the terminator
# followed by `)"`.
git_commit_text_command if {
	commands.is_tool(input, "Bash")
	not contains(command, "`")
	count(split(command, "$(")) == 2
	count(proc_scan_heredoc_parts) == 2
	regex.match(`^(git add [^;|&()<>]*&& )?git commit [^;|&()<>]*"\$\(cat $`, proc_scan_heredoc_parts[0])
	terminator_parts := split(proc_scan_norm_command, concat("", [" ", proc_scan_heredoc_tag]))
	count(terminator_parts) == 2
	terminator_parts[1] == ` )"`
}

# `git commit -F -` form: one heredoc after git add/commit ending in `-F -`, the
# terminator last, no substitution, and no smuggled token.
git_commit_text_command if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	count(proc_scan_heredoc_parts) == 2

	# `git -C <path>` is the documented form for worktree-scoped work.
	regex.match(`^(git( -C [^[:space:];|&()<>]+)? add [^;|&()<>]*&& )?git( -C [^[:space:];|&()<>]+)? commit [^;|&()<>]*-F - $`, proc_scan_heredoc_parts[0])
	terminator_parts := split(proc_scan_norm_command, concat("", [" ", proc_scan_heredoc_tag]))
	count(terminator_parts) == 2
	terminator_parts[1] == ""
	not git_commit_smuggled_word
}

# Unquoted words that could copy or launch if a second command rides in the git-only
# shape (a newline-chained payload once whitespace is collapsed).
git_commit_smuggled_word if {
	dangerous := {
		"cp", "mv", "install", "rsync", "zip", "unzip", "tar", "7z", "rar",
		"python", "python3", "bash", "sh", "dash", "zsh", "fish", "env",
		"xargs", "eval", "exec", "nohup", "setsid", "dd", "ln", "curl",
		"wget", "wine", "wine64", "proton", "steam", "xdg-open", "gio", "gh",
	}
	normalized := replace(replace(replace(scrubbed_command, "\t", " "), "\r", " "), "\n", " ")
	some token in split(lower(normalized), " ")
	token in dangerous
}

marker_scan_text := lower(scrubbed_command) if {
	git_commit_text_command
}

marker_scan_text := lower_source_text if {
	not bd_text_command
	not gh_text_body_command
	not git_commit_text_command
}

# Detecting stale launcher processes is allowed; launching is not. Exactly one
# occurrence, as `pgrep -x start_protected_game.exe`; a later launch makes two.
start_protected_process_detection_only if {
	count(split(marker_scan_text, "start_protected_game.exe")) == 2
	regex.match(`(?i)(^|[[:space:];|&()])(/usr/bin/)?pgrep[[:space:]]+-x[[:space:]]+(--[[:space:]]+)?start_protected_game\.exe([[:space:];|&()]|$)`, marker_scan_text)
}

# A python /proc reader (pgrep matches its own command line) may name the launcher in
# string literals and signal exact stale pids. Requires: one python invocation of inline
# code, optionally after `cd <dir> &&` (`python3 - <<'TAG'` or a fully quoted
# `python3 -c`); a `/proc/` mention; no `$(` or backtick; every occurrence inside a
# quoted literal and none in other tool fields; and no process-launch mechanism.
start_protected_process_detection_only if {
	proc_scan_detection_or_teardown_command
}

start_protected_process_detection_only if {
	pgrep_subprocess_detection_command
}

start_protected_process_detection_only if {
	launcher_named_only_as_nested_string_literal
}

proc_scan_detection_or_teardown_command if {
	commands.is_tool(input, "Bash")
	proc_scan_python_shape
	contains(lower(command), "/proc/")
	not contains(command, "$(")
	not contains(command, "`")
	not contains(detection_unquoted_command, "start_protected_game.exe")
	not proc_scan_exec_marker
	not contains(lower(other_text), "start_protected_game.exe")
}

# Whitespace normalized so the shapes read the same under `opa test` (raw text) and the
# live engine (newlines collapsed). The engine's wasm host lacks `regex.replace`,
# `regex.find_all_string_submatch_n` and `sprintf` (they evaluate undefined).
proc_scan_norm_command := concat(" ", [word |
	some word in split(replace(replace(replace(command, "\t", " "), "\r", " "), "\n", " "), " ")
	word != ""
])

proc_scan_heredoc_parts := split(proc_scan_norm_command, "<<")

# ---------------------------------------------------------------------------
# Shell riding on the heredoc redirection line: `python3 - <<'PY' | bash` runs whatever
# the program prints. A plain redirect (`> /tmp/out`, `2>&1`) is allowed; a chaining
# operator or a process substitution there, even after redirects, is refused. No python
# program's first line starts with one.
# ---------------------------------------------------------------------------
heredoc_tail_chains_command if {
	regex.match(
		`^['"][A-Za-z_][A-Za-z0-9_]*['"][[:space:]]*([0-9]*[<>]{1,2}&?[[:space:]]*[^[:space:]|;&(]+[[:space:]]*)*([|;&]|[0-9]*[<>]{1,2}&?[[:space:]]*\()`,
		proc_scan_heredoc_parts[1],
	)
}

# The tag of a quoted-tag heredoc (`<<'TAG'` or `<<"TAG"`), whose body is literal.
proc_scan_heredoc_tag := tag if {
	quote_parts := split(proc_scan_heredoc_parts[1], "'")
	count(quote_parts) >= 3
	regex.match(`^-? ?$`, quote_parts[0])
	tag := quote_parts[1]
	regex.match(`^[A-Za-z_][A-Za-z0-9_]*$`, tag)
}

proc_scan_heredoc_tag := tag if {
	quote_parts := split(proc_scan_heredoc_parts[1], `"`)
	count(quote_parts) >= 3
	regex.match(`^-? ?$`, quote_parts[0])
	tag := quote_parts[1]
	regex.match(`^[A-Za-z_][A-Za-z0-9_]*$`, tag)
}

# ---------------------------------------------------------------------------
# Text after the heredoc terminator is real shell. It is allowed only when inert
# (`echo "--- date ---"; date -u`): no `$`, backtick, `(`, `)`, `<`, `>` or `|`; every
# `;`/`&` statement headed by a word in `launcher_inert_heads` (no shell, wrapper or
# launcher); and no launcher name, which `launch_post_heredoc_region` judges.
# ---------------------------------------------------------------------------

proc_scan_heredoc_trailer := trailer if {
	terminator_parts := split(proc_scan_norm_command, concat("", [" ", proc_scan_heredoc_tag]))
	count(terminator_parts) == 2
	trailer := terminator_parts[1]
}

proc_scan_heredoc_trailer_inert if {
	proc_scan_heredoc_trailer == ""
}

proc_scan_heredoc_trailer_inert if {
	proc_scan_heredoc_trailer != ""
	not regex.match(`[$|()<>\x60]`, proc_scan_heredoc_trailer)
	not contains(lower(proc_scan_heredoc_trailer), "start_protected_game.exe")
	proc_scan_trailer_statement_count > 0
	proc_scan_trailer_inert_statement_count == proc_scan_trailer_statement_count
}

# Quotes and tabs to spaces, `&` to `;`, so `a && b` splits like `a; b`.
proc_scan_trailer_pieces := split(
	replace(replace(replace(replace(lower(proc_scan_heredoc_trailer), `"`, " "), "'", " "), "\t", " "), "&", ";"),
	";",
)

proc_scan_trailer_statement_count := count([idx |
	some idx, piece in proc_scan_trailer_pieces
	tokens := [token | some token in split(piece, " "); token != ""]
	count(tokens) > 0
])

proc_scan_trailer_inert_statement_count := count([idx |
	some idx, piece in proc_scan_trailer_pieces
	tokens := [token | some token in split(piece, " "); token != ""]
	count(tokens) > 0
	path_parts := split(tokens[0], "/")
	path_parts[count(path_parts) - 1] in launcher_inert_heads
])

proc_scan_python_shape if {
	count(proc_scan_heredoc_parts) == 2
	regex.match(`^(cd [^;|&()<>]+ && )?(/usr/bin/)?python3? - ?$`, proc_scan_heredoc_parts[0])
	not heredoc_tail_chains_command
	proc_scan_heredoc_trailer_inert
}

# The runtime preflight: a Steam pgrep, then the python /proc heredoc.
proc_scan_python_shape if {
	count(proc_scan_heredoc_parts) == 2
	regex.match(`^(/usr/bin/)?pgrep -x steam >/dev/null && echo steam-running \|\| echo steam-missing;? (/usr/bin/)?python3? - ?$`, proc_scan_heredoc_parts[0])
	not heredoc_tail_chains_command
	proc_scan_heredoc_trailer_inert
}

# Inline form: `python3 -c '<program>'` with nothing outside the quotes.
proc_scan_python_shape if {
	not contains(command, "<<")
	regex.match(`^[[:space:]]*(cd[[:space:]]+[^;|&()<>]+[[:space:]]+&&[[:space:]]+)?(?:/usr/bin/)?python3?[[:space:]]+-c[[:space:]]`, command)
	regex.match(`^[[:space:]]*(cd[[:space:]]+[^;|&()<>]+[[:space:]]+&&[[:space:]]+)?(?:/usr/bin/)?python3?[[:space:]]+-c[[:space:]]*$`, scrubbed_command)
}

# Quote-scrub of the full raw command, heredoc included.
detection_escapes_stripped := replace(replace(command, `\"`, ""), `\'`, "")

detection_double_parts := split(detection_escapes_stripped, `"`)

detection_outside_double := concat(" ", [detection_double_parts[idx] |
	some idx
	detection_double_parts[idx]
	idx % 2 == 0
])

detection_single_parts := split(detection_outside_double, "'")

detection_unquoted_command := lower(concat(" ", [detection_single_parts[idx] |
	some idx
	detection_single_parts[idx]
	idx % 2 == 0
]))

proc_scan_exec_markers := {
	"subprocess", "os.system", "system(", "popen", "spawn",
	"exec(", "execv", "execl", "eval(", "__import__", "importlib",
	"ctypes", "pexpect", "shell=", "startfile", "runpy",
	"multiprocessing", "sh -c", "wine", "proton",
	"steam -applaunch", "steam://", "xdg-open",
}

# Scanned against the RAW lowercased command, so quoting cannot hide them.
proc_scan_exec_marker if {
	some marker in proc_scan_exec_markers
	contains(lower(proc_scan_norm_command), marker)
}

# ---------------------------------------------------------------------------
# Structural "named only as data" exemption for read-only process detection, for a
# preflight with more statements than the whole-command shapes above allow.
#
# A launch needs the name as a shell word (shell quoting does not make a word data) or
# as an argv element of an exec call. Here every occurrence must be a nested literal,
# `'name'` inside "..." or "name" inside '...', which only an inline program's own
# literal can be. Quoted content sits at odd split indices, so the nested count must
# equal the total count.
#
# Also required: no `$(` or backtick (a substitution in the quoted program runs first);
# a `/proc` mention in the quoted text; no exec mechanism inside the quoted text; and no
# mention in other tool fields. Heredoc bodies have no enclosing quotes and never match.
# ---------------------------------------------------------------------------

launcher_named_only_as_nested_string_literal if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	not contains(lower(other_text), "start_protected_game.exe")
	launcher_mention_total > 0
	launcher_mention_nested == launcher_mention_total
	contains(mention_quoted_text, "/proc")
	not mention_quoted_exec_marker
}

# Escaped quotes removed so they cannot desync quote parity.
mention_scan_text := lower(replace(replace(proc_scan_norm_command, `\"`, ""), `\'`, ""))

# Double-quoted regions, joined by a newline so no match spans two of them.
mention_double_quoted_text := concat("\n", [segment |
	some idx, segment in split(mention_scan_text, `"`)
	idx % 2 == 1
])

mention_single_quoted_text := concat("\n", [segment |
	some idx, segment in split(mention_scan_text, "'")
	idx % 2 == 1
])

mention_quoted_text := concat("\n", [mention_double_quoted_text, mention_single_quoted_text])

launcher_mention_total := count(split(mention_scan_text, "start_protected_game.exe")) - 1

# A path-prefixed `'/opt/er/start_protected_game.exe'` never counts as nested.
launcher_mention_nested := nested_in_double + nested_in_single if {
	nested_in_double := count(split(mention_double_quoted_text, `'start_protected_game.exe'`)) - 1
	nested_in_single := count(split(mention_single_quoted_text, `"start_protected_game.exe"`)) - 1
}

mention_quoted_exec_marker if {
	some marker in proc_scan_exec_markers
	contains(mention_quoted_text, marker)
}

# ---------------------------------------------------------------------------
# The launcher named as data by a command that cannot execute it (a bd memory, a grep,
# a commit). This only ever silences the substring fallback; the command-position and
# executor-verb arms still deny. Every shape also requires no process-execution
# mechanism anywhere in the command.
#
#   (I) every occurrence is in a statement headed by a word in `launcher_inert_heads`,
#       matched on basename (`"$HOME/.local/bin/bd"` is `bd`). Statements split on `;`,
#       `&` and newlines; parentheses only separate tokens, so prose "(name)" stays in
#       its statement while `x; (wine <name>)` exposes `wine`.
#
#  (II) a single simple command headed by an inert word or an inline interpreter
#       (`python3 -c "print('... <name> ...')"`), every occurrence quoted. Shells are
#       absent from the head list, so `bash -c "'<name>'"` stays denied.
#
# (III) an interpreter program delivered by a quoted-tag heredoc; defined below
#       `launcher_inert_heads`.
#
# (I) and (II) also require: no `$(` or backtick, no heredoc, no `|` at all (so
# `echo <name> | sh` cannot pass), and no mention in other tool fields.
# ---------------------------------------------------------------------------

# (I) every occurrence is an argument of an inert (non-executing) command.
launcher_named_only_as_data if {
	launcher_data_command_shape
	launcher_data_naming_statement_count == launcher_mention_total
	launcher_data_inert_naming_count == launcher_data_naming_statement_count
}

# (II) a single simple command, every occurrence quoted.
launcher_named_only_as_data if {
	launcher_data_command_shape
	not regex.match(`[;|&()<>\x60\n\r]`, scrubbed_command)
	not contains(detection_unquoted_command, "start_protected_game.exe")
	launcher_data_head_allowed
}

# (III) a quoted-tag heredoc program naming the launcher only in string literals.
launcher_named_only_as_data if {
	launcher_heredoc_program_data
}

launcher_data_command_shape if {
	commands.is_tool(input, "Bash")
	not contains(command, "$(")
	not contains(command, "`")
	not contains(command, "<<")
	not contains(command, "|")
	not contains(lower(other_text), "start_protected_game.exe")
	launcher_mention_total > 0
	not launcher_data_exec_marker
}

# The launcher wrapper words (wine/proton/steam/xdg-open) are left out: prose about the
# rule names them, and a real wrapper invocation is caught as a statement head in (I)
# and (II) and by the executor-verb arms.
launcher_data_exec_marker if {
	some marker in proc_scan_exec_markers
	not marker in {"wine", "proton", "steam -applaunch", "steam://", "xdg-open"}
	contains(lower(proc_scan_norm_command), marker)
}

# Quotes folded to spaces so `"$HOME/.local/bin/bd" remember ...` heads with `bd`.
launcher_data_head_tokens := [token |
	some token in split(replace(replace(replace(lower(proc_scan_norm_command), `"`, " "), "'", " "), "\t", " "), " ")
	token != ""
]

launcher_data_head_basename := basename if {
	count(launcher_data_head_tokens) > 0
	parts := split(launcher_data_head_tokens[0], "/")
	basename := parts[count(parts) - 1]
}

launcher_data_head_allowed if {
	launcher_data_head_basename in launcher_inert_heads
}

launcher_data_head_allowed if {
	launcher_data_head_basename in launcher_inline_interpreter_heads
}

# Interpreters whose quoted argument is a program, not a command line.
launcher_inline_interpreter_heads := {"node", "perl", "python", "python3", "ruby"}

# Quote characters deleted, so a quoted argument survives for the statement-head read.
launcher_data_unquoted := lower(replace(replace(replace(replace(proc_scan_norm_command, `\"`, ""), `\'`, ""), `"`, ""), "'", ""))

# Separators normalized to `;`; parentheses are not separators here.
launcher_data_statement_text := replace(replace(replace(launcher_data_unquoted, "&", ";"), "\n", ";"), "\r", ";")

launcher_data_pieces := split(launcher_data_statement_text, "start_protected_game.exe")

# The statement naming each occurrence; an array, so identical statements count twice.
launcher_data_naming_statements := [statement |
	some idx
	piece := launcher_data_pieces[idx]
	idx < count(launcher_data_pieces) - 1
	statements := split(piece, ";")
	statement := statements[count(statements) - 1]
]

launcher_data_naming_statement_count := count(launcher_data_naming_statements)

launcher_data_inert_naming_count := count([1 |
	some idx
	statement := launcher_data_naming_statements[idx]
	cleaned := replace(replace(replace(replace(replace(replace(statement, "\t", " "), "(", " "), ")", " "), "[", " "), "]", " "), ",", " ")
	tokens := [token |
		some token in split(cleaned, " ")
		token != ""
	]
	count(tokens) > 0
	path_parts := split(tokens[0], "/")
	path_parts[count(path_parts) - 1] in launcher_inert_heads
])

# Commands that record, print, search or measure their arguments and never execute
# them (basenames). No interpreter, shell, wrapper or repo script. `sed`/`awk` can shell
# out via `system(`, which is an exec marker the shape check refuses.
launcher_inert_heads := {
	"awk", "basename", "bd", "cat", "cmp", "column", "comm", "cut", "date",
	"diff", "dirname", "echo", "false", "file", "fold", "gh", "git", "grep",
	"head", "jq", "ls", "md5sum", "mkdir", "nl", "od", "printf", "readlink",
	"realpath", "rg", "rtk", "sed", "sha1sum", "sha256sum", "sort", "stat",
	"strings", "tail", "tee", "touch", "tr", "true", "uniq", "wc", "xxd",
}

# ---------------------------------------------------------------------------
# (III) The launcher named as data inside a heredoc-delivered interpreter program: an
# edit of a repo file whose text names the launcher (refusal logic and safety docs do).
#
#   * one interpreter invocation reading a quoted-tag heredoc (`<<'PY'`), so the body
#     is literal and may hold backticks and `$(`; the region before `<<` may not;
#   * an inert trailer after the terminator, if any;
#   * every occurrence inside a quoted string literal of the raw command;
#   * no process-execution mechanism at all, the wrapper words included, since a
#     heredoc body gets no statement-head analysis; and
#   * no dynamic lookup that could reassemble an exec call (`getattr(os, 'sy' + 'stem')`).
#
# The `/proc` mention of the detection exemption is not required: it is a scoping
# heuristic, not a safety property.
# ---------------------------------------------------------------------------

launcher_heredoc_program_data if {
	commands.is_tool(input, "Bash")
	launcher_heredoc_program_shape
	launcher_mention_total > 0
	not contains(detection_unquoted_command, "start_protected_game.exe")
	not contains(lower(other_text), "start_protected_game.exe")
	not proc_scan_exec_marker
	not launcher_dynamic_dispatch_marker
}

# One heredoc after an optional `cd` (no `(` or backtick in it) and the interpreter.
launcher_heredoc_program_shape if {
	count(proc_scan_heredoc_parts) == 2
	regex.match(`^(cd [^;|&()<>\x60]+ && )?(/usr/bin/)?python3? - ?$`, proc_scan_heredoc_parts[0])
	not heredoc_tail_chains_command
	proc_scan_heredoc_trailer_inert
}

# `os.system` split and rejoined by `getattr`/`globals()` matches no exec marker.
launcher_dynamic_dispatch_markers := {
	"getattr", "__getattribute__", "globals(", "locals(", "vars(",
	"builtins", "__dict__",
}

launcher_dynamic_dispatch_marker if {
	some marker in launcher_dynamic_dispatch_markers
	contains(lower(proc_scan_norm_command), marker)
}

# Python shelling out to exact `pgrep -x` (the runtime preflight): exactly one
# subprocess.run, the pgrep call, and no other execution or launch marker.
pgrep_subprocess_detection_command if {
	commands.is_tool(input, "Bash")
	pgrep_subprocess_python_shape
	not contains(command, "$(")
	not contains(command, "`")
	not contains(lower(other_text), "start_protected_game.exe")
	not contains(detection_unquoted_command, "start_protected_game.exe")
	count(split(lower(proc_scan_norm_command), "start_protected_game.exe")) == 2
	count(split(lower(proc_scan_norm_command), "subprocess.run")) == 2
	regex.match(`(?i)subprocess\.run[[:space:]]*\([[:space:]]*\[[^\]]*['"]pgrep['"][^\]]*['"]-x['"][^\]]*\]`, proc_scan_norm_command)
	not pgrep_subprocess_forbidden_marker
}

pgrep_subprocess_python_shape if {
	proc_scan_python_shape
}

# A Steam pgrep, then the python heredoc.
pgrep_subprocess_python_shape if {
	count(proc_scan_heredoc_parts) == 2
	regex.match(`^(/usr/bin/)?pgrep -x steam >/dev/null && echo steam-running \|\| echo steam-missing;? (/usr/bin/)?python3? - ?$`, proc_scan_heredoc_parts[0])
	not heredoc_tail_chains_command
	terminator_parts := split(proc_scan_norm_command, concat("", [" ", proc_scan_heredoc_tag]))
	count(terminator_parts) == 2
	terminator_parts[1] == ""
}

# A `sleep`, then the python heredoc.
pgrep_subprocess_python_shape if {
	count(proc_scan_heredoc_parts) == 2
	regex.match(`^(/usr/bin/)?sleep [0-9]+(\.[0-9]+)?; (/usr/bin/)?python3? - ?$`, proc_scan_heredoc_parts[0])
	not heredoc_tail_chains_command
	terminator_parts := split(proc_scan_norm_command, concat("", [" ", proc_scan_heredoc_tag]))
	count(terminator_parts) == 2
	terminator_parts[1] == ""
}

pgrep_subprocess_forbidden_marker if {
	some marker in {
		"os.system", "system(", "popen", "spawn", "exec(", "execv",
		"execl", "eval(", "__import__", "importlib", "ctypes", "pexpect",
		"shell=", "shell =", "startfile", "runpy", "multiprocessing",
		" sh -c", "bash -c", "wine", "proton", "steam -applaunch",
		"steam://", "xdg-open", "/start_protected_game.exe",
	}
	contains(lower(proc_scan_norm_command), marker)
}

