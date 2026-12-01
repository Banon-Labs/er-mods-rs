# METADATA
# scope: package
# title: A teardown must relaunch in the same command
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-TEARDOWN-MUST-RELAUNCH
#   description: >-
#     Hard block on a Bash command that runs `scripts/er-teardown.py` without
#     launching again in the same command. Teardown belongs immediately before a
#     launch and nowhere else. Stapled to the front of a build it reads as launch
#     hygiene and is actually a kill: on 2026-09-12 it ended run
#     br-20260912-204637-08ba while the user was driving it, one line after that
#     run logged the placement fix they were inspecting, for a rebuild nobody had
#     asked for yet. `--status`, `--help` and `-h` are read-only and always allowed.
#
#     The rule is deliberately not "ask whether a run is live". The agent cannot
#     see whether a person is looking at the screen, and a memory saying "never
#     tear down a run the user is touching" did not stop it. Requiring the launch
#     in the same command makes the failure mode unreachable: the worst outcome
#     becomes a restarted game rather than no game.
#
#     Five standalone forms are excused: one after a proven measurement, one whose
#     `--reason=invalid-run-<token>` declares the run invalid, which AGENTS.md obliges the
#     agent to stop, one whose `--reason=stamped-<token>` ends the run that stamped the
#     commit its branch is about to push, once the `stamped_run` signal proves the stamp landed,
#     one whose `--reason=push-<token>` follows the user's own `authorize <sha>` reply, and one
#     the user's last typed message asked for, once the `user_asked_teardown` signal reads it.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
#     required_signals: ["frida_evidence", "stamped_run", "push_teardown", "user_asked_teardown"]
package cupcake.policies.claude.teardown_must_relaunch

import rego.v1

import data.cupcake.system.commands

tool_command := object.get(input.tool_input, "command", "")

# The texts this command hands to a shell, so a commit message or bd issue naming the script is
# prose, not a teardown.
executed_texts := commands.input_executed_texts

# Whitespace-normalized, so a command written across lines matches the same way in
# the live engine (which collapses whitespace) and under `opa test` (which does not).
norm_command_for(cmd) := concat(" ", [word |
	some word in split(replace(replace(replace(cmd, "\t", " "), "\r", " "), "\n", " "), " ")
	word != ""
])

# Every rule below works on tokens, never `regex.match`. Written as regexes they passed `opa test`
# and crashed the engine:
#
#     memory fault at wasm address 0x1d24804 in linear memory of size 0x1c0000:
#     wasm trap: out of bounds memory access
#
# in `re2::Regexp::Decref` <- `re2::RE2::~RE2` <- `reuse(re2::RE2*)` <- `opa_regex_match`: OPA's
# compiled-regex cache hands back freed memory once the rulebook compiles too many distinct
# regexes. A crashed evaluation returns `{}`, silencing every policy. Only
# `scripts/test-cupcake-policies.py`, which drives the real runtime, catches this.

# A token naming one of the two teardown scripts, by suffix: splitting every token and indexing
# its last component aborted the wasm evaluator on a long command.
token_names_teardown(tok) if {
	tok == "er-teardown.py"
}

token_names_teardown(tok) if {
	endswith(tok, "/er-teardown.py")
}

token_names_run_branch(tok) if {
	tok == "er-run-branch.py"
}

token_names_run_branch(tok) if {
	endswith(tok, "/er-run-branch.py")
}

# `~/Elden/launch.sh` is the user's own launcher; `er-run-gamescope.sh` runs `er-run-branch.py`
# inside gamescope's nested X server, so the game boots while the host Xwayland is at its client
# ceiling.
token_names_user_launcher(tok) if {
	endswith(tok, "Elden/launch.sh")
}

token_names_user_launcher(tok) if {
	tok == "er-run-gamescope.sh"
}

token_names_user_launcher(tok) if {
	endswith(tok, "/er-run-gamescope.sh")
}

# A teardown that kills something: the script in a command slot, its own next word not a
# read-only flag. Per invocation, so `er-teardown.py --status; er-teardown.py` still kills.
killing_teardown if {
	some text in executed_texts
	words := commands.command_slot_words(text)
	some index, word in words
	token_names_teardown(word)
	# Behind an exec launcher too (`chrt --idle 0 python3 scripts/er-teardown.py`); see "Exec
	# launchers" in `.cupcake/system/commands.rego`.
	commands.launched_word_in_command_slot(words, index)
	not next_word(words, index) in read_only_flags
}

# Flags that make the script kill nothing: `--status` reports; argparse exits on `--help`/`-h`
# before any teardown code; `--selftest` returns before the status and teardown branches and
# signals only children it spawned.
read_only_flags := {"--status", "--help", "-h", "--selftest"}

