# OPA unit tests for gh_pr_title_conventional.
# Run with:
#   opa test .cupcake/system/commands.rego \
#            .cupcake/policies/claude/gh_pr_title_conventional.rego \
#     .cupcake/tests/gh_pr_title_conventional_test.rego
package cupcake.policies.claude.gh_pr_title_conventional_test

import rego.v1

import data.cupcake.policies.claude.gh_pr_title_conventional as guard

RULE := "ER-EFFECTS-PR-TITLE-CONVENTIONAL"

bash_event(cmd) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd},
}

rule_ids(denials) := {d.rule_id | some d in denials}

denied(cmd) if {
	denials := guard.deny with input as bash_event(cmd)
	RULE in rule_ids(denials)
}

# --- the case this exists for -------------------------------------------------

# The exact title CI refused on 2026-09-09.
test_deny_the_title_ci_actually_refused if {
	denied(`gh pr create --draft --base main --title "Cancel a local invasion that lands in the wrong place" --body-file /tmp/b.md`)
}

test_deny_on_edit_too if {
	denied(`gh pr edit 421 --title "make the thing work"`)
}

test_deny_a_single_quoted_title if {
	denied(`gh pr create --title 'no type here'`)
}

test_deny_a_bare_title if {
	denied("gh pr create --title untyped")
}

# A type that is not on the list is not a type. `feature:` is the near miss worth naming.
test_deny_a_near_miss_type if {
	denied(`gh pr create --title "feature(x): close but not a listed type"`)
}

# A colon alone is not the shape either.
test_deny_a_colon_without_a_type if {
	denied(`gh pr create --title "invasion warp: cancel a local invasion"`)
}

test_deny_a_type_with_no_description if {
	denied(`gh pr create --title "feat:"`)
}

# --- what it must accept ------------------------------------------------------

test_allow_a_plain_type if {
	not denied(`gh pr create --title "feat: cancel a local invasion that lands in the wrong place"`)
}

test_allow_a_scope if {
	not denied(`gh pr create --title "fix(er-invasion-warp): re-pin the ersc.dll entry points"`)
}

test_allow_a_breaking_marker if {
	not denied(`gh pr create --title "chore!: drop the 1.16.2 address table"`)
}

test_allow_a_scoped_breaking_marker if {
	not denied(`gh pr create --title "feat(invasion-warp)!: change the config shape"`)
}

# --- what it must not reach ---------------------------------------------------

test_allow_a_pr_command_with_no_title if {
	not denied("gh pr create --draft --fill")
}

test_allow_a_pr_view if {
	not denied(`gh pr view 421 --json title`)
}

test_allow_a_pr_checks_read if {
	not denied("gh pr checks 421")
}

# A commit subject is a different gate's business; this one is only about PR titles.
test_allow_a_git_commit_with_a_bare_subject if {
	not denied(`git commit -m "no type here"`)
}

# The word appearing in prose is not the command.
test_allow_prose_mentioning_it if {
	not denied(`echo "remember to gh pr create later"`)
}

# --- whose title it is --------------------------------------------------------
#
# 2026-10-13: the kitty hand-off below was refused naming `push python-write guard fix`, the
# helper's own tab title. Only the title flags of the `gh pr create` / `gh pr edit` invocation
# itself are judged -- including when that invocation is one quoted argument to another program.

reasons(cmd) := {d.reason | some d in guard.deny with input as bash_event(cmd)}

kitty_handoff(gh_title) := concat("", [
	`cd /home/banon/projects/er-mods-rs/.worktrees/pr-kitty-tabs && python3 scripts/kitty-user-command.py `,
	`--title 'push python-write guard fix' --why 'The agent may not push. ...' -- `,
	`'git -C /home/banon/projects/er-mods-rs push -u origin fix/x && gh pr create -R Banon-Labs/er-mods-rs `,
	`--draft --base main --head fix/x --title "`, gh_title, `" --body-file /tmp/pr.md'`,
])

# The exact command refused on 2026-10-13.
test_allow_the_kitty_handoff_that_was_refused if {
	cmd := `cd /home/banon/projects/er-mods-rs/.worktrees/pr-kitty-tabs && python3 scripts/kitty-user-command.py --title 'push python-write guard fix' --why 'The agent may not push. ...' -- 'git -C /home/banon/projects/er-mods-rs push -u origin fix/x && gh pr create -R Banon-Labs/er-mods-rs --draft --base main --head fix/x --title "fix(cupcake): admit committed scripts in .worktrees checkouts; close six scratch-script escapes" --body-file /tmp/pr.md'`
	cmd == kitty_handoff("fix(cupcake): admit committed scripts in .worktrees checkouts; close six scratch-script escapes")
	not denied(cmd)
}

