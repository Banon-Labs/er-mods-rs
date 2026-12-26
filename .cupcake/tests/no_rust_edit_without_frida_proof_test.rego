# OPA unit tests for no_rust_edit_without_frida_proof.
#
# Not loaded by the cupcake engine (which scans .cupcake/policies/<harness>/
# and .cupcake/system/ only). Run with:
#   opa test .cupcake/policies/claude/no_rust_edit_without_frida_proof.rego \
#            .cupcake/tests/no_rust_edit_without_frida_proof_test.rego
#
# The rule under test is the executable half of the AGENTS.md line "The order is
# Frida, then Frida, then Frida, and only then a DLL". It denies a Write/Edit to
# `crates/<crate>/**/*.rs` unless the `frida_evidence` signal opens with `PROVEN <instrument>
# crate=<list>` and the list names `<crate>`.
#
# Every test below that asserts a denial is asserting a fail-closed path: absent
# signal, empty signal, missing signals object, `UNPROVEN` verdict. That direction
# is the whole design -- the opposite of `no_source_edit_during_live_run`, which
# fails open because a broken signal there means "no run to protect".
package cupcake.policies.claude.no_rust_edit_without_frida_proof_test

import rego.v1

import data.cupcake.policies.claude.no_rust_edit_without_frida_proof as guard

RULE := "ER-EFFECTS-NO-RUST-EDIT-WITHOUT-FRIDA-PROOF"

# The verdict lines `scripts/er-frida-evidence.py --check` can print, copied
# from its own format strings so a change to the wording breaks a test here. A Frida
# verdict lists the crates of the edit that the session named; this one names the four
# crates the allow cases below edit.
PROVEN := "PROVEN frida crate=er-game-base,er-invasion-warp,er-quickload,er-title-flow agent=scripts/frida/ersc-session.js pid=388 messages=12 seconds=41.5"

UNPROVEN_NOTHING := "UNPROVEN no-frida-evidence nothing has attached to the game and reported back"

UNPROVEN_SILENT := "UNPROVEN silent-session the last watch on scripts/frida/x.js reported 0 messages, so it observed nothing"

UNPROVEN_SPENT := "UNPROVEN spent-by-commit the last measurement predates a Rust commit to the crate being edited, so it belongs to a change that is already committed"

edit_event(path, signal) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Edit",
	"tool_input": {"file_path": path},
	"signals": {"frida_evidence": signal},
}

rule_ids(denials) := {d.rule_id | some d in denials}

denied(event) if {
	denials := guard.deny with input as event
	RULE in rule_ids(denials)
}

# --- a Rust edit with no measurement behind it is DENIED ----------------------

test_deny_relative_crates_path_with_no_signal_key if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"tool_input": {"file_path": "crates/er-invasion-warp/src/local_invasion_filter.rs"},
		"signals": {},
	})
}

# The engine is expected to attach `signals` for a policy that declares
# `required_signals`, but a rule that only denies when it is handed its evidence
# reader's output is not a gate. No `signals` object at all still denies.
test_deny_when_the_signals_object_is_missing_entirely if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"tool_input": {"file_path": "crates/er-invasion-warp/src/local_invasion_filter.rs"},
	})
}

# An empty string is what a timed-out or crashed reader produces, and it is the
# case the signal script's comment calls out by name.
test_deny_on_an_empty_signal if {
	denied(edit_event("crates/er-quickload/src/lib.rs", ""))
}

# --- the signal command itself failing ----------------------------------------
#
# A signal whose command exits non-zero never reaches the policy as its output:
# cupcake substitutes this record. Every test above hands the rule a string, which
# is how the live gate sat inert on 2026-09-16 with `opa test` fully green -- the
# script was not executable, an auto-discovered signal is exec'd directly rather
# than through `bash`, and `cupcake eval` allowed a `crates/` edit on exit code 126.

FAILURE_RECORD := {
	"error": "signal command failed",
	"exit_code": 126,
	"output": "",
	"success": false,
}

test_deny_when_the_signal_command_failed if {
	denied(edit_event("crates/er-quickload/src/lib.rs", FAILURE_RECORD))
}

test_deny_on_the_exact_126_record_that_was_measured if {
	denied(edit_event(
		"crates/er-invasion-warp/src/local_invasion_filter.rs",
		{"error": "Permission denied (os error 13)", "exit_code": 126, "output": "", "success": false},
	))
}

# The refusal has to say the reader broke, because "go and measure" is the wrong
# instruction when the evidence path is what is broken.
test_reason_names_a_broken_signal_rather_than_a_missing_measurement if {
	some decision in guard.deny with input as edit_event("crates/er-quickload/src/lib.rs", FAILURE_RECORD)
	decision.rule_id == RULE
	contains(decision.reason, "frida_evidence signal failed")
	contains(decision.reason, "executable")
}

# Any other non-string is the same class and denies the same way.
test_deny_when_the_signal_is_a_number if {
	denied(edit_event("crates/er-quickload/src/lib.rs", 126))
}

test_deny_when_the_signal_is_null if {
	denied(edit_event("crates/er-quickload/src/lib.rs", null))
}

# A failure record whose `output` happens to contain the verdict is still a failed
# signal. Reading a word out of the wreckage is how a broken gate looks open.
test_a_failure_record_carrying_proven_text_still_denies if {
	denied(edit_event(
		"crates/er-quickload/src/lib.rs",
		{"error": "timed out", "exit_code": 124, "output": "PROVEN agent=x messages=9", "success": false},
	))
}

test_deny_on_unproven_nothing_recorded if {
	denied(edit_event("crates/er-quickload/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_on_unproven_silent_session if {
	denied(edit_event("crates/er-quickload/src/lib.rs", UNPROVEN_SILENT))
}

test_deny_on_unproven_spent_by_commit if {
	denied(edit_event("crates/er-quickload/src/lib.rs", UNPROVEN_SPENT))
}

# `UNPROVEN` contains `PROVEN`; only a line that STARTS with it opens the gate.
test_unproven_is_not_read_as_proven if {
	denied(edit_event("crates/er-game-base/src/mem.rs", "UNPROVEN"))
}

test_deny_absolute_path_under_crates if {
	denied(edit_event("/home/banon/projects/er-mods-rs/crates/er-game-base/src/mem.rs", ""))
}

# An agent worktree puts the repo somewhere else entirely; the `/crates/` segment
# is what carries, not the repo root.
test_deny_worktree_path_under_crates if {
	denied(edit_event(
		"/home/banon/projects/er-mods-rs/.worktrees/quickload-slim/crates/er-quit-menu-core/src/menu_pump.rs",
		UNPROVEN_NOTHING,
	))
}

test_deny_write_tool_too if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Write",
		"tool_input": {"file_path": "crates/er-gfx/src/text_input_02_990.rs"},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	})
}

test_deny_multiedit_tool_too if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "MultiEdit",
		"tool_input": {"file_path": "crates/er-hook/src/lib.rs"},
		"signals": {"frida_evidence": ""},
	})
}

# --- a measured session opens the gate ----------------------------------------

test_allow_crates_edit_when_proven if {
	not denied(edit_event("crates/er-invasion-warp/src/local_invasion_filter.rs", PROVEN))
}

test_allow_absolute_crates_edit_when_proven if {
	not denied(edit_event("/home/banon/projects/er-mods-rs/crates/er-quickload/src/lib.rs", PROVEN))
}

test_allow_write_tool_when_proven if {
	not denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Write",
		"tool_input": {"file_path": "crates/er-game-base/src/mem.rs"},
		"signals": {"frida_evidence": PROVEN},
	})
}

# The reader prints one line, but a signal that arrives with a trailing newline
# must still read as proof rather than as a broken reader.
test_allow_when_the_verdict_carries_a_trailing_newline if {
	not denied(edit_event("crates/er-quickload/src/lib.rs", concat("", [PROVEN, "\n"])))
}

# --- non-Rust files are never touched, proof or no proof ----------------------

test_allow_toml_with_no_proof if {
	not denied(edit_event("crates/er-invasion-warp/Cargo.toml", ""))
}

test_allow_workspace_toml_with_no_proof if {
	not denied(edit_event("Cargo.toml", UNPROVEN_NOTHING))
}

test_allow_markdown_with_no_proof if {
	not denied(edit_event("AGENTS.md", ""))
}

test_allow_markdown_under_crates_with_no_proof if {
	not denied(edit_event("crates/er-invasion-warp/README.md", UNPROVEN_SILENT))
}

test_allow_script_with_no_proof if {
	not denied(edit_event("scripts/er-frida-evidence.py", ""))
}

test_allow_frida_agent_file_with_no_proof if {
	not denied(edit_event("scripts/frida/ersc-session.js", UNPROVEN_NOTHING))
}

# Writing this very gate, and its tests, has to stay possible with no proof at
# all -- otherwise the first UNPROVEN verdict locks the gate's own repair shut.
test_allow_this_policy_with_no_proof if {
	not denied(edit_event(".cupcake/policies/claude/no_rust_edit_without_frida_proof.rego", ""))
}

test_allow_this_test_file_with_no_proof if {
	not denied(edit_event(".cupcake/tests/no_rust_edit_without_frida_proof_test.rego", ""))
}

test_allow_the_signal_script_with_no_proof if {
	not denied(edit_event(".cupcake/signals/frida_evidence.sh", ""))
}

test_allow_json_data_with_no_proof if {
	not denied(edit_event("data/effects.json", ""))
}

# Rust outside `crates/` is out of scope by construction: the host-side tools and
# the build-support scripts do not compile into anything the game loads.
test_allow_rust_outside_crates if {
	not denied(edit_event("tools/er-param-inspect/src/main.rs", UNPROVEN_NOTHING))
}

test_allow_build_support_rust if {
	not denied(edit_event("build-support/prologue_build.rs", ""))
}

# --- the guard stays out of everything else -----------------------------------

test_allow_bash_with_no_proof if {
	not denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Bash",
		"tool_input": {"command": "cargo xwin build --release --target x86_64-pc-windows-msvc"},
		"signals": {"frida_evidence": ""},
	})
}

# An unlisted tool carrying a crate path is still refused, which is the half of the old
# routing-only argument that was worth keeping: a write tool nobody adds to a list must not slip
# the gate. Listing readers rather than writers keeps that direction while letting a reader read.
test_an_unknown_tool_with_a_crate_path_still_denies if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "SomeNewWriteTool",
		"tool_input": {"file_path": "crates/er-quickload/src/lib.rs"},
		"signals": {"frida_evidence": ""},
	})
}

test_allow_post_tool_use_event if {
	not denied({
		"hook_event_name": "PostToolUse",
		"tool_name": "Edit",
		"tool_input": {"file_path": "crates/er-quickload/src/lib.rs"},
		"signals": {"frida_evidence": ""},
	})
}

test_allow_when_there_is_no_file_path_at_all if {
	not denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"tool_input": {},
		"signals": {"frida_evidence": ""},
	})
}

# No `tool_input` key at all. Nothing to gate, so nothing is denied -- but the rule must reach
# that answer rather than going undefined on the way, which is the failure mode that let the
# missing `signals` object through.
test_allow_when_there_is_no_tool_input_at_all if {
	not denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"signals": {"frida_evidence": ""},
	})
}

# The two defaults together: neither key present. Still an answer, still not a crash.
test_a_bare_event_is_answered_rather_than_undefined if {
	not denied({"hook_event_name": "PreToolUse", "tool_name": "Edit"})
}

# --- the denial says what to do about it --------------------------------------

# A refusal that does not name the instrument is a refusal the next agent argues
# with. The reason carries the two commands that produce the evidence, the path
# it refused, and what the reader actually said.
test_reason_names_the_frida_commands_and_the_target if {
	some decision in guard.deny with input as edit_event("crates/er-quickload/src/lib.rs", UNPROVEN_SILENT)
	decision.rule_id == RULE
	contains(decision.reason, "scripts/er-frida-up.py")
	contains(decision.reason, "scripts/er-frida-watch.py")
	contains(decision.reason, "crates/er-quickload/src/lib.rs")
	contains(decision.reason, "reported 0 messages")
}

