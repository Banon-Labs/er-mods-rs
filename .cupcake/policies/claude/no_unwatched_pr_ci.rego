# METADATA
# scope: package
# title: Ban ending a turn while a pull request this session opened or pushed to has no watcher of its CI
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-UNWATCHED-PR-CI
#   description: >-
#     Incident: the main session ran `gh pr create --draft ... --head <branch>`, which
#     printed the new PR's URL, then ended several turns with nothing following that PR's checks;
#     its only background task polled `isDraft`. CI failed (stage / policy and stage / product: CI
#     runs on the merge with main, which the local pre-push suite had not tested) and the user had
#     to say "its failing CI".
#
#     The signal (scripts/cupcake_pr_ci_watch.py) reports each PR a `gh pr create` in this session
#     opened, not known from the transcript to be merged or closed, with no watcher of its checks
#     since the later of its creation and the latest landed push to its head branch. A watcher is a
#     background Bash or Monitor running `gh pr checks <n> --watch`, `gh run watch`, a loop polling
#     the checks or statusCheckRollup, or a script naming the PR whose file polls them; it counts
#     while it runs, or when it finished (completed or failed, not stopped or expired) after that
#     push. A foreground read showing every check settled counts too. The halt names each PR and the
#     watcher and tail split to start.
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_unwatched_pr_ci"]
package cupcake.policies.claude.no_unwatched_pr_ci

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	some p in [prs]
	decision := {
		"rule_id": "ER-EFFECTS-NO-UNWATCHED-PR-CI",
		"reason": reason_for(p),
		"severity": "HIGH",
	}
}

reason_for(p) := msg if {
	msg := concat("", [
		"A pull request this session opened or pushed to has CI running on GitHub and nothing in this session is watching it: ", p,
		". CI runs on the merge with main, which the local pre-push suite did not test, so a red check there is news only a watcher brings. ",
		"Start the watcher with run_in_background: true and open its tail split in this turn, and name its task id in the closing message. ",
		"When it reports a failed check, read that job's log (`gh run view --job <id> --log-failed`) and start the fix at once. ",
		"If the PR is already merged or closed, `gh pr view <N> --repo <owner>/<repo> --json state -q .state` records that and clears it.",
	])
}

prs := s if {
	startswith(raw, "UNWATCHEDPRCI:")
	s := trim(trim_prefix(raw, "UNWATCHEDPRCI:"), " \t\r\n")
	s != ""
}

raw := trim(signal_value, " \t\r\n")

signal_value := v if {
	v := input.signals.last_assistant_unwatched_pr_ci
	is_string(v)
} else := v if {
	v := input.signals.last_assistant_unwatched_pr_ci.output
	is_string(v)
} else := ""
