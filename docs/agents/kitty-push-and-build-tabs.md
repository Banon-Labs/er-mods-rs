# Kitty splits for pushes and long builds

The helpers below open a split: a new kitty window in the agent session's own tab, found through
`$KITTY_WINDOW_ID` (user request 2026-11-07: "Can we do kitty split instead of tab by default?").
`--tab` opens a new tab instead. Without `$KITTY_WINDOW_ID` the split opens in the focused tab, and
the helper's output says so.

## Every push gets a kitty split that follows it (user request 2026-10-19)

An authorized `git push` runs in the background, because the pre-push hook runs the whole check
suite. Right after starting it, open a split that shows it to the user:

```bash
python3 scripts/kitty-tail-push.py --log <the push task's output file> --title 'push <branch>'
```

The split follows the log with `tail --pid` on the newest `git push` process (or `--pid <n>`), so it
lasts exactly as long as the push. It then prints `PUSH SUCCEEDED` or `PUSH FAILED` from git's own
output, waits 5 seconds, and closes. `--selftest` covers the verdict, the window script's quoting
and the split and tab launch options.

## A red stage is fixed while the rest of the suite runs (user directive 2026-11-25)

The split is the user's view; it wakes nobody. The suite prints `>>> stage <name> RED (exit <n>)
<secs>s <log>` the moment a stage fails, and the other stages can run for another hour. On
2026-11-25 the policy stage of a push went red at 1702 s and sat there until the push's completion
notification, after every other stage. The user's words: "It would be wise, and prudent, to not
wait until all checks pass before addressing any one of the failing reds in each future case". So
every background `git push`, hand-run pre-push hook or full `check.sh` also gets a `Monitor`, armed
in the same turn, with `timeout_ms` 1800000:

```bash
tail -n +1 --pid=<git push pid> -F <the push task's output file> \
    | command grep --line-buffered -E '<MONITOR_FILTER>' \
    | python3 /home/banon/projects/er-mods-rs/scripts/monitor-throttle.py 10