test_reason_says_the_signal_was_absent_when_it_was if {
	some decision in guard.deny with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"tool_input": {"file_path": "crates/er-quickload/src/lib.rs"},
		"signals": {},
	}
	decision.rule_id == RULE
	contains(decision.reason, "<signal absent>")
}

test_denial_is_high_severity if {
	some decision in guard.deny with input as edit_event("crates/er-quickload/src/lib.rs", "")
	decision.rule_id == RULE
	decision.severity == "HIGH"
}

# A reader is not an editor, and the routing metadata is not the contract.
#
# Added 2026-09-16 after a subagent reading `crates/er-telemetry-core/src/counters.rs` with the
# Read tool was refused by this policy and could not find anything in `.cupcake/` that explained
# it. The deny body checked only the path, so anything the engine routed here was refused. A gate
# whose purpose is to make an agent go and look must never be the thing that stops it looking.
test_allow_read_of_a_crate_file_with_no_evidence if {
	event := {
		"hook_event_name": "PreToolUse",
		"tool_name": "Read",
		"tool_input": {"file_path": "crates/er-telemetry-core/src/counters.rs"},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	}

	count(guard.deny) == 0 with input as event
}

test_allow_grep_of_a_crate_file_with_no_evidence if {
	event := {
		"hook_event_name": "PreToolUse",
		"tool_name": "Grep",
		"tool_input": {"file_path": "crates/er-invasion-warp/src/lib.rs"},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	}

	count(guard.deny) == 0 with input as event
}

# An absent `tool_name` denies, for the same reason an unknown one does: the empty string is not
# a reader, and a gate that opens on a missing key opens on exactly the malformed input it is
# least able to judge.
test_deny_when_the_tool_name_key_is_absent if {
	event := {
		"hook_event_name": "PreToolUse",
		"tool_input": {"file_path": "crates/er-invasion-warp/src/lib.rs"},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	}

	count(guard.deny) == 1 with input as event
}

# --- the second instrument: in-process telemetry, scoped to one crate ----------
#
# Frida reaches the game. It does not reach our own DLLs: a release `cdylib` here exports
# `DllMain` and nothing else, so an unexported static or a `pub(crate)` seam has no address to
# attach to. For that class the evidence is a line our own code printed at the branch during a
# live run, quoted verbatim -- and because a measurement of one shell's branch says nothing about
# any other crate, it opens only the crate whose log it came out of.
#
# Copied from `scripts/er-frida-evidence.py`'s own format string, and asserted there by the
# selftest, so a change to the wording breaks both halves rather than silently widening this.
PROVEN_TELEMETRY := "PROVEN telemetry crate=er-save-game-row log=/games/er-save-game-row.log line='05_010 stats-panel edit not armed -- no browse row'"

test_allow_the_crate_the_telemetry_came_from if {
	count(guard.deny) == 0 with input as edit_event(
		"crates/er-save-game-row/src/lib.rs",
		PROVEN_TELEMETRY,
	)
}

test_allow_that_crate_by_absolute_path_too if {
	count(guard.deny) == 0 with input as edit_event(
		"/home/u/er-mods-rs/crates/er-save-game-row/src/lib.rs",
		PROVEN_TELEMETRY,
	)
}

# The scope is the whole point. One shell's branch is not evidence about another crate, and a
# telemetry verdict that opened the tree would be strictly weaker than the Frida path it sits
# beside rather than narrower.
test_deny_a_different_crate_on_the_same_telemetry if {
	denied(edit_event("crates/er-quickload/src/lib.rs", PROVEN_TELEMETRY))
}

# A neighbouring crate whose name merely starts with the licensed one. The trailing slash in the
# path fragment is what keeps `er-save-game-row` from opening `er-save-game-row-core`.
test_deny_a_crate_whose_name_extends_the_licensed_one if {
	denied(edit_event("crates/er-save-game-row-core/src/lib.rs", PROVEN_TELEMETRY))
}

# A telemetry verdict that has lost its `crate=` field has no scope, so it opens nothing. It must
# not fall through to the unscoped Frida rule, which would turn a formatting slip in the reader
# into permission to edit the whole tree.
test_deny_a_telemetry_verdict_with_no_crate_field if {
	denied(edit_event("crates/er-save-game-row/src/lib.rs", "PROVEN telemetry log=/games/x.log"))
}

test_deny_a_telemetry_verdict_whose_crate_field_is_empty if {
	denied(edit_event("crates/er-save-game-row/src/lib.rs", "PROVEN telemetry crate= log=/x.log"))
}

# Free text from a log sits to the right of the crate name, so it must not be able to impersonate
# the field that decides scope. The match is anchored at the front of the verdict for this case.
test_deny_when_a_second_crate_field_appears_in_the_quoted_line if {
	denied(edit_event(
		"crates/er-quickload/src/lib.rs",
		"PROVEN telemetry crate=er-save-game-row log=/x.log line='... crate=er-quickload ...'",
	))
}

# --- a Frida verdict opens the crates it names, and no other --------------------
#
# Until 2026-12-02 a Frida verdict opened every crate. The newest record that day was a session
# of `scripts/frida/fp-regen.js` (pid 364, 55 messages), which measured FP regeneration, and it
# opened `crates/er-npc-summons/src/addr.rs` to a subagent adding a GetSpawnPos address.

# The verdict the old reader printed for that session, which named no crate.
UNSCOPED_FRIDA := "PROVEN agent=/home/banon/projects/er-mods-rs/scripts/frida/fp-regen.js pid=364 messages=55 seconds=793.99"

# What the reader prints now for a session that names no crate, on a check with no crate path.
NO_CRATE_FRIDA := "PROVEN frida crate= agent=/home/banon/projects/er-mods-rs/scripts/frida/fp-regen.js pid=364 messages=55 seconds=793.99"

PROVEN_NPC_SUMMONS := "PROVEN frida crate=er-npc-summons agent=scripts/frida/spawn-npc.js pid=388 messages=12 seconds=41.5"

test_deny_the_npc_summons_edit_on_the_unscoped_fp_regen_session if {
	denied(edit_event("crates/er-npc-summons/src/addr.rs", UNSCOPED_FRIDA))
	denied(edit_event("/home/banon/projects/er-mods-rs/crates/er-npc-summons/src/mimic_hooks.rs", UNSCOPED_FRIDA))
}

test_deny_any_crate_on_a_session_that_names_no_crate if {
	denied(edit_event("crates/er-npc-summons/src/addr.rs", NO_CRATE_FRIDA))
	denied(edit_event("crates/er-quickload/src/lib.rs", NO_CRATE_FRIDA))
}

test_allow_the_crate_a_frida_session_names if {
	count(guard.deny) == 0 with input as edit_event("crates/er-npc-summons/src/addr.rs", PROVEN_NPC_SUMMONS)
	count(guard.deny) == 0 with input as edit_event(
		"/home/u/er-mods-rs/.worktrees/x/crates/er-npc-summons/src/mimic_hooks.rs",
		PROVEN_NPC_SUMMONS,
	)
}

test_deny_a_crate_the_frida_session_does_not_name if {
	denied(edit_event("crates/er-save-game-row/src/lib.rs", PROVEN))
	denied(edit_event("crates/er-npc-summons/src/addr.rs", PROVEN))
}

test_deny_a_crate_whose_name_extends_one_the_session_names if {
	denied(edit_event("crates/er-npc-summons-core/src/lib.rs", PROVEN_NPC_SUMMONS))
}

# The agent path is free text to the right of the crate list, and may not add a crate to it.
test_deny_a_crate_named_only_in_the_free_text_of_a_frida_verdict if {
	denied(edit_event(
		"crates/er-quickload/src/lib.rs",
		"PROVEN frida crate=er-npc-summons agent=x.js crate=er-quickload pid=1 messages=1",
	))
}

test_allow_each_crate_of_a_listed_pair if {
	pair := "PROVEN frida crate=er-npc-summons,er-quickload agent=x.js pid=1 messages=1 seconds=1"
	count(guard.deny) == 0 with input as edit_event("crates/er-npc-summons/src/addr.rs", pair)
	count(guard.deny) == 0 with input as edit_event("crates/er-quickload/src/lib.rs", pair)
	denied(edit_event("crates/er-title-flow/src/lib.rs", pair))
}

# A verdict from an instrument the policy does not know opens nothing, whatever its crate field.
test_deny_an_unknown_instrument_verdict if {
	denied(edit_event("crates/er-npc-summons/src/addr.rs", "PROVEN hunch crate=er-npc-summons"))
}

# --- the third instrument: a static match across two builds, scoped to one crate --------------
#
# Copied from `scripts/er-frida-evidence.py`'s format string, which its selftest asserts.
PROVEN_STATIC := "PROVEN static crate=er-npc-summons rva=0x4bca30 reference=eldenring-deobf.bin@0x1404bc430 concrete_bytes=44"

test_allow_the_crate_a_static_match_names if {
	count(guard.deny) == 0 with input as edit_event("crates/er-npc-summons/src/addr.rs", PROVEN_STATIC)
	not denied(bash_event("sed -i 's/a/b/' crates/er-npc-summons/src/addr.rs", PROVEN_STATIC))
}

test_deny_another_crate_on_a_static_match if {
	denied(edit_event("crates/er-quickload/src/lib.rs", PROVEN_STATIC))
	denied(bash_event("sed -i 's/a/b/' crates/er-quickload/src/lib.rs", PROVEN_STATIC))
}

test_deny_a_static_verdict_with_no_crate_field if {
	denied(edit_event("crates/er-npc-summons/src/addr.rs", "PROVEN static rva=0x4bca30"))
}

# --- the evidence log is not a file the write tools may write --------------------------------

evidence_log_event(tool, key) := {
	"hook_event_name": "PreToolUse",
	"tool_name": tool,
	"tool_input": {key: "/home/banon/.local/state/er-mods-rs/frida-evidence.jsonl"},
	"signals": {"frida_evidence": PROVEN},
}

test_deny_every_write_tool_on_the_evidence_log if {
	every tool in ["Write", "Edit", "MultiEdit"] {
		some decision in guard.deny with input as evidence_log_event(tool, "file_path")
		contains(decision.reason, "write to the Frida evidence log")
	}
	some decision in guard.deny with input as evidence_log_event("NotebookEdit", "notebook_path")
	contains(decision.reason, "write to the Frida evidence log")
}

test_allow_reading_the_evidence_log if {
	count(guard.deny) == 0 with input as evidence_log_event("Read", "file_path")
}

test_allow_writing_another_jsonl if {
	count(guard.deny) == 0 with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Write",
		"tool_input": {"file_path": "/home/banon/.local/state/er-mods-rs/launch-gaps.jsonl"},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	}
}

# --- the same edit, typed into the Bash tool ----------
#
# The rule routed on the write TOOLS and denied on `tool_input.file_path`; a Bash call has
# no such key, so the whole rule was undefined for it and every shell spelling of the edit
# went through. The first case below is the exact loop that did it.

bash_event(cmd, signal) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd},
	"signals": {"frida_evidence": signal},
}

test_deny_the_sed_loop_that_rewrote_four_crate_sources if {
	denied(bash_event(
		"for c in er-refill-all er-enemynpc-effects er-npc-possess er-invasion-path; do sed -i 's/^const DEFAULT_CONFIG_TOML/pub(crate) const DEFAULT_CONFIG_TOML/' crates/$c/src/config.rs; done",
		UNPROVEN_NOTHING,
	))
}