# The same hand-off carrying a bad PR title is still refused, and the refusal names the PR
# title rather than the tab title.
test_deny_a_bad_title_inside_the_kitty_handoff if {
	cmd := kitty_handoff("push it")
	denied(cmd)
	some r in reasons(cmd)
	contains(r, "title : push it\n")
	not contains(r, "push python-write guard fix")
}

test_deny_a_plain_bad_title if {
	denied(`gh pr create --title "bad"`)
}

test_allow_a_wrapper_title_when_gh_sets_none if {
	not denied(`python3 scripts/kitty-user-command.py --title 'push it' -- 'gh pr create --draft --fill'`)
}

test_allow_another_programs_title_before_gh if {
	not denied(`python3 tool.py --title 'not typed' && gh pr create --title "feat: typed"`)
}

test_allow_another_programs_title_after_gh if {
	not denied(`gh pr create --fill; tool --title 'not typed'`)
}

# The `;` is inside the quoted title, so it does not end the command.
test_allow_a_separator_inside_the_title if {
	not denied(`gh pr create --title "fix: a; b" --body-file /tmp/b.md`)
}

test_deny_the_short_flag if {
	denied(`gh pr create -t 'no type here'`)
}

test_deny_the_equals_form if {
	denied(`gh pr create --title="no type here"`)
}

test_allow_the_equals_form if {
	not denied(`gh pr create --title="feat: typed" --draft`)
}

test_deny_the_short_equals_form if {
	denied(`gh pr create -t=untyped`)
}

test_deny_a_single_quoted_title_in_a_double_quoted_wrapper if {
	denied(`bash -c "gh pr create --title 'no type here'"`)
}

test_deny_an_escaped_title_in_a_double_quoted_wrapper if {
	denied(`bash -c "gh pr create --title \"no type here\""`)
}

test_allow_an_escaped_title_in_a_double_quoted_wrapper if {
	not denied(`bash -c "gh pr create --title \"feat: typed\" --draft"`)
}

test_deny_two_levels_of_nesting if {
	denied(`bash -c "ssh host 'gh pr create --title untyped'"`)
}

# gh keeps the last of a repeated flag, so that is the one judged.
test_the_last_repeated_title_is_judged if {
	not denied(`gh pr create --title "no type" --title "feat: typed"`)
	denied(`gh pr create --title "feat: typed" --title "no type"`)
}

test_deny_across_a_line_continuation if {
	denied("gh pr create --draft \\\n  --title 'no type here'")
}

test_deny_the_second_of_two_invocations if {
	denied(`gh pr create --title "feat: typed" && gh pr edit 1 --title "no type"`)
}

test_deny_a_gh_named_by_path if {
	denied(`/usr/bin/gh pr create --title "no type"`)
}

# A body that quotes an example command is an argument of gh, which never runs it.
test_allow_a_body_quoting_an_untyped_example if {
	not denied(`gh pr create --draft --title "fix: read the right title" --body "refused: gh pr create --title 'push it'"`)
}

# The same text as another program's argument does run, so it is still judged.
test_deny_the_example_when_another_program_runs_it if {
	denied(`gh pr create --draft --title "fix: read the right title" && bash -c "gh pr create --title 'push it'"`)
}

# Two different bad titles yield two decisions, not a rule conflict.
test_two_bad_titles_are_both_reported if {
	cmd := `gh pr create --title "first bad"; gh pr edit 2 --title "second bad"`
	count(reasons(cmd)) == 2
}

# --- non-vacuity --------------------------------------------------------------

test_the_allow_cases_are_not_vacuous if {
	not denied(`gh pr create --title "feat: a typed subject"`)
	denied(`gh pr create --title "an untyped subject"`)
}

# --- the title is read whole (2026-10-19) -------------------------------------
#
# A valid single-quoted scoped title was refused as `title : fix`: an apostrophe in a preceding
# heredoc body opened a quote that ran to the title's own opening quote. These pin the exact
# title extracted, not only the verdict, so a truncation shows even where it happens to pass.

titles_of(cmd) := t if {
	t := guard.titles with input as bash_event(cmd)
}

cel_title := "fix(er-cel-shade): start with cel shading off"

pr_tail := `cd /home/banon/projects/er-mods-rs/.worktrees/er-shaders; timeout 25 gh pr create --draft --base main --head feat/er-cel-shade --title 'fix(er-cel-shade): start with cel shading off' --body-file /tmp/x.md`

test_a_single_quoted_scoped_title_is_read_whole if {
	titles_of(`gh pr create --draft --title 'fix(er-cel-shade): start with cel shading off'`) == {cel_title}
}

test_a_double_quoted_scoped_title_is_read_whole if {
	titles_of(`gh pr create --draft --title "fix(er-cel-shade): start with cel shading off"`) == {cel_title}
}

