# Agent Instructions

This project uses **bd** (beads) for issue tracking. **Invoke the real binary directly at `$HOME/.local/bin/bd`** -- do NOT use the bare `bd` command. The bare `bd` is a shell guard *function* (from the interactive shell snapshot) that errors with `bd guard error: unable to locate real bd binary` unless `BD_REAL_BIN` is exported, and non-interactive/agent shells do not get that function or env var. The local-bin path is the same ELF binary the guard would exec, so calling it directly works across current-user home directories. Run `$HOME/.local/bin/bd prime` for the bounded workflow context (memory search index + newest memories + ready queue); the project instructions themselves live in this file.

## A command for the user goes into a kitty split, never into the reply (user directive 2026-10-13)

When the agent wants the user to run a command, it does not paste a bash block into its
message. It opens one kitty split per command block, focused, with the command typed in but not
submitted, under a `#` comment block that says why it should be run. A split is a new kitty
window in the agent session's own tab (user request 2026-11-07: "Can we do kitty split instead of
tab by default?"); `--tab` opens a new tab instead:

```bash
python3 scripts/kitty-user-command.py --title 'push loading PR' \
    --why 'The agent may not push; this publishes fix/load-character-from-file.' \
    -- 'git -C /home/banon/projects/er-mods-rs/.worktrees/pr-x push -u origin fix/x'
```

