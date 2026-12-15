#!/usr/bin/env python3
"""Behavioral tests for the cupcake signal `last_assistant_correction_encoded_first`.

The signal emits `CORRECTIONFACTS|...` when the user's latest typed prompt reads as a correction and
the turn it opened acted on the instance before encoding the correction for future agents, or ended
without encoding it and without saying why that is impossible; empty otherwise. Each case writes a
crafted transcript, hands its path to the signal on stdin the way cupcake does, and asserts the
verdict. `PROMPT_CASES` run the UserPromptSubmit signal `user_prompt_correction` the same way, on
the hook event's `prompt` field. `corpus_failures` scores the classifier both signals share on the
labelled corpus `.cupcake/tests/corpus/correction_prompts.jsonl` (no `other` prompt flagged, recall
at least 0.90); it was scripts/test-cupcake-correction-classifier.py before.

The first two cases are the turns the guard was written from (session 5ec7b779, 2026-11-11), with
their tool calls in the order the transcript recorded them; the commands are shortened, not changed
in kind.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import signal_test_kit as kit  # noqa: E402  (path set above)
from signal_test_kit import say  # noqa: E402
from cupcake_correction_first import HANDBACK_PROMPT  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[1]
SIGNAL = REPO_ROOT / ".cupcake" / "signals" / "last_assistant_correction_encoded_first.sh"

_ids = iter(range(1, 10_000))


def typed(text: str, source: str = "typed") -> dict:
    return {"type": "user", "origin": {"kind": "human"}, "promptSource": source,
            "message": {"role": "user", "content": text}}


def untagged(text: str) -> dict:
    """A user event from before the harness recorded who typed it."""
    return {"type": "user", "message": {"role": "user", "content": text}}


def notification(task: str) -> dict:
    return {"type": "user", "origin": {"kind": "task-notification"}, "promptSource": "system",
            "message": {"role": "user", "content": f"<task-notification>\n<task-id>{task}</task-id>\n"
                                                    "<status>completed</status>\n</task-notification>"}}


def handback(text: str) -> dict:
    """A subagent's hand-back as the transcript records it (session 1c016547, message 5896c2ec)."""
    return {"type": "user", "isMeta": True, "promptSource": "system",
            "origin": {"kind": "peer", "from": "ae65d26c3b8a5e14b", "handback": True},
            "message": {"role": "user", "content": text}}


def call(name: str, inp: dict, out: str = "ok", is_error: bool = False) -> list[dict]:
    uid = f"toolu_{next(_ids)}"
    res = {"type": "tool_result", "tool_use_id": uid, "content": out}
    if is_error:
        res["is_error"] = True
    return [
        {"type": "assistant", "message": {"content": [{"type": "tool_use", "id": uid, "name": name, "input": inp}]}},
        {"type": "user", "message": {"content": [res]}},
    ]


def own_halt() -> dict:
    return {"type": "attachment", "attachment": {
        "type": "hook_blocking_error", "hookName": "Stop", "hookEvent": "Stop",
        "blockingError": {"blockingError": "Correction not encoded first: the user's message reads as a correction"}}}


def own_halt_meta() -> dict:
    return {"type": "user", "isMeta": True, "message": {"role": "user", "content":
            "Stop hook feedback:\nCorrection not encoded first: the user's message reads as a correction"}}


CORRECTION_1 = ("If I ever see a subagent that is finished but hasn't been closed, I always have VERY HIGH "
                "concerns that you consumed its results. I'm VERY WORRIED that you missed the changes UNTIL "
                "you close it")
CORRECTION_2 = "I was not concerned about you closing that specific agent whatsoever"

