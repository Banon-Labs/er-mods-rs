#!/usr/bin/env python3
"""Classifier for the authorize_all_pending Stop guard: a closing message that hands the user
`authorize <sha>` lines must cover every branch the session committed that is still unpushed, or
name the ones it leaves out.

    python3 scripts/cupcake_authorize_all_pending.py --selftest

The incident: a session had committed 11 branches (10 in this repository, 1 in the global cupcake
config at ~/.config/cupcake) and pushed none. Its closer handed over one `authorize 363c997a...`
line, for the newest branch only, and the user had to ask "only one authorize push?". Each line of
an all-`authorize` reply pays for one push (scripts/cupcake_push_authorization.py), so a closer
that hands over every pending phrase lets the user publish the lot in one reply.

What it reads, from the session transcript the hook event names (the shared reader of
scripts/cupcake_stop_signal.py and scripts/cupcake_turn_scan.py):

- the closing prose run of the last turn, and every `authorize <7..40 hex>` in it, matched by
  `cupcake_authorize_sha_tip.asked_shas`. A closer with none returns before anything else runs;
- every Bash call whose command runs `git ... commit`, and its tool_result (paired by
  `tool_use_id`, read with `cupcake_push_authorization.tool_result_blocks`). A result that is an
  error is skipped. Each `[<branch> <sha>] <subject>` line git printed names a committed branch
  (`[<branch> (root-commit) <sha>]` too; `[detached HEAD <sha>]` names none). A commit run in the
  background has no such line in its tool_result, only `Output is being written to: <file>`; that
  file is read for the lines instead (at most `MAX_OUTPUT_BYTES`), while it still exists;
- every `authorize <sha>` an earlier assistant message of the session offered. Each is resolved to
  the local branch whose tip it is a prefix of, in any repository the session ran git in
  (`cupcake_authorize_sha_tip.session_repo_dirs`: `git -C`, `--git-dir`, `cd <dir> && git ...`,
  and paths the closer names), the event's cwd, or this checkout. A branch whose tip has moved past
  the offered sha is not found this way.

Both widenings come from the incident session: one branch was committed by a `run_in_background`
Bash call, whose tool_result held only the output file's path, and another, in a second repository,
was committed before anything in the transcript, so no commit of it appears there at all. Earlier
closers of the session had offered `authorize` for both.

Where each commit was made: the directories `cupcake_authorize_sha_tip.command_repo_dirs` finds in
its command (`git -C <dir>`, `--git-dir`, `cd <dir> && git ...`), then the event's cwd, then this
checkout. The first of those in which `refs/heads/<branch>` exists and the printed sha names a
commit is the commit's repository. The same branch committed again in the same repository is
counted once.

What it measures, per committed branch, with git:

- its local tip, `git rev-parse refs/heads/<branch>`; a branch that no longer exists is not pending;
- whether that tip is an ancestor of `refs/remotes/origin/main` (else `origin/HEAD`); merged is
  not pending;
- `refs/remotes/origin/<branch>`; when it equals the tip, the branch is pushed and not pending.

A pending branch is covered when an `authorize` sha in the closer is a prefix of its tip, or when
the closer names the branch (so it can say why it is withheld, a missing run stamp for one) with a
reason other than sitting on other unpushed work (`stacked_only`, and the incident above it).
Every pending branch neither covers is reported; one named only for stacking carries a note and
`base <branch>: authorize <tip>` for each other branch its reason names that git finds. When git cannot answer for a branch, that branch
is not reported (fail-open); an unreadable transcript reports nothing. The git reads stop after
`GIT_BUDGET_SECONDS` in all, and the branches not yet read are not reported.

Output, one line, or nothing:

    AUTHALLPENDING:<label>: authorize <full tip>[ (<STACKED_NOTE>[; base <b>: authorize <tip>]...)][\t...]

The label is the branch, followed by ` (in <repository>)` when the branch lives in a repository
other than this checkout's.

Test seam: `CUPCAKE_AUTHORIZE_PENDING_OVERRIDE` is a JSON object `{"<branch>": "<full tip>"}`
naming the committed branches that are pending and their tips; a committed branch it does not name
is not pending. When it is set, git does not run at all, a branch committed through
`git -C <dir>` is labelled `(in <dir>)`, and an earlier offered sha resolves to every branch the
override names whose tip it is a prefix of. Only the regression tests set it; the Stop hook's
environment is Claude Code's, which the agent cannot write.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time

if os.path.dirname(os.path.abspath(__file__)) not in sys.path:
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from cupcake_authorize_sha_tip import (  # noqa: E402
    AUTH_RE, GIT_PINS, asked_shas, command_repo_dirs, session_repo_dirs)
from cupcake_push_authorization import tool_result_blocks  # noqa: E402

TAG = "AUTHALLPENDING:"
OVERRIDE_ENV = "CUPCAKE_AUTHORIZE_PENDING_OVERRIDE"
GIT_SECONDS = 1.5
#: All git reads of one run stop after this long; cupcake gives the signal 8 s (rulebook.yml).
GIT_BUDGET_SECONDS = 4.0
#: At most this many distinct committed branch names are measured per message, the newest first.
MAX_BRANCHES = 64
#: At most this many directories are asked which branch an offered sha is the tip of.
MAX_OFFER_DIRS = 64
#: At most this much of a background commit's output file is read.
MAX_OUTPUT_BYTES = 65536
# The path a backgrounded Bash call's tool_result names for its output.
OUTPUT_FILE_RE = re.compile(r"Output is being written to: (\S+?\.output)\b")

# A command that runs `git ... commit`: the word `git` (or a path ending in it), then anything but a
# command separator, then the word `commit`.
COMMIT_CMD_RE = re.compile(r"(?:^|[\s;&|(/])git\b[^;&|\n]*?\scommit(?![\w-])")
# The summary line `git commit` prints: `[<branch> <sha>] <subject>` or
# `[<branch> (root-commit) <sha>] <subject>`. `[detached HEAD <sha>]` has three words and no match.
COMMIT_LINE_RE = re.compile(r"^\[([^\s\[\]]+) (?:\(root-commit\) )?([0-9a-f]{7,40})\] ", re.M)


def committed(events: list[dict], cwd: str = "") -> list[tuple[str, str, list[str]]]:
    """`(branch, printed sha, candidate dirs)` for every branch a successful Bash `git commit` of
    `events` reported, the newest first, each (branch, dirs) pair once."""
    commands: dict[str, str] = {}
    found: list[tuple[str, str, list[str]]] = []
    for ev in events:
        if ev.get("type") == "assistant":
            for block in (ev.get("message") or {}).get("content") or []:
                if (isinstance(block, dict) and block.get("type") == "tool_use"
                        and block.get("name") == "Bash"):
                    command = (block.get("input") or {}).get("command")
                    if isinstance(command, str) and COMMIT_CMD_RE.search(command):
                        commands[str(block.get("id"))] = command
            continue
        for block in tool_result_blocks(ev):
            command = commands.get(str(block.get("tool_use_id")))
            if command is None or block.get("is_error"):
                continue
            text = _result_text(block)
            if not COMMIT_LINE_RE.search(text):
                text += "\n" + _background_output(text)
            for m in COMMIT_LINE_RE.finditer(text):
                found.append((m.group(1), m.group(2), command_repo_dirs(command, cwd)))
    out: list[tuple[str, str, list[str]]] = []
    seen: set[tuple[str, tuple[str, ...]]] = set()
    for branch, sha, dirs in reversed(found):
        key = (branch, tuple(dirs))
        if key not in seen:
            seen.add(key)
            out.append((branch, sha, dirs))
    return out


def _background_output(result: str) -> str:
    """The head of the output file a backgrounded Bash call's tool_result names, or ""."""
    m = OUTPUT_FILE_RE.search(result or "")
    if not m:
        return ""
    try:
        with open(m.group(1), "rb") as fh:
            return fh.read(MAX_OUTPUT_BYTES).decode("utf-8", errors="replace")
    except OSError:
        return ""


