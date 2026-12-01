# METADATA
# scope: package
# title: Refuse input injection that names no target window
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-BLOCK-UNTARGETED-INPUT
#   description: >-
#     Refuse wtype / ydotool, and xdotool input verbs without --window, from
#     agent Bash commands. These deliver to whatever window currently holds
#     focus, so on 2026-09-09 two F3 presses meant for Elden Ring landed in the
#     application the user was actually playing. Injection that names its
#     target window is allowed; read-only xdotool queries are untouched.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
package cupcake.policies.claude.block_compositor_input_injection

import rego.v1

import data.cupcake.system.commands

# Untargeted input goes wherever focus is. Measured 2026-09-09 with `scripts/frida/keystate-probe.js`
# while the game polled `GetAsyncKeyState` ~46 times a second: `wtype -k F3`, `xdotool key F3` and
# `ydotool key 61:1 61:0` produced zero down events in Elden Ring, and two reached another
# application. Checking focus first is no fix: `hyprctl activewindow` and `xdotool getwindowfocus`
# disagreed within the same minute, and focus can move between check and press.
#
# A press must name what it is aimed at. Three forms do:
#   * `xdotool key --window <id> ...`, which addresses one X window;
#   * a Frida `Interceptor` on `user32!GetAsyncKeyState` returning 0x8001 for the vkey, which
#     addresses the process and drives the DLL's real poll, edge latch and handler;
#   * the input harness's `inputmgr+0x90+eventId` keystate write, for a native game binding.
#
# `wtype` (Wayland virtual keyboard) and `ydotool` (uinput) have no target parameter at all.

command := object.get(input.tool_input, "command", "")

# --- command position ---------------------------------------------------------
#
# A program runs only where a shell would run it, so this looks only at the command slot of each
# text the command executes, as `commands.rego` decomposes it: quoted operands stay operands, a
# `bash -c '...'` payload is a text of its own, and a heredoc body no shell reads is data. A
# Python string, variable or grep pattern that names the tool presses nothing. Not seen: an
# interpreter spawning the tool from its own code (`os.system(...)` inside `python3 -c`).

# The bare `wtype`/`ydotool` name is the token; for `xdotool` only its input verbs (`search`,
# `getactivewindow`, `getwindowclassname` identify a window and stay allowed).
focus_addressed_tools := {"wtype", "ydotool"}

xdotool_input_verbs := {
	"key", "keydown", "keyup", "type", "click",
	"mousedown", "mouseup", "mousemove", "mousemove_relative",
}

# Each executed text as words. A newline, a backtick and `)` each end the command before them
# here, so they are spelled as `;` first (`$(<tool>)` leaves the tool name bare).
executed_words contains words if {
	some text in commands.input_executed_texts
	words := commands.command_slot_words(separators_spelled(text))
}

separators_spelled(text) := replace(replace(replace(replace(text, "\n", ";"), "\r", ";"), "`", ";"), ")", ";")

# Spans once per text, and the cheap tests first: a long body naming the tool hundreds of times
# would otherwise rescan the word list for each one (see `commands.data_heredoc_spans`).
injection_detected if {
	some words in executed_words
	spans := commands.data_heredoc_spans(words)
	some index, word in words
	untargeted_press_at(words, index, word)
	not commands.index_inside(spans, index)
	in_command_slot(words, index)
}

untargeted_press_at(words, index, word) if {
	some tool in focus_addressed_tools
	contains(word, tool)
	program_name(word) == tool
}

untargeted_press_at(words, index, word) if {
	contains(word, "xdotool")
	program_name(word) == "xdotool"
	words[index + 1] in xdotool_input_verbs
	not targets_a_window(words, index)
}

# The last path component, with one pair of enclosing quotes removed, so `/usr/bin/<tool>`,
# `"$HOME/bin/<tool>"` and `'<tool>'` all name the tool while `<tool>-notes.sh`,
# `<tool>_table.json` and `self.<tool>` do not.
program_name(word) := name if {
	parts := split(unenclosed(word), "/")
	name := parts[count(parts) - 1]
}

unenclosed(word) := substring(word, 1, count(word) - 2) if {
	count(word) > 2
	some quote in {"'", `"`}
	startswith(word, quote)
	endswith(word, quote)
} else := word