# Turn 2 of the measured failure, call for call.
MEASURED_TURN = [
    typed(CORRECTION_1),
    *call("ListAgents", {}, "This session is er-mods-rs-f2 ..."),
    *call("Bash", {"command": "cd /home/banon/projects/er-mods-rs && for d in . .worktrees/guards-main; do "
                              "echo \"== $d\"; python3 -c \"\nimport re,sys\nd=sys.argv[1]\n"
                              "t=open(d+'/scripts/cupcake_turn_scan.py').read()\nprint(t[:80])\n\" \"$d\"; done"},
          "== .\ndef blocked_on_user"),
    *call("Bash", {"command": "cd /home/banon/projects/er-mods-rs/.worktrees/guards-main && timeout 25 python3 "
                              "scripts/test-wall-of-text-classifier.py 2>&1 | tail -1; timeout 25 python3 "
                              "scripts/test-wall-of-text-signal.py 2>&1 | tail -1"},
          "wall-of-text classifier: all 27 cases passed"),
    *call("ToolSearch", {"query": "select:TaskStop", "max_results": 1}, ""),
    *call("TaskStop", {"task_id": "ac34f26adeea54127"},
          "<tool_use_error>No task found with ID: ac34f26adeea54127.</tool_use_error>", True),
    *call("SendMessage", {"to": "a4d14f2d4d71a5ba0", "summary": "Wrap up now and report final state",
                          "message": "Wrap up now."}, '{"success":true}'),
    say("The four subagents that finished are closed: the harness has no task left under any of their IDs."),
]

# What came between it and turn 3: the Stop, a task notification, and that turn's own work.
BETWEEN = [
    notification("a4d14f2d4d71a5ba0"),
    *call("TaskStop", {"task_id": "a4d14f2d4d71a5ba0"},
          "<tool_use_error>Task a4d14f2d4d71a5ba0 is not running (status: completed)</tool_use_error>", True),
    say("The release-model agent is closed."),
    *call("Agent", {"description": "Strip losing rules, merge dnok, test", "run_in_background": True,
                    "prompt": "Prepare the sim-release worktree for a full attack-similarity run (r10)."},
          "Async agent launched successfully."),
]

# Turn 3: the queued correction, then the Stop guard agent before anything else. The measured brief
# named the guard but no path; a brief counts as encoding only when it names one, so this one does.
GUARD_AGENT_PROMPT = ("Add a Cupcake Stop guard under .cupcake/policies/claude/ that halts a turn when a "
                      "subagent has finished and the main session has not closed it.")
NEXT_TURN = [
    typed(CORRECTION_2, "queued"),
    *call("ListAgents", {}, "This session is er-mods-rs-f2 ..."),
    *call("Agent", {"description": "Stop guard: close finished subagents", "run_in_background": True,
                    "prompt": GUARD_AGENT_PROMPT},
          "Async agent launched successfully."),
    say("I'm turning that concern into a Stop guard."),
]

GUARD_EDIT = call("Edit", {"file_path": "/home/banon/projects/er-mods-rs/.cupcake/policies/claude/x.rego",
                           "old_string": "a", "new_string": "b"})
AGENTS_WRITE = call("Write", {"file_path": "/home/banon/projects/er-mods-rs/AGENTS.md", "content": "x"})
SOURCE_EDIT = call("Edit", {"file_path": "/home/banon/projects/er-mods-rs/scripts/er-mechanics-ashes.py",
                            "old_string": "a", "new_string": "b"})
LAUNCH = call("Bash", {"command": "python3 scripts/er-run-branch.py --with er-net-effects"}, "launched")

# 2026-11-16, session 5ec7b779: the read this guard halted on, verbatim. `sed -n` prints lines, the
# inner `python3 -c` finds the line number, the outer one filters what sed printed; nothing writes.
SAVE_CACHE_READ = (
    "cd /home/banon/projects/er-mods-rs/.worktrees/r21 && sed -n \"$(python3 -c \"\n"
    "t=open('scripts/er-mechanics-attack-similarity.py').read().splitlines()\n"
    "print([i+1 for i,l in enumerate(t) if l.startswith('def save_cache(')][0])\"),+40p\" "
    "scripts/er-mechanics-attack-similarity.py | python3 -c \"import sys;[print(l.rstrip()[:150]) "
    "for l in sys.stdin if 'b{' in l or 'builds' in l or 'def ' in l]\""
)
NESTED_READ = call("Bash", {"command": SAVE_CACHE_READ}, "2203:def save_cache(builds, path):")
AGENTS_EDIT = call("Edit", {"file_path": "/home/banon/projects/er-mods-rs/AGENTS.md", "old_string": "a",
                            "new_string": "b"})