test_an_equals_form_scoped_title_is_read_whole if {
	titles_of(`gh pr create --draft --title='fix(er-cel-shade): start with cel shading off'`) == {cel_title}
	titles_of(`gh pr create --draft --title="fix(er-cel-shade): start with cel shading off"`) == {cel_title}
}

test_a_title_after_timeout_is_read_whole if {
	titles_of(pr_tail) == {cel_title}
	not denied(pr_tail)
}

# The refused command as typed: a heredoc whose body holds an apostrophe, backticks and
# parentheses, then the `gh pr create`.
refused_as_typed := concat("\n", [
	`cat > /tmp/x.md <<'EOF'`,
	"## Summary",
	"The shader didn't start off (it was `on`), so this flips the default.",
	"EOF",
	pr_tail,
])

# The same command as the engine delivered it to the policy (measured through
# scripts/cupcake-hook.sh and `cupcake eval`): the newlines before the apostrophe became spaces.
refused_as_delivered := concat("", [
	`cat > /tmp/x.md <<'EOF' ## Summary The shader didn't start off (it was `,
	"`on`), so this flips the default.\nEOF\n",
	pr_tail,
])

test_a_title_after_a_heredoc_with_an_apostrophe_is_read_whole if {
	titles_of(refused_as_typed) == {cel_title}
	not denied(refused_as_typed)
}

test_a_title_after_a_heredoc_is_read_whole_in_the_delivered_shape if {
	titles_of(refused_as_delivered) == {cel_title}
	not denied(refused_as_delivered)
}

test_every_heredoc_opener_spelling_is_cut if {
	every opener in [`<<EOF`, `<<'EOF'`, `<<"EOF"`, `<<-EOF`, `<< 'EOF'`, `<< EOF`, `<<\EOF`] {
		titles_of(concat("\n", [
			concat(" ", ["cat > /tmp/x.md", opener]),
			"it's (odd",
			"EOF",
			`gh pr create --title 'fix(er-cel-shade): start with cel shading off'`,
		])) == {cel_title}
	}
}

test_two_heredocs_are_both_cut if {
	cmd := concat("\n", [
		`cat > /tmp/a.md <<'EOF'`, "it's one", "EOF",
		`cat > /tmp/b.md <<'END'`, "it's (two", "END",
		pr_tail,
	])
	titles_of(cmd) == {cel_title}
}

test_a_bad_title_after_a_heredoc_is_still_denied if {
	denied(concat("\n", [`cat > /tmp/x.md <<'EOF'`, "don't", "EOF", `gh pr create --title 'no type here'`]))
}

# A heredoc body is data. An untyped example command inside one is not judged.
test_an_untyped_example_inside_a_heredoc_body_is_not_judged if {
	cmd := concat("\n", [
		`cat > /tmp/x.md <<'EOF'`,
		`refused: gh pr create --title 'push it'`,
		"EOF",
		`gh pr create --title "fix: read the right title" --body-file /tmp/x.md`,
	])
	not denied(cmd)
}

# A body a shell reads is a program, so a `gh pr create` in it is still judged.
test_a_shell_read_heredoc_body_is_still_judged if {
	denied(concat("\n", [`bash <<'EOF'`, `gh pr create --title 'no type here'`, "EOF"]))
}

# The `--body "$(cat <<'EOF' ... EOF )"` spelling, apostrophe in the body.
test_a_command_substitution_heredoc_body_is_cut if {
	cmd := concat("\n", [
		`gh pr create --title 'fix(er-cel-shade): start with cel shading off' --body "$(cat <<'EOF'`,
		"It's (finally) `off`.",
		"EOF",
		`)"`,
	])
	titles_of(cmd) == {cel_title}
}

# A `<<` with no terminating line removes nothing, so it cannot hide a later invocation.
test_an_unterminated_heredoc_marker_hides_nothing if {
	denied(concat("\n", [`echo "a << b"`, `gh pr create --title untyped`]))
}

test_a_here_string_is_not_an_opener if {
	denied(concat("\n", [`cat <<<EOF`, "EOF", `gh pr create --title untyped`]))
}

# --- a terminator behind the hook shim's `;` (2026-12-02) ----------------------
#
# The command below was refused as `title : feat`. scripts/cupcake-hook.sh turned the newline
# after the terminator into `; `, so the line read `EOF;`, which the cut did not take for a
# terminator; `cupcake eval` then collapsed the body's newlines up to the apostrophe in
# `user's`, and that apostrophe opened a quote that ran to the title's own opening quote.

one_question_title := "feat(cupcake): a closing question is one question, investigated, with a recommended option"

