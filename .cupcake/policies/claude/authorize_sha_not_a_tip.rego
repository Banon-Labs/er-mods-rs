# METADATA
# scope: package
# title: Ban handing the user an `authorize <sha>` that is no branch tip
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-AUTHORIZE-SHA-NOT-A-TIP
#   description: >-
#     A closing message handed the user `authorize e4c790bf1ac9ab5b5b0f47b0b0b3e3baa7e7c0c4` for a
#     branch whose tip was e4c790bfda34632b5d83c8395f6e5c505f4a6a99. The agent wrote the full sha
#     out from the 8-character prefix it had seen, without `git rev-parse`, so everything after the
#     prefix was invented. The push guard pays for a push only when the sha is a prefix of the
#     branch's local tip, so the pasted reply would have been refused and the authorization wasted.
#
#     The signal (scripts/cupcake_authorize_sha_tip.py, --selftest) reads every
#     `authorize <7..40 hex>` in the closing prose and halts on one that is a prefix of the tip of
#     no local branch (`git for-each-ref refs/heads` in the session's cwd and in this checkout;
#     linked worktrees share the refs). It also reads every other repository the session ran git
#     in (`git -C <dir>`, `--git-dir`, `cd <dir> && git ...` in its Bash calls) or the closing
#     message names by path: a closer once handed over the exact tip of a branch of
#     ~/.config/cupcake and was halted because only this repository was read. When git cannot be
#     run it allows. The matching lives in the
#     signal: a regex in a rego rule can trap cupcake's WASM runtime and silence every policy.
#   routing:
#     required_events: ["Stop"]
#     required_signals: ["last_assistant_authorize_sha_tip"]
package cupcake.policies.claude.authorize_sha_not_a_tip

import rego.v1

halt contains decision if {
	input.hook_event_name == "Stop"
	startswith(raw, "AUTHSHANOTIP:")
	shas != ""
	decision := {
		"rule_id": "ER-EFFECTS-AUTHORIZE-SHA-NOT-A-TIP",
		"reason": reason,
		"severity": "HIGH",
	}
}

reason := concat("", [
	"Your closing message hands the user `authorize <sha>` with a sha that is a prefix of the tip of no local branch in this repository, its worktrees, or another repository this session ran git in or your message names by path (`git for-each-ref refs/heads`): ",
	shas, ". ",
	"The push guard pays for a push only when the reply's sha is a prefix of the branch's current local tip, so pasting this line would spend the user's authorization on a refused push. ",
	"Take the phrase from `git rev-parse refs/heads/<branch>` and paste its output whole; never write a full sha out from a short one you saw in a log or a commit line. ",
	hint,
	"The incident: `authorize e4c790bf1ac9ab5b5b0f47b0b0b3e3baa7e7c0c4` was handed over for a branch whose tip was e4c790bfda34632b5d83c8395f6e5c505f4a6a99; everything after the first 8 characters was invented.",
])

hint := concat("", [
	"The nearest tip is branch ", branch, " at ", tip,
	": if that is the branch you meant, the phrase is `authorize ", tip, "`. ",
]) if {
	branch != ""
	tip != ""
} else := ""

# `AUTHSHANOTIP:<sha>[ <sha>...]\t<branch>\t<tip>`, split with string operations only.
fields := split(trim_prefix(raw, "AUTHSHANOTIP:"), "\t")

shas := field(0)

branch := field(1)

tip := field(2)

field(i) := v if {
	count(fields) > i
	v := trim(fields[i], " \t\r\n")
} else := ""

raw := trim(signal_value, " \t\r\n")

signal_value := v if {
	v := input.signals.last_assistant_authorize_sha_tip
	is_string(v)
} else := v if {
	v := input.signals.last_assistant_authorize_sha_tip.output
	is_string(v)
} else := ""
