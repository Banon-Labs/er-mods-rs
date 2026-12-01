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

# The defect is untargeted input, not input.
#
# Measured 2026-09-09 with `scripts/frida/keystate-probe.js` while the game polled
# `GetAsyncKeyState` ~46 times a second and `GetForegroundWindow` was never null: `wtype -k F3`,
# `xdotool key F3` and `ydotool key 61:1 61:0` produced zero down events in Elden Ring. Two of
# them were delivered to an unrelated application instead, because a focus-addressed press goes
# wherever focus is -- and Elden Ring was mapped, fullscreen and unfocused on another workspace.
#
# "Check focus first, then press" is not the fix and must not be offered as one: `hyprctl
# activewindow` reported `steam_app_1245620` in the same minute `xdotool getwindowfocus` reported
# a different application, and focus can move between the check and the press regardless.
#
# So the rule is that the press must name what it is aimed at. Three forms do:
#   * `xdotool key --window <id> ...`, which addresses one X window;
#   * a Frida `Interceptor` on `user32!GetAsyncKeyState` returning 0x8001 for the vkey, which
#     addresses the process and drives the DLL's real poll, edge latch and handler;
#   * the input harness's `inputmgr+0x90+eventId` keystate write, for a native game binding.
#
# `wtype` and `ydotool` have no target parameter at all -- wtype speaks the Wayland
# virtual-keyboard protocol and ydotool writes a uinput device, and both land on the focused
# surface by construction -- so there is no targeted form of them to allow.
#
# See bd never-inject-keys-at-the-compositor-it-hits-the-focused-app-2026-09-09.

command := object.get(input.tool_input, "command", "")

# --- command position (2026-10-14) -------------------------------------------
#
# The first version matched the tool name after any space or quote, so it fired on text that
# presses nothing. Two live denials in one session: a Python read of a transcript whose string
# literal held the tool name, and a Python script whose weapon-type variable had the same name.
# A grep for the name, a heredoc that writes a script mentioning it, and `print(<name>)` all
# matched the same way.
#
# A program runs only where a shell would run it, so that is the only place this looks: the
# command slot of each text the command executes, as `commands.rego` decomposes it. Quoted
# operands stay operands, a `bash -c '...'` payload becomes a text of its own, and a heredoc body
# no shell reads is data.
#
# What this cannot see, stated rather than hidden: an interpreter that spawns the tool from its
# own code (`os.system(...)` inside `python3 -c`). That is a different language's command
# position, and reading every quoted string as one is the false positive this replaces.

# `wtype` and `ydotool` exist only to synthesise focus-addressed input, so the bare tool name is
# the token. `xdotool` also answers read-only questions, so only its input-generating verbs are
# named -- `xdotool search`, `getactivewindow` and `getwindowclassname` are how a window is
# identified in the first place and stay allowed.
focus_addressed_tools := {"wtype", "ydotool"}

xdotool_input_verbs := {
	"key", "keydown", "keyup", "type", "click",
	"mousedown", "mouseup", "mousemove", "mousemove_relative",
}

# Each executed text as words. Three separators the shared tokeniser does not split on are
# spelled as `;` first, because each one ends the command before it here: a newline (the opa
# shape of a multi-line command, which the hook shim rewrites to `; ` in production), a backtick
# (substitution executes, and `scan_text` already falls back to the raw text when one is
# present), and `)` (so `$(<tool>)` leaves the tool name bare).
executed_words contains words if {
	some text in commands.input_executed_texts
	words := commands.command_slot_words(separators_spelled(text))
}

separators_spelled(text) := replace(replace(replace(replace(text, "\n", ";"), "\r", ";"), "`", ";"), ")", ";")

# The spans are computed once per text, before the words are walked, for the reason
# `commands.data_heredoc_spans` records: computed per candidate, a long body naming the tool
# hundreds of times rescans the word list for each one. The cheap tests run first for the same
# reason -- a substring test, then the span lookup, and only then the command-slot walk.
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

# `--window` has to belong to the press it targets: it is looked for between the `xdotool` and
# the end of that command. It used to count from anywhere in the text, so a targeted press beside
# an untargeted one let both through.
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

# The shared test, widened for the shapes the old regex caught and the shared wrapper set does
# not hold. Widening can only deny more, never less.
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
# A `bd` memory or a `git commit` names these tools in prose, and the first version admitted
# that only when the name was quoted. The command-slot test above admits it either way, since
# such a word is an operand; this keeps the old contract for those two commands so a bare name
# there still reads as a mistake to fix rather than a note to record.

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