```

`command grep`, never a bare `grep`: in the Claude Code tool shell `grep` is a function that runs
the embedded ugrep 7.8.4, which holds every match of this filter (and of any pattern with a space
in one of its alternatives) until its input ends. Measured 2026-12-02, after Monitor bn1jd6ugq sat
silent for 30 minutes while the `exit=0` it watched for was in its file. `monitor_rate_limit.rego`
(ER-EFFECTS-MONITOR-TOOL-SHELL-GREP) refuses a Monitor with a bare grep stage.

`kitty-tail-push.py` prints this exact command, with the pid and the filter filled in, after it
opens the split (`--monitor-command` prints only the command). The filter is `MONITOR_FILTER` in
`scripts/cupcake_red_stage_watch.py`, defined there once and used by both the helper and the Stop
guard below; copy it from the helper's output rather than from here. It matches the lines the
agent acts on, each by the shape its producer prints: a `>>> stage <name> RED` line, check.sh's
FAILED rows and `RED --` verdict, a `REFUSED --` refusal, a `[committed-compiles] FAIL:`, a
rustc, cargo or git `error:` / `error[E...]:` line, a rejected ref, a `fatal:`, and the task's
own `[exited with code <n>]`. Bare words do not: the filter before 2026-11-30,
`RED|FAIL|error|REFUSED|rejected|exited with code`, woke a session on `Compiling thiserror
v1.0.69` during a push's cargo run. A Monitor still armed with that old filter counts as a watch,
since the guard judges a filter by whether it passes a red stage line. `--pid` ends the Monitor
when the push ends; without
it, stop the Monitor with TaskStop once the push is over. A Monitor lasts 30 minutes at most, so
re-arm it on its expiry notice while the suite still runs. When it reports a red stage, read that
stage's log (the path on the line) and start the fix at once. The Stop guard
`.cupcake/policies/claude/no_unwatched_red_stage.rego` (signal
`.cupcake/signals/last_assistant_unwatched_red_stage.sh`, logic and `--selftest` in
`scripts/cupcake_red_stage_watch.py`) halts a turn while such a task runs with no running Monitor
that follows its output file and passes `RED`, and names the command to arm.
Close Elden Ring before pushing: check.sh refuses while it runs. When the game up is the run that
stamped the tip, close it with `python3 scripts/er-teardown.py --reason=stamped-<one-token-why>` as
the whole command (a trailing `| tail -<n>` is allowed), which the teardown guard admits only while
the `stamped_run` signal (`scripts/cupcake_stamped_run.py`) proves that run's own log carries
evidence `scripts/check-runtime-evidence.sh` accepts for the tip.

The user's `authorize <sha>` reply pays for the teardown its push needs, whatever the run up was
for (user directive 2026-10-22: "to authorize a push sha is to authorize a teardown"). Do not hand
the closing back to the user: while that reply is still their last message, close the game with
`python3 scripts/er-teardown.py --reason=push-<one-token-why>` as the whole command, then push. The
teardown guard admits it only while the `push_teardown` signal (`scripts/cupcake_push_teardown.py`)
reads the reply as an unspent `authorize <sha>` for a local branch tip.

If the agent forgets, the push does not burn the reply (fixed after 2026-10-27, when an authorized
push of 6e313ae7 died on "check.sh: REFUSED -- Elden Ring is running" with the agent's own
stamping run still up, and the reply counted as spent anyway). The pre-push hook now does two
things through `scripts/er-pre-push-clear.py`:

- Just before the check suite, if a game is up, the hook closes it itself with
  `er-teardown.py --reason=push-<tip12>` -- but only when the game is a live `er-run-branch.py`
  launch (the newest `br-*` run still has its `run.json` and a live launcher) and this push holds
  a fresh `authorize <sha>` record in `.cupcake/state/push-authorizations.jsonl`. A game the user
  started themselves, or a push the user typed in their own terminal, is never closed by the hook.
- When the hook refuses a push for something that is not about the pushed code -- a game it may
  not close, a dirty working tree, another push holding the gate tree, missing runtime evidence --
  it marks the reply refunded. The push guard and the `push-` teardown both treat a refunded reply
  as unspent, so the agent clears the problem and runs the same `git push` again without asking
  the user for a new reply. A push that reached the suite and failed it still spends the reply.

## A long background build is tailed in a kitty split (user directive 2026-10-19)

When the agent starts a long background build -- a duel or invasion build from
`scripts/er-weapon-build.py`, or any other pipeline run the user will want to follow -- it opens a
kitty split that tails the task's output until the task's process exits, and closes 5 seconds
later. The agent opens it itself, in the same turn the task starts; the user runs nothing:

```bash
python3 scripts/kitty-tail-task.py --title 'duel build' \
    --file <task output file> --match er-weapon-build.py --match '--fight duel'