def offered_shas(events: list[dict], closing: str = "") -> list[str]:
    """Every distinct sha an assistant message of `events` offered as `authorize <sha>`, the newest
    first, lowercased; the shas of `closing` are left out (the closer covers its own)."""
    own = set(asked_shas(closing))
    found: list[str] = []
    for ev in events:
        if ev.get("type") != "assistant":
            continue
        for block in (ev.get("message") or {}).get("content") or []:
            if isinstance(block, dict) and block.get("type") == "text":
                text = block.get("text") or ""
                if "authorize" in text.lower():
                    found.extend(m.group(1).lower() for m in AUTH_RE.finditer(text))
    out: list[str] = []
    for sha in reversed(found):
        if sha not in out and sha not in own:
            out.append(sha)
    return out


def resolve_offered(shas: list[str], dirs: list[str],
                    git: Git | None = None) -> list[tuple[str, str, list[str]]]:
    """`(branch, sha, [dir])` for each offered sha that is a prefix of a local branch tip in the
    repository of one of `dirs`, in `shas` order."""
    if not shas:
        return []
    override = os.environ.get(OVERRIDE_ENV)
    if override is not None:
        try:
            mapping = json.loads(override or "{}")
        except ValueError:
            mapping = {}
        mapping = mapping if isinstance(mapping, dict) else {}
        return [(branch, sha, []) for sha in shas for branch, tip in mapping.items()
                if isinstance(tip, str) and tip.lower().startswith(sha)]
    git = git or Git()
    heads: list[tuple[str, str, str]] = []  # (tip, branch, dir)
    seen: set[str] = set()
    for directory in dirs[:MAX_OFFER_DIRS]:
        repo = git.common(directory) if directory else ""
        if not repo or repo in seen:
            continue
        seen.add(repo)
        refs = git.out(directory, ["for-each-ref", "--format=%(objectname) %(refname:short)",
                                   "refs/heads"]) or ""
        for line in refs.splitlines():
            parts = line.split(None, 1)
            if len(parts) == 2:
                heads.append((parts[0].lower(), parts[1].strip(), directory))
    return [(branch, sha, [directory]) for sha in shas for tip, branch, directory in heads
            if tip.startswith(sha)]


def _result_text(block: dict) -> str:
    content = block.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(sub.get("text") or "" for sub in content
                         if isinstance(sub, dict) and sub.get("type") == "text")
    return ""