# The word after `index`, or "" at the end: a bare `words[index + 1]` would be undefined there
# and take the rule with it.
next_word(words, index) := word if {
	index + 1 < count(words)
	word := words[index + 1]
} else := ""

# Any invocation of the teardown script, with or without a path prefix, `--status` included.
runs_teardown if {
	some text in executed_texts
	words := commands.command_slot_words(text)
	some index, word in words
	token_names_teardown(word)
	commands.launched_word_in_command_slot(words, index)
}

invokes_run_branch if {
	some text in executed_texts
	words := commands.command_slot_words(text)
	some index, word in words
	token_names_run_branch(word)
	commands.launched_word_in_command_slot(words, index)
}

invokes_user_launcher if {
	some text in executed_texts
	words := commands.command_slot_words(text)
	some index, word in words
	token_names_user_launcher(word)
	commands.launched_word_in_command_slot(words, index)
}

# The relaunch that has to ride along. `er-run-branch.py` is the sanctioned
# launcher in this repo; `~/Elden/launch.sh` and `er-run-gamescope.sh` are accepted too.
relaunches if {
	invokes_run_branch
}

relaunches if {
	invokes_user_launcher
}

# A dry run launches nothing. Per segment: only the launch's own `--dry-run` counts.
dry_run if {
	some text in executed_texts
	some segment in commands.shell_segments(text)
	contains(segment, "er-run-branch.py")
	contains(segment, "--dry-run")
}

signals := object.get(input, "signals", {})
raw_evidence := object.get(signals, "frida_evidence", "")

evidence := raw_evidence if {
	is_string(raw_evidence)
}

evidence := "" if {
	not is_string(raw_evidence)
}

measurement_proven if {
	startswith(evidence, "PROVEN")
}

# A standalone teardown is allowed after the run produced its measurement (measure, end the run,
# edit, as the live-source-edit guard demands). Without the evidence it stays blocked.
standalone_segments_for(cmd) := split(replace(norm_command_for(cmd), "|", ";"), ";")

teardown_alone_after_measurement if {
	measurement_proven
	segments := [segment |
		some segment in standalone_segments_for(tool_command())
		norm_command_for(segment) != ""
	]
	non_cd := [segment |
		some segment in segments
		not cd_segment(segment)
	]
	count(non_cd) == 1
	teardown_segment_alone(non_cd[0])
}

# A run declared invalid (a required patch did not apply, the wrong build loaded) has no
# measurement and must be stopped. `--reason=invalid-run-<one-token>`, recorded in
# `er-run-outcome.txt`: one teardown segment, no chained work, plus at most an output trim
# (`| tail -<n>` / `| head -<n>`).
invalid_run_reason_prefix := "--reason=invalid-run-"

teardown_alone_declaring_invalid_run if {
	teardown_alone_declaring_allowing(invalid_run_reason_prefix, invalid_run_extra_flags)
}

# Ending the run that stamped the commit about to be pushed: `scripts/check.sh` (pre-push) exits 2
# while a game is up. `--reason=stamped-<one-token>`, shaped like the invalid-run form, and only
# when the `stamped_run` signal reads `PROVEN`: `scripts/cupcake_stamped_run.py` prints it when the
# newest `br-*` run is up, launched on a branch some checkout holds, its log carries a
# `build git=` stamp on that branch, and that checkout's `scripts/check-runtime-evidence.sh` passes
# for the tip on this run's evidence.
stamped_reason_prefix := "--reason=stamped-"

raw_stamped_run := object.get(signals, "stamped_run", "")

stamped_run := raw_stamped_run if {
	is_string(raw_stamped_run)
}

stamped_run := "" if {
	not is_string(raw_stamped_run)
}

stamp_proven if {
	startswith(stamped_run, "PROVEN ")
}

teardown_alone_after_stamping_run if {
	stamp_proven
	teardown_alone_declaring(stamped_reason_prefix)
}

# A teardown the user's push authorization pays for (user directive 2026-10-22: "to authorize a
# push sha is to authorize a teardown"), whatever the run was for. `--reason=push-<one-token>`,
# shaped like the forms above, only when the `push_teardown` signal reads `AUTHORIZED`:
# `scripts/cupcake_push_teardown.py` prints it when the user's last message is exactly
# `authorize <sha>`, the sha is a pushable local branch tip, and that reply has paid for no push.
push_reason_prefix := "--reason=push-"

raw_push_teardown := object.get(signals, "push_teardown", "")

push_teardown := raw_push_teardown if {
	is_string(raw_push_teardown)
}

push_teardown := "" if {
	not is_string(raw_push_teardown)
}

teardown_alone_for_authorized_push if {
	startswith(push_teardown, "AUTHORIZED\t")
	teardown_alone_declaring(push_reason_prefix)
}

