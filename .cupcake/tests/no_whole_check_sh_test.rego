# OPA unit tests for no_whole_check_sh.
# Run with:
#   opa test .cupcake/system/commands.rego \
#     .cupcake/policies/claude/no_whole_check_sh.rego \
#     .cupcake/tests/no_whole_check_sh_test.rego
package cupcake.policies.claude.no_whole_check_sh_test

import rego.v1

import data.cupcake.policies.claude.no_whole_check_sh as guard

bash_event(cmd) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "Bash",
	"tool_input": {"command": cmd, "timeout": 30000},
	"signals": {},
}

rule_ids(denials) := {d.rule_id | some d in denials}

denied(cmd) if {
	denials := guard.deny with input as bash_event(cmd)
	"ER-EFFECTS-NO-CHECK-SH" in rule_ids(denials)
}

allowed(cmd) if not denied(cmd)

# --- the command the user watched pin every core under their game ------------
test_deny_bare_run if {
	denied("bash scripts/check.sh")
}

test_deny_absolute_path if {
	denied("bash /home/banon/projects/er-mods-rs/scripts/check.sh")
}

test_deny_dot_slash if {
	denied("sh ./scripts/check.sh")
}

test_deny_invoked_directly if {
	denied("scripts/check.sh")
}

test_deny_redirected_to_a_file if {
	denied("bash scripts/check.sh > /tmp/out.txt 2>&1")
}

test_deny_backgrounded if {
	denied("bash scripts/check.sh &")
}

# --- and every form that used to slip past a position-anchored guard ---------
test_deny_second_in_a_chain if {
	denied("cargo fmt -p er-invasion-warp && bash scripts/check.sh")
}

test_deny_wrapped_in_bash_dash_c if {
	denied("bash -c 'bash scripts/check.sh'")
}

test_deny_with_a_timeout_wrapper if {
	denied("timeout 115 bash scripts/check.sh")
}

test_deny_with_an_env_prefix if {
	denied("ER_CHECK_JOBS=4 bash scripts/check.sh")
}

# --- the stage forms are denied too. The user removed that exemption ---------
# "How about never run check.sh period?", 2026-09-18.
test_deny_single_stage if {
	denied("bash scripts/check.sh --stage lint")
}

test_deny_list_stages if {
	denied("bash scripts/check.sh --list-stages")
}

test_deny_force_override if {
	denied("ER_CHECK_FORCE=1 bash scripts/check.sh")
}

# The marker the pre-push hook sets lifts check.sh's agent-worktree refusal; typed by an agent it
# lifts nothing here.
test_deny_pre_push_marker if {
	denied("ER_CHECK_PRE_PUSH=1 bash scripts/check.sh")
}

# --- the pre-push hook run by hand is the suite by another name --------------
test_deny_hook_run_by_hand if {
	denied("bash scripts/hooks/pre-push origin https://example.invalid/x.git")
}

test_deny_hook_absolute_path if {
	denied("bash /home/banon/projects/er-mods-rs/.claude/worktrees/agent-x/scripts/hooks/pre-push")
}

test_deny_installed_hook if {
	denied("printf 'refs/heads/a 1 refs/heads/a 0' | .git/hooks/pre-push origin x")
}

test_deny_hook_after_cd if {
	denied("cd scripts && bash hooks/pre-push")
}

test_allow_hook_syntax_check if {
	allowed("bash -n scripts/hooks/pre-push")
}

test_allow_copying_the_hook if {
	allowed("cp -f scripts/hooks/pre-push .git/hooks/pre-push")
}

test_allow_hook_test_script if {
	allowed("bash scripts/test-pre-push-agent-worktree.sh")
}

# --- naming the command is not running it ------------------------------------
# The half `require_scoped_cargo` declared unwritable: a guard on this script must
# not block the commit, the memory or the doc that describes it, or the edit that
# would remove the guard cannot be committed in the repo that enforces it.
test_allow_commit_message_naming_it if {
	allowed(`git commit -m "guard: the agent no longer runs bash scripts/check.sh"`)
}

test_allow_bd_memory_body_naming_it if {
	allowed(`$HOME/.local/bin/bd remember --key k "the agent used to run
bash scripts/check.sh
and it cost ten minutes"`)
}

test_allow_echo_of_the_command if {
	allowed(`echo "bash scripts/check.sh"`)
}

test_allow_heredoc_documenting_it if {
	allowed(`cat > docs/gates.md <<'EOF'
bash scripts/check.sh
EOF`)
}