class Git:
    """git reads under one shared time budget; every read answers None once it is spent."""

    def __init__(self, budget: float = GIT_BUDGET_SECONDS) -> None:
        self.deadline = time.monotonic() + budget
        self.env = {k: v for k, v in os.environ.items() if k not in GIT_PINS}
        self.commons: dict[str, str] = {}

    def run(self, directory: str, args: list[str]) -> tuple[int, str] | None:
        left = self.deadline - time.monotonic()
        if left <= 0 or not directory or not os.path.isdir(directory):
            return None
        try:
            proc = subprocess.run(["git", "-C", directory, *args], capture_output=True, text=True,
                                  timeout=GIT_SECONDS, env=self.env)
        except (OSError, subprocess.SubprocessError):
            return None
        return proc.returncode, proc.stdout.strip()

    def out(self, directory: str, args: list[str]) -> str | None:
        got = self.run(directory, args)
        return got[1] if got and got[0] == 0 and got[1] else None

    def common(self, directory: str) -> str:
        """The repository `directory` belongs to (its top for a `.git` common dir), or ""."""
        if directory not in self.commons:
            common = self.out(directory, ["rev-parse", "--path-format=absolute", "--git-common-dir"])
            common = os.path.normpath(common) if common else ""
            if os.path.basename(common) == ".git":
                common = os.path.dirname(common)
            self.commons[directory] = common
        return self.commons[directory]


def pending_tips(commits: list[tuple[str, str, list[str]]], home: list[str],
                 git: Git | None = None,
                 where: dict[str, str] | None = None) -> list[tuple[str, str]]:
    """`(label, full tip)` of every committed branch still pending, in `commits` order. `where`,
    when given, gets each label's directory, for reading its base branches' tips later."""
    override = os.environ.get(OVERRIDE_ENV)
    if override is not None:
        try:
            mapping = json.loads(override or "{}")
        except ValueError:
            mapping = {}
        out: list[tuple[str, str]] = []
        for branch, _sha, dirs in commits[:MAX_BRANCHES]:
            tip = mapping.get(branch) if isinstance(mapping, dict) else None
            if isinstance(tip, str) and re.fullmatch(r"[0-9a-fA-F]{40,64}", tip):
                label = f"{branch} (in {dirs[0]})" if dirs else branch
                if (label, tip.lower()) not in out:
                    out.append((label, tip.lower()))
        return out
    git = git or Git()
    home_repos = {git.common(d) for d in home if d} - {""}
    out = []
    seen: set[tuple[str, str]] = set()
    names: set[str] = set()
    for branch, sha, dirs in commits:
        # The cap counts distinct branch names, not commits: the incident session's 63 transcript
        # commits named 32 branches, and a cap on commits cut off the offered shas listed after them.
        if branch not in names and len(names) >= MAX_BRANCHES:
            continue
        names.add(branch)
        for directory in [*dirs, *home]:
            repo = git.common(directory) if directory else ""
            if not repo:
                continue
            tip = git.out(directory, ["rev-parse", "--verify", "-q", f"refs/heads/{branch}"])
            if not tip or not git.out(directory, ["rev-parse", "--verify", "-q", f"{sha}^{{commit}}"]):
                continue
            if (repo, branch) in seen:
                break
            seen.add((repo, branch))
            if _merged(git, directory, tip):
                break
            if git.out(directory, ["rev-parse", "--verify", "-q",
                                   f"refs/remotes/origin/{branch}"]) == tip:
                break
            label = branch if repo in home_repos else f"{branch} (in {repo})"
            out.append((label, tip.lower()))
            if where is not None:
                where[label] = directory
            break
    return out


def _merged(git: Git, directory: str, tip: str) -> bool:
    for base in ("refs/remotes/origin/main", "refs/remotes/origin/HEAD"):
        if git.out(directory, ["rev-parse", "--verify", "-q", base]) is None:
            continue
        got = git.run(directory, ["merge-base", "--is-ancestor", tip, base])
        return bool(got) and got[0] == 0
    return False


def _names(closing: str, branch: str) -> bool:
    return re.search(r"(?<![\w./-])" + re.escape(branch) + r"(?![\w/-]|\.\w)", closing) is not None


# --- the reason a named branch is withheld ---------------------------------------------------------
#
# The second incident: closers repeatedly withheld a branch of ~/.config/cupcake because "it sits on
# nine unpushed <other branch> commits", and the guard passed it because the closer named the
# branch. The user: "You head back because you don't find it produent to push work and commit it,
# not because it \"sits on nine unpushed commits\"", then "How is that a valid reason?". Being
# stacked on other unpushed work never blocks a push: the base branch gets its own `authorize`
# line, or the push carries its commits along.
#
# So a naming only counts when the reason given with it is not that alone. The reason is read from
# the sentences that name the branch, each joined by the next sentence when that one opens with a
# pronoun ("<branch> is held back. It sits on ..."). A branch whose stated reasons include "stacked
# on unpushed work" (a STACK_RE verb and an UNPUSHED_RE object, in one sentence) is reported, unless
# a sentence naming it also gives a REAL_RE reason (a missing run stamp, failing, untested,
# unfinished, in review, in conflict). A sentence with no stacking wording keeps passing as before,
# whatever it says, so a closer that never mentions stacking is judged as it always was. "not
# ready" is no REAL_RE reason: the incident's closers called the stacked branch not ready.

SENTENCE_SPLIT_RE = re.compile(r"(?<=[.!?:;])\s+(?=\S)|\n+")
PRONOUN_START_RE = re.compile(r"^[\s*>`(\-]*(it|its|it's|that|this|that one|this one|they|both|"
                              r"which|the branch|the latter|the former)\b", re.I)
STACK_RE = re.compile(r"\b(sits?|sitting|sat|stacked|stacks?|stacking|built|builds|based|rebased|"
                      r"rests?|resting|depends?|depending|dependent|dependency|atop|on top of|"
                      r"waits?|waiting|behind|after|above|requires?|needs?|blocked)\b", re.I)