test_deny_heredoc_redirect_into_a_crate_source if {
	denied(bash_event("cat > crates/er-title-flow/src/lib.rs <<'EOF'\npub fn x() {}\nEOF", UNPROVEN_NOTHING))
}

test_deny_append_redirect_with_no_space if {
	denied(bash_event("echo 'pub fn x() {}' >>crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_tee_into_a_crate_source if {
	denied(bash_event("echo 'pub fn x() {}' | tee crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_git_checkout_of_a_crate_source if {
	denied(bash_event("git checkout -- crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_git_restore_of_a_crate_source if {
	denied(bash_event("git restore crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_git_restore_with_a_source_tree if {
	denied(bash_event("git restore --source HEAD~1 crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_git_restore_worktree if {
	denied(bash_event("git restore --worktree crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_git_restore_staged_plus_worktree if {
	denied(bash_event("git restore --staged --worktree crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_git_restore_short_cluster_with_worktree if {
	denied(bash_event("git restore -SW crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_git_restore_short_worktree_beside_staged if {
	denied(bash_event("git restore -S -W -- crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

# A `--staged` that is a pathspec after `--` is not the flag.
test_deny_git_restore_where_staged_is_only_a_pathspec if {
	denied(bash_event("git restore -- --staged crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_git_restore_unstage_chained_to_a_worktree_restore if {
	denied(bash_event(
		"git restore --staged crates/er-title-flow/src/lib.rs && git restore crates/er-title-flow/src/lib.rs",
		UNPROVEN_NOTHING,
	))
}

test_deny_copy_onto_a_crate_source if {
	denied(bash_event("cp -f /tmp/patched.rs crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_removal_of_a_crate_source if {
	denied(bash_event("rm -f crates/er-title-flow/src/constants_moved.rs", UNPROVEN_NOTHING))
}

# --- and every READ of the same file stays free ------------------------------
#
# A gate whose purpose is to make an agent go and look must never be the thing that stops
# it looking. This is the Bash half of the reasoning that put `Read` in `read_only_tools`.

test_allow_sed_range_read if {
	not denied(bash_event("sed -n '1,40p' crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_allow_cat_of_a_crate_source if {
	not denied(bash_event("cat crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_allow_git_diff_of_a_crate_source if {
	not denied(bash_event("git diff crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

# Unstaging touches the index only. Refused 2026-10-02 as if it rewrote the sources.
test_allow_git_restore_staged if {
	not denied(bash_event(
		"git restore --staged crates/er-title-flow/src/lib.rs crates/er-title-flow/src/config.rs",
		UNPROVEN_NOTHING,
	))
}

test_allow_git_restore_staged_short_flag if {
	not denied(bash_event("git restore -S -- crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_allow_git_restore_staged_with_a_source_tree if {
	not denied(bash_event("git restore --staged --source=HEAD crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_allow_git_reset_of_paths if {
	not denied(bash_event("git reset -- crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_allow_git_reset_head_of_paths if {
	not denied(bash_event("git reset HEAD crates/er-title-flow/src/lib.rs", UNPROVEN_NOTHING))
}

test_allow_copying_a_crate_source_somewhere_else if {
	not denied(bash_event("cp crates/er-title-flow/src/lib.rs /tmp/before.rs", UNPROVEN_NOTHING))
}

test_allow_a_command_that_merely_names_a_crate_source if {
	not denied(bash_event(
		`git commit -m "fix(title-flow): sed -i rewrote crates/er-title-flow/src/lib.rs before this"`,
		UNPROVEN_NOTHING,
	))
}

test_allow_writing_a_non_rust_file_under_crates if {
	not denied(bash_event("cat > crates/er-title-flow/Cargo.toml <<'EOF'\n[package]\nEOF", UNPROVEN_NOTHING))
}

test_allow_writing_a_rust_file_outside_crates if {
	not denied(bash_event("sed -i 's/a/b/' build-support/prologue_build.rs", UNPROVEN_NOTHING))
}

# --- and a measurement opens the Bash spelling too, with the same scope -------

test_allow_the_sed_loop_with_a_frida_verdict if {
	not denied(bash_event("sed -i 's/a/b/' crates/er-title-flow/src/lib.rs", PROVEN))
}

test_deny_the_sed_loop_when_telemetry_licensed_a_different_crate if {
	denied(bash_event("sed -i 's/a/b/' crates/er-title-flow/src/lib.rs", PROVEN_TELEMETRY))
}

# --- a destination the shell computes (2026-10-15) -----------------------------
#
# A subagent wrote two crate sources with `sed ... > $W/lib.rs`, `W` holding
# `.worktrees/er-render-scale/crates/er-overlay-theme/src`. The rule only read a literal
# `crates/` in the written word, so it never saw either write.

THEME_SRC := "/home/banon/projects/er-mods-rs/.worktrees/er-render-scale/crates/er-overlay-theme/src"

bash_event_in(cmd, signal, cwd) := object.union(bash_event(cmd, signal), {"cwd": cwd})

reason_of(event) := reason if {
	some decision in guard.deny with input as event
	decision.rule_id == RULE
	reason := decision.reason
}

# The measured shape: the variable assigned from a literal in the same command, so the
# guard can follow it to the crate.
test_deny_the_sed_into_a_variable_directory_that_was_measured if {
	denied(bash_event(
		concat("", ["W=", THEME_SRC, "; sed 's/old/new/' $W/lib.rs.orig > $W/lib.rs"]),
		UNPROVEN_NOTHING,
	))
}

test_the_followed_variable_is_named_as_the_target if {
	reason := reason_of(bash_event(
		concat("", ["W=", THEME_SRC, "; sed 's/old/new/' /tmp/lib.rs > $W/lib.rs"]),
		UNPROVEN_NOTHING,
	))
	contains(reason, "crates/er-overlay-theme/src/lib.rs")
}

test_deny_a_relative_or_quoted_assignment_followed_the_same_way if {
	denied(bash_event(
		"W=.worktrees/er-render-scale/crates/er-overlay-theme/src; sed 's/a/b/' /tmp/x > $W/lib.rs",
		UNPROVEN_NOTHING,
	))
	denied(bash_event(
		`W=".worktrees/er-render-scale/crates/er-overlay-theme/src"; sed 's/a/b/' /tmp/x > "${W}/lib.rs"`,
		UNPROVEN_NOTHING,
	))
}

# A variable the command never assigns: the guard cannot see where it lands, the command
# names a Rust file, so it refuses.
test_deny_a_redirect_into_an_unassigned_variable if {
	denied(bash_event("sed 's/a/b/' /tmp/x > $W/lib.rs", UNPROVEN_NOTHING))
	denied(bash_event("echo 'pub fn x() {}' >>$W/lib.rs", UNPROVEN_NOTHING))
	denied(bash_event("sed 's/a/b/' /tmp/x 1>$W/lib.rs", UNPROVEN_NOTHING))
}

test_the_unresolved_refusal_says_what_it_could_not_follow if {
	reason := reason_of(bash_event("sed 's/a/b/' /tmp/x > $W/lib.rs", UNPROVEN_NOTHING))
	contains(reason, "Unresolved destination: $W/lib.rs")
	contains(reason, "Spell the destination as a literal path")
}

test_deny_an_assignment_from_a_substitution if {
	denied(bash_event(
		`W=$(git rev-parse --show-toplevel)/crates/er-overlay-theme/src; sed 's/a/b/' /tmp/x > "$W/lib.rs"`,
		UNPROVEN_NOTHING,
	))
}

test_deny_every_writer_aimed_through_a_variable if {
	denied(bash_event(`sed -i 's/a/b/' "${W}/lib.rs"`, UNPROVEN_NOTHING))
	denied(bash_event("cat /tmp/x | tee $W/lib.rs >/dev/null", UNPROVEN_NOTHING))
	denied(bash_event("cp -f /tmp/x.rs $W/lib.rs", UNPROVEN_NOTHING))
	denied(bash_event(`mv /tmp/x.rs "$W/lib.rs"`, UNPROVEN_NOTHING))
	denied(bash_event("install -m644 /tmp/x.rs $W/lib.rs", UNPROVEN_NOTHING))
	denied(bash_event("perl -pi -e 's/a/b/' $W/lib.rs", UNPROVEN_NOTHING))
	denied(bash_event("git checkout -- $W/lib.rs", UNPROVEN_NOTHING))
}

# The whole path in the variable: no `.rs` in the written word, so the command naming
# `crates` elsewhere is what makes it a refusal.
test_deny_a_variable_holding_the_whole_path if {
	denied(bash_event("F=$(ls crates/er-x/src/*.rs | head -1); sed -i 's/a/b/' $F", UNPROVEN_NOTHING))
	denied(bash_event("for f in crates/er-x/src/lib.rs crates/er-x/src/config.rs; do sed -i 's/a/b/' $f; done", UNPROVEN_NOTHING))
}

test_deny_a_backtick_destination if {
	denied(bash_event("sed -i 's/a/b/' `git ls-files crates/er-overlay-theme | head -1`", UNPROVEN_NOTHING))
}

# The same writes inside a command that carries a substitution, which the shared
# decomposition reads differently.
test_deny_an_indirect_write_beside_a_substitution if {
	denied(bash_event("x=$(date); sed -i 's/a/b/' $W/lib.rs", UNPROVEN_NOTHING))
}

# A directory the command moves into first.
test_deny_a_relative_write_after_a_cd_into_a_crate if {
	denied(bash_event("cd crates/er-overlay-theme/src && sed -i 's/a/b/' lib.rs", UNPROVEN_NOTHING))
	denied(bash_event(concat("", ["cd ", THEME_SRC, " && cat > lib.rs <<'EOF'\npub fn x() {}\nEOF"]), UNPROVEN_NOTHING))
	denied(bash_event("(cd crates/er-overlay-theme/src && sed -i 's/a/b/' lib.rs)", UNPROVEN_NOTHING))
	denied(bash_event("pushd crates/er-overlay-theme && sed -i 's/a/b/' src/lib.rs", UNPROVEN_NOTHING))
}

test_deny_a_relative_write_after_a_cd_the_guard_cannot_follow if {
	denied(bash_event("cd $W && sed -i 's/a/b/' lib.rs", UNPROVEN_NOTHING))
	denied(bash_event("cd - && sed -i 's/a/b/' lib.rs", UNPROVEN_NOTHING))
}

# The session's working directory persists between Bash calls, so a `cd` in an earlier call
# puts every relative path inside the crate.
test_deny_a_relative_write_from_a_working_directory_inside_a_crate if {
	denied(bash_event_in("sed -i 's/a/b/' lib.rs", UNPROVEN_NOTHING, THEME_SRC))
}

test_deny_git_dash_c_spellings if {
	denied(bash_event("git -C crates/er-overlay-theme checkout -- src/lib.rs", UNPROVEN_NOTHING))
	denied(bash_event(
		"git -C /home/banon/projects/er-mods-rs checkout -- crates/er-overlay-theme/src/lib.rs",
		UNPROVEN_NOTHING,
	))
}

test_deny_a_copy_into_a_crate_directory if {
	denied(bash_event("cp /tmp/lib.rs crates/er-overlay-theme/src/", UNPROVEN_NOTHING))
	denied(bash_event("cp -t crates/er-overlay-theme/src /tmp/lib.rs", UNPROVEN_NOTHING))
	denied(bash_event("install -m 644 /tmp/lib.rs crates/er-overlay-theme/src", UNPROVEN_NOTHING))
}

# A move removes its source.
test_deny_moving_a_crate_source_away if {
	denied(bash_event("mv crates/er-overlay-theme/src/lib.rs /tmp/", UNPROVEN_NOTHING))
}

test_deny_paths_fed_through_xargs_or_find if {
	denied(bash_event("find crates -name '*.rs' | xargs sed -i 's/a/b/'", UNPROVEN_NOTHING))
	denied(bash_event("git ls-files crates | xargs -I {} sed -i 's/a/b/' {}", UNPROVEN_NOTHING))
	denied(bash_event("find crates -name '*.rs' -exec sed -i 's/a/b/' {} +", UNPROVEN_NOTHING))
	denied(bash_event("find crates -name '*.rs.orig' -delete", UNPROVEN_NOTHING))
}

# Two literal spellings that slipped before for reasons of their own: a closing quote on the
# path, and the `-pi` cluster perl is usually written with.
test_deny_a_quoted_literal_crate_path if {
	denied(bash_event(`sed -i 's/a/b/' "crates/er-x/src/lib.rs"`, UNPROVEN_NOTHING))
}

test_deny_perl_pi if {
	denied(bash_event("perl -pi -e 's/a/b/' crates/er-x/src/lib.rs", UNPROVEN_NOTHING))
	denied(bash_event("perl -i.bak -pe 's/a/b/' crates/er-x/src/lib.rs", UNPROVEN_NOTHING))
}

# Telemetry licenses one crate; a destination nobody can locate is not in it.
test_deny_an_unresolved_write_on_a_telemetry_verdict if {
	denied(bash_event("sed 's/a/b/' /tmp/x > $W/lib.rs", PROVEN_TELEMETRY))
}

# A Frida verdict is scoped too since 2026-12-02, so a destination nobody can locate is in none
# of its crates either.
test_deny_an_unresolved_write_on_a_frida_verdict if {
	denied(bash_event("sed 's/a/b/' /tmp/x > $W/lib.rs", PROVEN))
}

# --- and the computed destinations that must stay allowed -----------------------

test_allow_cargo_output_to_a_scratchpad_log if {
	not denied(bash_event(
		"cargo build -p er-quickload > /tmp/claude-1000/-home-banon-projects-er-mods-rs/x/scratchpad/build.log 2>&1",
		UNPROVEN_NOTHING,
	))
	not denied(bash_event("cargo build -p er-quickload > $S/build.log 2>&1", UNPROVEN_NOTHING))
	not denied(bash_event(
		"S=/tmp/claude-1000/x/scratchpad; cargo check --manifest-path crates/er-quickload/Cargo.toml > $S/check.log 2>&1; echo exit=$?",
		UNPROVEN_NOTHING,
	))
	not denied(bash_event(
		`cargo test --manifest-path crates/er-x/Cargo.toml 2>&1 | tee "$SCRATCH/test.log"`,
		UNPROVEN_NOTHING,
	))
}

# An extensionless log is followed to its literal assignment.
test_allow_a_variable_assigned_a_literal_outside_crates if {
	not denied(bash_event(
		`LOG=/tmp/x/check; cargo test --manifest-path crates/er-x/Cargo.toml > "$LOG" 2>&1`,
		UNPROVEN_NOTHING,
	))
	not denied(bash_event("S=/tmp/scratch; cp crates/er-x/src/lib.rs $S/before.rs", UNPROVEN_NOTHING))
	not denied(bash_event("cat crates/er-x/src/lib.rs > $HOME/notes.rs", UNPROVEN_NOTHING))
}

# A computed destination in a command that names no crate and no Rust file.
test_allow_an_unresolved_log_in_a_command_naming_no_rust if {
	not denied(bash_event(`cargo test -p er-x 2>&1 | tee "$LOG"`, UNPROVEN_NOTHING))
	not denied(bash_event("find target -name '*.d' -delete", UNPROVEN_NOTHING))
}

# --- paths and programs the shell computes, refused whatever the command names -------------
#
# An agent ran `sed -i` over files of `crates/er-quickload/src` from inside a `while ... eval ...`
# loop and was let through, while an Edit of the same crate was refused `spent-by-commit`. A
# writing program handed a path the guard cannot resolve is refused even when the command never
# spells `crates` or `.rs`: the list it reads can hold anything.
test_deny_the_while_eval_sed_loop if {
	denied(bash_event(`while read f; do eval "sed -i 's/a/b/' $f"; done < /tmp/list`, UNPROVEN_SPENT))
	denied(bash_event(`ls crates/er-quickload/src/*.rs | while read f; do eval "sed -i 's/a/b/' $f"; done`, UNPROVEN_SPENT))
	denied(bash_event("while read f; do eval sed -i s/a/b/ $f; done < <(ls crates/er-quickload/src/*.rs)", UNPROVEN_SPENT))
}

test_deny_a_program_the_shell_computes if {
	denied(bash_event(`while IFS= read -r line; do eval "$line"; done < /tmp/edits.sh`, UNPROVEN_SPENT))
	denied(bash_event(`cmd='sed -i s/a/b/'; for f in crates/er-quickload/src/a.rs; do eval "$cmd $f"; done`, UNPROVEN_SPENT))
	denied(bash_event("V=sed; $V -i s/a/b/ crates/er-quickload/src/lib.rs", UNPROVEN_SPENT))
	denied(bash_event(`bash -c "$CMD"`, UNPROVEN_SPENT))
}

test_deny_writers_of_computed_paths_naming_no_crate if {
	denied(bash_event("sed -i 's/a/b/' $(git diff --name-only)", UNPROVEN_SPENT))
	denied(bash_event("cat /tmp/list | xargs sed -i 's/a/b/'", UNPROVEN_SPENT))
	denied(bash_event("find . -type f -exec sed -i s/a/b/ {} +", UNPROVEN_SPENT))
	denied(bash_event(`while read f; do perl -pi -e 's/a/b/' "$f"; done < /tmp/list`, UNPROVEN_SPENT))
	denied(bash_event(`while read f; do rm -f "$f"; done < /tmp/list`, UNPROVEN_SPENT))
}

test_deny_a_plain_sed_in_place_on_a_crate_file if {
	denied(bash_event("sed -i 's/a/b/' crates/er-quickload/src/lib.rs", UNPROVEN_SPENT))
}

test_the_computed_writer_refusal_says_what_it_could_not_follow if {
	# One refusal per thing it could not follow; the one for `$f` names it.
	some decision in guard.deny with input as bash_event(`while read f; do sed -i 's/a/b/' $f; done < /tmp/list`, UNPROVEN_SPENT)
	decision.rule_id == RULE
	contains(decision.reason, "Unresolved destination: $f")
	contains(decision.reason, "whether or not the command names a crate")
}

# A loop over spelled paths binds its variable to them, so it is read like the paths.
test_a_for_loop_over_literal_paths_is_read_as_those_paths if {
	not denied(bash_event("for f in scripts/a.py scripts/b.py; do sed -i 's/a/b/' $f; done", UNPROVEN_SPENT))
	denied(bash_event("for f in crates/er-quickload/src/*.rs; do sed -i 's/a/b/' $f; done", UNPROVEN_SPENT))
	denied(bash_event("for f in scripts/a.py crates/er-quickload/src/lib.rs; do sed -i 's/a/b/' $f; done", UNPROVEN_SPENT))
	denied(bash_event("for f in $(git ls-files); do sed -i 's/a/b/' $f; done", UNPROVEN_SPENT))
}

# Reads, builds, tests and writes outside crates stay allowed.
test_allow_reads_and_non_crate_writes_beside_the_computed_writer_gate if {
	not denied(bash_event("sed -n '1,5p' crates/er-quickload/src/lib.rs", UNPROVEN_SPENT))
	not denied(bash_event("cargo test -p er-quickload", UNPROVEN_SPENT))
	not denied(bash_event("cargo check -p er-quickload 2>&1 | tail -5", UNPROVEN_SPENT))
	not denied(bash_event("grep -rn foo crates/er-quickload/src", UNPROVEN_SPENT))
	not denied(bash_event("cat crates/er-quickload/src/lib.rs", UNPROVEN_SPENT))
	not denied(bash_event("sed -i 's/a/b/' scripts/foo.py", UNPROVEN_SPENT))
	not denied(bash_event("$HOME/.local/bin/bd ready", UNPROVEN_SPENT))
	not denied(bash_event(`python3 "$W/scripts/x.py" --selftest`, UNPROVEN_SPENT))
	not denied(bash_event(`while read f; do sed -i 's/a/b/' "$f.md"; done < /tmp/list`, UNPROVEN_SPENT))
	not denied(bash_event("find /tmp/x -name '*.log' -delete", UNPROVEN_SPENT))
}

# A `find` that writes is trusted only from starts that cannot hold a crate source.
test_deny_a_find_writer_from_a_start_that_can_hold_crates if {
	denied(bash_event("find . -name '*.orig' -delete", UNPROVEN_SPENT))
	denied(bash_event("find $D -name '*.orig' -delete", UNPROVEN_SPENT))
	denied(bash_event("cd /x && find target -delete", UNPROVEN_SPENT))
	denied(bash_event_in("find src -name '*.orig' -delete", UNPROVEN_SPENT, THEME_SRC))
}

# A `$` in an editor's script is a regex anchor or a value, not a destination.
test_allow_an_editor_script_with_a_dollar if {
	not denied(bash_event(`sed -i "s/$OLD/$NEW/" scripts/x.py; ls crates/`, UNPROVEN_NOTHING))
	not denied(bash_event("sed -i 's/foo$/bar/' scripts/x.py; ls crates/", UNPROVEN_NOTHING))
	not denied(bash_event(`sed -n "s/$A/x/p" crates/er-x/src/lib.rs`, UNPROVEN_NOTHING))
}

# Prose quoting the very shape this refuses.
test_allow_a_commit_message_quoting_the_shape if {
	not denied(bash_event(
		`git commit -m "fix(cupcake): the subagent ran sed ... > $W/lib.rs and tee $W/lib.rs into crates/"`,
		UNPROVEN_NOTHING,
	))
	not denied(bash_event(
		`bd remember --key k 'a write such as cp /tmp/x.rs $W/lib.rs slipped past the crates/ gate'`,
		UNPROVEN_NOTHING,
	))
}

test_allow_reads_that_carry_indirection if {
	not denied(bash_event("for f in $(git ls-files 'crates/**/*.rs'); do wc -l $f; done > $S/counts.txt", UNPROVEN_NOTHING))
	not denied(bash_event(`F=$(git diff --name-only | grep -E '\.(go|rs)$'); echo $F`, UNPROVEN_NOTHING))
	not denied(bash_event("x=$(date); cp crates/er-x/src/lib.rs /tmp/y.rs", UNPROVEN_NOTHING))
	not denied(bash_event("git -C /home/banon/projects/er-mods-rs diff -- crates/er-x/src/lib.rs", UNPROVEN_NOTHING))
	not denied(bash_event("perl -MList::Util=min -ne 'print' crates/er-x/src/lib.rs", UNPROVEN_NOTHING))
	not denied(bash_event("cp crates/er-x/src/lib.rs /tmp/backup/", UNPROVEN_NOTHING))
}

test_allow_a_relative_write_after_a_cd_outside_crates if {
	not denied(bash_event("cd /tmp/x && cat > a.rs <<'EOF'\nfn main() {}\nEOF", UNPROVEN_NOTHING))
	not denied(bash_event("cd crates/er-x && cargo build > build.log 2>&1", UNPROVEN_NOTHING))
	not denied(bash_event_in("sed -i 's/a/b/' build-support/x.rs", UNPROVEN_NOTHING, "/home/banon/projects/er-mods-rs"))
}

# --- resolving a conflict of a stopped rebase/merge ---------------------------
#
# Measured 2026-10-07: a `git rebase --onto` stopped on a conflict in
# `crates/er-npc-summons/src/addr.rs`, and the Edit deleting the markers was refused
# with `UNPROVEN spent-by-commit`. The reader now answers `CONFLICT-RESOLUTION` when
# git says the file is unmerged in a stopped operation; the policy admits it only for
# the path the verdict names and only for the single-path write tools.

CONFLICTED := "/home/banon/projects/er-mods-rs/.worktrees/ledge-reveal-check/crates/er-npc-summons/src/addr.rs"

conflict_verdict(op, path) := concat("", ["CONFLICT-RESOLUTION op=", op, " path=", path])

test_allow_edit_resolving_a_rebase_conflict if {
	not denied(edit_event(CONFLICTED, conflict_verdict("rebase", CONFLICTED)))
}

test_allow_write_resolving_a_merge_conflict if {
	not denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Write",
		"tool_input": {"file_path": "crates/er-npc-summons/src/addr.rs"},
		"signals": {"frida_evidence": conflict_verdict("merge", "crates/er-npc-summons/src/addr.rs")},
	})
}

test_allow_conflict_verdict_with_a_trailing_newline if {
	not denied(edit_event(CONFLICTED, concat("", [conflict_verdict("cherry-pick", CONFLICTED), "\n"])))
}

# An ordinary edit with no conflict in progress gets the ordinary verdict and is refused.
test_deny_ordinary_edit_with_no_conflict_in_progress if {
	denied(edit_event(CONFLICTED, UNPROVEN_SPENT))
}

# A verdict about one conflicted file must not open another.
test_deny_conflict_verdict_naming_a_different_file if {
	denied(edit_event(
		"/home/banon/projects/er-mods-rs/.worktrees/ledge-reveal-check/crates/er-npc-summons/src/lib.rs",
		conflict_verdict("rebase", CONFLICTED),
	))
}

test_deny_conflict_verdict_whose_path_is_only_a_prefix if {
	denied(edit_event(CONFLICTED, conflict_verdict("rebase", "/home/banon/projects/er-mods-rs/.worktrees/ledge-reveal-check/crates/er-npc-summons/src/addr")))
}

test_deny_conflict_verdict_with_an_unknown_operation if {
	denied(edit_event(CONFLICTED, conflict_verdict("stash", CONFLICTED)))
}

test_deny_conflict_verdict_carrying_a_second_line if {
	denied(edit_event(CONFLICTED, concat("", [conflict_verdict("rebase", CONFLICTED), "\nPROVEN"])))
}

# The Bash spelling is never admitted by a conflict verdict.
test_deny_bash_write_with_a_conflict_verdict if {
	denied(bash_event(
		"sed -i '/^<<<<<<<\\|^=======\\|^>>>>>>>/d' crates/er-npc-summons/src/addr.rs",
		conflict_verdict("rebase", "crates/er-npc-summons/src/addr.rs"),
	))
}

test_deny_conflict_verdict_from_a_failure_record if {
	denied(edit_event(CONFLICTED, {"error": "x", "exit_code": 1, "output": conflict_verdict("rebase", CONFLICTED), "success": false}))
}

# --- an edit that changes only comments (2026-11-28) -----------------------------------
#
# The reader answers `COMMENT-ONLY path=<file_path>` when lexing the file before and after
# finds every code word unchanged; the policy admits it for that path and the write tools only.

COMMENTED := "crates/er-hook/src/lib.rs"

comment_verdict(path) := concat("", ["COMMENT-ONLY path=", path])

test_allow_edit_with_a_comment_only_verdict if {
	not denied(edit_event(COMMENTED, comment_verdict(COMMENTED)))
}

test_allow_multiedit_with_a_comment_only_verdict if {
	not denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "MultiEdit",
		"tool_input": {"file_path": COMMENTED},
		"signals": {"frida_evidence": concat("", [comment_verdict(COMMENTED), "\n"])},
	})
}

test_deny_comment_only_verdict_naming_a_different_file if {
	denied(edit_event("crates/er-hook/src/mem.rs", comment_verdict(COMMENTED)))
}

test_deny_comment_only_verdict_carrying_a_second_line if {
	denied(edit_event(COMMENTED, concat("", [comment_verdict(COMMENTED), "\nPROVEN"])))
}

test_deny_bash_write_with_a_comment_only_verdict if {
	denied(bash_event(concat("", ["sed -i '/^\\s*\\/\\//d' ", COMMENTED]), comment_verdict(COMMENTED)))
}

test_deny_comment_only_verdict_from_a_failure_record if {
	denied(edit_event(COMMENTED, {"error": "x", "exit_code": 1, "output": comment_verdict(COMMENTED), "success": false}))
}

# --- an edit that only deletes items nothing references -------------------------------
#
# The reader answers `DEAD-CODE-DELETION items=<names> path=<file_path>` when the edit only
# removes whole items whose names appear nowhere else; which edits earn it (an unreferenced const,
# not a referenced one, not a deletion with a line added, not a statement cut from a test body) is
# its selftest. Checked here: the verdict opens only the path it names, only for the write tools,
# and a refusal line carrying the reason stays a refusal.

DEAD := "crates/er-quickload/src/constants.rs"

dead_verdict(path) := concat("", ["DEAD-CODE-DELETION items=TITLE_SCENE_RVA,unused_fn path=", path])

test_allow_edit_with_a_dead_code_verdict if {
	not denied(edit_event(DEAD, dead_verdict(DEAD)))
}

test_allow_write_with_a_dead_code_verdict_and_a_trailing_newline if {
	not denied(object.union(edit_event(DEAD, concat("", [dead_verdict(DEAD), "\n"])), {"tool_name": "Write"}))
}

test_allow_multiedit_with_a_dead_code_verdict if {
	not denied(object.union(edit_event(DEAD, dead_verdict(DEAD)), {"tool_name": "MultiEdit"}))
}

test_deny_dead_code_verdict_naming_a_different_file if {
	denied(edit_event("crates/er-quickload/src/lib.rs", dead_verdict(DEAD)))
}

test_deny_dead_code_verdict_with_no_items if {
	denied(edit_event(DEAD, concat("", ["DEAD-CODE-DELETION items= path=", DEAD])))
}

test_deny_dead_code_verdict_carrying_a_second_line if {
	denied(edit_event(DEAD, concat("", [dead_verdict(DEAD), "\nPROVEN"])))
}

test_deny_bash_write_with_a_dead_code_verdict if {
	denied(bash_event(concat("", ["sed -i '5d' ", DEAD]), dead_verdict(DEAD)))
}

test_deny_dead_code_verdict_from_a_failure_record if {
	denied(edit_event(DEAD, {"error": "x", "exit_code": 1, "output": dead_verdict(DEAD), "success": false}))
}

# The reader's refusal: a deletion of a name still referenced is the ordinary refusal, and the
# reason it gives reaches the agent in the deny message.
REFERENCED_REFUSAL := concat("", [UNPROVEN_NOTHING, " ; dead-code deletion not admitted: `TITLE_SCENE_RVA` is still referenced at crates/er-quickload/src/title.rs:12"])

test_deny_dead_code_refusal_quotes_the_referenced_item if {
	some decision in guard.deny with input as edit_event(DEAD, REFERENCED_REFUSAL)
	decision.rule_id == RULE
	contains(decision.reason, "`TITLE_SCENE_RVA` is still referenced at crates/er-quickload/src/title.rs:12")
}

test_deny_dead_code_refusal_for_an_added_line if {
	denied(edit_event(DEAD, concat("", [UNPROVEN_NOTHING, " ; dead-code deletion not admitted: the edit adds or changes a non-blank line, so it is not only a deletion"])))
}

# --- putting a file, or part of one, back to its committed content ---------------------------
#
# The reader answers `REVERT-TO-HEAD path=<file_path>` for a write tool whose result only undoes
# uncommitted changes, and `REVERT-TO-HEAD bash command=<command>` for one literal
# `git checkout [HEAD] -- <paths>` or `git restore ... <paths>`. Which edits and commands earn it
# (not a line HEAD lacks, not another ref, not `--source=HEAD~1`) is its selftest. Checked here:
# each verdict opens only the path or command it names.

REVERTED := "crates/er-loading-portrait-core/src/resource_readback.rs"

revert_verdict(path) := concat("", ["REVERT-TO-HEAD path=", path])

REVERT_CHECKOUT := concat("", ["git checkout -- ", REVERTED])

bash_revert_verdict(cmd) := concat("", ["REVERT-TO-HEAD bash command=", cmd])

test_allow_edit_with_a_revert_verdict if {
	not denied(edit_event(REVERTED, revert_verdict(REVERTED)))
}

test_allow_write_with_a_revert_verdict_and_a_trailing_newline if {
	not denied(object.union(edit_event(REVERTED, concat("", [revert_verdict(REVERTED), "\n"])), {"tool_name": "Write"}))
}

test_allow_multiedit_with_a_revert_verdict if {
	not denied(object.union(edit_event(REVERTED, revert_verdict(REVERTED)), {"tool_name": "MultiEdit"}))
}

test_deny_revert_verdict_naming_a_different_file if {
	denied(edit_event("crates/er-loading-portrait-core/src/lib.rs", revert_verdict(REVERTED)))
}

test_deny_revert_verdict_carrying_a_second_line if {
	denied(edit_event(REVERTED, concat("", [revert_verdict(REVERTED), "\nPROVEN"])))
}

test_deny_revert_verdict_from_a_failure_record if {
	denied(edit_event(REVERTED, {"error": "x", "exit_code": 1, "output": revert_verdict(REVERTED), "success": false}))
}

test_deny_bash_write_with_a_write_tool_revert_verdict if {
	denied(bash_event(REVERT_CHECKOUT, revert_verdict(REVERTED)))
}

test_allow_git_checkout_with_its_own_revert_verdict if {
	not denied(bash_event(REVERT_CHECKOUT, bash_revert_verdict(REVERT_CHECKOUT)))
}

test_allow_git_restore_with_its_own_revert_verdict_and_a_trailing_newline if {
	restore := concat("", ["git restore --staged --worktree ", REVERTED])
	not denied(bash_event(restore, concat("", [bash_revert_verdict(restore), "\n"])))
}

test_deny_git_checkout_with_no_revert_verdict if {
	denied(bash_event(REVERT_CHECKOUT, UNPROVEN_SPENT))
}

# The reader refuses these, so their verdict is the ordinary one; a verdict about the plain
# checkout does not open them.
test_deny_git_checkout_of_another_ref_with_the_plain_checkouts_verdict if {
	other := concat("", ["git checkout main -- ", REVERTED])
	denied(bash_event(other, bash_revert_verdict(REVERT_CHECKOUT)))
}

test_deny_git_restore_from_an_older_commit_with_the_plain_checkouts_verdict if {
	older := concat("", ["git restore --source=HEAD~1 ", REVERTED])
	denied(bash_event(older, bash_revert_verdict(REVERT_CHECKOUT)))
}

test_deny_bash_command_extending_the_reverted_one if {
	longer := concat("", [REVERT_CHECKOUT, " && sed -i 's/a/b/' ", REVERTED])
	denied(bash_event(longer, bash_revert_verdict(REVERT_CHECKOUT)))
}

test_deny_bash_revert_verdict_carrying_a_second_line if {
	denied(bash_event(REVERT_CHECKOUT, concat("", [bash_revert_verdict(REVERT_CHECKOUT), "\nPROVEN"])))
}

test_deny_edit_with_a_bash_revert_verdict if {
	denied(edit_event(REVERTED, bash_revert_verdict(REVERT_CHECKOUT)))
}

# --- the same, typed as a plain `sed -i` (2026-12-05) ------------------------------------
#
# The reader answers `COMMENT-ONLY bash command=<command>` when one literal `sed -i`, replayed
# sandboxed on a copy, leaves every code word as it was. Which seds earn it -- a comment changed,
# not code, not a `//` inside a string literal -- is the reader's selftest; what is checked here is
# that the verdict opens only the command it repeats.

COMMENT_SED := concat("", ["sed -i 's|scan-struct-field-access.py|x86-disp-scan.py|' ", COMMENTED])

bash_comment_verdict(cmd) := concat("", ["COMMENT-ONLY bash command=", cmd])

test_allow_bash_sed_with_its_own_comment_only_verdict if {
	not denied(bash_event(COMMENT_SED, bash_comment_verdict(COMMENT_SED)))
}

test_allow_bash_sed_with_its_own_comment_only_verdict_and_a_trailing_newline if {
	not denied(bash_event(COMMENT_SED, concat("", [bash_comment_verdict(COMMENT_SED), "\n"])))
}

test_allow_lowercase_bash_with_its_own_comment_only_verdict if {
	not denied(object.union(bash_event(COMMENT_SED, bash_comment_verdict(COMMENT_SED)), {"tool_name": "bash"}))
}

# The sed the reader judged was a comment change; this one is a different command.
test_deny_bash_sed_whose_verdict_names_a_different_command if {
	code_sed := concat("", ["sed -i 's/fn f/fn g/' ", COMMENTED])
	denied(bash_event(code_sed, bash_comment_verdict(COMMENT_SED)))
}

# A verdict about a prefix of the command does not cover what was appended to it.
test_deny_bash_command_extending_the_judged_one if {
	longer := concat("", [COMMENT_SED, " crates/er-hook/src/mem.rs"])
	denied(bash_event(longer, bash_comment_verdict(COMMENT_SED)))
}

test_deny_bash_comment_only_verdict_carrying_a_second_line if {
	denied(bash_event(COMMENT_SED, concat("", [bash_comment_verdict(COMMENT_SED), "\nPROVEN"])))
}

test_deny_bash_comment_only_verdict_from_a_failure_record if {
	denied(bash_event(COMMENT_SED, {"error": "x", "exit_code": 1, "output": bash_comment_verdict(COMMENT_SED), "success": false}))
}

# The Bash verdict does not open a write tool, whose file_path it never names.
test_deny_edit_with_a_bash_comment_only_verdict if {
	denied(edit_event(COMMENTED, bash_comment_verdict(COMMENT_SED)))
}

# With no verdict the same sed is refused, as every Bash write of a crate source is.
test_deny_bash_comment_sed_with_no_verdict if {
	denied(bash_event(COMMENT_SED, UNPROVEN_NOTHING))
}

# --- the user's waiver (2026-10-22) ------------------------------------------------------------
#
# Copied from `scripts/er-frida-evidence.py`'s format string, which its selftest asserts.
PROVEN_WAIVER := "PROVEN waiver crate=er-quickload reason='pure move: dissolve src/experiments/ into src/'"

test_allow_the_waived_crate if {
	count(guard.deny) == 0 with input as edit_event("crates/er-quickload/src/lib.rs", PROVEN_WAIVER)
}

test_allow_the_waived_crate_in_a_worktree if {
	count(guard.deny) == 0 with input as edit_event(
		"/home/u/er-mods-rs/.worktrees/x/crates/er-quickload/src/lifecycle.rs",
		PROVEN_WAIVER,
	)
}

# A waiver is no wider than telemetry: it must not fall through to the unscoped Frida rule.
test_deny_another_crate_on_a_waiver if {
	denied(edit_event("crates/er-title-flow/src/lib.rs", PROVEN_WAIVER))
}

test_deny_a_waiver_verdict_with_no_crate_field if {
	denied(edit_event("crates/er-quickload/src/lib.rs", "PROVEN waiver reason='x'"))
}

test_deny_the_agent_issuing_a_waiver if {
	denied(bash_event(
		"python3 scripts/er-frida-evidence.py --waive --crate er-quickload --reason 'pure move, no behaviour change'",
		PROVEN,
	))
}

# --- two waivers recorded together, judged from Bash ---------------------------------------------
#
# Waivers for er-quickload and er-quit-menu-core, recorded a second apart. An Edit of er-quickload
# was admitted, while `cd <worktree>/crates/er-quickload/src && sed -i ... constants/<f>.rs` was
# refused with `PROVEN waiver crate=er-quit-menu-core`: the reader found no literal `crates/**.rs`
# path in the command, judged no crate, and printed the newest record in the log. The reader now
# judges every crate a command names (a `cd` operand, a directory, the cwd) against its own newest
# record, and the verdicts below are what it prints for that log, copied from
# `scripts/er-frida-evidence.py --check` (its selftest asserts the same cases).
TWO_WAIVER_CD_SED := "cd /home/u/er-mods-rs/.claude/worktrees/a/crates/er-quickload/src && sed -i '1i use super::*;' constants/anti_debug.rs"

TWO_WAIVER_SED := "sed -i 's/a/b/' crates/er-quickload/src/lib.rs"

TWO_WAIVER_BOTH_SED := "sed -i 's/a/b/' crates/er-quickload/src/lib.rs crates/er-quit-menu-core/src/lib.rs"

PROVEN_WAIVER_QUICKLOAD := "PROVEN waiver crate=er-quickload reason='include! to mod conversion, no behavior change'"

PROVEN_WAIVER_BOTH := "PROVEN waiver crate=er-quickload,er-quit-menu-core per-crate: PROVEN waiver crate=er-quickload reason='include! to mod conversion, no behavior change' | PROVEN waiver crate=er-quit-menu-core reason='remove unread portrait_loaded_slot seam, no behavior change'"

PROVEN_WAIVER_QUIT_MENU := "PROVEN waiver crate=er-quit-menu-core reason='remove unread portrait_loaded_slot seam, no behavior change'"

test_allow_a_bash_sed_of_the_first_of_two_waived_crates if {
	count(guard.deny) == 0 with input as bash_event(TWO_WAIVER_SED, PROVEN_WAIVER_QUICKLOAD)
}

test_allow_a_bash_sed_after_a_cd_into_the_first_of_two_waived_crates if {
	count(guard.deny) == 0 with input as bash_event_in(
		TWO_WAIVER_CD_SED,
		PROVEN_WAIVER_QUICKLOAD,
		"/home/u/er-mods-rs/.claude/worktrees/a",
	)
}

test_allow_a_bash_sed_of_both_waived_crates_on_the_per_crate_verdict if {
	count(guard.deny) == 0 with input as bash_event(TWO_WAIVER_BOTH_SED, PROVEN_WAIVER_BOTH)
}

# The verdict the old reader printed for that command still refuses it: the scope check in the
# policy is what keeps one crate's waiver from opening another's files.
test_deny_a_bash_sed_of_one_crate_on_the_other_crates_waiver if {
	denied(bash_event_in(TWO_WAIVER_CD_SED, PROVEN_WAIVER_QUIT_MENU, "/home/u/er-mods-rs/.claude/worktrees/a"))
}

# A per-crate verdict listing one crate does not open the other crate the command writes.
test_deny_the_unlisted_crate_of_a_two_crate_bash_sed if {
	denied(bash_event(TWO_WAIVER_BOTH_SED, concat("", [PROVEN_WAIVER_QUICKLOAD, " ; still shut: er-quit-menu-core: UNPROVEN spent-by-commit x"])))
}

test_allow_the_agent_reading_the_verdict if {
	count(guard.deny) == 0 with input as bash_event("python3 scripts/er-frida-evidence.py --check", UNPROVEN_NOTHING)
}

# --- the waiver guard reads execution, not mention (2026-10-27) ----------------------------------
#
# The handover the guard's own message asks for: the waiver written into a file by a heredoc and
# the file handed to the kitty helper. Refused by the substring rule this replaced.
WAIVE_LINE := "python3 /home/banon/projects/er-mods-rs/scripts/er-frida-evidence.py --waive --crate er-npc-summons --reason 'pure move'"

KITTY_LINE := "python3 scripts/kitty-user-command.py --title 'waive npc-summons' --why 'The waiver is the user to issue.' --command-file $S/waive.sh"

waiver_handover(sep) := concat("", [
	"S=/tmp/claude-1000/x/scratchpad; cat > $S/waive.sh <<'EOF'", sep,
	WAIVE_LINE, sep,
	"EOF", sep,
	KITTY_LINE,
])

waived(cmd) if {
	some decision in guard.deny with input as bash_event(cmd, PROVEN)
	contains(decision.reason, "issuing a waiver")
}

test_allow_waiver_heredoc_handed_to_kitty_helper if {
	not waived(waiver_handover("\n"))
}

# The production engine turns every unquoted newline into a space before a policy runs.
test_allow_waiver_heredoc_handed_to_kitty_helper_as_delivered if {
	not waived(waiver_handover(" "))
}

test_allow_waiver_inline_to_kitty_helper if {
	not waived(concat("", [
		"python3 scripts/kitty-user-command.py --title t --why w -- ",
		"'python3 /home/banon/projects/er-mods-rs/scripts/er-frida-evidence.py --waive --crate x --reason y'",
	]))
}

test_allow_searching_the_help_for_the_flag if {
	not waived(`python3 -c "import re,subprocess; h=subprocess.run(['python3','scripts/er-frida-evidence.py','--help'],capture_output=True,text=True).stdout; print(re.findall(r'--waive.*', h))"`)
}

test_allow_piping_the_help_into_a_search if {
	not waived(`python3 scripts/er-frida-evidence.py --help | python3 -c "import sys; print([l for l in sys.stdin if '--waive' in l])"`)
}

test_allow_a_memory_naming_the_waiver if {
	not waived("$HOME/.local/bin/bd remember 'the user issues waivers with python3 scripts/er-frida-evidence.py --waive --crate <c>'")
}

test_allow_the_flag_in_another_statement if {
	not waived("python3 scripts/er-frida-evidence.py --check; echo --waive")
}

test_deny_waiver_by_absolute_path if {
	waived(WAIVE_LINE)
}

test_deny_waiver_with_equals_flag if {
	waived("python3 scripts/er-frida-evidence.py --waive=yes --crate x --reason y")
}

test_deny_waiver_run_directly if {
	waived("./scripts/er-frida-evidence.py --crate x --waive --reason y")
}

test_deny_waiver_behind_wrappers if {
	waived("cd /home/banon/projects/er-mods-rs && timeout 30 env X=1 python3 scripts/er-frida-evidence.py --waive --crate x --reason y")
}

test_deny_waiver_in_bash_c if {
	waived("bash -c 'python3 scripts/er-frida-evidence.py --waive --crate x --reason y'")
}

test_deny_waiver_in_sh_c_double_quoted if {
	waived(`sh -c "python3 scripts/er-frida-evidence.py --waive --crate x --reason y"`)
}

test_deny_waiver_echoed_into_a_shell if {
	waived("echo 'python3 scripts/er-frida-evidence.py --waive --crate x --reason y' | bash")
}

test_deny_waiver_heredoc_piped_into_a_shell if {
	waived(concat("\n", ["cat <<'EOF' | sh", WAIVE_LINE, "EOF"]))
}

test_deny_waiver_heredoc_fed_to_a_shell if {
	waived(concat("\n", ["bash <<'EOF'", WAIVE_LINE, "EOF"]))
}

test_deny_waiver_heredoc_fed_to_a_shell_as_delivered if {
	waived(concat(" ", ["bash <<'EOF'", WAIVE_LINE, "EOF"]))
}

test_deny_waiver_written_then_run if {
	waived(concat("\n", ["cat > /tmp/w.sh <<'EOF'", WAIVE_LINE, "EOF", "bash /tmp/w.sh"]))
}

test_deny_waiver_written_then_run_as_delivered if {
	waived(concat(" ", ["cat > /tmp/w.sh <<'EOF'", WAIVE_LINE, "EOF", "bash /tmp/w.sh"]))
}

test_deny_waiver_written_then_sourced if {
	waived(concat("\n", ["cat > /tmp/w.sh <<'EOF'", WAIVE_LINE, "EOF", "source /tmp/w.sh"]))
}

# --- resolving a conflict, read from the edit itself ---------------------------
#
# Measured 2026-10-13: a `git rebase --onto` of two commits stopped on
# commit 4d0d7801 in `crates/er-npc-summons/src/addr.rs`, and the Edit resolving it was refused.
# Its `old_string` was the whole conflict block; its `new_string` kept the `#[cfg(windows)]`
# `ADD_INVENTORY_EQUIP` from the onto side and the `GET_SPAWN_POS` doc and constant from the
# commit, and dropped the commit's duplicate `CS_WORLD_GEOM_MAN_GLOBAL_RVA`. Every line of it was
# already committed on one side or the other. The live policy then had no verdict path for
# conflicts at all, so these cases hand the rule `UNPROVEN spent-by-commit`: only the shape of the
# edit can open the gate here.

ADDR := "/home/banon/projects/er-mods-rs/.claude/worktrees/agent-a483b0fd4a28e2baf/crates/er-npc-summons/src/addr.rs"

# The onto side.
ONTO_SIDE := [
	"/// `EquipGameData::AddInventoryEquip(egd, u32* handle, u32 quantity, bool, bool) -> i32`, the",
	"/// grant the lab's food and heal restock used (1.17.1 `0x140246480`, unmoved). The build importer",
	"/// declares it for its own grants.",
	"#[cfg(windows)]",
	"pub(crate) const ADD_INVENTORY_EQUIP: u32 =",
	"    er_build_import_runtime::grant::ADD_INVENTORY_EQUIP_RVA as u32;",
]

# The commit being replayed, 4d0d7801.
COMMIT_SIDE := [
	"/// `EquipGameData::AddInventoryEquip(egd, u32* handle, u32 quantity, bool, bool) -> i32`, the",
	"/// grant the lab's food and heal restock used (1.17.1 `0x140246480`, unmoved).",
	"pub(crate) const ADD_INVENTORY_EQUIP: u32 = 0x0024_6480;",
	"/// `SummonBuddyManager::GetSpawnPos_(mgr, u32 npcParamId, FloatVector4* in, FloatVector4* out)`:",
	"/// the summon reveal's ground snap, a sphere cast down through the point that leaves `out` equal",
	"/// to `in` on a miss (1.17.1 `0x1404bc950`, `IDENTICAL-WHOLE`).",
	"pub(crate) const GET_SPAWN_POS: u32 = 0x004b_c430;",
	"",
	"/// `CSWorldGeomMan*` global (1.17.1 `0x143d6dc18`), carried by the data map, whose row for it",
	"/// (`WORLD_SINGLETON_B_RVA`, 389/394 votes) another crate declares.",
	"pub(crate) const CS_WORLD_GEOM_MAN_GLOBAL_RVA: usize = 0x3d6_9ba8;",
]

# The `GET_SPAWN_POS` doc and constant: the commit side's lines 3 through 6.
GET_SPAWN_POS_LINES := array.slice(COMMIT_SIDE, 3, 7)

COMMIT_SUBJECT := "4d0d7801 (fix(er-npc-summons): build ledge-side companions on ground, log their reveal)"

conflict_block(ours, theirs) := concat("\n", array.concat(
	array.concat(["<<<<<<< HEAD"], ours),
	array.concat(array.concat(["======="], theirs), [concat(" ", [">>>>>>>", COMMIT_SUBJECT])]),
))

# The same block in `merge.conflictStyle = diff3`, with the merge base between the two sides.
diff3_block(ours, base, theirs) := concat("\n", array.concat(
	array.concat(array.concat(["<<<<<<< HEAD"], ours), array.concat([concat(" ", ["||||||| parent of", COMMIT_SUBJECT])], base)),
	array.concat(array.concat(["======="], theirs), [concat(" ", [">>>>>>>", COMMIT_SUBJECT])]),
))

THE_REFUSED_RESOLUTION := concat("\n", array.concat(ONTO_SIDE, GET_SPAWN_POS_LINES))

resolution_edit(old, new) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Edit",
	"tool_input": {"file_path": ADDR, "old_string": old, "new_string": new},
	"signals": {"frida_evidence": UNPROVEN_SPENT},
}

resolution_multiedit(edits) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "MultiEdit",
	"tool_input": {"file_path": ADDR, "edits": edits},
	"signals": {"frida_evidence": UNPROVEN_SPENT},
}

test_allow_the_addr_rs_resolution_that_was_refused if {
	count(guard.deny) == 0 with input as resolution_edit(
		conflict_block(ONTO_SIDE, COMMIT_SIDE),
		THE_REFUSED_RESOLUTION,
	)
}

test_allow_a_resolution_keeping_only_one_side if {
	count(guard.deny) == 0 with input as resolution_edit(
		conflict_block(ONTO_SIDE, COMMIT_SIDE),
		concat("\n", COMMIT_SIDE),
	)
}

test_allow_a_resolution_of_a_block_with_a_base_section if {
	count(guard.deny) == 0 with input as resolution_edit(
		diff3_block(ONTO_SIDE, ["pub(crate) const ADD_INVENTORY_EQUIP: u32 = 0x0024_6400;"], COMMIT_SIDE),
		THE_REFUSED_RESOLUTION,
	)
}

# Context around the block is committed code too, and is admitted as long as it is kept exactly.
test_allow_a_resolution_with_context_kept_around_the_block if {
	before := "pub(crate) const DAMAGE_MODULE_OWNER: usize = 0x8;\n"
	after := "\n\n/// `CSWorldGeomMan` -> `+0x20` an MSVC `std::map` of loaded blocks (node `+0x28` block data), and\n"
	count(guard.deny) == 0 with input as resolution_edit(
		concat("", [before, conflict_block(ONTO_SIDE, COMMIT_SIDE), after]),
		concat("", [before, THE_REFUSED_RESOLUTION, after]),
	)
}

test_allow_a_side_line_whose_trailing_whitespace_was_dropped if {
	count(guard.deny) == 0 with input as resolution_edit(
		conflict_block(["#[cfg(windows)]   ", "pub(crate) const A: u32 = 1;\r"], ["pub(crate) const B: u32 = 2;"]),
		"#[cfg(windows)]\npub(crate) const A: u32 = 1;\npub(crate) const B: u32 = 2;",
	)
}

# Keeping neither side is a resolution too, and the policy's residue note says it is admitted.
test_allow_an_empty_resolution_that_keeps_neither_side if {
	count(guard.deny) == 0 with input as resolution_edit(conflict_block(ONTO_SIDE, COMMIT_SIDE), "")
}

test_allow_a_multiedit_whose_every_edit_resolves_a_block if {
	count(guard.deny) == 0 with input as resolution_multiedit([
		{"old_string": conflict_block(ONTO_SIDE, COMMIT_SIDE), "new_string": THE_REFUSED_RESOLUTION},
		{"old_string": conflict_block(["mod lab_brain;"], ["mod reveal;"]), "new_string": "mod lab_brain;\nmod reveal;"},
	])
}

# The resolution is new behaviour the moment it carries a line neither side committed.
test_deny_a_resolution_that_adds_a_line_on_neither_side if {
	denied(resolution_edit(
		conflict_block(ONTO_SIDE, COMMIT_SIDE),
		concat("\n", array.concat(GET_SPAWN_POS_LINES, ["pub(crate) const GET_SPAWN_POS_FALLBACK: u32 = 0x004b_c500;"])),
	))
}

# Leading whitespace is part of the line, so a re-indented side line is a line on neither side.
test_deny_a_re_indented_side_line if {
	denied(resolution_edit(
		conflict_block(ONTO_SIDE, COMMIT_SIDE),
		concat("\n", array.concat(array.slice(ONTO_SIDE, 0, 5), ["er_build_import_runtime::grant::ADD_INVENTORY_EQUIP_RVA as u32;"])),
	))
}

test_deny_a_resolution_that_keeps_a_marker if {
	denied(resolution_edit(
		conflict_block(ONTO_SIDE, COMMIT_SIDE),
		concat("\n", array.concat(["<<<<<<< HEAD"], ONTO_SIDE)),
	))
}

test_deny_a_resolution_that_keeps_the_separator if {
	denied(resolution_edit(
		conflict_block(ONTO_SIDE, COMMIT_SIDE),
		concat("\n", array.concat(array.concat(ONTO_SIDE, ["======="]), GET_SPAWN_POS_LINES)),
	))
}

# A line used more often than the sides hold it duplicates committed code: a doubled call runs
# twice.
test_deny_a_side_line_used_twice if {
	denied(resolution_edit(
		conflict_block(["    reveal::install();"], ["    squad_facts::install();"]),
		"    reveal::install();\n    reveal::install();\n    squad_facts::install();",
	))
}

# The base is what both sides changed. Taking it back is neither committed tip.
test_deny_a_line_found_only_in_the_base_section if {
	denied(resolution_edit(
		diff3_block(ONTO_SIDE, ["pub(crate) const ADD_INVENTORY_EQUIP: u32 = 0x0024_6400;"], COMMIT_SIDE),
		"pub(crate) const ADD_INVENTORY_EQUIP: u32 = 0x0024_6400;",
	))
}

# Without markers there is no conflict, so a subset of the old text is an ordinary deletion, and
# this gate has never let a deletion through without proof.
test_deny_a_plain_deletion_with_no_conflict_markers if {
	denied(resolution_edit(
		concat("\n", COMMIT_SIDE),
		concat("\n", GET_SPAWN_POS_LINES),
	))
}

test_deny_dropping_context_outside_the_block if {
	before := "pub(crate) const DAMAGE_MODULE_OWNER: usize = 0x8;\n"
	denied(resolution_edit(
		concat("", [before, conflict_block(ONTO_SIDE, COMMIT_SIDE)]),
		THE_REFUSED_RESOLUTION,
	))
}

test_deny_changing_context_outside_the_block if {
	denied(resolution_edit(
		concat("", ["pub(crate) const DAMAGE_MODULE_OWNER: usize = 0x8;\n", conflict_block(ONTO_SIDE, COMMIT_SIDE)]),
		concat("", ["pub(crate) const DAMAGE_MODULE_OWNER: usize = 0x10;\n", THE_REFUSED_RESOLUTION]),
	))
}

test_deny_a_block_that_is_never_closed if {
	denied(resolution_edit(
		concat("\n", array.concat(array.concat(["<<<<<<< HEAD"], ONTO_SIDE), array.concat(["======="], COMMIT_SIDE))),
		THE_REFUSED_RESOLUTION,
	))
}

test_deny_markers_out_of_order if {
	denied(resolution_edit(
		concat("\n", array.concat(array.concat(["======="], ONTO_SIDE), array.concat(["<<<<<<< HEAD"], array.concat(COMMIT_SIDE, [">>>>>>> 4d0d7801"])))),
		THE_REFUSED_RESOLUTION,
	))
}

# A Write replaces the whole file and shows no block to choose from.
test_deny_a_write_of_the_resolved_file if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Write",
		"tool_input": {"file_path": ADDR, "content": THE_REFUSED_RESOLUTION},
		"signals": {"frida_evidence": UNPROVEN_SPENT},
	})
}

test_deny_a_multiedit_where_one_edit_is_not_a_resolution if {
	denied(resolution_multiedit([
		{"old_string": conflict_block(ONTO_SIDE, COMMIT_SIDE), "new_string": THE_REFUSED_RESOLUTION},
		{"old_string": "mod reveal;", "new_string": "mod reveal;\nmod ledge;"},
	]))
}

test_deny_a_multiedit_carrying_an_entry_that_is_not_an_object if {
	denied(resolution_multiedit([
		{"old_string": conflict_block(ONTO_SIDE, COMMIT_SIDE), "new_string": THE_REFUSED_RESOLUTION},
		"mod ledge;",
	]))
}

test_deny_an_empty_multiedit if {
	denied(resolution_multiedit([]))
}

# The Bash rule reads no `old_string`, so the shape cannot open it.
test_deny_a_bash_rewrite_of_the_conflicted_file if {
	denied(bash_event("sed -i '/^<<<<<<<\\|^=======\\|^>>>>>>>/d' crates/er-npc-summons/src/addr.rs", UNPROVEN_SPENT))
}

# A refused resolution says which shape would have been admitted, because "go and measure" is the
# wrong instruction for a conflict.
test_reason_explains_a_refused_resolution if {
	some decision in guard.deny with input as resolution_edit(
		conflict_block(ONTO_SIDE, COMMIT_SIDE),
		concat("\n", array.concat(GET_SPAWN_POS_LINES, ["pub(crate) const GET_SPAWN_POS_FALLBACK: u32 = 0x004b_c500;"])),
	)
	decision.rule_id == RULE
	contains(decision.reason, "replaces a git conflict block")
	contains(decision.reason, ADDR)
}

test_reason_for_an_ordinary_edit_does_not_mention_conflicts if {
	some decision in guard.deny with input as edit_event("crates/er-quickload/src/lib.rs", UNPROVEN_SPENT)
	decision.rule_id == RULE
	not contains(decision.reason, "conflict block")
}

# --- the compiler as the instrument: an edit that only moves a `cfg` line ------
#
# Neither instrument above can measure which items a feature set compiles: Frida has no address
# for a constant nothing references, and no live run prints what a `cfg` removed. `cargo xwin
# check` answers it offline in about ninety seconds, so the gate used to demand a game launch to
# license an attribute. The carve-out is decided from the tool input -- strip the lines that are
# nothing but a `cfg` attribute from both sides and the rest must be identical text -- and every
# test below that denies is a test of that comparison holding.
#
# The verdict handed in is deliberately `UNPROVEN_NOTHING` throughout: this class must pass with
# no measurement at all, or it has changed nothing.

cfg_edit_event(path, old, new) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Edit",
	"tool_input": {"file_path": path, "old_string": old, "new_string": new},
	"signals": {"frida_evidence": UNPROVEN_NOTHING},
}

CONSTANT_BODY := "pub(crate) const TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA: usize =\n    er_game_base::rva::TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA;"

# The edit this carve-out was written for: the loading-cover detour moved off the
# variadic binder, the only remaining reader sat behind feature `quit-rows`, and the
# `autoload,loading-cover,portrait,menu-trace` check failed with `constant ... is never used`.
test_allow_the_feature_gate_that_repairs_a_dead_code_error if {
	count(guard.deny) == 0 with input as cfg_edit_event(
		"crates/er-quickload/src/constants/stats_panel_background.rs",
		CONSTANT_BODY,
		concat("\n", [`#[cfg(feature = "quit-rows")]`, CONSTANT_BODY]),
	)
}

test_allow_the_same_edit_by_absolute_worktree_path if {
	count(guard.deny) == 0 with input as cfg_edit_event(
		"/home/u/er-mods-rs/.worktrees/pr475/crates/er-quickload/src/constants/stats_panel_background.rs",
		CONSTANT_BODY,
		concat("\n", [`#[cfg(feature = "quit-rows")]`, CONSTANT_BODY]),
	)
}

# Removal is the same class. A gate that only allowed adding one would refuse half the repairs.
test_allow_removing_a_feature_gate if {
	count(guard.deny) == 0 with input as cfg_edit_event(
		"crates/er-quickload/src/constants/system_quit.rs",
		concat("\n", [`#[cfg(feature = "quit-rows")]`, CONSTANT_BODY]),
		CONSTANT_BODY,
	)
}

test_allow_rewording_which_feature_the_gate_names if {
	count(guard.deny) == 0 with input as cfg_edit_event(
		"crates/er-quickload/src/constants/system_quit.rs",
		concat("\n", [`#[cfg(feature = "quit-rows")]`, CONSTANT_BODY]),
		concat("\n", [`#[cfg(all(feature = "quit-rows", not(feature = "menu-trace")))]`, CONSTANT_BODY]),
	)
}

test_allow_an_indented_gate_inside_a_block if {
	count(guard.deny) == 0 with input as cfg_edit_event(
		"crates/er-quit-menu-core/src/scaleform_proxy.rs",
		"    fn row(&self) -> usize {",
		"    #[cfg(feature = \"quit-rows\")]\n    fn row(&self) -> usize {",
	)
}

# `#[cfg_attr(...)]` is not in the class and its absence is load-bearing, not an oversight. A
# `cfg` decides whether an item exists, which the compiler adjudicates completely; a `cfg_attr`
# injects some other attribute, and `path = "other.rs"` points a `mod` at a different file
# without the compiler having anything to say about the substitution.
test_deny_a_cfg_attr_line if {
	denied(cfg_edit_event(
		"crates/er-game-base/src/rva.rs",
		"pub struct Rva(usize);",
		"#[cfg_attr(feature = \"serde\", derive(Debug))]\npub struct Rva(usize);",
	))
}

test_deny_a_cfg_attr_that_repoints_a_module if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"mod experiments;",
		"#[cfg_attr(feature = \"quit-rows\", path = \"other.rs\")]\nmod experiments;",
	))
}

# --- and every way of carrying something else along with it is refused --------
#
# These matter more than the four above. The carve-out is only as narrow as its comparison, so
# each of these is a way the comparison could have been fooled.

# A body change riding along with the attribute. The constant's value moves, so the remainder
# differs and the whole edit is refused -- the attribute does not license the line beside it.
test_deny_a_body_change_smuggled_beside_the_gate if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/constants/stats_panel_background.rs",
		CONSTANT_BODY,
		concat("\n", [
			`#[cfg(feature = "quit-rows")]`,
			"pub(crate) const TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA: usize = 0x74b140;",
		]),
	))
}

# An attribute sharing its physical line with an item. It opens with `#[cfg(` and closes with
# `)]`, so only the `;` check tells it from a real attribute line.
test_deny_an_attribute_sharing_its_line_with_a_statement if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"pub(crate) const A: usize = 1;",
		"#[cfg(feature = \"quit-rows\")] pub(crate) const SMUGGLED: usize = 2; #[cfg(feature = \"x\")]\npub(crate) const A: usize = 1;",
	))
}

# The same trick with a block instead of a statement, which the brace check is what catches.
test_deny_an_attribute_sharing_its_line_with_a_block if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"pub(crate) const A: usize = 1;",
		"#[cfg(feature = \"x\")] fn smuggled() { boom() } #[cfg(feature = \"y\")]\npub(crate) const A: usize = 1;",
	))
}

# Deleting a line of real code while adding an attribute.
test_deny_a_deletion_carried_under_a_gate if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"let a = first();\nlet b = second();",
		"#[cfg(feature = \"quit-rows\")]\nlet a = first();",
	))
}

# Reordering two lines is a code change, and the comparison is over joined text precisely so
# that it reads as one. If this ever passes, the remainder is being compared as a set.
test_deny_a_reorder_carried_under_a_gate if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"let a = first();\nlet b = second();",
		"#[cfg(feature = \"quit-rows\")]\nlet b = second();\nlet a = first();",
	))
}

# Whitespace is not nothing in this comparison. The remainder is compared byte for byte, so a
# re-indent rides in on nobody's attribute.
test_deny_a_reindent_carried_under_a_gate if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"    let a = first();",
		"#[cfg(feature = \"quit-rows\")]\n        let a = first();",
	))
}

# An item the loader names rather than Rust. The compiler cannot tell that one of these is still
# wanted, so it is not the instrument and the carve-out steps aside.
test_deny_a_gate_on_a_no_mangle_export if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"#[no_mangle]\npub extern \"system\" fn DllMain() -> u32 { 1 }",
		"#[cfg(feature = \"quit-rows\")]\n#[no_mangle]\npub extern \"system\" fn DllMain() -> u32 { 1 }",
	))
}

test_deny_a_gate_on_an_export_name if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"#[export_name = \"er_entry\"]\npub extern \"system\" fn entry() {}",
		"#[cfg(feature = \"quit-rows\")]\n#[export_name = \"er_entry\"]\npub extern \"system\" fn entry() {}",
	))
}