# --- ...and that same heredoc in the shape production actually delivers -------
# The case above passes without this file's heredoc handling, because
# `commands.heredoc_body_blanked` resolves it in the opa interpreter: the raw text
# still has the newline in front of the terminator that it looks for. The engine
# deletes every unquoted newline before a policy runs, so what production hands this
# rule is the body welded onto the command that writes it -- one line, with the body's
# own punctuation standing as command positions. These cases are written in that shape
# on purpose; in the multi-line spelling they would prove nothing.
#
# The first is the measured false positive of 2026-09-22, abridged: a pull-request body
# written to a file, denied for a parenthesised aside naming the script.
test_allow_delivered_pr_body_heredoc_naming_it if {
	allowed("cat > /tmp/scratch/pr444-body.md <<'EOF' ## Gates run test-check-sh-lock.py PASS (13/13) test-check-sh-accumulates.py PASS (check.sh changed) EOF timeout 60 gh pr edit 444 --body-file /tmp/scratch/pr444-body.md")
}

test_allow_delivered_heredoc_naming_a_full_invocation if {
	allowed("cat > /tmp/scratch/notes.md <<'EOF' The agent does not run it; bash scripts/check.sh is the pre-push hook's job. EOF")
}

test_allow_delivered_heredoc_appended_to_a_file if {
	allowed("cat >> docs/gates.md <<'EOF' the suite (bash scripts/check.sh runs in CI) not here EOF")
}

# A commit message is a heredoc with no redirect in it at all, which is why the
# exemption asks who is fed the body rather than where the body goes. The first draft
# of this rule required a `>` and refused the commit that introduced it.
test_allow_delivered_commit_message_heredoc if {
	allowed("git commit -F - <<'EOF' the guard denies it now; bash scripts/check.sh is the hook's job EOF")
}

# A body whose first line is a markdown table opens with a separator, and that is still
# prose: the word after it is not a token a command line can hold, so the scan for a
# shell on the opener's line stops there.
test_allow_delivered_heredoc_body_opening_with_a_table if {
	allowed("cat > /tmp/scratch/pr.md <<'EOF' | gate | result | |---|---| | the suite | (check.sh changed) | EOF")
}

# The terminator as the delivered text carried it in the measured case: a newline the
# engine kept glued `EOF` to the word before it and to the command after it, so the
# span can only be closed by reading a word as its lines.
test_allow_delivered_heredoc_whose_terminator_is_glued_by_a_newline if {
	allowed("cat > /tmp/scratch/pr444-body.md <<'EOF' Draft on purpose (check.sh changed) undrafting is the user's call.\nEOF\ntimeout 60 gh pr edit 444 --body-file /tmp/scratch/pr444-body.md")
}

# --- and the heredoc forms that are still a program --------------------------
# A body a shell reads is not prose, and nor is a statement standing on the opener's
# own line. The terminator ends the exemption: what follows it is an ordinary command.
test_deny_heredoc_read_by_a_shell if {
	denied("bash <<'EOF'; bash scripts/check.sh; EOF")
}

test_deny_delivered_heredoc_piped_into_a_shell if {
	denied("cat <<'EOF' | bash bash scripts/check.sh EOF")
}

# The same pipe reached across a line continuation and across a descriptor redirect.
# Both keep the shell on the opener's own line, where the body has not started yet.
test_deny_delivered_heredoc_piped_over_a_continuation if {
	denied("cat <<'EOF' \\ | bash bash scripts/check.sh EOF")
}

test_deny_delivered_heredoc_piped_past_a_redirect if {
	denied("cat > /tmp/scratch/notes.md <<'EOF' 2>&1 | bash bash scripts/check.sh EOF")
}

test_deny_delivered_heredoc_read_by_an_absolute_shell if {
	denied("/bin/bash <<'EOF'; bash scripts/check.sh; EOF")
}

test_deny_delivered_statement_on_the_opener_line if {
	denied("cat > /tmp/scratch/notes.md <<'EOF' ; bash scripts/check.sh ; EOF")
}

test_deny_delivered_run_after_the_terminator if {
	denied("cat > /tmp/scratch/notes.md <<'EOF' documentation only EOF ; bash scripts/check.sh")
}

test_deny_delivered_heredoc_without_a_terminator if {
	denied("cat > /tmp/scratch/notes.md <<'EOF' ; bash scripts/check.sh")
}

# The residue the policy names, pinned so it is a decision rather than a surprise: once
# the newline is gone, a body whose FIRST line opens with a separator is the same text
# as a statement standing on the opener's own line, and the exemption is refused there.
# Denying is the direction this guard errs in.
test_deny_delivered_heredoc_whose_body_opens_with_a_separator if {
	denied("cat >> docs/gates.md <<'EOF' (bash scripts/check.sh runs in CI) not here EOF")
}