UNPUSHED_RE = re.compile(r"\b(unpushed|un-pushed|not (yet )?(been )?pushed|not on (the )?remote|"
                         r"not on origin|base branch|parent branch|pushed first|goes? (out|up) "
                         r"first|land(s|ed)? first|merged first)\b", re.I)
REAL_RE = re.compile(r"\b(run stamp|stamp|stamped|unstamped|fail(s|ed|ing|ure)?|red|untested|not "
                     r"(yet )?(been )?tested|no tests?|unfinished|not (yet )?finished|not done|"
                     r"incomplete|half[- ]done|wip|work in progress|in progress|broken|review|"
                     r"conflicts?|conflicting|unverified|not (yet )?verified)\b", re.I)
BRANCH_TOKEN_RE = re.compile(r"(?<![\w./-])([A-Za-z0-9][\w.-]*/[\w./-]*[\w-])(?![\w/-]|\.\w)")


def _sentences(closing: str) -> list[str]:
    return [s for s in SENTENCE_SPLIT_RE.split(closing) if s and s.strip()]


def reason_spans(closing: str, branch: str) -> list[str]:
    """Each sentence of `closing` that names `branch`, joined by the next when that one opens with a
    pronoun and does not name the branch itself."""
    sentences = _sentences(closing)
    spans = []
    for i, sentence in enumerate(sentences):
        if not _names(sentence, branch):
            continue
        span = sentence
        if (i + 1 < len(sentences) and PRONOUN_START_RE.match(sentences[i + 1])
                and not _names(sentences[i + 1], branch)):
            span += " " + sentences[i + 1]
        spans.append(span)
    return spans


def _stacked_sentence(text: str) -> bool:
    return any(STACK_RE.search(s) and UNPUSHED_RE.search(s) for s in _sentences(text))


def stacked_only(closing: str, branch: str) -> list[str] | None:
    """When the reasons `closing` gives for withholding `branch` say it sits on other unpushed work
    and give no real one, the other branch names those reasons mention (its bases, maybe none);
    else None."""
    spans = reason_spans(closing, branch)
    if not any(_stacked_sentence(s) for s in spans):
        return None
    if any(REAL_RE.search(s) for s in spans):
        return None
    bases: list[str] = []
    for span in spans:
        for m in BRANCH_TOKEN_RE.finditer(span):
            name = m.group(1)
            if name != branch and name not in bases:
                bases.append(name)
    return bases


def judge(closing: str, pending: list[tuple[str, str]]) -> list[tuple[str, str]]:
    """The pending `(label, tip)` that no `authorize` sha of `closing` covers and that `closing`
    does not name, or names with no reason but sitting on other unpushed work; [] when the closer
    hands over no `authorize <sha>`."""
    shas = asked_shas(closing)
    if not shas:
        return []
    missing = []
    for label, tip in pending:
        branch = label.split(" (in ", 1)[0]
        if any(tip.startswith(s) for s in shas):
            continue
        if _names(closing, branch) and stacked_only(closing, branch) is None:
            continue
        missing.append((label, tip))
    return missing


#: The words the facts line marks a stacked-only branch with; the policy keys its advice on them.
STACKED_NOTE = "withheld only for sitting on other unpushed work, which blocks no push"


def stacked_notes(closing: str, missing: list[tuple[str, str]], where: dict[str, str],
                  git: Git | None = None) -> dict[str, list[tuple[str, str | None]]]:
    """For each missing label whose only stated reason is stacking: the branch names its reasons
    mention, each with its local tip in the branch's repository (`where[label]`, from
    `pending_tips`), or None when no such branch is there (a path, say); the facts line shows only
    the resolved ones. Under the override, the tips come from the override's mapping."""
    notes: dict[str, list[tuple[str, str | None]]] = {}
    override = os.environ.get(OVERRIDE_ENV)
    mapping: dict = {}
    if override is not None:
        try:
            mapping = json.loads(override or "{}")
        except ValueError:
            mapping = {}
        mapping = mapping if isinstance(mapping, dict) else {}
    for label, _tip in missing:
        branch = label.split(" (in ", 1)[0]
        if not _names(closing, branch):
            continue
        bases = stacked_only(closing, branch)
        if bases is None:
            continue
        resolved: list[tuple[str, str | None]] = []
        for base in bases:
            tip: str | None
            if override is not None:
                got = mapping.get(base)
                tip = got.lower() if isinstance(got, str) else None
            else:
                directory = where.get(label, "")
                git = git or Git()
                got = git.out(directory, ["rev-parse", "--verify", "-q", f"refs/heads/{base}"]) \
                    if directory else None
                tip = got.lower() if got else None
            resolved.append((base, tip))
        notes[label] = resolved
    return notes


def facts_line(missing: list[tuple[str, str]],
               notes: dict[str, list[tuple[str, str | None]]] | None = None) -> str:
    entries = []
    for label, tip in missing:
        entry = f"{label}: authorize {tip}"
        if notes and label in notes:
            bases = [f"base {b}: authorize {t}" for b, t in notes[label] if t]
            entry += f" ({STACKED_NOTE}" + ("; " + "; ".join(bases) if bases else "") + ")"
        entries.append(entry.replace("\t", " ").replace("\n", " "))
    return TAG + "\t".join(entries)


def _event_cwd() -> str:
    try:
        event = json.loads(os.environ.get("CUPCAKE_SIGNAL_EVENT") or "{}")
    except ValueError:
        return ""
    cwd = event.get("cwd") if isinstance(event, dict) else None
    return cwd if isinstance(cwd, str) else ""