push_teardown_note := concat("", ["\n\n`push_teardown` signal: ", push_teardown]) if {
	push_teardown != ""
} else := ""

# A standalone teardown the user asked for. Refused 2026-10-16: the user typed "do I need to keep
# the game up? If no, close it", the agent ran `er-teardown.py --reason=user-asked-close` as the
# whole command, and this guard denied it for want of a Frida measurement -- on a run launched to
# produce pre-push runtime evidence, which no Frida session was ever going to measure. The agent
# could not obey a direct order to close the game and had to hand the user a command instead.
#
# The guard exists because the agent cannot see whether a person is using the game. When the person
# says to close it, that question is answered by the only one who can answer it. The signal reads
# the user's last typed message through the same transcript chain walk the push authorization uses
# (`scripts/cupcake_user_asked_teardown.py`), so the agent cannot manufacture the request, and it
# never answers `ASKED` for a subagent. Only the whole-command shape is excused, with any one-token
# reason: a teardown stapled to a build still denies, whatever the user said.
raw_user_asked := object.get(signals, "user_asked_teardown", "")

user_asked_for_teardown if {
	is_string(raw_user_asked)
	startswith(raw_user_asked, "ASKED\t")
}

teardown_alone_on_user_request if {
	user_asked_for_teardown
	lone_teardown_segment != ""
}

# The whole command is one teardown segment declaring `prefix`, optionally behind a `cd` and
# followed by an output trim.
teardown_alone_declaring(prefix) if {
	declares_reason(lone_teardown_segment, prefix)
}

# The one segment of a command that is a teardown and nothing else, when a `cd` and an output trim
# are all that ride along with it; undefined for any other command. Shared by the stamped, push and
# user-asked forms; the measured one predates the trim admission and is left as it was, and the
# invalid-run one admits extra flags through `teardown_alone_declaring_allowing`.
lone_teardown_segment := non_cd[0] if {
	non_cd := [segment |
		some segment in standalone_segments_for(tool_command())
		norm_command_for(segment) != ""
		not cd_segment(segment)
		not output_trim_segment(segment)
	]
	count(non_cd) == 1
	teardown_segment_alone(non_cd[0])
}

# `teardown_alone_declaring`, with `extra_flags` admitted as words of the teardown segment.
teardown_alone_declaring_allowing(prefix, extra_flags) if {
	non_cd := [segment |
		some segment in standalone_segments_for(tool_command())
		norm_command_for(segment) != ""
		not cd_segment(segment)
		not output_trim_segment(segment)
	]
	count(non_cd) == 1
	teardown_segment_alone_allowing(non_cd[0], extra_flags)
	declares_reason(non_cd[0], prefix)
}

# `--walked` overrides er-teardown.py's own refusal to kill a wedged game whose threads were never
# walked, and an invalid run can be exactly that. Refused 2026-10-17 on `er-teardown.py --walked
# --reason=invalid-run-unsupported-bmp-dll 2>&1 | tail -4`: a husk at 0 cpu ticks with a known
# cause (a bettermultiplayer.dll built for 2.7.0.x loaded into 2.7.1.0), a kill the user ordered,
# and no stall walk possible because the frida server was stale. The flag changes what the script
# does, not what else the command does, so it is admitted for the invalid-run form only; the
# measured, stamped and push forms still count it as trailing work.
invalid_run_extra_flags := {"--walked"}

declares_reason(segment, prefix) if {
	some tok in split(norm_command_for(segment), " ")
	startswith(tok, prefix)
	count(tok) > count(prefix)
}

# What the signal answered, for the denial. It prints only for a command naming the stamped form,
# so this is empty for every other teardown.
stamped_run_note := concat("", ["\n\n`stamped_run` signal: ", stamped_run]) if {
	stamped_run != ""
} else := ""

# `tail -3`, `head -15`: exactly two words, the second a dash and digits. Spelled without a regex
# for the engine-crash reason recorded at the top of this file.
output_trim_segment(segment) if {
	words := [tok |
		some tok in split(norm_command_for(segment), " ")
		tok != ""
	]
	count(words) == 2
	words[0] in {"tail", "head"}
	startswith(words[1], "-")
	count(words[1]) > 1
	trim(substring(words[1], 1, -1), "0123456789") == ""
}

cd_segment(segment) if {
	words := [tok |
		some tok in split(norm_command_for(segment), " ")
		tok != ""
	]
	count(words) == 2
	words[0] == "cd"
}

# Per segment: the segment's only unexcused word is the script itself. (`killing_teardown`
# already rules out a teardown that is only prose.)
teardown_segment_alone(segment) if {
	teardown_segment_alone_allowing(segment, set())
}