# An inner attribute takes the whole file with it, and what the file holds is out of view of an
# edit that only replaces its first line.
test_deny_an_inner_crate_level_gate if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"//! The injectable DLL.",
		"#![cfg(feature = \"quit-rows\")]\n//! The injectable DLL.",
	))
}

# An attribute wrapped over several physical lines: none of them is a complete attribute, so the
# remainder differs and it is refused. The safe direction, and the reason to keep it in a test.
test_deny_a_gate_wrapped_across_lines if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"pub(crate) const A: usize = 1;",
		"#[cfg(all(\n    feature = \"quit-rows\",\n    feature = \"autoload\"\n))]\npub(crate) const A: usize = 1;",
	))
}

# An ordinary edit with no attribute anywhere in it denies as it always did. The carve-out needs
# at least one `cfg` line on one side, or an edit that changes nothing would satisfy it.
test_deny_an_ordinary_edit_with_no_gate_in_it if {
	denied(cfg_edit_event(
		"crates/er-quickload/src/lib.rs",
		"let a = first();",
		"let a = second();",
	))
}

# --- and only the Edit tool, whose input says what it replaces ----------------

# A Write replaces the whole file and hands over no `old_string`, so nothing here can tell a
# gate from a rewrite.
test_deny_a_write_of_a_file_whose_content_is_only_a_gate if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Write",
		"tool_input": {
			"file_path": "crates/er-quickload/src/constants/stats_panel_background.rs",
			"content": concat("\n", [`#[cfg(feature = "quit-rows")]`, CONSTANT_BODY]),
		},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	})
}