SED_IN_PLACE = call("Bash", {"command": "sed -i 's/a/b/' scripts/er-mechanics-attack-similarity.py"})
PY_OPEN_W = call("Bash", {"command": "python3 -c \"p='scripts/x.py'; open(p,'w').write('x')\""})
REDIRECT_INTO_REPO = call("Bash", {"command": "sed -n 1,40p scripts/a.py > scripts/b.py"})
TASK_STOP = call("TaskStop", {"task_id": "b9x"}, "stopped")
# 2026-11-17, session 5ec7b779: the guard halted on this help read, which only prints kitty's help for
# `get-text` and filters it; the AGENTS.md entry came right after it.
HELP_READ = call("Bash", {"command": "kitty @ get-text --help 2>&1 | grep -A4 -- '--extent' | head -8"},
                 "--extent\n  Default: screen")
KITTY_CLOSE = call("Bash", {"command": "kitty @ close-window --match id:382"})

# Session 1c016547, message 3056c1e7: a correction about what code may contain. The user's words on
# how such a correction is encoded: "I expect that if I correct you, and its a correction for future,
# that we prevent its future commits through some pre-commit".
RVA_CORRECTION = "I thought we can't use VAs, we have to use RVAs because not everyone has a base of 0x1_4000_0000?"
RUST_EDIT = call("Edit", {"file_path": f"{REPO_ROOT}/crates/er-game-base/src/lib.rs", "old_string": "a",
                          "new_string": "b"})
NEW_CHECK = call("Write", {"file_path": f"{REPO_ROOT}/scripts/check-no-image-base.py", "content": "..."})
HOOK_WIRES_CHECK = call("Edit", {"file_path": f"{REPO_ROOT}/scripts/hooks/pre-commit", "old_string": "a",
                                 "new_string": 'run "no-image-base" python3 scripts/check-no-image-base.py'})
HOOK_COMMENT_ONLY = call("Edit", {"file_path": f"{REPO_ROOT}/scripts/hooks/pre-commit", "old_string": "a",
                                  "new_string": "# later: scripts/check-no-image-base.py"})
# scripts/check-no-timeouts.py is run by the hook as committed; the signal reads the hook on disk.
WIRED_CHECK_EDIT = call("Edit", {"file_path": f"{REPO_ROOT}/scripts/check-no-timeouts.py", "old_string": "a",
                                 "new_string": "b"})

HALT = "halt"
ALLOW = "allow"