The reply then says in prose which splits it opened and what each one does. The helper wraps
the command as `bash -c '...'` because the shells run fish, and it finds kitty through
`$KITTY_LISTEN_ON` because `kitty.conf` uses a random port (`listen_on tcp:127.0.0.1:0`). It
finds the agent's tab through `$KITTY_WINDOW_ID` (`--match=window_id:<id> --next-to=id:<id>`);
without it the split opens in the focused tab and the helper's output says so.
`--dry-run` shows what it would send; `--selftest` proves the quoting in bash and fish;
`--live-selftest` sends that quoting through a real fish split and checks what fish ran and that
the split shares the agent window's tab. Run the
live one after touching the helper: on 2026-10-13 the offline test passed while keystroke-typed
text reached fish mangled, which is why everything now goes in as a bracketed paste. The same day
two handed-over tabs came up as bare prompts, because the text was sent before fish drew its first
prompt and its startup ate it; the helper now waits for kitty's `at_prompt` and exits non-zero
unless the comments and the command are on screen, so a window it reports is a window with the
command in it.
A handed-over command is watched from the moment the user presses enter, not only at its end
(user, 2026-11-17: "If I did run the command, you would not know until I tell you. If the command
started, you would not know until I tell you. If the command failed, you would not know until I
tell you, because you set no monitors"). The agent had watched only for the file `py-spy record`
writes when it succeeds, 20 minutes in, so a failure would never have reached it. Pass
`--status-file <path>`: the window then appends a `started` line, the command's own output, and an
`exit=<code>` line to that file whether it succeeds or fails. Before the turn ends, arm the
`Monitor` the helper prints after it opens the window (`--watch-command <path>` prints it again for
a re-arm), never a hand-written pipeline: it reads the file from its first byte and ends at `exit=`.
The hand-written `tail -n 0 -F | grep ... | monitor-throttle.py` of 2026-12-02 (bn1jd6ugq) stayed
silent for 30 minutes while `exit=0` sat in the file, because the tool shell's `grep` is an embedded
ugrep that holds matches of a pattern like `^exit=|X ` until its input ends; a bare grep stage in a
Monitor is now refused (ER-EFFECTS-MONITOR-TOOL-SHELL-GREP). When the command changes a PR (`gh pr
ready|merge|close|reopen`), the helper also prints a `run_in_background` poll of that PR: arm it
too, because the user can make the change outside the split, and the Stop guard
`no_ask_without_receiver.rego` halts while such a split is open with no poll of its PR running.
When the command has ended, read everything the window shows and close it, in one step:
`python3 scripts/kitty-user-command.py --consume <window_id>`. It prints the screen and scrollback,
then closes the window, and refuses while the command still runs. A hand-over window left open
means its output was never read (user, 2026-11-17: "I see this, which means I share it with you
because its still open and that indicates you haven't read it either", of a py-spy tab whose
`Errors: 22708` the agent never saw, having read only the file py-spy wrote).
A long command goes in a file passed as `--command-file <path>`: a `git push && gh pr
create ... --body-file ...` chain inline ran the policy engine out of memory on 2026-10-13.
The Stop hook refuses a closing message that carries a shell code block.

A push and a long background build each also get a kitty split: `python3 scripts/kitty-tail-push.py
--log <push task output> --title 'push <branch>'` for a push (`--help`, `--selftest`), and the
`tail-build-task` skill for a build or board run.

So does a background subagent (user, 2026-11-11: "I don't understand how you could have a round
running without me being able to see the output"). Right after an Agent call answers with
`agentId: <id>`, and after a SendMessage that resumes one, the main session runs
`python3 scripts/kitty-tail-agent.py <id>` (several ids open one tab each). The tab opens with
`--keep-focus` and runs `scripts/watch-workflow.py --agent`, which renders
`~/.claude/projects/<project>/<session>/subagents/agent-<id>.jsonl` in color as the agent writes it
and closes 5 s after the main transcript says the agent finished or was stopped. Enforced by
`.cupcake/policies/claude/no_untailed_agent.rego` over `.cupcake/signals/last_assistant_untailed_agent.sh`
(`scripts/cupcake_untailed_agent.py`; `--replay` judges recent transcripts), tested by
`scripts/test-untailed-agent-signal.py`, `scripts/kitty-tail-agent.py --selftest` (`--live-selftest`
against a real tab) and the `untailed_agent*.jsonl` fixtures in `scripts/test-cupcake-stop-guards.py`.
A background push or check suite also gets a `Monitor` that wakes the agent on a red stage, and a
red stage is read and fixed while the other stages still run (user, 2026-11-25: "It would be wise,
and prudent, to not wait until all checks pass before addressing any one of the failing reds in
each future case"). `scripts/kitty-tail-push.py` prints the Monitor command after it opens the
split. Enforced by `.cupcake/policies/claude/no_unwatched_red_stage.rego` over
`.cupcake/signals/last_assistant_unwatched_red_stage.sh` (`scripts/cupcake_red_stage_watch.py
--selftest`, fixtures `unwatched_red_stage*.jsonl` in `scripts/test-cupcake-stop-guards.py`).
A pull request the session opens, or pushes to, gets a watcher of its GitHub checks too, because CI
runs on the merge with main, which the local pre-push suite does not test (a PR opened
with only an `isDraft` poll behind it went red on `stage / policy` and `stage / product`, and the
user had to say "its failing CI"). Start `gh pr checks <N> --watch --repo <owner>/<repo>` with
`run_in_background` and tail it with `python3 scripts/kitty-tail-task.py --split --title 'CI: PR
#<N>' --file <its output file>`; a `gh run watch`, a loop polling the checks or
`statusCheckRollup`, or a merge-when-green script naming the PR also counts. The Stop guard
`.cupcake/policies/claude/no_unwatched_pr_ci.rego` (ER-EFFECTS-NO-UNWATCHED-PR-CI) over
`.cupcake/signals/last_assistant_unwatched_pr_ci.sh` (`scripts/cupcake_pr_ci_watch.py --selftest`)
halts a turn while a PR a `gh pr create` in the session opened, not seen merged or closed, has no
such watcher still running or finished after the latest push to its head branch. Tested by
`.cupcake/tests/no_unwatched_pr_ci_test.rego` and the `unwatched_pr_ci*.jsonl` fixtures in
`scripts/test-cupcake-stop-guards.py`.

## A command written for the user is spelled absolutely

Every command example in this file, and in every Cupcake block message, is written
repo-relative because the agent's shell is already in the repo root. **A command the
user will read is a different artifact and must carry the full path** -- inside the kitty
tab above as much as anywhere -- because their shell is somewhere else and
`python3 scripts/er-teardown.py` names nothing there:

```bash
python3 /home/banon/projects/er-mods-rs/scripts/er-teardown.py    # hand the user THIS
python3 scripts/er-teardown.py                                    # run it yourself as THIS
```

"Run it from `/home/banon/projects/er-mods-rs`" is not a substitute -- it makes the
user do the joining, and the joining is the part that was wrong. This is the same practice
the global instructions already state for artifact paths, applied to commands: absolute,
clickable, pasteable as-is. The habit came from somewhere executable and was fixed
there too -- `bash_no_python_file_write.rego` used to admit ONLY the repo-relative
spelling and deny this repo's own absolute path, so the guard taught the relative form
and then the relative form reached the user (measured 2026-09-21, on a teardown the
user asked for twice and could not run).

## Quick Reference

```bash
$HOME/.local/bin/bd ready              # Find available work
$HOME/.local/bin/bd show <id>          # View issue details
$HOME/.local/bin/bd update <id> --claim  # Claim work atomically
$HOME/.local/bin/bd close <id>         # Complete work
$HOME/.local/bin/bd dolt push          # Push beads data to remote
```

For task startup in this repo, read relevant `bd` memories (`$HOME/.local/bin/bd memories <topic>` and `$HOME/.local/bin/bd recall <key>`) before broad source inspection or implementation. Treat memories as the first-pass continuation context; do not discover them midstream after choosing an approach.

## Elden Ring launch, bundle and save boundaries

Do not launch Elden Ring through Steam from agent workflows. Forbidden launch forms include `steam -applaunch 1245620`, `steam://run/1245620`, `steam://rungameid/1245620`, and `xdg-open` or similar wrappers around those URLs. Do not launch `start_protected_game.exe` directly or through Proton/Wine/Steam; that is the protected/EAC launcher, not an approved agent runtime target. Process detection of stale `start_protected_game.exe` is allowed, but launching it is not. Runtime work must use only an approved, explicitly gated direct/offline `eldenring.exe` probe path.

Do not bundle `ersc.dll`. Seamless Co-op is a compatibility target, but this repo must not copy, move, archive, release-package, or stage `SeamlessCoop/ersc.dll` into me3/product release artifacts or repo `target/` bundles. For er-net-effects ME3 profiles, still include a `[[natives]]` entry that references the game-installed Seamless Co-op DLL under the Elden Ring install's `Game/SeamlessCoop/ersc.dll`; this is a runtime profile reference, not bundling or staging the DLL. **Resolve that install path, do not copy one from these notes.** This machine now runs a NATIVE LINUX Steam install -- `$HOME/.local/share/Steam/steamapps/common/ELDEN RING/Game/` -- which is what every `.me3` profile in `~/Elden/` actually references, and `$HOME/Elden/launch.sh` derives from `ME3_STEAM_DIR`. The `C:\SteamLibrary\...` path this line used to name belongs to the retired WSL2 setup: there is no `/mnt/c` here (the Windows partitions mount as `/mnt/win-c`, `/mnt/win-d`), so every such path silently resolves to nothing and a `find` over it returns empty rather than erroring -- which reads as "the file is missing" instead of "you looked in the wrong place".

Do not COMMIT game-derived binaries either (user directive 2026-07-02): no extracted or transformed game assets (`.gfx`, `.dcx`, `.bnd`, `.tpf`, `.sl2`, texture/font payloads) as repo files, including test fixtures. Version FINGERPRINTS (length + FNV/sha constants) and deterministic generators instead; tests that need real asset bytes read them from the local extraction corpus (env-overridable root, e.g. `ER_GFX_CORPUS_ROOT` in `crates/er-gfx/tests/common/mod.rs`) and SKIP when it is absent. Large embedded byte arrays in `.rs` sources are the same problem in different clothing -- prefer runtime derivation from the game's own in-memory data or structured edit tables (see `er_gfx::options_02_040::quit6`) over byte dumps.

User-provided or configured save files are read-only sources, including repo/local `save-files` inputs and arbitrary picked `.sl2`/`.co2` paths. Runtime/profile-switch writes must go only to the game-owned active default save copy/staged tree. The narrow exception is the live game-owned `%APPDATA%/EldenRing/<steamid>/ER0000.{sl2,co2}` path itself, which must remain writable because Elden Ring owns it and may crash or fail if it is forced read-only.

## Never instruct the user in their own game (user directive 2026-09-15)

When a runtime measurement needs something to happen in game, say WHAT EVIDENCE IS NEEDED and stop.
Do not spell out the steps, the order, or the menus. The user has played this game for years, they
taught this repo how Seamless works, and a procedure recited back at them is both useless and
wrong often enough to cost real time.

The failure this was written from, 2026-09-15: the agent wrote "use Dried Fingers, then rehost".
That order is impossible -- Seamless's Dried Fingers cannot be activated in a session where it has
already been used, so a fresh session must come FIRST and the item second. The user had already
said so twice in the same session ("I can't activate dried finger unless I have a new session with
no prior activation"). The agent recited a sequence it had been corrected on, in the wrong order,
to the person who corrected it.

Concretely:

- Ask for an OUTCOME: "a fresh session with the item used in it", "a host advertising from a world
  the item is active in". Never a button sequence, never "open X then cancel then use Y".
- The reason the agent wants it may be stated once, briefly, because that is what lets the user
  choose a better route than the one the agent had in mind.
- If the agent genuinely needs a specific in-game action performed a specific way, driving it is
  an option the agent has and should weigh; asking for it is also allowed since the 2026-07-22
  order was removed. What is still wrong either way is reciting a sequence back to the user in an
  order they have already corrected.
- Game facts the user states are ground truth about their game and are not re-derived or
  re-ordered. Write them down (`bd remember`) rather than paraphrasing them back later.

The 2026-07-22 standing order that the agent drive every in-game input was REMOVED by the user on
2026-09-23. It said that asking the user to perform an input was an instruction-following failure
and that every runtime test had to be agent-driven end to end. It no longer holds: pinning
`er-input-harness` to drive a menu walk is now a choice to justify per run, not an obligation, and
the user playing their own game is an ordinary way for a run to proceed. The guidance above it still
stands and is what governs -- ask for an OUTCOME, never recite a button sequence.

## User steering and prose

User steering is not evidence. When the user proposes a concrete technical hypothesis or fallback during RE/runtime work, treat it as a lead to verify, not as ground truth and not as permission to skip research. Before implementing a user-steered objective claim, inspect the current static/runtime evidence that could confirm or falsify it, state the verified delta in the work artifacts/logs, and only then choose the next code change. If the evidence contradicts part of the steering, preserve the valid intent but correct the mechanism instead of reflexively agreeing.

### Prose-to-knowledge gate

If and only if the agent's recent user-facing prose referred to an entity, identifier, plan node, claim, or term as meaningful but the agent did not have enough information to communicate what that prose meant, the agent must say plainly that it does not know what the referenced thing is **before** starting any search, lookup, or inspection to clarify it. The admission must be user-visible in the same turn and precede every relevant tool call. Do not replace it with a tentative definition, a plan built on the unknown term, or search narration. If that admission was not made first, do not perform the clarifying lookup in that turn.

## Reusable Tooling / Hard-Coded Path Corrections

Persistent user directive (2026-07-17): when a tool, script, helper, or documented workflow fails because of a hard-coded local path, username, machine layout, or one-off assumption, fix the reusable tool/instruction at the point of failure before continuing the one-off task. Prefer env-overridable, current-user-aware defaults (`$HOME`, discovered repo root, explicit `*_DIR`/`*_BIN` overrides, bounded known-location fallbacks) over `/home/banon`, `/home/choza`, or other user-specific literals. Do not paper over the failure by running an ad-hoc command that only works in the current session; preserve the reusable fix with validation so future identical use cases benefit.

## Non-Interactive Shell Commands

**ALWAYS use non-interactive flags** with file operations to avoid hanging on confirmation prompts.

Shell commands like `cp`, `mv`, and `rm` may be aliased to include `-i` (interactive) mode on some systems, causing the agent to hang indefinitely waiting for y/n input.

**Use these forms instead:**
```bash
# Force overwrite without prompting
cp -f source dest           # NOT: cp source dest
mv -f source dest           # NOT: mv source dest
rm -f file                  # NOT: rm file

# For recursive operations
rm -rf directory            # NOT: rm -r directory
cp -rf source dest          # NOT: cp -r source dest
```

**Other commands that may prompt:**
- `scp` - use `-o BatchMode=yes` for non-interactive
- `ssh` - use `-o BatchMode=yes` to fail instead of prompting
- `apt-get` - use `-y` flag
- `brew` - use `HOMEBREW_NO_AUTO_UPDATE=1` env var

### Beads usage

- Use `$HOME/.local/bin/bd` for ALL task tracking -- do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `$HOME/.local/bin/bd prime` for the memory search index, the newest memories, and the top of the ready queue. It does NOT carry a command reference or the session-close protocol -- those are in this file (`## Quick Reference`, `## Session Completion`), and bd's own non-memory output is a 367-byte header (measured). `bd prime` is bounded to ~4 KB by `scripts/beads-prime.sh` + `scripts/gen-beads-prime.py`, because the unbounded form is 4.6 MB and even a titles-only index was 157 KB -- past what the harness inlines, so it got persisted to a file and never read. The full title list is written beside it at `.beads/PRIME-memory-index.txt`; `scripts/test-beads-prime-size.py` keeps the output small.
- Use `$HOME/.local/bin/bd remember` for persistent knowledge -- do NOT use MEMORY.md files (and to READ a memory use `$HOME/.local/bin/bd recall <key>`, NOT `bd remember <key>` which clobbers it)

## Never End A Turn The User Would Answer With Nothing (user directive 2026-09-09)

Before ending a turn, ask what the ideal user reply is. If the honest answer is **nothing** -- they
would have to say "ok, go on" -- the turn must not end. Ending there costs the user a round trip
that carries zero information, and it is the single most common way this repo's work stalls.

The shapes that mean you stopped too early, all of them observed:

- Telling the user their input is not needed: "nothing", "the ball is in my court", "no action
  needed from you".
- Announcing your own next action instead of taking it: "Rebuilding and relaunching now", "next
  I'll ...", "let me now ...". If you know the command, run it.
- Offering work you are already authorised to do: "say the word and I'll ...", "want me to ...".
  The standing orders in this file already say yes; asking again is the round trip.
- Parking that work behind a condition instead of asking for it: "relaunching is the next step
  whenever you want it", "I can rebuild when you're ready", "just let me know", "on standby". It
  asks nothing, so it does not read as a question, and the only reply it admits is "yes, go on" --
  the answer to that sentence on 2026-09-15 was "I always want". Take the action; if something
  genuinely blocks it, say what blocks it in one line.
- A diagnosis with no edit. The finding is not the deliverable.
- Filing a fix instead of starting it (user directive 2026-11-10: "The only time I would want you
  to mention a fix and not work on it is if you're blocked when it relates to what we are working
  on already"). A gap the user points out, or one you find, is worked on in the same turn: a
  background agent in its own worktree when it touches files other work is changing. "It waits for
  the other change, which edits the same files" is not a blocker; a separate worktree takes it.
  Only a real blocker -- an external one, or a running task whose result the fix needs -- lets a
  filed fix wait, and the closing message names it. A running job is not a blocker for applying a
  written fix to files it has already loaded (user, 2026-11-20: "yes, your quoted message and my
  last message are consistent, but inconsistent with yoru actions", after "I'll apply it when the
  kit run (b3fgttzcf) ends"): the edit changes it only if it restarts, so apply it now. Enforced by
  `.cupcake/policies/claude/no_filed_not_started.rego` over
  `.cupcake/signals/last_assistant_filed_not_started.sh` (`scripts/cupcake_filed_not_started.py
  --selftest`, fixtures `filed_*.jsonl` in `scripts/test-cupcake-stop-guards.py`).

A turn MAY legitimately end on the user, and these are the only cases:

- A real external blocker: a credential, an interactive login, a purchase, a decision only they own.
- A question only they can answer: a preference, a subjective judgement.
- An in-game **observation** you have no oracle for ("did the popup appear?"), or an in-game
  **input** you have a reason not to drive yourself. The 2026-07-22 order that made asking for an
  input illegitimate was removed on 2026-09-23, so this is now a judgement call rather than a
  prohibition -- but a turn that ends here still has to say what it is asking for and why.
- The finished thing is delivered and you are reporting it.

This is enforced, not advisory: the Stop hook halts a turn whose closing message matches the first
list without matching the second. When it fires, do not rewrite the sentence to slip past it --
take the next action instead, then report what happened.

"The finished thing is delivered" means the whole plan, not the last step of it (user, after a
closer said the last merge "finishes the job" while the session's compaction summary still listed
"Later: waves 10 and 11": "does that mean we have completed all cleanup phases?", then "So what
are we doing here then?"). A closing message that calls the work finished names any numbered plan
unit (wave, phase, milestone, batch, step, stage) the session still holds as pending, as still to
do or with what blocks it. Pending means listed in the latest compaction summary's Pending Tasks,
or named by earlier prose as next, left or later and not reported done since. The Stop guard
`.cupcake/policies/claude/no_done_with_pending_plan.rego` (ER-EFFECTS-NO-DONE-WITH-PENDING-PLAN)
over `.cupcake/signals/last_assistant_done_with_pending_plan.sh`
(`scripts/cupcake_done_with_pending_plan.py --selftest`; `--replay [N] [glob]` judges past
closers) halts such a closer and names the units and where they came from. Tested by
`.cupcake/tests/no_done_with_pending_plan_test.rego` and the `done_pending_plan*.jsonl` fixtures
in `scripts/test-cupcake-stop-guards.py`.

Asking for an in-game action or event means the receiver is already armed (user directive
2026-10-02: "you set no monitors, so you needed nothing from me"). Before a closing "I need you
to", "please <verb>", "let me know when" or "once you <verb>", the session must hold a live
`Monitor` on the instrument that captures the result, or a `run_in_background` wait whose own exit
is the event (an until-loop on the log). A backgrounded watcher or build does not count: its exit
is not what the user is being asked to cause. Questions answered by the user's typed reply --
judgement, preference, decision, credential, what they see where no oracle exists -- are exempt.
The same holds for state the agent can read itself on GitHub (user correction 2026-11-28: "Once i
mark them as ready, you're completely reliant on me to tell you that they are marked as ready. They
are marked as ready. The "once you mark them as ready, I'll merge them" is missing the step of human
involvement, which I don't see why it would be required here"). The closing message had said CI
passed on two draft PRs and "Once you mark them ready, I'll merge them", with nothing polling the
PRs. An ask for a change on GitHub -- mark a PR ready, approve a review, merge or close something,
change a repo setting, start or re-run CI -- needs a live `run_in_background` until-loop or
`Monitor` that polls that state for a PR the ask names (`until [ "$(gh pr view <N> --json isDraft
-q .isDraft)" = false ]; do sleep 20; done`), so the agent acts the moment it flips. A log tail or
a wait on something else does not receive it, and an `authorize commit` or `authorize <sha>` ask
still needs no watcher.
Enforced by `.cupcake/policies/claude/no_ask_without_receiver.rego` over
`.cupcake/signals/last_assistant_ask_without_receiver.sh`, tested by
`scripts/test-ask-without-receiver-signal.py` and `scripts/test-cupcake-stop-guards.py`.

An ask to mark a PR ready also hands the user the way to do it (user correction 2026-12-01:
"waiting for you to provide me links to PRs you want made ready or a kitty tab/split that has the
command prefilled and for me to not have to remind you of this ever again"). That day's closers
said "b7ml62pxe is waiting for you to mark cupcake-config #9 ready" with no link, after one earlier
closer had carried it. For every PR a closing message asks to have marked ready, or says it waits
on the user to, the same message holds its full `https://github.com/<owner>/<repo>/pull/<N>` link,
or the session has an open split from `scripts/kitty-user-command.py` with `gh pr ready <N> --repo
<owner>/<repo>` typed in, opened after the PR was created and not yet consumed. The Stop guard
`.cupcake/policies/claude/ready_ask_needs_link.rego` (ER-EFFECTS-READY-ASK-NEEDS-LINK) over
`.cupcake/signals/last_assistant_ready_ask_link.sh` (`scripts/cupcake_ready_ask_link.py
--selftest`; `--replay` judges recent closers) halts a closer that does neither and names the PRs
and both remedies. Tested by `.cupcake/tests/ready_ask_needs_link_test.rego` and the
`ready_ask_*.jsonl` fixtures in `scripts/test-cupcake-stop-guards.py`.

A promise that a PR merges once the user marks it ready also says what its CI checks still have to
do (user correction: "I marked as ready and nothing happened. You lied because CI checks didn't run
yet"). The closer had said a `scripts/merge-when-ready.py` task merges the PR "once you mark it
ready" while its `stage / policy` check was pending; merge-when-ready waits for ready and green
checks, so the ready flip changed nothing the user could see. The Stop guard
`.cupcake/policies/claude/ready_merge_needs_checks.rego` (ER-EFFECTS-READY-MERGE-NEEDS-CHECKS) over
`.cupcake/signals/last_assistant_ready_merge_checks.sh` (`scripts/cupcake_ready_merge_checks.py
--selftest`; `--replay` judges recent closers, `--judge '<text>'` one closer) halts a closer that
promises such a merge without that condition. It measures each PR with `gh pr checks`: a PR whose
checks all passed is not halted; a pending one needs the wait stated ("once its CI passes", the
pending check named); a failed one needs the failure stated; when gh cannot answer, any statement of
the checks will do. Tested by `.cupcake/tests/ready_merge_needs_checks_test.rego` and the
`ready_merge_checks_*.jsonl` fixtures in `scripts/test-cupcake-stop-guards.py`, which pin the
measurement through `CUPCAKE_PR_CHECKS_OVERRIDE`.

A monitor or loop that is no longer needed is stopped first, before anything else (user directive
2026-10-07: "any time you have a monitor that runs after you don't need it, the first thing you
should do is stop it"). A turn may not end while a background Bash or Monitor task this session
started is still running, unless the closing message names that task id in a sentence saying why it
is still needed. Still running means no finished notification, no Monitor expiry and no TaskStop for
it in the transcript. Enforced by `.cupcake/policies/claude/no_unexplained_running_tasks.rego` over
`.cupcake/signals/last_assistant_unexplained_running_tasks.sh`, tested by
`scripts/test-unexplained-running-tasks-signal.py` and `scripts/test-cupcake-stop-guards.py`.
A blank reply answering a Stop hook's halt (the lone U+00A0 of ~/AGENTS.md, which the transcript
stores as U+0020) passes this guard and ER-EFFECTS-PAUSE-NAMES-BLOCKER when the stop loop's latest
message that said something named what runs and nothing started after it
(`scan.stop_loop_blank_reply`, fixtures `nbsp_reply_*.jsonl`).

What runs is read, never inferred (user words 2026-11-11: "I refuse to tell you, and encourge you to
find a way to self discover what shells you kick off. I didn't run any shells"). The shells of this
Claude Code session and of its subagents, who started each and what it is doing, and the agents still
working come from `python3 scripts/cupcake_session_tasks.py` (`--brief`, `--json`), which reads the
process table under the Claude Code process and the session's transcripts; a subagent's shells never
reach the main transcript, so the transcript alone cannot say. While anything runs, each turn opens
with that report, injected by `.cupcake/policies/claude/session_tasks_context.rego` over
`.cupcake/signals/session_tasks.sh`. A closing message that pauses names what it is blocked on from
that report: a shell's task id, or an agent's id or description ("blocked on bx12, the board
regeneration"). The Stop guard `.cupcake/policies/claude/idle_hold.rego`
(ER-EFFECTS-PAUSE-NAMES-BLOCKER) over `.cupcake/signals/last_assistant_idle_hold.sh` halts a paused
message that names none of it and quotes the report. Tested by `python3 scripts/cupcake_session_tasks.py
--selftest`, `scripts/test-session-tasks-signal.py`, `scripts/test-idle-hold-signal.py` and
`scripts/test-cupcake-stop-guards.py`; `python3 scripts/cupcake_replay.py idle-hold` replays past Stop
boundaries.

A subagent that has finished is consumed and then closed with TaskStop before the turn ends (user
directive 2026-11-11: "If I ever see a subagent that is finished but hasn't been closed, I always
have VERY HIGH concerns that you consumed its results. I'm VERY WORRIED that you missed the changes
UNTIL you close it"). Finished means its latest notification says "finished", not "is waiting on its
own background work"; a SendMessage that resumes it reopens it until it next notifies; a TaskStop the
harness refuses because the agent already completed still closes it. A Workflow run is closed the
same way, by a TaskStop naming the task id its launch printed, once its completed or failed
notification has been read (user, 2026-11-29, of a `wf_015a442b-193` pill left in the status bar
for days after run w7o94dimq completed and was read: "Who was responsible for closing it?"). Enforced by
`.cupcake/policies/claude/no_unclosed_finished_agents.rego` over
`.cupcake/signals/last_assistant_unclosed_finished_agents.sh` (`finished_open_agents` in
`scripts/cupcake_turn_scan.py`, which reads workflow runs through `workflow_states`), tested by
`scripts/test-unclosed-finished-agents-signal.py` and `scripts/test-cupcake-stop-guards.py`
(`unclosed_finished_workflow*.jsonl`). An agent that is waiting on its own background work is not
closed until it finishes: a TaskStop on it kills that work (2026-11-11, a waiting agent's selftest).
`.cupcake/policies/claude/no_stop_waiting_agent.rego` refuses a TaskStop on a subagent still running
or waiting, or on a shell a subagent started, unless the user's last message tells the agent to stop,
kill, close or cancel it. A shell whose agent already handed back its final report (SubagentHandback)
is orphaned and may be stopped: the global Stop guard GLOBAL-SUBAGENT-ORPHANED-SHELLS halts at once
on one and asks the main session to decide per shell whether its result is still needed (2026-12-02,
agent a69d22b5c9c48336e's glob b4o0x1znn) (`.cupcake/signals/task_stop_waiting_agent.sh`,
`scripts/cupcake_task_stop_waiting_agent.py`, tested by `scripts/test-task-stop-waiting-agent-signal.py`).
A question about a task, or a message that only names it, is answered and nothing is stopped (user,
2026-11-28, after "are needed?" about a subagent and its shell was answered with a TaskStop on both:
"Nobody asked you to stop both. What was asked of you is known").

A subagent never arms a `Monitor`. Every Monitor event wakes the subagent, and each turn it ends
after one sends the main session a task notification that has to be answered. A subagent waiting
on its own long work runs one `run_in_background` Bash command whose exit is the event it needs
(an until-loop on the run's done marker or its pid), reads the log when that exits, and reports
progress only in its final result. The main session keeps Monitor, under
`.cupcake/policies/claude/monitor_rate_limit.rego`. Enforced by
`.cupcake/policies/claude/no_subagent_monitor.rego` (ER-EFFECTS-NO-SUBAGENT-MONITOR), a PreToolUse
deny on `Monitor`, over `.cupcake/signals/subagent_id.sh`, which prints the hook event's `agent_id`:
Claude Code sets it only on a subagent's events, and cupcake leaves it out of the policy's `input`.
Tested by `.cupcake/tests/no_subagent_monitor_test.rego` and `scripts/test-cupcake-policies.py`,
whose cases run the real signal.

A forecast of time or effort cites a measured number, or is not made (user correction 2026-11-11:
"You also estimated yesterday over 24 hours ago after I started this project that generating
similiarity scores woudln't be a big lift", and "Should an LLM be prohibited from making non-cited
claims about timelines?"). A closing message that says how long a run takes or has left states the
measured number it projects from: a timed sample, the running job's pace, or a timing-log figure. A
forecast of development effort ("nearly free", "not a big lift", "easy", "a couple of hours of
work") has no such number before the work exists and is not made: say it is unmeasured. The
record behind it is in the docstring of `scripts/cupcake_unmeasured_estimate.py`. Enforced by `.cupcake/policies/claude/no_unmeasured_estimate.rego` over
`.cupcake/signals/last_assistant_unmeasured_estimate.sh` (`scripts/cupcake_unmeasured_estimate.py
--selftest`; `--replay` judges the closing messages of recent transcripts), tested by
`scripts/test-unmeasured-estimate-signal.py` and the `unmeasured_estimate*.jsonl` fixtures in
`scripts/test-cupcake-stop-guards.py`.

Text in a markdown file is guidance, not a "rule" (user correction 2026-11-11: "This is probably the
100th time I've told you that its logically inconsistent to use the word rule in reference to
markdown files"). An entry in AGENTS.md, in a `docs/` file, in a memory or in a note binds nothing:
an agent can miss it or ignore it and nothing stops the turn that does. Only executable enforcement
(a policy, a test, a hook) binds. So a closing message calls such an entry a note, a convention,
guidance, or a description of what a guard enforces ("AGENTS.md describes it"), and keeps the word
for a rego, policy or lint rule, a named guard's, or the game's. The word itself goes in quotes.
Enforced by `.cupcake/policies/claude/no_markdown_rule.rego` over
`.cupcake/signals/last_assistant_markdown_rule.sh` (`scripts/cupcake_markdown_rule.py --selftest`;
`--replay` judges the closing messages of recent transcripts), tested by
`scripts/test-markdown-rule-signal.py` and the `markdown_rule*.jsonl` fixtures in
`scripts/test-cupcake-stop-guards.py`.

A correction is encoded for future agents before the instance is touched (user directive 2026-11-11:
"My largest concern is that every time I correct you, you fix the issue instead of fix it for future
agents first"). When the user's message corrects how you work, the turn's first change is a guard
plus tests under `.cupcake/`, or an AGENTS.md entry where a guard is impossible,
made directly or by an agent whose brief names those paths; reads may come first, and the fix to the
instance comes after. A `SendMessage` to an agent launched earlier in the session with such a brief
counts as that launch does, so a follow-up of the same correction can go to the agent already
encoding it (session 1c016547: the user's "I challenged you because i hoped you would address an
issue instead of re-iterating the issue that I presented" was halted when it was sent to the agent
changing `no_negated_opener.rego`); a `SendMessage` to any other agent is an action on the instance.
If nothing can carry it, the closing message says why. The UserPromptSubmit
policy `.cupcake/policies/claude/correction_encoded_first_reminder.rego` (signal
`.cupcake/signals/user_prompt_correction.sh`) flags the correction when it is typed, and the Stop
guard `.cupcake/policies/claude/correction_encoded_first.rego` (signal
`.cupcake/signals/last_assistant_correction_encoded_first.sh`) halts a turn that acted first. Both use
`scripts/cupcake_correction_first.py` (`--selftest`); tested by
`scripts/test-correction-first-signal.py` (which also scores the classifier on the corpus
`.cupcake/tests/corpus/correction_prompts.jsonl`) and `scripts/test-cupcake-stop-guards.py`.

A correction about what code may contain is encoded where commits are judged: a check the git
pre-commit hook runs (user: "I expect that if I correct you, and its a correction for future, that
we prevent its future commits through some pre-commit"). The user had pointed at a runtime constant
written as an absolute address at image base 0x1_4000_0000, where the repo writes module base +
RVA, and the agent fixed that one constant while nothing would stop the next commit from carrying
another. A `.cupcake` guard judges the agent's tool calls and never sees what a commit contains, and
an AGENTS.md entry binds nothing. So the encoding is a `scripts/check-*.py` with a `--selftest`,
called from `scripts/hooks/pre-commit` (`core.hooksPath` is `scripts/hooks`), written before the
instance is fixed. The Stop guard counts an edit of `scripts/hooks/pre-commit`, an edit of a check
script whose name the hook's code holds (on disk, or from the turn's own edit of the hook, so a
check written first and wired in later counts from where it was written), and an agent launch whose
brief names `scripts/hooks/pre-commit`. A check script the hook does not run counts as the instance.
The guard does not tell a code-content correction from a behavior one: on the corpus, three of 55
corrections are about code content, and the best term list found flags those three and one more, so
it accepts every form for every correction and its halt text and the UserPromptSubmit line say which
form fits which.

Every single write to a policy file leaves the policy set compiling. Cupcake compiles every policy
before it runs any, so one that does not compile refuses every tool call in every session on that
checkout, the edit that would repair it included, and only the user can undo that. Write a whole
policy with one Write, or define a new function in the same Edit as its first call, or in an
earlier one. The PreToolUse guard `.cupcake/policies/claude/rego_must_compile.rego`
(ER-EFFECTS-REGO-MUST-COMPILE) denies a Write, Edit, MultiEdit or Bash write that would leave a
`.rego` under a `.cupcake` directory failing to compile, and quotes opa. Its signal builds the
content the write would leave, puts it in a copy of that `.cupcake` directory, lets cupcake pick
the files it would compile, and runs `opa check` on exactly that set. A file the engine does not
load (`tests/`, `signals/`, a policy with no METADATA block) is not judged, and the write is allowed
when the check cannot run (no opa or cupcake, a timeout). Enforced by
`.cupcake/policies/claude/rego_must_compile.rego` over `.cupcake/signals/rego_compile_check.sh`
(`scripts/cupcake_rego_compile_check.py --selftest`), tested by
`.cupcake/tests/rego_must_compile_test.rego` and `scripts/test-rego-compile-check-signal.py`.

When the user is waiting on a run's result, the job is to get that run done and hand over the
result (user correction 2026-11-12: "You're telling me lots of stuff that has nothing to do with
you running and giving me a complete result"). A run that failed or was stopped is diagnosed,
fixed and started again in the same stretch of work: the user asking for its result is the ask
to run it, and a fix that is in but not run is not a result. A closing message carries the result,
or the running job's id and what it is doing; the causes found, the checks passed, the timings
and side findings go to the commit message, the docs and the bd issue, not to the user. No guard
carries this: what counts as the result is a judgement a signal script cannot make.

That includes a run the harness killed. Neither a restart nor an offer of one comes before the
diagnosis (user correction 2026-11-17: "I do have a standing rule to re-run something without
understanding why it broke, how to fix it, or if its a real issue", after the agent answered a
memory-pressure kill with "Reply `restart`"). The harness's notice that the kill "says nothing
about the command" is a claim to check, not the diagnosis. Read the kernel and journal record for
the kill time (`journalctl -k`, systemd-oomd, `/proc/pressure/memory`), and the run's own peak
memory (workers times RSS). Name what held the memory. Then fix the run if it was the cause, or
show that it was not before restarting. No guard carries this: whether a kill was diagnosed is a
judgement a signal script cannot make.

A run of hours shares this machine with the user, who will at some point use a lot of memory
(user correction 2026-11-18: "Sometimes, when you run something that takes 24 hours on this
computer, something the user does will use a lot of memory and cause this problem recurrently. I
think you have to figure out a way to shrink the memory footprint and or segment runs so that they
can be resumed"). The kit run that day was stopped by its memory guard at 9h50m, 139 of 218 sets
done, while its own memory had been flat for 3 hours and other programs grew 7 GiB; an `--only` run
kept no sets, so all 139 were lost. So a long run is built to lose little when stopped:
- Every run keeps each finished unit of work on disk as it ends and reads those back on a restart
  (attack similarity: `save_set`/`load_set`, for `--only` runs as well as full ones). A run that
  keeps nothing is not started for hours of work.
- A stop for memory pressure resumes on its own once memory is back, rather than ending the run.
- A worker gives its memory back between units (a fresh worker per unit), so the run's footprint
  is the units in flight, not everything its workers ever touched.
No guard carries this yet: which runs are long, and what their unit of work is, is a judgement a
signal script cannot make.

A model question is checked on the items it names before a full run is spent on it (user
correction 2026-11-16: "And you think the full run will be revealing instead of targeting specific
weapons?"). A full attack-similarity run takes about 12 hours and recomputes everything whenever
any loaded script changes. That day the agent restarted one while a fix to the same model was
still being written, which made that run's 12 hours throwaway. Its last two model errors were found
by looking at specific items, never by a full run: a stale cache warning, and the user asking about
Rosus's Summons' three bursts. So:
- Run the items in question, and the candidates that could displace them, first, with `--only`
  A subset runs each member's lookalike group whole (selftest check 32), so its nets are meant to
  equal the full run's for those items.
- Start the full run only when no fix to the model is in flight, because it is needed only to rank
  across every attack.
No guard carries this: whether a fix in flight touches the run's model is a judgement a signal
script cannot make.

A "best" answer ranks every candidate the build can use, or it is not given as the best (user
correction 2026-11-19: "The Intelligence build's top sorceries are invalid results if the run didn't
rank all spells that require intelligence or more accurately, can be used by that build"). The agent
had reported a best spell pair and a sorcery ranking from a 37-attack `--only` list picked by hand,
which left out Carian Slicer and other sorceries the line can cast. So:
- The candidate list of a kit or ranking question comes from the game data, not from a hand list:
  every spell the line can cast (`Context.cast_short` empty, its catalyst included) and every skill
  on a weapon it can wield (`Context.wields`). A narrower `--only` list is for checking a model
  question on named items (the note above), never for naming a winner.
- A result from a subset says so in the same sentence ("of the 37 attacks run"), and the
  candidates it left out are named or counted.
No guard carries this: whether a reply's "best" covers every candidate is a judgement a signal
script cannot make.

A result that answers a question asked in an earlier turn opens by quoting that question (user
correction 2026-11-14: "You said no but I don't know what the question was because it was over 12
hours ago", of a reply that opened "No." on a question asked before an 18-hour run). The user has
moved on since asking, so the reply carries the question, verbatim and short, then the answer to it.
No guard carries this: whether a closing message answers an earlier question is a judgement a
signal script cannot make.

A question about a running job never holds the job's fix hostage (user correction 2026-11-15: "the
majority of the cost came from you asking me and waiting for a response while I was sleeping").
The agent asked whether to restart a full run that was still in its selftest, with the restart as
the recommended option; the answer came 12 hours later, when the run was 94% through, and the
restart threw that away. When the answer's cost grows with the hours it takes to arrive, and the
evidence already says which option is right (a known-wrong model, a run not yet past its cheap
phase), take the recommended option at once and say so in the closing message: the user can undo
it on waking, while hours of a run on known-wrong code cannot be got back. Ask, and wait, only when
the options are close or the action destroys work the user values that the evidence does not show
to be wrong. This narrows "ask before stopping a run the user watches": that note guards a run
from being stopped for a cosmetic fix, not from a fix to the result it is computing. No guard
carries this: whether waiting changes a decision's cost is a judgement a signal script cannot make.

A user's reaction to a result is not a new constraint on it (user correction 2026-11-14: "Why would
you choose to build without death's poker? Just because I said "Oh no"?", after the agent answered
"Oh no...ghostflame ignition is the better version of ghostflame call, but its unique to one weapon
:(" with a re-ranking that dropped Death's Poker). Disappointment, surprise or a remark about an item
leaves the answer standing: the model's pick stays the answer, and a variant that excludes something
is computed only when the user asks for it. If the remark states a mechanic, check it against the
model and say whether it agrees. No guard carries this: whether a remark asks for a change or only
reacts is a judgement a signal script cannot make.

A reply carries what the user asked for and nothing they did not (user correction 2026-11-24: "I
didn't ask", after the agent answered the bare statement "Water is blue" with a paragraph on O-H
absorption; the same day, of "The tag is 1.2.0 with no leading v" tacked onto a release report: "Is
this information for me? Or for you in future releases?"). A statement is not a question: answer
it only as far as it needs an answer, and add no explanation, background or side fact the user did
not request. A fact the agent tripped over while working (a lookup that missed, a format it had to
discover) belongs in the repo or in a memory if a future agent needs it, never in the reply. A
pause while a check suite runs is the same (user, 2026-11-25: "Is there a reason why you're
reporting on which number passed? Is nine relevant?", of "Nine of the pre-push stages for #630
have passed"): a tally of what passed so far changes nothing the user would do. The pause names the
task id it is blocked on and, if one exists, the red stage and its fix; nothing else. No guard
carries this: whether a sentence was asked for is a judgement a signal script cannot make, and a
count of passed stages is also what an evidence line rightly carries.

A reply to a what, how, why or which question opens with the answer, not with something that did
not happen. The Stop guard `.cupcake/policies/claude/no_negated_opener.rego`
(ER-EFFECTS-NO-NEGATED-OPENER) halts a turn when the user's prompt holds a question sentence
starting with what, how, why or which (after filler such as "OK, so"), the question does not
itself ask about change or absence ("what changed?", "what's left?", "which failed?"), and the
closing message's first prose sentence starts with Nothing or None. Who and when questions are
left out, since "Nobody" or "Not before 3" can be their answer.

A challenge is met with the fix, not with a concession (user correction, after "How is that a
valid reason?" was answered "It isn't a valid reason." and a restatement of why a push was held
back: "There is no response that says \"it isn't X\" for any situtation. In these cases, a
response is NOT the right act", and "I challenged you because i hoped you would address an issue
instead of re-iterating the issue that I presented"). When the user challenges something the agent
said or did, the turn addresses the issue: it does the work the challenge points at (there, check
the held-back commits and hand over their push), and does not explain or restate the issue. The
same guard halts a turn when the user's prompt holds any question sentence and the closing
message's first prose sentence opens with a pronoun and a negated be/do/have ("It isn't", "It's
not", "That isn't", "It wasn't", "That was not", "No, it isn't"), and its halt says to encode the
correction first, then do the work. A rewrite after either halt is judged against the Stop hook's
own feedback, which opens a stop-loop turn and is never judged, so it is never halted twice.
Enforced by `.cupcake/policies/claude/no_negated_opener.rego` over
`.cupcake/signals/last_assistant_negated_opener.sh` (`scripts/cupcake_negated_opener.py
--selftest`), tested by `.cupcake/tests/no_negated_opener_test.rego` and the `negated_opener*.jsonl`
fixtures in `scripts/test-cupcake-stop-guards.py`.

A closing message that asks the user something asks one question and says nothing else (user
correction 2026-12-02: "Give me one question at a time", then "Give me one question at a time
without a statement proceeding it", after a closer put eight decision questions in one table).
The question comes already investigated (the user, the same day: "I'm asking a LOT of questions I
would have hoped would have already been answered by the initial investigation", after "rebuild
buff-merge or drop it?" came with no word on who uses that code, and the agent's answer, "only
you", had not traced its consumers: traced afterwards, `hit_skill` is read only by
`er-mechanics-ash-stats.py --conflict`, whose report nothing reads, while the ash table uses
`AshScorer`).
Under the question sit at least two options, as a list or table, each saying what it changes for
whoever consumes the code, traced through its actual callers and outputs (pages, data files, other
scripts), and one marked recommended: the user only decides. A brief for an agent that may return
an ask verdict requires that investigation in the agent's result. The rest of the questions wait
for later turns, one a turn. A question-only closer ends the turn on the user, so it need not name
running tasks (no_unexplained_running_tasks and ER-EFFECTS-PAUSE-NAMES-BLOCKER accept it). The Stop
guard `.cupcake/policies/claude/one_question_per_message.rego` (ER-EFFECTS-ONE-QUESTION) over
`.cupcake/signals/last_assistant_one_question.sh` (`scripts/cupcake_one_question.py --selftest`)
halts a closer with more than one question, a statement before or after its question, fewer than
two options under it, or no option marked recommended. Quoted earlier questions ("You asked ..."),
quotes, blockquotes and code are not counted, and a question about what the user perceives ("Does
the font look right to you?") is an observation that needs no options. Whether the consequences were traced is a judgement it
cannot make. Tested by `.cupcake/tests/one_question_per_message_test.rego` and the
`one_question_*.jsonl` fixtures in `scripts/test-cupcake-stop-guards.py`.

Most of those questions should not be asked at all (user, 2026-12-02: "Just a reminder that any
question you can answer yourself and act on yourself is preferred"). When the evidence settles a
question, the agent decides it, acts on it, and reports what it decided and why. Only a decision
that is the user's own becomes a question: a preference, a credential, or a destructive step they
have not authorized. A recommended option the agent could carry out on its own authority is the
sign the question was the agent's to answer. No guard carries this: whether the evidence settles
a question is a judgement a signal script cannot make.

A question the user asks about a game cost the model leaves out is pointing at the model, not
asking to be taught (user correction 2026-11-12: "this information wasn't for me; I already had
plenty of intuition about this", on "how seriously does heavy roll impact the build compared to
more damage stats?", asked right after the model's Intelligence line, END 33, was shown unable to
carry weapons, swaps and 89 poise at medium roll). The user knows the game; what they lack is the
model reflecting it. So measure the cost, then put it into the model's inputs (here: an attacker
build is a line whose Endurance keeps its loadout at medium roll), and the closing reports what
the model now does with it. A stat a line holds at a floor because "the model prices nothing it
buys" is the same gap, found before the user has to ask (user, 2026-11-12: "it sounds like we put
no value on mind then?", of an agent brief that left MND at the class base): before fixing any
stat, search the repo's other models for a price of what it buys (`er-mechanics-pouch`'s FP plan
already prices Mind as Crimson flasks kept) and use it, or say in the brief that none exists. The
price counts every source of what the stat buys, not the stat alone (user, the same day: "Most
people put almost no points into mind and no more than 1 or 2 blue flasks when in invasions ...
because starlight shards exist and the craftable DLC item to give FP"): FP comes from the bar,
the FP items that refill it between engagements, and Cerulean flasks, so Mind buys only the FP
one engagement spends before an item can refill it. No
guard carries this either: whether a question asks for knowledge or points at a gap is a judgement
a signal script cannot make.

The model's accuracy and consistency are the agent's to establish, not the user's to referee
(user correction 2026-11-16: "I don't know what the model is doing, I just want it to be accurate,
and logically consistent", after the agent explained Savage Claws' landing by the model's rules,
said a whiffing opponent's recovery held him, and only on the user's follow-up read the code and
found the caught-defender play ignores that recovery although the same situation's dodge floor
gates every press before the catch). So:
- Before a reply explains a result by "the model's rules", read the rule in the code, and check
  it against the game and against every other stage of the model that uses the same input. A
  closing message never states model behavior it has not read.
- When one stage honors a constraint another ignores (a floor, a reach, a poise, a cue), that is
  a defect: say so plainly and start the fix in the same turn.
- Answer in game terms: what lands, what it costs, and how sure. Model internals go in the code
  comments and docs, not to the user, unless the user asks for them.
No guard carries this: whether a reply's explanation matches code it has read is a judgement a
signal script cannot make.

Corpus builds say what players run, not what is good (user correction 2026-11-12: "111 real
Intelligence builds might all be bad builds :)", then "I told you this information because I think
you're overvaluing real builds", after the agent justified an INT 65 line as the median of 111
corpus builds and argued a line was realistic because 95% of corpus mages wear under 89 poise).
Never cite corpus prevalence as the reason a stat, a piece of gear or a model input is right. What
a build should be comes from the game: its graphs and soft caps, equip load and roll tiers, the
poise breakpoints, and the outcome model. The corpus stays the source for what the opponent pool
is and for usage questions ("what do players run"), and is named as such when used. A usage
figure fed into a model line is the same mistake (user, 2026-11-12: "46 endurance seems a little
crazy given it can't use weapons though", of an Intelligence line, STR 15 / DEX 11, whose medium
roll budget carried the 12.5 weight its archetype's corpus builds hold in their hands): a line
carries the weight of what its own stats can wield, never what its archetype's players carry.
This repeats
the user's 2026-11-10 words in attack-similarity.md section 6a: "Having real builds on Nyasu is
irrelevant to objectives". No guard carries this: whether a corpus figure is used as a usage fact
or as a justification is a judgement a signal script cannot make.

An item that buys an effect is a choice, never a default (user correction 2026-11-13: "Its not
like people will always use either talisman, or the shield for increased regen", of a brief that
would add the turtle talismans' stamina regeneration to the regen scores). A talisman, a shield
or a buff that a build may or may not carry enters a model in only two ways:
- **For an opponent of the pool:** the pool row's own equipment, read per row.
- **For an attacker line:** only when the model's pick for that slot prices the item above what
  else the slot would hold, the same way a stat above its floor is priced. Its value is reported
  as an option ("with Green Turtle: ..."), never folded into a line that did not choose it.
No guard carries this: whether an item is a priced choice or an assumed default is a judgement a
signal script cannot make.

A game mechanic the user states is a lead to verify, never the fact a model is built on (user
correction 2026-11-13: "It sounds like you built something entirely based on user feedback instead
of facts?"). The burden of proof is the agent's, for the user's claims and its own alike (the user,
the same day: "Unfortunately, the burden is on you to prove user's statement of facts and your own
with citations"):
- Every mechanic a model uses, or a reply states, carries a citation: an address or decompile
  line, a param row, or a measurement with the command that produced it.
- A claim without a citation is marked `INFERRED`. An `INFERRED` rule already in a model is a debt
  to prove, not a settled input.

The agent had coded "a weapon's passive counts from any equipped slot" from the
user's "I get benefits from shield on back", then recoded it from the user's next message, with no
read of the game in between. The rules for such a claim:
- **Establish it first.** Before a model encodes where, when or how much a mechanic applies, the
  game's own code or params establish it. Read statically first.
- **Quote the user's words as the hypothesis.** They go in the brief, quoted, as the hypothesis to
  check. In the code they may appear as `USER-STATED` only beside the citation that verifies them.
- **Until the read exists, change nothing.** The model keeps its previous behavior, marked
  `INFERRED`, and the closing message names the read that is running.
- **A habit is not a mechanic.** A player's own habit ("I don't use it to block because other
  shields are better") is a usage fact about one player. It never sets the pool's behavior or a
  line's behavior.

The line "game facts the user states are ground truth" under "Never instruct the user in their
own game" covers how to play: orders and menus. It does not cover a number or a rule a model
computes. No guard carries this: whether a sentence states a mechanic or a usage habit is a
judgement a signal script cannot make, and a guard on the `USER-STATED` label would only teach
agents to drop the label.

## RTK / Code Search Caveat

**Do NOT rely on `rtk` (the workspace RTK inspection wrapper) for code or identifier searches -- it produces false negatives and mangled output.** `rtk grep` REDACTS/aliases certain identifier tokens in BOTH its output AND its matching, so a search for a token that is actually present returns zero matches or garbled text. Confirmed redacted/aliased tokens include `online`, `continue`, `splash`, `experiments` (shown as `n`/`ln`), `input`, `block`, and `GOLD_SAVE` (shown as `n`) -- among others. Concretely, `rtk grep -n "fn apply_online_disable"` returns no matches even though the function exists, and `rtk grep "ONLINE_DISABLE_RVA"` exits 1 on a symbol that is present. `rtk find` / `rtk ls` are likewise flaky (empty output for valid queries). Treat any rtk-grep zero-result as untrustworthy, never as proof of absence.

**Prefer the harness `Read` tool and `python3 -c` regex one-liners for content/identifier searches** -- python reads the REAL file bytes and is unaffected by rtk redaction. Example:

```bash
python3 -c "import re,glob; [print(f'{f}:{i}:',l.rstrip()) for f in glob.glob('src/**/*.rs',recursive=True) for i,l in enumerate(open(f,encoding='utf-8',errors='replace'),1) if re.search(r'PATTERN',l)]"
```

Note the cupcake/OPA PreToolUse guard still INTERCEPTS raw `grep`/`ls`/`find`/`cat` bash commands and forces them through `rtk` (denying them otherwise), so you cannot just run bare `grep`. Use the `Read` tool and `python3` (neither is intercepted by the guard) instead of bash `grep`/`rtk grep` for inspection.

## Local Hidden Worktrees

- `/.worktrees/` is intentionally gitignored and may contain local git worktrees/sandboxes (for example `.worktrees/bevy-shader-tinkering`, a Bevy WGSL shader lab). Do not treat these directories as repo dirt, and do not delete one by hand: removal goes through `scripts/worktree-ledger.py` and `scripts/after-merge-cleanup.py` (below), which keep anything holding work.

### A worktree is removed when its work is done (user directive 2026-12-02)

User words, verbatim: "90 older worktrees. Damn. We really really really really really need to get
in a better habit of tracking these and deleting them when we are done". The inventory that day
counted 275 registered worktrees: hand-made ones under `.worktrees/`, the Agent tool's under
`.claude/worktrees/`, the gate worktrees each of those grew under its own `.worktrees/`, and a few
beside the repo. So:

- `python3 scripts/worktree-ledger.py` lists every worktree with its branch, uncommitted files,
  commits origin/main lacks (patch-equivalent ones and ones a merged PR holds dropped), PR, upstream,
  last activity, live processes and a verdict: `remove` (clean, nothing unmerged, no ignored files
  but build output, caches, logs or copies, no live process, idle 24 h), `review` (holds work),
  `active`, `pinned` (a gate worktree), `main`. `--json` for the data, `--prune` to remove the
  `remove` ones (each inspected again first; a local branch goes only when fully merged), and
  `--record <path> --purpose '<why>'` to note what a new worktree is for.
- A PR is merged with its cleanup in the same command:
  `gh pr merge <N> --merge && python3 scripts/after-merge-cleanup.py <N>`. The cleanup removes every
  worktree holding the PR's head branch under the ledger's refusals (all but the 24 h idle window) and
  prints what it kept and why.
- The same cleanup fast-forwards the local `main` to origin/main (user: "you have told me to review
  a lot of work but your agent isn't using it because you never pull main"), so later worktrees
  branch from merged code. Not checked out anywhere, only the ref moves; checked out, that tree
  moves with `git merge --ff-only` only when `git status --porcelain` is empty. It never forces or
  resets: a dirty tree or a diverged `main` is left alone, the output says why, and the cleanup
  exits 3 (`merge-when-ready.py` exits 7). Code: `fast_forward_main` in
  `scripts/worktree-ledger.py`, tested by its `--selftest`.
- That cleanup runs only after a merge this session makes, so a PR merged on GitHub or by another
  session never moved local `main` (it once sat 55 commits behind origin/main while agents kept
  starting work on it). The PreToolUse guard `.cupcake/policies/claude/no_work_on_stale_main.rego`
  (ER-EFFECTS-NO-WORK-ON-STALE-MAIN) refuses work-starting calls while the local `main` of the
  repository they work in lacks commits origin's `main` has: Edit, Write, MultiEdit, NotebookEdit,
  an Agent launch, and Bash `git worktree add`, `git checkout -b`, `git switch -c` and
  `git branch <new>`. Its message names the fast-forward-only sync (`git -C <checkout of main>
  pull --ff-only origin main`, or `git -C <repo> fetch origin main:main` when `main` is checked
  out nowhere), which it never refuses, nor a command that runs it before the work. A diverged
  `main` is refused too, and the message lists how to see its own commits instead. Origin's state
  comes from `git ls-remote origin refs/heads/main` (0.37-0.40 s measured), cached 60 s per
  repository, plus the local `origin/main`; with no network, a timeout (3 s) or no `origin` it
  allows. Signal `.cupcake/signals/main_sync_state.sh` over `scripts/cupcake_main_sync.py
  --selftest`; tested by `.cupcake/tests/no_work_on_stale_main_test.rego` and the stale-main cases
  in `scripts/test-cupcake-policies.py`.
- Waiting for PRs to become mergeable goes through
  `python3 scripts/merge-when-ready.py <N> [<N> ...] [--repo <owner>/<name>]`, run with
  `run_in_background` (`--selftest` fakes gh). It merges each PR with `gh pr merge <N> --merge`
  once it is open, not a draft, mergeable and its checks are green, runs `after-merge-cleanup.py
  <N>`, and exits non-zero naming the PR the moment one conflicts with its base, a check goes red
  or a merge is refused, so the task notification fires. A hand-written loop once printed "merge
  refused, retrying" for hours on a PR in conflict with main and never woke the agent. The
  PreToolUse guard `.cupcake/policies/claude/no_gh_pr_merge_loop.rego`
  (ER-EFFECTS-NO-GH-PR-MERGE-LOOP) refuses a Bash command that runs `gh pr merge` inside a
  `while`, `until` or `for` loop (its condition included) and names the script; a single merge,
  or one chained with its cleanup, stays allowed. Tested by
  `.cupcake/tests/no_gh_pr_merge_loop_test.rego` and the merge-loop cases in
  `scripts/test-cupcake-policies.py`.
- A `review` worktree is finished, pushed or deleted by whoever made it; nothing removes one for
  them.

Enforced by the Stop guard `.cupcake/policies/claude/merged_pr_worktree.rego`
(ER-EFFECTS-MERGED-PR-WORKTREE) over `.cupcake/signals/last_assistant_merged_worktree.sh`
(`scripts/cupcake_merged_worktree.py --selftest`), which halts a turn that merged a PR, or says one
merged, while a worktree still holds its branch and `after-merge-cleanup.py <N>` never ran in the
session. The SessionStart context `.cupcake/policies/claude/worktree_ledger_context.rego` over
`.cupcake/signals/worktree_ledger.sh` puts the count of week-old `remove` and `review` worktrees in
front of every session, read from the ledger's cache. Tested by `scripts/worktree-ledger.py
--selftest`, `.cupcake/tests/merged_pr_worktree_test.rego`,
`.cupcake/tests/worktree_ledger_context_test.rego`, and the `merged_worktree_*.jsonl` and
SessionStart cases in `scripts/test-cupcake-stop-guards.py`.
- Work inside a `.worktrees/<name>` checkout only when that checkout is the intended active repo/branch. Do not merge sandbox contents into `main` just because they live under the repo root; persist shared policy in tracked root files instead.
- The Bevy shader lab is local tinkering by default. Productizing it into the main workspace requires an explicit user request and normal review of the `Cargo.toml`/`Cargo.lock` impact.

## Pre-Existing Issues Are Yours To Fix (user directive 2026-07-17)

Every pre-existing issue you encounter -- a red gate, a lint violation, a broken check, a tracked
file that already fails, latent tech debt -- is to be treated as **solely generated by you and
pre-authorized by the user**. Do NOT disclaim it ("not mine", "pre-existing", "out of scope",
"someone else committed this") and move on. You own it.

Handling:
- **Default: parallel background subagent.** If the issue does NOT interfere with your current task,
  dispatch a background subagent to fix it (make the gate green, remove the violation) while you keep
  working on your original objective. It is a real deliverable, not a footnote -- see it through to a
  clean state, left uncommitted for the main session to commit after the user's `authorize commit`
  (a subagent never commits or lints; see "Commits And Lints Wait For The User's `authorize commit`").
- **Blocker: do it first.** If the issue interferes with or blocks your current task (a gate you must
  pass to commit/validate, a broken dependency you need, a failure that makes your own proof
  untrustworthy), it is a blocker: fix it BEFORE the original task, not in parallel.
- **Blocker + major digression that touches this code: isolate it in a worktree.** When the fix is
  both a real blocker AND a substantial change to shared source (not a small localized fix), run the
  subagent in its OWN git worktree under an agreed untracked dir -- `.worktrees/<name>` (gitignored;
  see Local Hidden Worktrees) or under `./target` -- via the Agent tool's `isolation: "worktree"` or
  an explicit `git worktree add`. That keeps its edits/commits out of your main working tree so they
  cannot collide with your in-flight work; bring the result back only once it is green. A small,
  localized, non-conflicting fix does NOT need a worktree -- a plain background subagent in the main
  tree is fine (it must avoid the exact files you are editing).

The pre-authorization is standing, so you do not need to ask before fixing a pre-existing issue; just
fix it (in parallel, first, or worktree-isolated as described above) and report it alongside your
main work.

## Commits And Lints Wait For The User's `authorize commit` (user directive 2026-10-17)

The user's words: "Lets have a subagent policy to never run lints or formatting or perform
formatting ourselves until we are just about to commit, and only commit when authorized instead of
what your agent just did which is tank my FPS with a commit to a worktree when the files wouldn't
be lost anyway because we are in a virgin worktree in a persistent drive."

What happened: a subagent committed in a gitignored worktree on a persistent drive. The commit
preserved nothing the worktree was not already keeping, and its hooks ran the check suite while the
user was playing a game.

Concretely:

- **A subagent never commits and never runs a lint or formatter.** Not in the main tree, not in a
  worktree, not with `git -C`, whatever the conversation says. It leaves its changes uncommitted
  where it made them and reports the paths; uncommitted files in a worktree on this drive are not
  at risk.
- **The main session commits only after the user's own reply `authorize commit`** -- that message
  and nothing else, typed by the user. One reply pays for one commit. Ask for it when the work is
  ready to keep; do not commit on a timer, after a runtime run, or to "preserve" anything.
- **Lints and formatters run only between that reply and the commit it pays for**: `cargo fmt`,
  `cargo clippy`, `rustfmt`, `shellcheck`, `ruff`, `black`, `prettier` and their kin,
  `scripts/check-comment-caps.py` (with or without `--fix`), `scripts/check-no-lossy-utf8.py`, and any
  `--fix` sweep. Never format files by hand to satisfy a formatter either. Tests are not lints and
  stay allowed at any time: `cargo test -p <crate>`, `opa test`, a gate's `--selftest`, and running
  a script to produce data. `scripts/check.sh` stays refused outright (`no_whole_check_sh`).
- **The commit is one plain command**: `git [-C <dir>] commit -F <file>` or
  `git commit -m '<single-quoted message>'`, with nothing chained to it -- no `git add -A &&`, no
  heredoc, no `$(...)`. Stage in a separate command first.

Enforced by `.cupcake/policies/claude/git_commit_authorization.rego` and
`.cupcake/policies/claude/no_lint_before_commit.rego` over the `commit_authorization` signal
(`scripts/cupcake_commit_authorization.py`, tested by `scripts/test-commit-authorization-signal.py`).
The signal reads the session transcript the same way the push signal does, shares its reader, and
records spent authorizations in the gitignored `.cupcake/state/commit-authorizations.jsonl`. When
either guard denies, it names the phrase to ask for.

Finished work that is reported uncommitted is asked for in the same message (user correction
2026-12-02: "NOW I know why work is getting lost: \"the fix is uncommitted\" and you don't ask me
to authorize commits on ANYTHING pending"). For hours that day the closing messages said "This is
uncommitted in `.worktrees/hit-skill-buff`, and the selftests pass" and "The fix is uncommitted in
`.worktrees/split-watch`" with no ask, and about ten worktrees of tested work piled up where only
a commit the user pays for could take it. So a closing message that reports work as uncommitted
names what is pending, in the order it will be committed, and ends with `authorize commit` alone on
its line, which pays for the first; after each commit the next closer asks again for the next one.
The phrase inside a sentence hands the user nothing to send, and `authorize <sha>` commits nothing.
The Stop guard `.cupcake/policies/claude/uncommitted_needs_commit_ask.rego`
(ER-EFFECTS-UNCOMMITTED-NEEDS-COMMIT-ASK) over `.cupcake/signals/last_assistant_commit_ask.sh`
(`scripts/cupcake_commit_ask.py --selftest`; `--replay` judges recent closers) halts a closer that
reports work as uncommitted without that line. It measures before it halts: each path, branch or
worktree the report names is asked `git status`, and a tree that is clean, gone or outside any
repository is not pending; a report naming no tree is taken as written. It leaves alone a
question-only closer (the one-question guard refuses the line beside it) and a turn spending the
user's `authorize commit` on the tree it reports. A closer that is only the phrase passes it,
no_unexplained_running_tasks and ER-EFFECTS-PAUSE-NAMES-BLOCKER. Tested by
`.cupcake/tests/uncommitted_needs_commit_ask_test.rego` and the `commit_ask_*.jsonl` fixtures in
`scripts/test-cupcake-stop-guards.py`.

This replaces the 2026-07-17 / 2026-07-21 "Commit Timing" section, which told agents to commit after a
completed runtime run without asking. A completed run is now a reason to ask for `authorize commit`,
not a reason to commit.

For **`bd remember`**: record a memory **after** a step, and **only if the finding is worth keeping**
(validated, durable, non-obvious) -- not eagerly for every intermediate hypothesis or run. The bd
memory commit-immediately-after-runtime-validation-2026-07-17 describes the replaced commit practice and
no longer governs commits.

## Session Completion

**When ending a work session**, you MUST complete ALL steps below. Work is complete when it is tested and reported, and committed only if the user replied `authorize commit`; it does not have to be pushed. Never push to `main`.

**MANDATORY WORKFLOW:**

1. **File issues for remaining work** - Create issues for anything that needs follow-up
2. **Run tests and builds** (if code changed) - Lints and formatters wait for step 4
3. **Update issue status** - Close finished work, update in-progress items
4. **Commit only on the user's `authorize commit`, and leave the branch local unless the user
   authorizes the push.** A subagent never commits and never lints. The main session asks the user
   for `authorize commit` when the work is ready to keep; after that reply, and only then, it runs
   the lints and formatters the change touches, then makes the one plain commit the reply pays for
   (see "Commits And Lints Wait For The User's `authorize commit`"). Without that reply, leave the
   changes uncommitted and say which files they are. The agent does not
   push on its own initiative -- user directive 2026-09-17: *"I stopped the monitor, because quite
   frankly you should NEVER be pushing."* Not a tag, not a deletion, not main, not a force, not
   through a `Monitor`, and not because a CI-state hook reports a failing job. A CI report is
   context, never an instruction to update the remote.

   **The one exception (user directive 2026-10-07): an exact `authorize <sha>` reply.** The agent
   may push one branch if and only if the user's most recent typed message is made only of
   `authorize <sha>` lines -- nothing else in the message, though one paste of them counts -- and
   one `<sha>` (7 to 40 hex digits) is a prefix of that branch's current local tip. Each line pays
   for one push (user, 2026-12-04: "accept messages that only contain authorization messages"). To get one, name the branch and give the user the
   phrase with the full tip sha: `authorize <git rev-parse refs/heads/<branch>>`. The push must
   then be the plain form `git push [-u] <remote> <branch>` (or `git -C <repo> push ...`) and
   nothing else in the command; run it in the background, because the pre-push hook runs the full
   check suite. One authorization pays for one push: a second push, a moved tip or a new commit
   needs a new `authorize <sha>` reply. Only the user's own typed prompt counts -- not assistant
   text, tool output, a system reminder, a task notification or an accepted prompt suggestion --
   and only the main session can use it, never a subagent. Without that reply, say plainly which
   commits are unpushed and on which branch, and hand the user the exact command.

   Enforced by `.cupcake/policies/claude/git_block_any_push.rego` over the `push_authorization`
   signal (`scripts/cupcake_push_authorization.py`, tested by
   `scripts/test-push-authorization-signal.py`), which reads the session transcript and the
   branch tip itself and records spent authorizations in the gitignored
   `.cupcake/state/push-authorizations.jsonl`. When the guard denies a push it names the branch
   and the exact phrase to ask for. `.cupcake/policies/claude/transcript_write_guard.rego` keeps
   the transcript the authorization is read from out of the agent's reach.

   **The phrase waits for a run of that exact tip.** Hand the user `authorize <sha>` only after a
   DLL built at that commit has run in the game and written its log, which is the evidence
   `scripts/check-runtime-evidence.sh` reads. A branch whose commits change `crates/` is refused
   at push time by the pre-push hook and by `ER-EFFECTS-REQUIRE-RUNTIME-EVIDENCE` until a log
   carries `build git=<tip>`, so an authorization asked for earlier is spent on a push that fails
   (user, 2026-10-16: "I knew it needed a run stamp to push. I was hoping you would figure it out
   (again) prior to asking me to authorize a push"; and 2026-10-19: "to authorize a push, you must
   have runtime evidence"). Before asking, run `bash scripts/check-runtime-evidence.sh <full tip
   sha>` from that checkout. If it exits 1, build the changed shells at the tip
   (`bash scripts/er-build-dlls.sh <package>`, in the background), launch them with
   `python3 scripts/er-run-branch.py --with <package> --stamp-only` (in the background), and read
   its last line. `--stamp-only` waits up to 120 s for `check-runtime-evidence.sh <HEAD>` to exit 0,
   then closes the game through er-teardown (`--reason=stamped-<run-id>`) whether or not the stamp
   landed, and says which; it exits 5 when the stamp did not land. A stamp-only run holds the game
   for nothing once its stamp is in, which is why nothing is left to close by hand (2026-10-27, an
   er-npc-summons stamp landed in seconds and the game stayed up for minutes). A push that changes
   no crate needs no run. The Stop hook enforces this:
   `.cupcake/policies/claude/no_authorize_without_run_stamp.rego` over the
   `last_assistant_authorize_without_run_stamp` signal halts a closing message that asks for
   `authorize <sha>` while that check exits 1, and allows when it cannot measure.

   **The phrase is copied from git, never typed out.** A closer once handed over
   `authorize e4c790bf1ac9ab5b5b0f47b0b0b3e3baa7e7c0c4` for a branch whose tip was
   e4c790bfda34632b5d83c8395f6e5c505f4a6a99: the full sha was written from an 8-character prefix,
   so the pasted reply would have been refused. Take it from `git rev-parse refs/heads/<branch>`.
   The Stop guard `.cupcake/policies/claude/authorize_sha_not_a_tip.rego`
   (ER-EFFECTS-AUTHORIZE-SHA-NOT-A-TIP) over `.cupcake/signals/last_assistant_authorize_sha_tip.sh`
   (`scripts/cupcake_authorize_sha_tip.py --selftest`) halts a closer whose `authorize <sha>` is a
   prefix of no local branch tip, names the nearest branch, and allows when git cannot run. Tested
   by `.cupcake/tests/authorize_sha_not_a_tip_test.rego` and the `authorize_sha_*.jsonl` fixtures in
   `scripts/test-cupcake-stop-guards.py`.

   **A closer that hands over `authorize <sha>` hands over every pending branch.** A session once
   committed 11 branches across this repository and ~/.config/cupcake, pushed none, and its closer
   gave one `authorize` line, for the newest; the user had to ask "only one authorize push?". A
   reply of several `authorize` lines pays for one push each, so every branch the session committed
   that is still unpushed gets its line in the same message, or is named there with the reason it
   is held back. Sitting on other unpushed commits is not such a reason (user, of closers that
   withheld a ~/.config/cupcake branch because "it sits on nine unpushed `feat/live-state-fresh-check`
   commits": "How is that a valid reason?"): the base branch gets its own `authorize` line, or the
   push carries its commits along. A missing run stamp, a failing check, or work not finished or
   tested still is one. The Stop guard `.cupcake/policies/claude/authorize_all_pending.rego`
   (ER-EFFECTS-AUTHORIZE-ALL-PENDING) over `.cupcake/signals/last_assistant_authorize_all_pending.sh`
   (`scripts/cupcake_authorize_all_pending.py --selftest`; `--replay <transcript> --at <text>`
   judges a past closer) collects the session's branches from its `git commit` results (a
   backgrounded commit's output file included) and from the `authorize <sha>` lines earlier
   closers offered, resolved to the branch whose tip each is in any repository the session ran git
   in. It treats a branch as pending when its local tip exists, is not on origin/main and differs from
   origin/<branch>, halts a closer that neither covers nor names one, and lists each with
   `authorize <full tip>` from git. A branch counts as named only when the sentences naming it
   (each with the next one when that opens with a pronoun) do not give stacking on unpushed work as
   the reason, or also give a real one; a branch named only for stacking is listed with
   `base <branch>: authorize <tip>` for each base its reason names that git finds. It allows when git or the transcript cannot be read. Tested by
   `.cupcake/tests/authorize_all_pending_test.rego` and the `authorize_all_pending*.jsonl` fixtures
   in `scripts/test-cupcake-stop-guards.py`.
5. **Clean up** - Clear stashes
6. **Verify** - Uncommitted changes named by path, any authorized commit made, and the unpushed
   branches named
7. **Hand off** - Provide context for next session / review path

**CRITICAL POINTS:**
- Never commit without the user's exact `authorize commit` reply, one commit per reply; never run a
  lint or formatter outside that window; a subagent does neither
- Never push without the user's exact `authorize <sha>` reply for that branch's tip, one push per
  reply, and never ask a peer session or a subagent to push on your behalf
- Work is complete when it is tested and reported; committing waits for `authorize commit`, and
  publishing it is the user's call
- Naming an unpushed branch is not the banned "ready to push when you are" hedge -- the hedge
  offers work you could do, and this is work you may not do without their reply. State it as a
  fact, give the `authorize <full sha>` phrase for the branch, and move on
- Opening a pull request needs the branch on the remote, so an agent can open one only after an
  authorized push of that branch. Its body starts from `.github/pull_request_template.md`, which
  `gh pr create --body-file` does not apply for you: the headings `## What changed`, `## Why`,
  `## Evidence`, no counts GitHub already shows (files, lines, commits), 2500 characters at most,
  and the footer
  `🤖 Written by Claude Code (<model>), authorized by @<gh api user -q .login>`. The PR-body guards
  refuse a body without them
- Its title is the merge commit's subject, and CI's `pr-title` job runs
  `scripts/conventional-commit-subject.py --subject "$PR_TITLE"` on it: a Conventional Commits
  type, and 100 characters at most. CI once refused a 128-character title the local guard had
  passed, because the guard kept its own copy of the type regex and checked no length. Now the
  PreToolUse guard `.cupcake/policies/claude/gh_pr_title_conventional.rego`
  (ER-EFFECTS-PR-TITLE-CONVENTIONAL) refuses a `gh pr create` or `gh pr edit` whose `--title`,
  `-t`, `--title=` or `-t=` value that same checker refuses, and quotes the checker's message. The
  policy picks the title of the `gh pr` invocation itself (not another program's `--title`, not a
  heredoc body, and inside `bash -c '...'` too); the signal `.cupcake/signals/pr_title_check.sh`
  (`scripts/cupcake_pr_title_check.py --selftest`) runs the checker's own `main` on every title
  the command could set. A title the checker could not judge (no python, a timeout) is allowed.
  Tested by `.cupcake/tests/gh_pr_title_conventional_test.rego` and the PR-title cases in
  `scripts/test-cupcake-policies.py`
<!-- END BEADS INTEGRATION -->

## Runtime-Affecting Refactor Feasibility

When the user asks whether a runtime-affecting refactor is possible/easy/safe, investigate first before answering. Do not guess from source shape alone. Minimum feasibility check: inspect the runtime entrypoints, loader/export expectations, staging scripts, existing probes, and the current known-working runtime proof path; identify what could break and what smoke would prove non-regression. Do not call the refactor non-breaking until a live runtime smoke passes. Never commit or push a runtime-affecting refactor to `main` before the required smoke proof exists.

## Upstream (`fromsoftware-rs`)

**Never file, open, or propose filing an upstream issue/PR/report** (against
`fromsoftware-rs` or any other external project) -- not even as a recommendation or
follow-up. When our code and upstream disagree (e.g. a struct offset mismatch), resolve
it **in this repo**: confirm the correct value via static RE of the binary, fix or pin our
side, and record the finding in `bd` for the next agent. Treat upstream as a read-only
reference we adopt from, never as a place we contribute back to.

## Conventions & Patterns

This entry stays here because `scripts/color-spelling.baseline.json` counts its spelling in this
file.

- **Write `color`, never `colour`** (user request 2026-10-20), in prose, identifiers, config keys
  and messages alike. `scripts/check-color-spelling.py` (in check.sh's `lint` stage) is a ratchet
  over every tracked text file: `scripts/color-spelling.baseline.json` records each file's count,
  and the gate fails when a file rises above its number, when a file with no entry has any, and
  when a file falls below its number without the baseline being lowered in the same diff. After
  respelling, run `python3 scripts/check-color-spelling.py --write-baseline` and commit the
  smaller numbers with the change. `_reasons` marks the files whose spelling is someone else's
  contract -- the build planner's JSON keys, the `colour_levels` key users already have in
  `er-cel-shade.toml`, the generated English word list -- so those need a
  migration rather than a respelling; a reason never lets its file grow. The Edit guard
  `.cupcake/policies/claude/edit_color_spelling_guard.rego` refuses an edit that adds one outside a
  double-quoted span; it does not judge `Write`, whose previous count it cannot see.
