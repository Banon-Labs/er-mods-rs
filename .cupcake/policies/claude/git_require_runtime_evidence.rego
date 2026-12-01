# METADATA
# scope: package
# title: Refuse a push of game code that has never run
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-REQUIRE-RUNTIME-EVIDENCE
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
#     required_signals: ["runtime_evidence_for_head", "runtime_evidence_note"]
package cupcake.policies.claude.git_require_runtime_evidence

import rego.v1

import data.cupcake.system.commands

# A push of code that runs inside the game is refused when no run executed the pushed tip.
# `scripts/check-runtime-evidence.sh` (pre-push) is the second enforcement point.
#
# The reason uses `concat`: Cupcake's wasm runtime does not implement `sprintf`, which evaluates
# undefined and silences the rule while `cupcake eval` reports allow
# (`scripts/check-cupcake-wasm-builtins.py` checks the builtins against the runtime).
#
# The signal decides which repository the push is about (`scripts/cupcake_push_target_repo.py`)
# and what counts as evidence: a DLL log whose `build git=<sha>` line names the tip, not `+dirty`.
#
# Not on purpose: no crate changed (NOTRUNTIME), the signal cannot measure (UNKNOWN; the pre-push
# hook and CI still stand behind it), and whether the run passed (only that one ran).
deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	any_executed_push
	evidence_verdict == "MISSING"

	decision := {
		"rule_id": "ER-EFFECTS-REQUIRE-RUNTIME-EVIDENCE",
		"reason": concat("", [
			"This push carries changes under crates/ that have never run. ",
			evidence_note,
			". Build (scripts/er-build-dlls.sh), launch, and let the DLL write its log before ",
			"pushing -- or push a commit that does not change game code. Override deliberately ",
			"with ER_ALLOW_UNPROVEN_PUSH=1 in the signal's environment if you are pushing ",
			"something you know is unproven and have said so.",
		]),
		"severity": "HIGH",
	}
}

executed_texts := commands.input_executed_texts

any_executed_push if {
	some text in executed_texts
	is_git_push(lower(text))
}

# The same invocation shape the main-push guard recognises, including `git -C <repo> push` and the
# global options that may sit before the verb. Kept as its own copy rather than imported: these two
# policies are evaluated independently and a shared helper would couple their failure modes.
git_push_command_pattern := `(^|[;&|(
])\s*(command\s+)?git([ \t]+((-c|--git-dir|--work-tree|--namespace|--config-env)(=|[ \t]+)("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+)|--(bare|no-pager|paginate|literal-pathspecs|no-replace-objects|exec-path)(=("[^"\n]*"|'[^'\n]*'|[^ \t;&|()\n]+))?))*[ \t]+push([ \t;&|)\n]|$)`

is_git_push(cmd) if {
	regex.match(git_push_command_pattern, cmd)
}

# A bare word compared as a string, so the parsing stays in bash where it is selftested.
default evidence_verdict := "UNKNOWN"

evidence_verdict := trim_space(input.signals.runtime_evidence_for_head)

default evidence_note := "no measurement was available"

evidence_note := trim_space(input.signals.runtime_evidence_note)