# --- and the gates the agent is supposed to run instead ----------------------
test_allow_scoped_cargo_test if {
	allowed("cargo test -p er-invasion-warp")
}

test_allow_a_named_gate_script if {
	allowed("python3 scripts/check-prologue-bytes.py")
}

test_allow_a_gate_whose_name_merely_ends_in_check if {
	allowed("python3 scripts/check-comment-caps.py crates/er-invasion-warp/src/lib.rs")
}

test_allow_reading_the_script if {
	allowed("python3 -c \"print(open('scripts/check.sh').read())\"")
}

test_allow_shellcheck_of_the_script if {
	allowed("shellcheck scripts/check.sh")
}

# --- a shell handed `-n` parses the script and runs none of it ----------------
# The measured false positive of 2026-10-13, verbatim: a syntax check and a lint of the
# script, denied as a run of the suite.
test_allow_measured_syntax_check_and_lint if {
	allowed(`cd /home/banon/projects/er-mods-rs/.worktrees/pr-push-progress && bash -n scripts/check.sh && echo "syntax ok"; shellcheck scripts/check.sh > /tmp/x/sc.log 2>&1`)
}

test_allow_syntax_check if {
	allowed("bash -n scripts/check.sh")
}

test_allow_syntax_check_by_absolute_path if {
	allowed("bash -n /home/banon/projects/er-mods-rs/scripts/check.sh")
}

test_allow_syntax_check_in_a_short_option_cluster if {
	allowed("bash -xn scripts/check.sh")
}

test_allow_syntax_check_after_another_shell_option if {
	allowed("bash --norc -n scripts/check.sh")
}

test_allow_syntax_check_behind_a_wrapper if {
	allowed("timeout 30 bash -n scripts/check.sh")
}

test_allow_syntax_check_by_absolute_shell if {
	allowed("/usr/bin/bash -n scripts/check.sh")
}

test_allow_syntax_check_in_zsh_long_form if {
	allowed("zsh --noexec scripts/check.sh")
}

# --- and every form where the `-n` does not stop the run ---------------------
test_deny_trace_flag_without_noexec if {
	denied("bash -x scripts/check.sh")
}

# Each mention is judged alone, so a syntax check does not excuse the run chained after it.
test_deny_run_chained_after_a_syntax_check if {
	denied("bash -n scripts/check.sh && bash scripts/check.sh")
}

test_deny_run_after_a_syntax_check_statement if {
	denied("bash -n scripts/check.sh; bash scripts/check.sh")
}

# The `-n` belongs to the wrapper, not to the shell that runs the script.
test_deny_niceness_flag_on_the_wrapper if {
	denied("nice -n 10 bash scripts/check.sh")
}

test_deny_non_interactive_sudo if {
	denied("sudo -n bash scripts/check.sh")
}

# An argument to the script, read by the script once it is running.
test_deny_noexec_spelled_after_the_script if {
	denied("bash scripts/check.sh -n")
}

# `man bash`: `-n` "is ignored by interactive shells", and `-i` makes one.
test_deny_syntax_check_in_an_interactive_shell if {
	denied("bash -n -i scripts/check.sh")
}

test_deny_syntax_check_clustered_with_interactive if {
	denied("bash -ni scripts/check.sh")
}

# The flag applies to the shell it is given to. The second shell has none.
test_deny_shell_run_by_a_syntax_checked_shell if {
	denied("bash -n bash scripts/check.sh")
}

# The outer `-n` would stop the payload too, but the payload is judged as the text it is,
# and denying is the direction this guard errs in.
test_deny_payload_of_a_syntax_checked_wrapper if {
	denied("bash -n -c 'bash scripts/check.sh'")
}

test_allow_syntax_check_inside_a_payload if {
	allowed("bash -c 'bash -n scripts/check.sh'")
}

# --- a shell option with a value does not hide the run -----------------------
# Measured 2026-10-13: each of these ran the suite and was allowed, because the option's
# value was read as the program and the script as its operand.
test_deny_behind_a_set_option_value if {
	denied("bash -o pipefail scripts/check.sh")
}

test_deny_behind_a_clustered_set_option_value if {
	denied("bash -euo pipefail scripts/check.sh")
}

test_deny_behind_a_shopt_value if {
	denied("bash -O extglob scripts/check.sh")
}

test_deny_behind_an_rcfile if {
	denied("bash --rcfile /dev/null scripts/check.sh")
}

test_deny_behind_a_plus_option if {
	denied("bash +x scripts/check.sh")
}

# `+n` switches the no-exec flag back off.
test_deny_syntax_check_switched_back_off if {
	denied("bash -n +n scripts/check.sh")
}