teardown_segment_alone_allowing(segment, extra_flags) if {
	contains(segment, "er-teardown.py")
	words := [tok |
		some tok in split(norm_command_for(segment), " ")
		tok != ""
	]
	rest := [words[i] |
		some i, _ in words
		not cd_word(words[i])
		not cd_value_at(words, i)
		not interpreter_word(words[i])
		not redirect_word(words[i])
		not reason_word(words, words[i])
		not reason_value_at(words, i)
		not words[i] in extra_flags
	]
	count(rest) == 1
	token_names_teardown(rest[0])
}

cd_word(tok) if {
	tok == "cd"
}

cd_value_at(words, i) if {
	i > 0
	words[i - 1] == "cd"
}

interpreter_word(tok) if {
	tok in {"python", "python3"}
}

redirect_word(tok) if {
	contains(tok, ">")
}

redirect_word(tok) if {
	startswith(tok, "/dev/")
}

reason_word(_, tok) if {
	tok == "--reason"
}

reason_word(_, tok) if {
	startswith(tok, "--reason=")
}

reason_value_at(words, i) if {
	i > 0
	words[i - 1] == "--reason"
}

block_reason := "🧁 Cupcake blocked a teardown that does not relaunch. `scripts/er-teardown.py` belongs immediately before a launch and nowhere else -- stapled to the front of a build it reads as hygiene and is actually a kill. On 2026-09-12 exactly that ended run br-20260912-204637-08ba while the user was driving it, one line after the run logged the fix they were inspecting. Put the launch in the SAME command:\n\n    python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py > /dev/null 2>&1; python3 /home/banon/projects/er-mods-rs/scripts/er-run-branch.py --with <pkg> ...\n\nBuild FIRST, in its own command, then tear down and relaunch together -- the build does not need the game stopped. `--status`, `--selftest`, `--help` and `-h` are read-only and always allowed. A `--dry-run` launch does not count: it stages nothing and still leaves the user with no game.\n\nA teardown that is the WHOLE command is allowed once this run has produced the measurement that justified having the game up -- the `frida_evidence` signal has to read `PROVEN`, the same evidence the live-source-edit guard demands before an edit. That is also the form to hand the user when they ask for one:\n\n    python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py --reason=<one-token-why>\n\nA run that has become INVALID needs no measurement, and stopping it is an obligation, not an option: AGENTS.md (\"Elden Ring Runtime Probe Hygiene\") says that when structured evidence shows a required DLL/runtime patch did not apply, the wrong build is loaded, or the test state cannot answer the user's question, the agent must stop the agent-launched run before continuing implementation. Declare it in the reason, as the whole command (a trailing `| tail -<n>` or `| head -<n>` is allowed):\n\n    python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py --reason=invalid-run-<one-token-why>\n\nA run launched to stamp a commit for its push has to end before that push, because `scripts/check.sh`, which the pre-push hook runs, refuses while the game is up. Once its stamp is in, end it as the whole command, with the same trim allowed:\n\n    python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py --reason=stamped-<one-token-why>\n\nThat form needs the `stamped_run` signal to read `PROVEN`: the newest `br-*` run is up, it was launched on a branch some checkout holds, its own log opens with a `build git=` line on that branch, and that checkout's `scripts/check-runtime-evidence.sh` passes for the tip on this run's evidence. Its answer is quoted below when it was asked.\n\nA push the user authorized needs the game closed too, whatever the run was for. When the user's last message is exactly `authorize <sha>` for a branch tip whose push is still waiting, end it as the whole command, with the same trim allowed:\n\n    python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py --reason=push-<one-token-why>\n\nThat form needs the `push_teardown` signal to read `AUTHORIZED`.\n\nThe same whole-command form, with any one-token reason, is also allowed when the user's last typed message asks to close, quit, kill or tear down the game: the `user_asked_teardown` signal has to read `ASKED`. It never excuses a teardown chained with other work.\n\nSpell it absolutely there. The user's shell is not in the repo root, so `python3 scripts/er-teardown.py` names nothing for them. `--reason` takes ONE token: a quoted multi-word value is trailing work to this guard and is denied."

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	killing_teardown
	not teardown_alone_after_measurement
	not teardown_alone_declaring_invalid_run
	not teardown_alone_after_stamping_run
	not teardown_alone_for_authorized_push
	not teardown_alone_on_user_request
	not relaunches

	decision := {
		"rule_id": "ER-EFFECTS-TEARDOWN-MUST-RELAUNCH",
		"severity": "HIGH",
		"reason": concat("", [block_reason, stamped_run_note, push_teardown_note, "\n\nSource: ", tool_command()]),
	}
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	killing_teardown
	relaunches
	dry_run

	decision := {
		"rule_id": "ER-EFFECTS-TEARDOWN-MUST-RELAUNCH",
		"severity": "HIGH",
		"reason": concat("", [block_reason, "\n\nSource: ", tool_command()]),
	}
}