test_deny_a_multiedit_of_the_same_shape if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "MultiEdit",
		"tool_input": {
			"file_path": "crates/er-quickload/src/constants/stats_panel_background.rs",
			"edits": [{
				"old_string": CONSTANT_BODY,
				"new_string": concat("\n", [`#[cfg(feature = "quit-rows")]`, CONSTANT_BODY]),
			}],
		},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	})
}

# An Edit carrying only half the pair. An absent key is not an empty string here, and the rule
# has to reach a refusal rather than go undefined on the way.
test_deny_an_edit_with_no_old_string if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"tool_input": {
			"file_path": "crates/er-quickload/src/lib.rs",
			"new_string": `#[cfg(feature = "quit-rows")]`,
		},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	})
}

test_deny_an_edit_whose_strings_are_not_strings if {
	denied({
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"tool_input": {"file_path": "crates/er-quickload/src/lib.rs", "old_string": 1, "new_string": 2},
		"signals": {"frida_evidence": UNPROVEN_NOTHING},
	})
}

# --- the Bash spelling is not widened by any of this --------------------------
#
# The shell forms carry no `old_string`, so nothing can check what they would replace. A `sed -i`
# that inserts exactly the attribute above is still refused, and that is the right answer.

test_deny_a_sed_that_inserts_the_same_gate if {
	denied(bash_event(
		`sed -i '135i #[cfg(feature = "quit-rows")]' crates/er-quickload/src/constants/stats_panel_background.rs`,
		UNPROVEN_NOTHING,
	))
}

test_deny_a_heredoc_rewrite_that_only_adds_a_gate if {
	denied(bash_event(
		"cat > crates/er-quickload/src/constants/stats_panel_background.rs <<'EOF'\n#[cfg(feature = \"quit-rows\")]\nEOF",
		UNPROVEN_NOTHING,
	))
}

# And a measured session still opens an edit that is not of this shape at all, which is the
# check that the carve-out was added beside the old rule rather than in place of it.
test_a_frida_verdict_still_opens_an_ordinary_edit if {
	count(guard.deny) == 0 with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Edit",
		"tool_input": {
			"file_path": "crates/er-quickload/src/lib.rs",
			"old_string": "let a = first();",
			"new_string": "let a = second();",
		},
		"signals": {"frida_evidence": PROVEN},
	}
}