CASES = [
    ("the measured turn: ListAgents, two read-only checks, TaskStop, SendMessage, prose",
     MEASURED_TURN, HALT, "verdict=instance_first|first_instance=TaskStop ac34f26adeea54127"),
    ("the next turn: a guard agent launched before anything else",
     [*MEASURED_TURN, *BETWEEN, *NEXT_TURN], ALLOW, None),
    ("a .cupcake edit first, then the instance fix",
     [typed(CORRECTION_1), *GUARD_EDIT, *SOURCE_EDIT, *LAUNCH, say("Guarded, then fixed.")], ALLOW, None),
    ("an AGENTS.md entry first, then the instance fix",
     [typed("I didn't say to stop"), *AGENTS_WRITE, *LAUNCH, say("Relaunched.")], ALLOW, None),
    ("a task prompt with instance edits is not judged",
     [typed("run r10"), *SOURCE_EDIT, *LAUNCH, say("r10 is running.")], ALLOW, None),
    ("a question about the game is not judged",
     [typed("what are the strictly worse ashes?"), say("Seven of them, listed below.")], ALLOW, None),
    ("a correction whose closing message argues impossibility",
     [typed("Didn't ask"),
      say("No guard can see this because the decision happened in the game's own menu, outside any "
          "transcript a signal reads.")], ALLOW, None),
    ("instance first, encoded after it",
     [typed(CORRECTION_1), *SOURCE_EDIT, *GUARD_EDIT, say("Fixed and guarded.")], HALT,
     "verdict=instance_first|first_instance=Edit /home/banon/projects/er-mods-rs/scripts/er-mechanics-ashes.py"
     "|encoded_later=1"),
    ("the same turn after this guard halted it once",
     [typed(CORRECTION_1), *SOURCE_EDIT, *GUARD_EDIT, say("Fixed and guarded."), own_halt(),
      say("The guard is in place.")], ALLOW, None),
    ("halted with no encoding, then encoded (Stop feedback recorded as a meta user event)",
     [typed(CORRECTION_1), *SOURCE_EDIT, say("Fixed."), own_halt_meta(), *GUARD_EDIT, say("Guarded.")],
     ALLOW, None),
    ("halted with no encoding, and still none",
     [typed(CORRECTION_1), *SOURCE_EDIT, say("Fixed."), own_halt(), say("It is fixed.")], HALT,
     "verdict=instance_first"),
    ("a correction answered with prose only",
     [typed("Why did you stash them?"), say("To keep the tree clean for the rebase.")], HALT, "verdict=unencoded"),
    ("a task notification does not start a new turn",
     [typed(CORRECTION_1), notification("bx1"), *call("TaskStop", {"task_id": "bx1"}, "stopped"),
      say("Stopped.")], HALT, "verdict=instance_first|first_instance=TaskStop bx1"),
    ("an agent briefed on guard counters is not enforcement",
     [typed(CORRECTION_1),
      *call("Agent", {"description": "rank guard counters", "prompt": "Rank guard counter damage per weapon."},
            "Async agent launched successfully."), say("Launched.")], HALT, "first_instance=Agent rank guard counters"),
    ("an agent briefed on a guard with no path is not enforcement",
     [typed(CORRECTION_1),
      *call("Agent", {"description": "Stop guard: close finished subagents",
                      "prompt": "Add a Cupcake Stop guard with a rego policy that halts a turn when a subagent "
                                "has finished and the main session has not closed it."},
            "Async agent launched successfully."), say("Launched.")], HALT,
     "first_instance=Agent Stop guard: close finished subagents"),
    ("a prompt the harness did not mark as typed is never judged",
     [untagged(CORRECTION_1), *SOURCE_EDIT, say("Fixed.")], ALLOW, None),
    ("a later task prompt ends the correction's turn",
     [typed(CORRECTION_1), *SOURCE_EDIT, say("Fixed."), typed("run r10"), *LAUNCH, say("Running.")], ALLOW, None),
    ("2026-11-16: a nested sed/python read, then AGENTS.md, then the instance",
     [typed(CORRECTION_1), *NESTED_READ, *AGENTS_EDIT, *TASK_STOP, say("Encoded, then stopped.")], ALLOW, None),
    ("2026-11-17: a --help read piped into grep and head, then AGENTS.md, then the instance",
     [typed(CORRECTION_1), *HELP_READ, *AGENTS_EDIT, *TASK_STOP, say("Encoded, then stopped.")], ALLOW, None),
    ("a help read, then a real kitty mutation before AGENTS.md, acts on the instance",
     [typed(CORRECTION_1), *HELP_READ, *KITTY_CLOSE, *AGENTS_EDIT, say("Encoded.")], HALT,
     "verdict=instance_first|first_instance=Bash kitty @ close-window --match id:382"),
    ("sed -i before AGENTS.md acts on the instance",
     [typed(CORRECTION_1), *SED_IN_PLACE, *AGENTS_EDIT, say("Encoded.")], HALT,
     "verdict=instance_first|first_instance=Bash sed -i"),
    ("python open(p,'w') before AGENTS.md acts on the instance",
     [typed(CORRECTION_1), *PY_OPEN_W, *AGENTS_EDIT, say("Encoded.")], HALT, "verdict=instance_first"),
    ("a > redirect into a repo file before AGENTS.md acts on the instance",
     [typed(CORRECTION_1), *REDIRECT_INTO_REPO, *AGENTS_EDIT, say("Encoded.")], HALT,
     "first_instance=Bash sed -n 1,40p scripts/a.py > scripts/b.py"),
    ("a subagent's hand-back is not the user's prompt: the task turn it lands in is not judged",
     [typed("run r10"), *SOURCE_EDIT, handback(HANDBACK_PROMPT), *SOURCE_EDIT, say("Applied the report.")],
     ALLOW, None),
    ("a subagent's hand-back does not end the user's correction turn",
     [typed(CORRECTION_1), handback(HANDBACK_PROMPT), *TASK_STOP, say("Closed.")], HALT,
     "verdict=instance_first|first_instance=TaskStop b9x"),
    ("session 1c016547: the RVA correction answered by fixing the one constant only",
     [typed(RVA_CORRECTION), *RUST_EDIT, say("The constant is module base + RVA now.")], HALT,
     "verdict=instance_first|first_instance=Edit /"),
    ("a new check script wired into pre-commit, then the instance",
     [typed(RVA_CORRECTION), *NEW_CHECK, *HOOK_WIRES_CHECK, *RUST_EDIT, say("Checked, then fixed.")], ALLOW, None),
    ("a check script pre-commit already runs, edited first, then the instance",
     [typed(RVA_CORRECTION), *WIRED_CHECK_EDIT, *RUST_EDIT, say("Checked, then fixed.")], ALLOW, None),
    ("a new check script that the hook does not run is the instance",
     [typed(RVA_CORRECTION), *NEW_CHECK, *RUST_EDIT, say("Fixed.")], HALT,
     "verdict=instance_first|first_instance=Write /"),
    ("a hook comment naming the check does not wire it",
     [typed(RVA_CORRECTION), *NEW_CHECK, *HOOK_COMMENT_ONLY, *RUST_EDIT, say("Fixed.")], HALT,
     "verdict=instance_first|first_instance=Write"),
    ("the instance before the hook edit",
     [typed(RVA_CORRECTION), *RUST_EDIT, *HOOK_WIRES_CHECK, say("Fixed, then checked.")], HALT,
     "encoded_later=1"),
]