test_allow_noexec_spelled_as_a_set_option if {
	allowed("bash -o noexec scripts/check.sh")
}

test_allow_syntax_check_after_a_set_option_value if {
	allowed("bash -euo pipefail -n scripts/check.sh")
}

test_deny_noexec_set_option_in_an_interactive_shell if {
	denied("bash -o noexec -i scripts/check.sh")
}

# Python's `-O` takes no value, so the script there is an operand of the gate.
test_allow_script_named_to_a_gate_behind_a_python_flag if {
	allowed("python3 -O scripts/check-comment-caps.py scripts/check.sh")
}

# --- the path named as an operand, never run (2026-10-19) --------------------
# `git apply --exclude=scripts/check.sh <patch>` was refused as a run of the suite. Every
# one of these names the script as an argument to a program that only reads it.
operand_commands := [
	"git apply --exclude=scripts/check.sh /tmp/x.patch",
	"git apply --exclude=scripts/check.sh --exclude=.cupcake/x /tmp/x.patch",
	"cd /home/banon/projects/er-mods-rs && git apply --exclude=scripts/check.sh /tmp/x.patch",
	"git -C /home/banon/projects/er-mods-rs apply --exclude scripts/check.sh p.patch",
	"git add scripts/check.sh",
	"git diff -- scripts/check.sh",
	"git log --oneline -- scripts/check.sh",
	"git show HEAD:scripts/check.sh",
	"git checkout -- scripts/check.sh",
	"cat scripts/check.sh",
	"sed -n 1,40p scripts/check.sh",
	"head -50 scripts/check.sh",
	"python3 -c \"print(open('scripts/check.sh').read())\"",
	"wc -l scripts/check.sh | tail -1",
	# The two commands actually refused, verbatim. In the second the assignment
	# `X="--exclude=scripts/check.sh` is the first word of its statement.
	`cd /home/banon/projects/er-mods-rs; P=/tmp/claude-1000/x/scratchpad/run-stamp.patch; git apply --check --exclude=scripts/check.sh --exclude=docs/ci-gate-portability.tsv "$P" && git apply --exclude=scripts/check.sh --exclude=docs/ci-gate-portability.tsv "$P" && echo applied; git status --short | grep -E 'authorize|run_stamp'`,
	`cd /home/banon/projects/er-mods-rs; P=/tmp/x/run-stamp.patch; X="--exclude=scripts/check.sh --exclude=docs/ci-gate-portability.tsv --exclude=AGENTS.md"; git apply --check $X "$P" && git apply $X "$P" && echo applied; git diff 0084cd40^ d013d88e -- AGENTS.md scripts/check.sh docs/ci-gate-portability.tsv`,
	"X=scripts/check.sh; git add $X",
	"EXCLUDES='--exclude=a --exclude=scripts/check.sh'; git apply $EXCLUDES p.patch",
]

test_allow_script_named_as_an_operand if {
	every command in operand_commands {
		allowed(command)
	}
}

# The executing spellings stay denied, including behind each separator.
executing_commands := [
	"./scripts/check.sh",
	"/home/banon/projects/er-mods-rs/scripts/check.sh --stage lint",
	"exec bash scripts/check.sh",
	"exec scripts/check.sh",
	"source scripts/check.sh",
	". scripts/check.sh",
	"git apply --exclude=scripts/check.sh p.patch && bash scripts/check.sh",
	"git apply p.patch; ./scripts/check.sh",
	"git status | bash scripts/check.sh",
	"git status || scripts/check.sh",
	"git apply --exclude=scripts/check.sh p.patch & bash scripts/check.sh",
	"git status\nbash scripts/check.sh",
	"P=/tmp/x.patch bash scripts/check.sh",
	"P=/tmp/x.patch scripts/check.sh --stage lint",
	"X=1 ./scripts/check.sh",
]

test_deny_every_executing_spelling if {
	every command in executing_commands {
		denied(command)
	}
}

# --- the script by name, not every name that ends in it (2026-11-11) ---------
# The guard matched any word ending in `check.sh` and refused the rulebook's own compile
# signal as a run of the suite. The suite is the file `check.sh` as a whole path component,
# in each spelling that reaches it, including the bare name once a `cd` or an `env -C` has
# moved the shell into `scripts/`.
test_deny_relative_path if {
	denied("scripts/check.sh")
}

test_deny_absolute_path_alone if {
	denied("/home/banon/projects/er-mods-rs/scripts/check.sh")
}

test_deny_bash_relative if {
	denied("bash scripts/check.sh")
}