# The command as typed.
one_question_typed := concat("\n", [
	"cd /home/banon/projects/er-mods-rs && python3 scripts/kitty-tail-agent.py a0141e670f0d580d1 2>&1 | tail -1; B=/tmp/claude-1000/-home-banon-projects-er-mods-rs/9853a628-1518-44fe-961a-d50c974ffbc8/scratchpad/pr-one-question.md; cat > $B <<'EOF'",
	"## What changed",
	"",
	"- New Stop guard ER-EFFECTS-ONE-QUESTION (`one_question_per_message.rego` over `last_assistant_one_question.sh`, `scripts/cupcake_one_question.py`). It halts a closer that asks more than one question, puts a statement before or after its question, or offers fewer than two options with none marked recommended.",
	"- `no_unexplained_running_tasks` and ER-EFFECTS-PAUSE-NAMES-BLOCKER accept a closer that is one question and nothing else.",
	"- AGENTS.md: the one-question entry, and the user's reminder that a question the evidence settles is decided and acted on, not asked.",
	"",
	"## Why",
	"",
	"On 2026-12-02 a closer put eight worktree decisions in one table. The user asked for \"one question at a time without a statement proceeding it\", and for questions that arrive already investigated.",
	"",
	"## Evidence",
	"",
	"- `python3 scripts/cupcake_one_question.py --selftest`: 26/26",
	"- `opa test` on the policy: 10/10; on the whole policy set: 2652/2652",
	"- `scripts/test-cupcake-stop-guards.py`: 186 Stop, 9 UserPromptSubmit cases pass",
	"- Pre-push suite passed on 785c2462.",
	"",
	"🤖 Written by Claude Code (Claude Opus 5.5), authorized by @chozandrias76",
	"",
	"🤖 Generated with [Claude Code](https://claude.com/claude-code)",
	"EOF",
	"gh pr create --draft --head fix/one-question-per-message --base main --title 'feat(cupcake): a closing question is one question, investigated, with a recommended option' --body-file $B",
])

# The same command as the policy received it (measured: scripts/cupcake-hook.sh, then
# `cupcake eval --debug-files`, read from the ENRICH section).
one_question_delivered := concat("\n", [
	"cd /home/banon/projects/er-mods-rs && python3 scripts/kitty-tail-agent.py a0141e670f0d580d1 2>&1 | tail -1; B=/tmp/claude-1000/-home-banon-projects-er-mods-rs/9853a628-1518-44fe-961a-d50c974ffbc8/scratchpad/pr-one-question.md; cat > $B <<'EOF' ## What changed - New Stop guard ER-EFFECTS-ONE-QUESTION (`one_question_per_message.rego` over `last_assistant_one_question.sh`, `scripts/cupcake_one_question.py`). It halts a closer that asks more than one question, puts a statement before or after its question, or offers fewer than two options with none marked recommended. - `no_unexplained_running_tasks` and ER-EFFECTS-PAUSE-NAMES-BLOCKER accept a closer that is one question and nothing else. - AGENTS.md: the one-question entry, and the user's reminder that a question the evidence settles is decided and acted on, not asked.",
	"",
	"## Why",
	"",
	"On 2026-12-02 a closer put eight worktree decisions in one table. The user asked for \"one question at a time without a statement proceeding it\", and for questions that arrive already investigated.",
	"",
	"## Evidence",
	"",
	"- `python3 scripts/cupcake_one_question.py --selftest`: 26/26",
	"- `opa test` on the policy: 10/10; on the whole policy set: 2652/2652",
	"- `scripts/test-cupcake-stop-guards.py`: 186 Stop, 9 UserPromptSubmit cases pass",
	"- Pre-push suite passed on 785c2462.",
	"",
	"🤖 Written by Claude Code (Claude Opus 5.5), authorized by @chozandrias76",
	"",
	"🤖 Generated with [Claude Code](https://claude.com/claude-code)",
	"EOF; gh pr create --draft --head fix/one-question-per-message --base main --title 'feat(cupcake): a closing question is one question, investigated, with a recommended option' --body-file $B",
])

test_the_one_question_pr_title_is_read_whole_as_typed if {
	titles_of(one_question_typed) == {one_question_title}
	not denied(one_question_typed)
}

test_the_one_question_pr_title_is_read_whole_as_delivered if {
	titles_of(one_question_delivered) == {one_question_title}
	not denied(one_question_delivered)
}

# The shim's `EOF;` shape still judges the title after it.
test_a_bad_title_behind_a_shim_terminator_is_still_denied if {
	cmd := concat("\n", [`cat > /tmp/x.md <<'EOF' it's one`, "it's (two", `EOF; gh pr create --title 'no type here'`])
	titles_of(cmd) == {"no type here"}
	denied(cmd)
}