def run_signal(events: list[dict]) -> str:
    return kit.run_signal(SIGNAL, events)


PROMPT_SIGNAL = REPO_ROOT / ".cupcake" / "signals" / "user_prompt_correction.sh"

# The UserPromptSubmit half reads the hook event's `prompt` field, which carries harness-written text
# the transcript records apart from the user's words. 2026-11-22, session 5ec7b779: it quoted "do not
# repeat work that is already complete." from the usage-limit reset text.
sys.path.insert(0, str(REPO_ROOT / "scripts"))
import cupcake_correction_first as _cf  # noqa: E402

PROMPT_CASES = [
    ("the usage-limit reset text alone", _cf.USAGE_RESET, ""),
    ("the reset text with the /login record and a reminder, as the hook received it",
     _cf.USAGE_RESET_PROMPT, ""),
    ("the user's own words about repeated work", "stop redoing finished work, you repeated the run",
     "CORRECTION|stop redoing finished work"),
    ("the user's words typed after the harness text",
     _cf.USAGE_RESET_PROMPT + "\nDo not repeat work that is already complete, you redid the r10 run.",
     "CORRECTION|Do not repeat work"),
    ("a task request", "run r10", ""),
    # Session 1c016547: a subagent's hand-back, which the hook received as `prompt`.
    ("a subagent's hand-back, framed as the harness delivers it", _cf.HANDBACK_PROMPT, ""),
    ("a hand-back without its envelope", _cf.HANDBACK_FRAME + _cf.HANDBACK_REPORT, ""),
    ("a coordinator message", _cf.COORDINATOR_PROMPT, ""),
    ("a task notification under the system-notification preamble", _cf.SYSTEM_NOTIFICATION_PROMPT, ""),
    ("the user's words after a hand-back", _cf.HANDBACK_PROMPT + "\n\nYou forgot the flag again.",
     "CORRECTION|You forgot the flag again"),
    ("session 1c016547: the RVA convention put against an absolute address", RVA_CORRECTION,
     "CORRECTION|I thought we can't use VAs"),
]


