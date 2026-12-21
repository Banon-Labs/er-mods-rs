# METADATA
# scope: package
# title: Refuse starting work while the local main is behind origin's main
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-WORK-ON-STALE-MAIN
#   description: >-
#     Refuse a work-starting tool call (Edit, Write, MultiEdit, NotebookEdit, an Agent
#     launch, or a Bash `git worktree add`, `git checkout -b`, `git switch -c` or
#     `git branch <new>`) while the local `main` of the repository it works in lacks
#     commits origin's `main` has. The main checkout's `main` once sat 55 commits behind
#     origin/main while agents kept starting work in it and in worktrees branched from it:
#     `scripts/after-merge-cleanup.py` fast-forwards `main` only when a session runs it
#     after merging a PR itself, so merges made anywhere else never moved it. The deny
#     names the fast-forward-only command that syncs it, and that command is never
#     refused. The verdict is `scripts/cupcake_main_sync.py`'s (`--selftest`); a signal
#     that cannot measure (no network, a timeout, no origin) prints nothing and allows.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Edit", "Write", "MultiEdit", "NotebookEdit", "Agent", "Task", "Bash", "edit", "write", "multiedit", "notebookedit", "agent", "task", "bash"]
#     required_signals: ["main_sync_state"]
package cupcake.policies.claude.no_work_on_stale_main

import rego.v1

guarded_tools := {"edit", "write", "multiedit", "notebookedit", "agent", "task", "bash"}

signal_text := v if {
	v := input.signals.main_sync_state
	is_string(v)
} else := v if {
	v := input.signals.main_sync_state.output
	is_string(v)
} else := ""

# `MAINSYNC<tab>kind<tab>repo<tab>behind<tab>local<tab>origin<tab>sync<tab>what`, one per stale repository.
stale contains fields if {
	some line in split(signal_text, "\n")
	startswith(line, "MAINSYNC\t")
	fields := split(line, "\t")
	count(fields) >= 8
	fields[1] in {"BEHIND", "DIVERGED"}
}

behind_text(n) := "commits it lacks (not fetched yet, so not counted)" if n == "?"

else := concat("", [n, " commit(s) it lacks"])

reason(f) := concat("", [
	"The local `main` of ", f[2], " is behind origin's `main` (local ", f[4], ", origin ", f[5], ", ",
	behind_text(f[3]), "). Work started now (", f[7], ") builds on code from before those merges. ",
	"Sync it first, fast-forward only:\n\n    ", f[6], "\n\nthen run this tool call again. ",
	"The sync command is never refused by this guard. If git refuses it because uncommitted ",
	"files in that checkout overlap the incoming commits, its output names them.",
]) if {
	f[1] == "BEHIND"
}

else := concat("", [
	"The local `main` of ", f[2], " has diverged from origin's `main` (local ", f[4], ", origin ", f[5],
	", ", behind_text(f[3]), " plus commits of its own that origin lacks), so it cannot be ",
	"fast-forwarded and work started now (", f[7], ") builds on a `main` nobody merged. ",
	"List the commits only local `main` holds with\n\n    git -C ", f[2], " log --oneline origin/main..main\n\n",
	"and ask the user what to do with them; this repository takes changes to `main` only through PRs.",
])

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	lower(object.get(input, "tool_name", "")) in guarded_tools
	some f in stale
	decision := {
		"rule_id": "ER-EFFECTS-NO-WORK-ON-STALE-MAIN",
		"severity": "HIGH",
		"reason": reason(f),
	}
}