```

The split opens with `--keep-focus`, refuses when the match names no process or several, and is the
user's view only: the agent still reads the outcome from the task's completion and its files. The
`tail-build-task` skill carries the details. A board regeneration (`gen-r3-weapon-boards.py`) writes
its progress to per-shard logs, so its split is `python3 scripts/kitty-tail-task.py --boards --title
boards --file <task output file>`, which follows those. The Stop guard
`.cupcake/policies/claude/no_untailed_long_run.rego` halts a turn that backgrounded a run from its
signal's `LONG_RUNS` list (boards, weapon and DLL builds, the check suite, `git push`, ...) without
such a split or tab.

Any other background task gets a split, which the global Stop guard
`~/.config/cupcake/policies/claude/background_task_needs_tail.rego` asks for. In this repo it
suggests `python3 /home/banon/projects/er-mods-rs/scripts/kitty-tail-task.py --split --title
'tail: <what> (<task id>)' --file <task output file>`: with `--file` and no `--pid` or `--match`,
the helper follows whatever holds the first file open for writing, and the split closes 5 s after
it exits. The global `kitty-tail-bg` it suggests elsewhere is refused here by
`bash_no_python_file_write.rego`, since it is a python program this repo has not committed.

A tail split whose task has finished is closed by the self-closer, never by hand (user, 2026-11-16:
"this is not permission to close them, its permission to ensure the self closer self closes before
re-running it"). Splits opened the old way (`--hold tail -F`, no `--pid`) never exit on their own;
`kitty-tail-task.py --reap` closes each one whose followed files no live process holds open for
writing and that have been quiet for its grace period. Before running it on the user's windows,
prove it on a test split (`--reap-selftest`): it must close the split of a finished writer and
leave the split of a live one open.

A tail split is for the user, so it follows the files that say how far the run is and how long it
has left. It does not follow the agent's own instruments: a memory sampler, a trace, a probe log
(user, 2026-11-17: "the memory information is for you probably, whereas the progress information
and duration is for me", of a split that interleaved a 15-second memory sampler with the run's
progress lines). Those files are read by the agent, which reports only what they conclude. Pass
`--file` for the progress output alone.

A queue that runs several steps one after another writes one log per step, and its split follows
every one of them from the start, with `--pid` on the queue's shell: `tail -F` picks up a log that
does not exist yet. On 2026-11-17 an agent's queue split followed only its first step's log, so it
sat on that step's `exit 0` line for the whole second step, and the user asked why it had not
closed. Reopening a view (same task id in the title) closes the earlier ones.

## A draft PR the session opened gets an undraft split, and is watched (user request 2026-11-23)

The global draft guard refuses `gh pr ready` for the agent, so the user takes a PR out of draft
(user, 2026-11-23: "for each draft just in this session, open kitty splits to undraft when needed,
and monitor them"). For every draft PR the session opens, once it is the one to merge next, open
the command for them instead of asking in prose:

```bash
python3 scripts/kitty-user-command.py --title 'undraft #<n>' --why '<why it is ready>' \
    --status-file <scratchpad>/undraft-<n>.status -- 'gh pr ready <n> --repo Banon-Labs/er-mods-rs'
```

Then arm a run_in_background until-loop on that status file's `exit=` line (tailed like any other
background task), keep its CI under `gh pr checks <n> --watch` in the background, and merge it with
a merge commit (the repo allows no squash) once both are done and its checks pass, with the
worktree cleanup chained to it: `gh pr merge <n> --merge --repo Banon-Labs/er-mods-rs && python3
scripts/after-merge-cleanup.py <n>`. The Stop guard `merged_pr_worktree.rego` halts a turn that
merged a PR whose worktree is still on disk (AGENTS.md, "A worktree is removed when its work is
done").
## "CI is still running" needs a watcher of those checks (user correction 2026-11-25)

The `CI STATE (measured, not remembered)` line that each prompt injects is one read of
`gh pr checks`, and so is a `gh pr checks <n>` call. Neither one follows CI. A closing message may
say that CI is running, pending or queued, or that a CI job has not finished, only while a
background task of the session is watching that pull request's checks. The watcher's output is
tailed in a split, and its task id is named in the closing message:

```bash
gh pr checks <n> --watch --interval 30 > <log> 2>&1      # run_in_background; or: gh run watch <run-id>
python3 scripts/kitty-tail-task.py --title 'CI: PR #<n>' --file <log> --match 'gh pr checks'
```

This came from a session that closed with "CI on GitHub is still running; `compiles` and
`cargo-test` hadn't finished at last check." after one read of that line. Nothing was watching the
checks, and no split was open. The user's reply: "I don't believe you because your rego policy that
told you to open a kitty tab/split to tail the output didn't run". Remote CI is not a local task, so
none of the background-task guards had anything to check. The Stop guard
`.cupcake/policies/claude/no_unwatched_ci_claim.rego` now halts such a claim when no live
`gh pr checks --watch`, `gh run watch` or until/while polling loop is following it. Its signal is
`.cupcake/signals/last_assistant_ci_running_claim.sh`, and the classifier lives in
`scripts/cupcake_ci_running_claim.py` (`--selftest`). Quoted text is skipped, and so is a report
that CI finished, passing or failing. `no_untailed_long_run` counts both watchers as long runs, so
a watcher without its split halts as well.
