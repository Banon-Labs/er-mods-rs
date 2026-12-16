# METADATA
# scope: package
# title: A merge waits in scripts/merge-when-ready.py, not in a hand-written shell loop
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-GH-PR-MERGE-LOOP
#   description: >-
#     Refuse a Bash command that runs `gh pr merge` inside a `while`, `until` or `for` loop,
#     the loop's condition included. A main session once waited on a background loop that
#     polled several PRs and ran `gh pr merge N --merge` for each one that looked ready. One PR
#     conflicted with main (`mergeable CONFLICTING`, `mergeStateStatus DIRTY`); `gh pr merge`
#     printed "is not mergeable: the merge commit cannot be cleanly created", the loop printed
#     "merge refused, retrying" and went round again, for hours. It never exited, so the task
#     notification never fired and the agent never heard; the user found the conflicts by asking.
#
#     scripts/merge-when-ready.py does the same wait and exits non-zero, naming the PR, the
#     moment a PR conflicts, a check goes red or a merge is refused, and runs
#     scripts/after-merge-cleanup.py for each PR it sees merged. A single `gh pr merge N ...`,
#     and one chained with `&& python3 scripts/after-merge-cleanup.py N`, are not loops and stay
#     allowed. Quoted text (a commit message, a PR body) and data heredoc bodies are not read;
#     a `bash -c '...'` payload is.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Bash", "bash"]
package cupcake.policies.claude.no_gh_pr_merge_loop

import rego.v1

import data.cupcake.system.commands

command := object.get(input.tool_input, "command", "")

# A cheap pre-filter, so the decomposition runs only on commands that could hold a merge loop.
candidate if {
	contains(command, "gh")
	contains(command, "merge")
	some kw in {"while", "until", "for"}
	contains(command, kw)
}

# Every shell text the command executes, data heredoc bodies resolved and the separators inside
# quoted spans blanked (commands.rego), so `bash -c 'while ...; do gh pr merge ...; done'` is read
# and a commit message naming the same words is not: inside quotes no `;` puts `while` or `done`
# in command position, and the opening quote stays on its first word.
texts := commands.input_executed_texts if candidate

# Token operations, no regex per word (see the header of commands.rego). Every separator becomes
# a `;` word of its own, so command position is "first word, or after `;`, `do`, `then`, ...".
separator_words := {
	";": " ; ", "&": " ; ", "|": " ; ", "(": " ; ", ")": " ; ", "{": " ; ", "}": " ; ",
	"`": " ; ", "\n": " ; ", "\r": " ; ", "\t": " ",
}

words(text) := [w | some w in split(strings.replace_n(separator_words, text), " "); w != ""]

slot_lead := {";", "do", "then", "else", "elif", "if", "while", "until", "!"}

in_slot(ws, i) if i == 0

in_slot(ws, i) if {
	i > 0
	ws[i - 1] in slot_lead
}

loop_opener(ws, i) if {
	ws[i] in {"while", "until", "for"}
	in_slot(ws, i)
}

loop_closer(ws, i) if {
	ws[i] == "done"
	in_slot(ws, i)
}

gh_word(w) if w == "gh"

gh_word(w) if endswith(w, "/gh")

# `gh pr merge`, `gh -R o/r pr merge`, `gh --repo o/r pr merge`, `gh --repo=o/r pr merge`.
gh_merge_at(ws, k) if {
	gh_word(ws[k])
	ws[k + 1] == "pr"
	ws[k + 2] == "merge"
}

gh_merge_at(ws, k) if {
	gh_word(ws[k])
	ws[k + 1] in {"-R", "--repo"}
	ws[k + 3] == "pr"
	ws[k + 4] == "merge"
}

gh_merge_at(ws, k) if {
	gh_word(ws[k])
	startswith(ws[k + 1], "--repo=")
	ws[k + 2] == "pr"
	ws[k + 3] == "merge"
}

# Inside a loop: more loops opened before it than closed. The condition of a `while`/`until`
# counts, since `until gh pr merge N; do sleep 60; done` retries the merge just the same.
inside_loop(ws, k) if {
	opened := count([i | some i, _ in ws; i < k; loop_opener(ws, i)])
	closed := count([i | some i, _ in ws; i < k; loop_closer(ws, i)])
	opened > closed
}

merge_in_loop if {
	some text in texts
	ws := words(text)
	some k, _ in ws
	gh_merge_at(ws, k)
	inside_loop(ws, k)
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "Bash")
	merge_in_loop
	decision := {
		"rule_id": "ER-EFFECTS-NO-GH-PR-MERGE-LOOP",
		"severity": "HIGH",
		"reason": concat("", [
			"🧁 Cupcake blocked `gh pr merge` inside a shell loop. A loop that retries a refused ",
			"merge never exits, so its task notification never fires: one printed \"merge refused, ",
			"retrying\" for hours on a PR in conflict with main and nobody heard.\n\n",
			"Run this instead, with run_in_background:\n\n",
			"  python3 scripts/merge-when-ready.py <N> [<N> ...] [--repo OWNER/NAME]\n\n",
			"It merges each PR with `gh pr merge <N> --merge` once it is open, not a draft, mergeable ",
			"and its checks are green, runs scripts/after-merge-cleanup.py <N>, and exits non-zero ",
			"naming the PR the moment one conflicts, a check goes red or a merge is refused. A single ",
			"`gh pr merge <N> --merge && python3 scripts/after-merge-cleanup.py <N>` is still allowed.",
		]),
	}
}