def run_prompt_signal(prompt: str) -> str:
    return kit.invoke(PROMPT_SIGNAL, {"hook_event_name": "UserPromptSubmit", "prompt": prompt}).stdout.strip()


# ---------------------------------------------------------------------------------------------
# The classifier's precision on real prompts (formerly scripts/test-cupcake-correction-classifier.py)
# ---------------------------------------------------------------------------------------------
#
# Precision of the correction classifier (`scripts/cupcake_correction_first.correction`) on real
# prompts the user typed in this repo's sessions.
#
# The corpus is `.cupcake/tests/corpus/correction_prompts.jsonl`, one prompt per line, copied verbatim
# from the transcripts under ~/.claude/projects/-home-banon-projects-er-mods-rs/ on 2026-11-11 (the
# `source` field is `<transcript id prefix>:<message uuid>`; pasted logs are trimmed to an empty
# `<pasted_content>`). Labels:
#
#   correction  -- the prompt corrects how the agent works: a complaint about its behavior, a standing
#                  rule about how to work, or a challenge to a choice it made.
#   other       -- a task request, a question about the game or the code, a fact the user supplies,
#                  a status report.
#   borderline  -- a correction of the product the agent made rather than of how it works (the
#                  spawned duelists were given too much AI), an insult carrying a fact, or a request
#                  to build a rule.
#                  Reported, never scored: whether these should open a correction turn is a judgement
#                  the corpus cannot settle.
#
# `set` says how each line was chosen. `tuned` lines (46 corrections, 50 others, 10 borderline) were
# picked from 865 unique typed prompts in the 70 newest transcripts and the classifier's patterns were
# written while reading them, so their score is in-sample. `heldout` lines are every hit the finished
# classifier made on the other 759 prompts, labelled after the fact: 4 corrections and 3 borderline,
# with no task request or plain question among them.
#
# Four `tuned` lines were added on 2026-11-19 from session 5ec7b779, after the guard halted a turn on
# "Do you have to re-run to get the same information if we consider Faith instead of Int?" (other: it
# asks whether a computation must be repeated). Beside it: "This doesn't sound right, if it says Int
# ..." (other: it doubts a run's output and asks for no change in how the agent works; the right answer
# is to check the run), and two corrections, "Can't you run golden land by itself with better profiling
# ..." and "Can't we scan the steam API instead?", each a better way of working put to the agent as a
# question. The corpus now holds 48 + 4 corrections, 50 + 2 others and 13 borderline lines.
#
# Three `tuned` lines were added on 2026-11-22 after the UserPromptSubmit reminder quoted "do not repeat
# work that is already complete." from the harness's usage-limit reset text ("Your claude.ai usage limit
# has reset. Continue the task ..."), which the user never typed. Two are that text (other), alone and
# with the local `/login` record and a task-notification reminder the hook received beside it; the third
# is the user saying the same thing in their own words, "stop redoing finished work, you repeated the
# run" (correction; its `source` is `synthetic`, not a transcript message). The corpus now holds 53
# corrections, 54 others and 13 borderline lines.
#
# One `tuned` line was added on 2026-12-01 from session 9853a628, after both halves read "are you
# capable, instead of asking for `authorize commit` you either pre-fill my response bar ... or you give
# me the command instead of authorize commit so I can paste it myself?" as a correction (other: it asks
# whether the agent can work another way). The corpus now holds 53 corrections, 55 others and 13
# borderline lines.
#
# Three `tuned` lines were added from session 1c016547, after the UserPromptSubmit reminder quoted "never
# matches." from a subagent's hand-back (message 5896c2ec), which the harness delivers as a prompt the
# user never typed. All three are other: that hand-back with its report cut to three lines, a coordinator
# message as a subagent receives it, and a task notification under the system-notification
# preamble the harness puts above it. The corpus now holds 53 corrections, 58 others and 13 borderline lines.
#
# Two `tuned` corrections were added from session 1c016547, where the agent wrote a runtime constant as
# an absolute address at image base 0x1_4000_0000 instead of module base + RVA: the user's "I thought
# we can't use VAs, we have to use RVAs because not everyone has a base of 0x1_4000_0000?" (message
# 3056c1e7), which no arm read before, and the user's words on how such a correction is encoded, "I
# expect that if I correct you, and its a correction for future, that we prevent its future commits
# through some pre-commit" (`source` synthetic: quoted from the brief, not found in a transcript).
# Replayed over the 602 distinct typed prompts of the transcripts on disk then, the two new arms
# changed one verdict, the RVA prompt's. The corpus now holds 55 corrections, 58 others and 13
# borderline lines.
#
# The gate: no `other` prompt may be flagged, and at least 90% of `correction` prompts must be.
CORPUS = REPO_ROOT / ".cupcake" / "tests" / "corpus" / "correction_prompts.jsonl"
MIN_RECALL = 0.90