# `--window` counts only between the `xdotool` and the end of that command, so a targeted press
# beside an untargeted one does not let both through.
targets_a_window(words, index) if {
	ends := [position |
		some position, word in words
		position > index
		word == commands.command_slot_separator
	]
	end := min(array.concat(ends, [count(words)]))
	some position, word in words
	position > index
	position < end
	window_option(word)
}

window_option("--window")

window_option(word) if startswith(word, "--window=")

# The shared test, widened (which can only deny more) for wrappers the shared set does not hold.
in_command_slot(words, index) if {
	start := commands.command_slot_start(words, index)
	count([position |
		some position, _ in words
		position >= start
		position < index
		not slot_wrapper(words, position)
	]) == 0
}

slot_wrapper(words, position) if commands.command_slot_wrapper_at(words, position)

slot_wrapper(words, position) if words[position] in extra_slot_wrappers

# `NAME=value` with any value, including a path, which the shared rule declines.
slot_wrapper(words, position) if regex.match(`^[A-Za-z_][A-Za-z0-9_]*=`, words[position])

# The value of a wrapper's own option: `sudo -u root <tool>`, `xargs -I {} <tool>`.
slot_wrapper(words, position) if {
	position > 1
	start := commands.command_slot_start(words, position)
	some wrapper_position, wrapper in words
	wrapper_position >= start
	wrapper_position < position - 1
	words[position - 1] in wrapper_valued_options[wrapper]
}

extra_slot_wrappers := {"{", "!", "if", "elif", "while", "until", "time", "xargs", "doas", "watch"}

wrapper_valued_options := {
	"sudo": {"-u", "-g", "-U", "-C", "-h", "-p", "-r", "-t", "-D", "-R"},
	"doas": {"-u", "-C"},
	"xargs": {"-I", "-n", "-P", "-L", "-s", "-d", "-E", "-a"},
	"timeout": {"-s", "-k"},
}

# --- text-recording commands -------------------------------------------------
#
# In a `bd` memory or a `git commit` the tool may be named only inside quotes; a bare name there
# still denies.

injection_detected if {
	text_recording_command
	tokens := [token | some token in split(unquoted_command, " "); token != ""]
	some index, token in tokens
	recorded_tool_name(tokens, index)
}

recorded_tool_name(tokens, index) if program_name(tokens[index]) in focus_addressed_tools

recorded_tool_name(tokens, index) if {
	program_name(tokens[index]) == "xdotool"
	tokens[index + 1] in xdotool_input_verbs
}

text_recording_command if {
	regex.match(`^[[:space:]]*((\$HOME|\$\{HOME\}|~|/home/[[:alnum:]._-]+|/root|/Users/[[:alnum:]._-]+)/\.local/bin/)?bd[[:space:]]+(create|update|comment|comments|remember|close)([[:space:]]|$)`, command)
}

text_recording_command if {
	regex.match(`^[[:space:]]*(command[[:space:]]+)?git[[:space:]]+commit([[:space:]]|$)`, command)
}

# Keep only the text outside quoted spans: escaped quotes first, then double, then single.
escapes_stripped := replace(replace(command, `\"`, ""), `\'`, "")

double_parts := split(escapes_stripped, `"`)

outside_double := concat(" ", [double_parts[idx] |
	some idx
	double_parts[idx]
	idx % 2 == 0
])

single_parts := split(outside_double, "'")

unquoted_command := concat(" ", [single_parts[idx] |
	some idx
	single_parts[idx]
	idx % 2 == 0
])

block_reason := concat("", [
	"This press names no target window, so it goes wherever focus is. On 2026-09-09 that put two ",
	"F3 presses into an unrelated application while Elden Ring sat unfocused, and a probe measured ",
	"ZERO of them reaching the game. Checking focus first does not fix it: hyprctl and the X ",
	"server disagreed about focus in the same minute, and focus can move between the check and ",
	"the press. Name the target instead: `xdotool key --window <id> ...` for an X window, a Frida ",
	"Interceptor on user32!GetAsyncKeyState returning 0x8001 for the vkey (see ",
	"scripts/frida/f3-toggle-drive.js) for an OS-level hotkey, or the input harness's ",
	"inputmgr+0x90 keystate write for a native game binding. wtype and ydotool have no target ",
	"parameter at all. Read-only xdotool queries are not blocked.",
])

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	injection_detected

	decision := {
		"rule_id": "ER-EFFECTS-BLOCK-UNTARGETED-INPUT",
		"severity": "HIGH",
		"reason": concat("", [block_reason, "\n\nSource: ", command]),
	}
}