def stop_signal(hook) -> None:
    """The `last_assistant_authorize_all_pending` signal, run by scripts/cupcake_stop_signal.py."""
    turn = hook.turn
    if turn is None or not turn.text_runs:
        return
    closing = turn.text_runs[-1]
    if not asked_shas(closing):
        return
    cwd = _event_cwd()
    repo_root = os.environ.get("CUPCAKE_SIGNAL_REPO_ROOT") or os.path.dirname(
        os.path.dirname(os.path.abspath(__file__)))
    home = [d for d in (cwd, repo_root) if d]
    git = Git()
    commits = committed(hook.events, cwd)
    offers = offered_shas(hook.events, closing)
    if offers:
        dirs = home + [d for d in session_repo_dirs(hook.turns, closing, cwd) if d not in home]
        commits += resolve_offered(offers, dirs, git)
    if not commits:
        return
    where: dict[str, str] = {}
    missing = judge(closing, pending_tips(commits, home, git, where))
    if missing:
        print(facts_line(missing, stacked_notes(closing, missing, where, git)))


# --- selftest -----------------------------------------------------------------------------------


def selftest() -> int:
    import shutil
    import tempfile
    from pathlib import Path

    import starved_or_hung

    failures: list[str] = []

    def case(label: str, got: object, want: object) -> None:
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    a, b, c = "a" * 40, "b" * 40, "c" * 40

    def bash(tid: str, command: str) -> dict:
        return {"type": "assistant", "message": {"content": [
            {"type": "tool_use", "name": "Bash", "id": tid, "input": {"command": command}}]}}

    def result(tid: str, text: str, error: bool = False) -> dict:
        block = {"type": "tool_result", "tool_use_id": tid, "content": text}
        if error:
            block["is_error"] = True
        return {"type": "user", "message": {"content": [block]}}

    # Which commits a transcript reports.
    events = [
        bash("t1", "git commit -F /tmp/m"), result("t1", "[feat/a 1234567] feat: a\n 1 file changed"),
        bash("t2", "git -C /r/wt commit -m 'x'"),
        result("t2", "hook output\n[fix/b (root-commit) abcdef0] fix: b"),
        bash("t3", "git commit -m y"), result("t3", "[feat/c 7654321] y", error=True),
        bash("t4", "git log --oneline"), result("t4", "[feat/d 1111111] not a commit"),
        bash("t5", "git commit --amend --no-edit"), result("t5", "[detached HEAD 2222222] z"),
        bash("t6", "git commit -m again"), result("t6", "[feat/a 3333333] again"),
        bash("t7", "cd /r/x && git add . && git commit -F m"), result("t7", "[feat/e 4444444] e"),
        bash("t8", "echo hi"), result("t8", "[feat/f 5555555] echo"),
    ]
    case("commits: newest first, one per branch and directory set, errors and non-commits skipped",
         committed(events, "/cwd"),
         [("feat/e", "4444444", ["/r/x"]), ("feat/a", "3333333", []),
          ("fix/b", "abcdef0", ["/r/wt"])])
    case("commit content as a list of text blocks",
         committed([bash("t1", "git commit -m x"),
                    {"type": "user", "message": {"content": [{"type": "tool_result",
                     "tool_use_id": "t1", "content": [{"type": "text", "text": "[m/x 89abcde] s"}]}]}}]),
         [("m/x", "89abcde", [])])
    case("`git commit-tree` is not a commit command",
         committed([bash("t1", "git commit-tree HEAD^{tree}"), result("t1", "[q 1234567] s")]), [])

    # The judgement.
    pending = [("feat/new", a), ("feat/old", b), ("fix/cfg (in /home/u/.config/cupcake)", c)]
    case("the incident: one authorize for the newest of three pending branches",
         judge(f"Reply:\n\nauthorize {a}", pending),
         [("feat/old", b), ("fix/cfg (in /home/u/.config/cupcake)", c)])
    case("every pending branch covered by a prefix", judge(
        f"authorize {a[:12]}\nauthorize {b}\nauthorize `{c[:7]}`", pending), [])
    case("an uncovered branch named in the closer passes",
         judge(f"authorize {a}\n\nfeat/old waits on a run stamp; fix/cfg waits on review.",
               pending), [])
    case("a name inside a longer branch name does not count",
         judge(f"authorize {a}\nfeat/older and fix/cfg-two", pending),
         [("feat/old", b), ("fix/cfg (in /home/u/.config/cupcake)", c)])
    case("a name ending a sentence counts", judge(f"authorize {a}\nSee feat/old. And fix/cfg.",
                                                 pending), [])
    case("no authorize line: nothing judged", judge("feat/new is pushed.", pending), [])
    case("`authorize commit` is not a push phrase", judge("authorize commit", pending), [])
    case("nothing pending", judge(f"authorize {a}", []), [])
    case("the facts line", facts_line([("feat/old", b), ("fix/cfg (in /x)", c)]),
         f"{TAG}feat/old: authorize {b}\tfix/cfg (in /x): authorize {c}")

    # A branch named only because it sits on other unpushed work is not excused.
    tail = ("fix/tail-helper-through-variable (in /home/u/.config/cupcake)", c)
    stack = [("feat/new", a), tail]
    incident = (f"authorize {a}\n\nfix/tail-helper-through-variable is held back: it sits on nine "
                "unpushed `feat/live-state-fresh-check` commits.")
    case("the stacking incident: named, but only for sitting on unpushed commits, halts",
         judge(incident, stack), [tail])
    case("... and its base is read from the reason",
         stacked_only(incident, "fix/tail-helper-through-variable"),
         ["feat/live-state-fresh-check"])
    case("the reason in the next sentence, opened by a pronoun, counts as the branch's",
         judge(f"authorize {a}\nfix/tail-helper-through-variable is held back. It is stacked on "
               "feat/live-state-fresh-check, which is not pushed yet.", stack), [tail])
    for wording in ("depends on feat/base, which is unpushed",
                    "is built on top of the unpushed feat/base",
                    "waits for its base branch to go out first",
                    "is stacked on top of 9 unpushed commits"):
        case(f"stacking wording halts: {wording!r}",
             judge(f"authorize {a}\nfix/tail-helper-through-variable {wording}.", stack), [tail])
    case("stacked and missing its run stamp passes (the stamp is a real reason)",
         judge(f"authorize {a}\nfix/tail-helper-through-variable sits on unpushed feat/base "
               "commits and has no run stamp yet.", stack), [])
    case("stacked, with a real reason in another sentence naming it, passes",
         judge(f"authorize {a}\nfix/tail-helper-through-variable sits on unpushed commits.\n"
               "fix/tail-helper-through-variable also fails its selftest.", stack), [])
    for wording in ("is not finished", "is untested", "waits on review",
                    "has a merge conflict with main"):
        case(f"a real reason alone still passes: {wording!r}",
             judge(f"authorize {a}\nfix/tail-helper-through-variable {wording}.", stack), [])
    case("'not ready' on top of stacking is no real reason",
         judge(f"authorize {a}\nfix/tail-helper-through-variable is not ready: it sits on "
               "unpushed work.", stack), [tail])
    case("a pronoun sentence about another branch does not taint a plain naming",
         judge(f"authorize {a}\nfix/tail-helper-through-variable waits on its run stamp.\n"
               "feat/new is stacked on unpushed commits. It goes too.", stack), [])
    case("a stacking sentence that does not name the branch is not its reason",
         judge(f"authorize {a}\nfeat/x sits on unpushed work.\n"
               "fix/tail-helper-through-variable is not tested.", stack), [])
    case("the stacked facts line carries the note and the base's phrase",
         facts_line([tail], {tail[0]: [("feat/live-state-fresh-check", b), ("scripts/x", None)]}),
         f"{TAG}{tail[0]}: authorize {c} ({STACKED_NOTE}; base feat/live-state-fresh-check: "
         f"authorize {b})")
    case("... and with no base resolved, the note alone",
         facts_line([tail], {tail[0]: [("scripts/x", None)]}),
         f"{TAG}{tail[0]}: authorize {c} ({STACKED_NOTE})")

    # A background commit: the tool_result names only the output file, which holds the line.
    with tempfile.TemporaryDirectory(prefix="authorize-all-pending-bg-") as bgdir:
        out_file = Path(bgdir, "b2jmbdhiq.output")
        out_file.write_text("[conventional-commit-subject] OK: 'fix: r3'\n"
                            "[cleanup/r3-boards-shared-meminfo 72f6ca47] fix: r3\n"
                            "[exited with code 0]\n", encoding="utf-8")
        bg = (f"Command running in background with ID: b2jmbdhiq. Output is being written to: "
              f"{out_file}. You will be notified when it completes")
        case("the incident's 72f6ca47: a backgrounded commit is read from its output file",
             committed([bash("t1", "git commit -F msg"), result("t1", bg)]),
             [("cleanup/r3-boards-shared-meminfo", "72f6ca47", [])])
        case("... and a backgrounded command that is no commit is not",
             committed([bash("t1", "cargo build"), result("t1", bg)]), [])
        out_file.unlink()
        case("... and an output file since removed names nothing",
             committed([bash("t1", "git commit -F msg"), result("t1", bg)]), [])

    # Shas offered by earlier closers.
    def say(text: str) -> dict:
        return {"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}}

    offers = [say(f"reply:\n\nauthorize {b}\nauthorize {c[:10]}"), say("no phrase"),
              say(f"again `authorize {b}`, and authorize commit"), say(f"authorize {a}")]
    case("offered shas: newest first, once each, the closer's own left out",
         offered_shas(offers, f"authorize {a}"), [b, c[:10]])

    # The override seam.
    saved = os.environ.pop(OVERRIDE_ENV, None)
    try:
        os.environ[OVERRIDE_ENV] = json.dumps({"fix/disowning-third-party-code": c, "feat/a": a})
        case("the override resolves an offered sha to the branch whose tip it prefixes",
             resolve_offered([c[:10], "d" * 12], []),
             [("fix/disowning-third-party-code", c[:10], [])])
        commits = [("feat/a", "1234567", []), ("fix/b", "abcdef0", ["/r/wt"]),
                   ("feat/c", "7654321", [])]
        os.environ[OVERRIDE_ENV] = json.dumps({"feat/a": a, "fix/b": b.upper()})
        case("the override names the pending tips and labels a `-C` commit with its dir",
             pending_tips(commits, ["/nonexistent"]), [("feat/a", a), ("fix/b (in /r/wt)", b)])
        os.environ[OVERRIDE_ENV] = "not json"
        case("an unreadable override: nothing pending", pending_tips(commits, []), [])
        os.environ.pop(OVERRIDE_ENV, None)

        # Against throwaway repositories: a remote, a clone with merged, pushed, pending and
        # deleted branches, a linked worktree, and a second repository.
        if shutil.which("git") is None:
            failures.append("git is not installed, so the reader cases cannot run")
        else:
            with tempfile.TemporaryDirectory(prefix="authorize-all-pending-") as tmp:
                env = {k: v for k, v in os.environ.items() if k not in GIT_PINS}

                def g(cwd: Path, *args: str) -> str:
                    return starved_or_hung.run(
                        ["git", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false",
                         "-c", "user.email=selftest@example.invalid", "-c", "user.name=selftest",
                         *args], cwd=cwd, text=True, check=True, window=10, env=env).stdout.strip()

                remote, repo, wt, other = (Path(tmp, n) for n in ("remote.git", "repo", "wt", "other"))
                remote.mkdir()
                g(remote, "init", "-q", "--bare", "-b", "main", ".")
                repo.mkdir()
                g(repo, "init", "-q", "-b", "main", ".")
                g(repo, "remote", "add", "origin", str(remote))
                g(repo, "commit", "-q", "--allow-empty", "-m", "base")
                for name in ("merged", "pushed", "pending", "gone"):
                    g(repo, "switch", "-q", "-c", f"feat/{name}", "main")
                    g(repo, "commit", "-q", "--allow-empty", "-m", name)
                g(repo, "switch", "-q", "main")
                g(repo, "merge", "-q", "--ff-only", "feat/merged")
                g(repo, "push", "-q", "origin", "main", "feat/pushed")
                g(repo, "fetch", "-q", "origin")
                g(repo, "worktree", "add", "-q", "-b", "feat/linked", str(wt), "main")
                g(wt, "commit", "-q", "--allow-empty", "-m", "linked")
                gone_sha = g(repo, "rev-parse", "--short", "feat/gone")
                g(repo, "branch", "-q", "-D", "feat/gone")
                other.mkdir()
                g(other, "init", "-q", "-b", "main", ".")
                g(other, "commit", "-q", "--allow-empty", "-m", "base")
                g(other, "switch", "-q", "-c", "fix/cfg")
                g(other, "commit", "-q", "--allow-empty", "-m", "cfg")

                def tip(cwd: Path, ref: str) -> str:
                    return g(cwd, "rev-parse", ref)

                def short(cwd: Path, ref: str) -> str:
                    return g(cwd, "rev-parse", "--short", ref)

                commits = [
                    ("feat/pending", short(repo, "feat/pending"), []),
                    ("feat/merged", short(repo, "feat/merged"), []),
                    ("feat/pushed", short(repo, "feat/pushed"), []),
                    ("feat/gone", gone_sha, []),
                    ("feat/linked", short(wt, "feat/linked"), [str(wt)]),
                    ("fix/cfg", short(other, "fix/cfg"), [str(other)]),
                    ("feat/pending", short(repo, "feat/pending"), [str(wt)]),
                ]
                got = pending_tips(commits, [str(repo)])
                case("the reader: merged, pushed and deleted branches are not pending; the linked "
                     "worktree's branch is unlabelled, another repository's is labelled, and a "
                     "branch reached twice is counted once", got,
                     [("feat/pending", tip(repo, "feat/pending")),
                      ("feat/linked", tip(repo, "feat/linked")),
                      (f"fix/cfg (in {other})", tip(other, "fix/cfg"))])
                g(repo, "push", "-q", "origin", "feat/pending")
                case("... and once pushed, a branch is not pending",
                     [x[0] for x in pending_tips(commits, [str(repo)])],
                     ["feat/linked", f"fix/cfg (in {other})"])
                g(repo, "switch", "-q", "feat/pending")
                g(repo, "commit", "-q", "--allow-empty", "-m", "after push")
                g(repo, "switch", "-q", "main")
                case("... until a later commit moves it past its remote",
                     [x[0] for x in pending_tips(commits[:1], [str(repo)])], ["feat/pending"])
                case("a directory outside any repository: nothing", pending_tips(
                    [("feat/pending", short(repo, "feat/pending"), [])], [tmp]), [])
                case("a spent budget reads nothing", pending_tips(commits, [str(repo)], Git(0)), [])
                cfg_tip = tip(other, "fix/cfg")
                # A prefix of main's tip with its 8th digit changed: appending a fixed digit
                # matched the tip whenever that digit happened to be it, one run in 16.
                main_tip = tip(other, "main")
                not_tip = main_tip[:7] + ("1" if main_tip[7] == "0" else "0")
                case("an offered sha resolves to its branch in the repository that has it, and a "
                     "sha that is no tip resolves to nothing",
                     resolve_offered([cfg_tip[:12], not_tip],
                                     [str(repo), str(other), str(wt)]),
                     [("fix/cfg", cfg_tip[:12], [str(other)])])
                case("the incident's d03232d6: a branch committed before the transcript, known "
                     "only from an earlier offer, is pending",
                     pending_tips(resolve_offered([cfg_tip], [str(other)]), [str(repo)]),
                     [(f"fix/cfg (in {other})", cfg_tip)])
                many = [("feat/linked", short(wt, "feat/linked"), [])] * (MAX_BRANCHES + 5)
                case("the cap counts branch names, so repeats of one do not crowd out the rest",
                     [x[0] for x in pending_tips(many + [("fix/cfg", cfg_tip, [str(other)])],
                                                 [str(repo)])],
                     ["feat/linked", f"fix/cfg (in {other})"])

                # The signal through its wrapper, on a transcript of commits and a closer.
                root = Path(__file__).resolve().parents[1]
                signal = root / ".cupcake" / "signals" / "last_assistant_authorize_all_pending.sh"
                if not signal.is_file():
                    failures.append(f"missing signal script {signal}")
                else:
                    def run(closing: str, cwd: Path, earlier: str = "") -> str:
                        lines = [{"type": "user", "message": {"content": "push them"}}]
                        if earlier:
                            lines.append(bash("e0", f"cd {other} && git status"))
                            lines.append(result("e0", "On branch fix/cfg"))
                            lines.append(say(earlier))
                            lines.append({"type": "user", "message": {"content": "and now?"}})
                        for i, (branch, sha, dirs) in enumerate(commits[:3]):
                            lines.append(bash(f"c{i}", f"git -C {cwd} commit -m s"))
                            lines.append(result(f"c{i}", f"[{branch} {sha}] s"))
                        lines.append({"type": "assistant",
                                      "message": {"content": [{"type": "text", "text": closing}]}})
                        transcript = Path(tmp, "t.jsonl")
                        transcript.write_text("".join(json.dumps(x) + "\n" for x in lines),
                                              encoding="utf-8")
                        event = {"hook_event_name": "Stop", "transcript_path": str(transcript),
                                 "cwd": str(cwd)}
                        proc = starved_or_hung.run(["bash", str(signal)], input=json.dumps(event),
                                                   text=True, window=20, env=env)
                        return proc.stdout.strip()

                    pend = tip(repo, "feat/pending")
                    g(repo, "switch", "-q", "-c", "feat/second", "main")
                    g(repo, "commit", "-q", "--allow-empty", "-m", "second")
                    g(repo, "switch", "-q", "main")
                    commits[1] = ("feat/second", short(repo, "feat/second"), [])
                    second = tip(repo, "feat/second")
                    case("signal: one authorize of two pending branches halts, naming the other",
                         run(f"authorize {pend}", repo), f"{TAG}feat/second: authorize {second}")
                    case("signal: both handed over passes",
                         run(f"authorize {pend}\nauthorize {second}", repo), "")
                    case("signal: the other named passes",
                         run(f"authorize {pend}\n\nfeat/second waits on its run stamp.", repo), "")
                    case("signal: the other named only as stacked on unpushed work halts, with "
                         "its base's tip read from git",
                         run(f"authorize {pend}\n\nfeat/second is held back: it sits on unpushed "
                             "feat/pending commits.", repo),
                         f"{TAG}feat/second: authorize {second} ({STACKED_NOTE}; base "
                         f"feat/pending: authorize {pend})")
                    case("signal: no authorize line says nothing", run("Both are unpushed.", repo), "")
                    case("signal: a branch of another repository offered by an earlier closer, "
                         "with no commit in the transcript, halts too",
                         run(f"authorize {pend}\nauthorize {second}", repo,
                             f"authorize {cfg_tip}"),
                         f"{TAG}fix/cfg (in {other}): authorize {cfg_tip}")
    finally:
        os.environ.pop(OVERRIDE_ENV, None)
        if saved is not None:
            os.environ[OVERRIDE_ENV] = saved

    for failure in failures:
        print(f"FAIL {failure}")
    print("cupcake_authorize_all_pending selftest: "
          + ("ok" if not failures else f"{len(failures)} failure(s)"))
    return 1 if failures else 0


def replay(path: str, at: str = "", cwd: str = "") -> int:
    """Judge a past closer of the transcript at `path`: the first assistant message holding `at`,
    or the last one with text. Branch state is today's, so a branch pushed since reads as pushed.
    Read-only: it reads the transcript and asks git, as the Stop signal does."""
    import cupcake_turn_scan as scan

    started = time.monotonic()
    events = scan.load_events(path)
    cut = None
    for i, ev in enumerate(events):
        text = scan.assistant_text(ev) if ev.get("type") == "assistant" else ""
        if text and (not at or at in text):
            cut = i
            if at:
                break
    if cut is None:
        print("no such closer")
        return 1
    events = events[:cut + 1]
    closing = scan.assistant_text(events[cut])
    cwd = cwd or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    home = [cwd]
    reader = Git(budget=60)
    commits = committed(events, cwd)
    offers = offered_shas(events, closing)
    dirs = home + [d for d in session_repo_dirs(scan.split_turns(events), closing, cwd)
                   if d not in home]
    resolved = resolve_offered(offers, dirs, reader)
    where: dict[str, str] = {}
    pending = pending_tips(commits + resolved, home, reader, where)
    missing = judge(closing, pending)
    print(f"{len(commits)} committed in the transcript, {len(offers)} offered shas resolved to "
          f"{len(resolved)} branches, {len(pending)} pending now, {len(missing)} not covered "
          f"({time.monotonic() - started:.2f}s)")
    for branch, sha, where in resolved:
        print(f"  offered {sha[:12]} is the tip of {branch} in {where[0] if where else '-'}")
    for label, tip in pending:
        print(f"  pending {label} {tip}")
    print(facts_line(missing, stacked_notes(closing, missing, where, reader))
          if missing else "no halt")
    return 0


if __name__ == "__main__":
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    if len(sys.argv) >= 3 and sys.argv[1] == "--replay":
        at = sys.argv[sys.argv.index("--at") + 1] if "--at" in sys.argv[3:-1] else ""
        sys.exit(replay(sys.argv[2], at))
    sys.exit(0)