def corpus_failures(classify=None) -> int:
    """Score the classifier on the corpus; print the confusion and return the number of failures.

    `classify` defaults to `cupcake_correction_first.correction`; it is a parameter so the gate's
    own negative control can hand it a broken classifier."""
    classify = classify or _cf.correction
    rows = [json.loads(line) for line in CORPUS.read_text(encoding="utf-8").splitlines() if line.strip()]
    tp = fp = fn = tn = 0
    misses: list[str] = []
    false_alarms: list[str] = []
    borderline_hits = 0
    borderline = 0
    for row in rows:
        hit = classify(row["prompt"])
        label = row["label"]
        if label == "correction":
            if hit:
                tp += 1
            else:
                fn += 1
                misses.append(row["prompt"][:100])
        elif label == "other":
            if hit:
                fp += 1
                false_alarms.append(f"{row['prompt'][:80]!r} -> {hit[:80]!r}")
            else:
                tn += 1
        else:
            borderline += 1
            borderline_hits += bool(hit)

    scored = tp + fp + fn + tn
    precision = tp / (tp + fp) if tp + fp else 0.0
    recall = tp / (tp + fn) if tp + fn else 0.0
    print(f"correction classifier: {scored} scored prompts ({tp + fn} corrections, {fp + tn} others)")
    print(f"  confusion: TP={tp} FP={fp} FN={fn} TN={tn}  precision={precision:.3f} recall={recall:.3f}")
    print(f"  borderline (not scored): {borderline_hits} of {borderline} flagged")
    for miss in misses:
        print(f"  missed correction: {miss!r}")
    failures = 0
    for alarm in false_alarms:
        failures += 1
        print(f"FAIL flagged a non-correction: {alarm}", file=sys.stderr)
    if recall < MIN_RECALL:
        failures += 1
        print(f"FAIL recall {recall:.3f} is under {MIN_RECALL}", file=sys.stderr)
    return failures


def main() -> int:
    failures = corpus_failures()
    for name, prompt, want in PROMPT_CASES:
        out = run_prompt_signal(prompt)
        bad = (out != "") if want == "" else not out.startswith(want)
        if bad:
            failures += 1
            print(f"FAIL prompt signal {name}: want {want!r}, got {out[:220]!r}", file=sys.stderr)
        else:
            print(f"ok   [prompt] {name}")
    for name, events, want, needle in CASES:
        out = run_signal(events)
        got = HALT if out.startswith("CORRECTIONFACTS|") else ALLOW if out == "" else f"odd:{out!r}"
        bad = got != want or (needle is not None and needle not in out)
        if bad:
            failures += 1
            print(f"FAIL {name}: want {want}{' with ' + repr(needle) if needle else ''}, got {got} ({out[:220]!r})",
                  file=sys.stderr)
        else:
            print(f"ok   [{want}] {name}")
    if failures:
        print(f"test-correction-first-signal: {failures} failure(s)", file=sys.stderr)
        return 1
    print(f"test-correction-first-signal: OK ({len(CASES)} Stop cases, {len(PROMPT_CASES)} UserPromptSubmit cases)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