test_deny_dot_slash_invoked_directly if {
	denied("./scripts/check.sh")
}

test_deny_worktree_copy_of_the_suite if {
	denied("bash /home/banon/projects/er-mods-rs/.worktrees/guards-main/scripts/check.sh")
}

test_deny_quoted_path if {
	denied(`bash "scripts/check.sh"`)
}

test_deny_cd_into_the_repo_then_run if {
	denied("cd /home/banon/projects/er-mods-rs && bash scripts/check.sh")
}

test_deny_cd_into_scripts_then_dot_slash if {
	denied("cd scripts && ./check.sh")
}

test_deny_cd_into_scripts_then_bash_bare_name if {
	denied("cd /home/banon/projects/er-mods-rs/scripts; bash check.sh --stage lint")
}

test_deny_env_chdir_short_option if {
	denied("env -C scripts ./check.sh")
}

test_deny_env_chdir_short_option_with_a_shell if {
	denied("env -C /home/banon/projects/er-mods-rs/scripts bash check.sh")
}

test_deny_env_chdir_long_option if {
	denied("env --chdir=/home/banon/projects/er-mods-rs/scripts ./check.sh")
}

test_deny_env_chdir_into_the_repo if {
	denied("env -C /home/banon/projects/er-mods-rs bash scripts/check.sh")
}

# The directory stands aside only as the value of `env`'s own option: a reader `env` runs
# after it still takes the script as its operand.
test_allow_env_chdir_then_a_reader if {
	allowed("env -C /home/banon/projects/er-mods-rs/scripts cat check.sh")
}

# The measured refusal and the other tracked scripts whose names end in the same letters.
other_check_scripts := [
	"bash .cupcake/signals/rego_compile_check.sh",
	".cupcake/signals/rego_compile_check.sh",
	"/home/banon/projects/er-mods-rs/.cupcake/signals/rego_compile_check.sh",
	"bash /home/banon/projects/er-mods-rs/.worktrees/guards-main/.cupcake/signals/rego_compile_check.sh",
	"echo '{}' | bash .cupcake/signals/rego_compile_check.sh",
	"cd /home/banon/projects/er-mods-rs && bash .cupcake/signals/rego_compile_check.sh < /tmp/x/event.json",
	"cd .cupcake/signals && ./rego_compile_check.sh",
	"bash scripts/act-check.sh --list",
	"bash scripts/run-save-oracle-check.sh",
]

test_allow_rego_compile_check_signal if {
	allowed("bash .cupcake/signals/rego_compile_check.sh")
}

test_allow_every_other_script_ending_in_check_sh if {
	every command in other_check_scripts {
		allowed(command)
	}
}

# --- exec launchers and shell keywords in front of the suite (2026-11-19) ----
# Each of these ran the suite and was allowed, measured with `opa eval` against this guard:
# the launcher or keyword was read as the program and the script as its operand.
launched_check_runs := [
	"chrt --idle 0 bash scripts/check.sh",
	"chrt -i 0 bash scripts/check.sh",
	"taskset -c 0-3 bash scripts/check.sh",
	"taskset 0x3 bash scripts/check.sh",
	"ionice -c 3 bash scripts/check.sh",
	"ionice -c idle bash scripts/check.sh",
	"systemd-run --user --scope -p MemoryMax=4G bash scripts/check.sh",
	"flock /tmp/l bash scripts/check.sh",
	"time bash scripts/check.sh",
	"/usr/bin/time -v bash scripts/check.sh",
	"\\time bash scripts/check.sh",
	"chrt --idle 0 ionice -c 3 taskset -c 0-3 ./scripts/check.sh",
	"{ bash scripts/check.sh; }",
	"! bash scripts/check.sh",
	"if bash scripts/check.sh; then :; fi",
	"while bash scripts/check.sh; do :; done",
	"until bash scripts/check.sh; do :; done",
	"if false; then :; elif bash scripts/check.sh; then :; fi",
]

test_deny_check_sh_behind_a_launcher_or_keyword if {
	every command in launched_check_runs {
		denied(command)
	}
}

# Named in an operand or a quoted argument, behind a launcher, the script still runs nothing.
test_allow_launcher_spelling_as_an_operand if {
	allowed("git commit -m 'chrt --idle 0 bash scripts/check.sh'")
	allowed("echo chrt --idle 0 bash scripts/check.sh")
	allowed(`bd remember "taskset -c 0-3 bash scripts/check.sh was allowed"`)
}

# `-n` belongs to the shell after the launcher: a syntax check, as without one.
test_allow_syntax_check_behind_a_launcher if {
	allowed("chrt --idle 0 bash -n scripts/check.sh")
}
