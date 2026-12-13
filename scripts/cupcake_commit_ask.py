#!/usr/bin/env python3
"""Classifier for the uncommitted_needs_commit_ask Stop guard: a closing message that reports
finished work as uncommitted hands the user `authorize commit` on a line of its own.

User correction, 2026-12-02, verbatim: "NOW I know why work is getting lost: \"the fix is
uncommitted\" and you don't ask me to authorize commits on ANYTHING pending".

What happened, read from session 9853a628's transcript: for hours the closing messages reported
finished agent work as "uncommitted in `/home/banon/projects/er-mods-rs/.worktrees/hit-skill-buff`",
"The fix is uncommitted in `.../split-watch`, and its tests pass", "Frida evidence now counts only
for the crates it names, uncommitted in `.../frida-proof-scope`", with no `authorize commit` line.
Only a commit the user pays for with that exact reply can land
(`git_commit_authorization.rego`), so every such closer left its work where nothing would ever
pick it up. About ten worktrees of tested work piled up that way.

The rule. A closing message halts when all of these hold:

1. It reports work as uncommitted (TRIGGER_RE): "uncommitted", "not (yet) committed", "isn't
   committed", "haven't committed", "nothing is committed", "none committed". Fenced code, inline
   code, double-quoted spans and blockquote lines are blanked first, so quoting the user's words
   or a command trips nothing. "no uncommitted files", "without uncommitted changes" and "Nothing
   removed had uncommitted files" deny there is any, and are skipped (NEGATED_BEFORE_RE). So is a
   description of what a running job or a later step will leave (`prospective`): "Wave 1 is
   running as workflow task `wy8txi48y`: 15 batches, each implemented in its own worktree and left
   uncommitted, ..." was halted as finished work, though nothing had finished. A job in progress
   ("is running", "running as workflow task"), a future ("will", "'ll", but not the agent's own
   "I'll") or "go into <path> and stay" earlier in the report's sentence makes it prospective,
   unless a clause of its own sits between ("; the fix is uncommitted", ", and the fix is done and
   left uncommitted").
2. What it names is measured, not taken on its word. For each report, the paths, branches and
   worktree names in the same sentence or table row are its targets; else those of the sentence
   before it in the same paragraph, the table right after it, or the sentence after it
   (`neighbour_text`), never the whole message. Each target is resolved on disk and its tree asked
   (`git status --porcelain`):
   - dirty: work is pending, and the target is listed in the halt;
   - clean, absent, or outside any repository: nothing a commit could take, so that report is not
     pending (a scratchpad list of worktrees to delete, a removed worktree, an already-committed
     one);
   - a git call that ran out of time: unmeasured, and trusted as pending, since the message itself
     said so;
   - a branch with no worktree in this repository or in one a named path lives in: unresolved. It
     neither confirms nor refutes, so it counts only when nothing else was measured.
   A report naming nothing measurable is pending as written: "It's uncommitted in the main tree"
   ("main tree"/"main checkout" resolve to the session's repository) or "Nothing is committed yet".
3. It carries no line holding only `authorize commit` (backticks optional). The phrase inside a
   sentence ("it needs your `authorize commit` before it can be pushed", 2026-12-02) hands the
   user nothing to send, and `authorize <sha>` is a push, which commits nothing.

It allows:

- a closer that is one question and nothing else (`cupcake_one_question.question_only`):
  `ER-EFFECTS-ONE-QUESTION` forbids the phrase line beside it, and the ask waits for the next turn;
- a closer while the user's latest typed prompt is exactly `authorize commit` and the turn has run
  a `git commit` (it is spending that reply). Targets in the directory that commit ran in are not
  pending; any other dirty target still needs the next ask, and a report with no target is allowed.
- a blank reply to a Stop hook's halt is judged by the loop's latest closer that said something
  (`cupcake_turn_scan.stop_loop_blank_reply`), so it cannot slip past: the phrase can always be
  added.

Why the measurement and not only the words. Phrase matching alone halted the closers that talk
about other people's uncommitted files: "The 110 still hold uncommitted files, so deleting them
can't be undone" names a scratchpad list, not work to keep. A dirty-tree scan of every worktree
alone would halt every closer of every session: 170 worktrees were registered in this checkout on
2026-12-02 (`git worktree list --porcelain`), and that day's worktree ledger counted 132 holding
uncommitted files or unmerged commits. The words choose what the message claims; the tree decides
whether the claim is work a commit could take.

`CUPCAKE_COMMIT_ASK_TREE_STATE` = dirty | clean | absent pins every measurement, for the
regression fixtures, whose paths exist on no other machine.
"""
from __future__ import annotations

import os
import re
import subprocess
import sys
import time
from dataclasses import dataclass, field

USER_WORDS = (
    'NOW I know why work is getting lost: "the fix is uncommitted" and you don\'t ask me to '
    "authorize commits on ANYTHING pending"
)

# --- the report ----------------------------------------------------------------------------------

TRIGGER_RE = re.compile(
    r"\buncommitted\b"
    r"|\bnot\s+(?:yet\s+|been\s+|yet\s+been\s+)?committed\b"
    r"|n['’]t\s+(?:yet\s+|been\s+|yet\s+been\s+)?committed\b"
    r"|\b(?:nothing|none)\s+(?:of\s+(?:it|them|this|these)\s+)?(?:is\s+|are\s+|was\s+|has\s+been\s+)?"
    r"committed\b",
    re.IGNORECASE,
)
# "no uncommitted files", "without uncommitted changes", "Nothing removed had uncommitted files",
# "nothing uncommitted": the sentence says there is none.
NEGATED_BEFORE_RE = re.compile(
    r"(?:\b(?:no|without|zero|never|nothing)|\bnothing\b[^.;|\n]{0,40}?\b(?:had|has|have|holds?|with))"
    r"\s+(?:[\w-]+\s+){0,2}$",
    re.IGNORECASE,
)
ASK_LINE_RE = re.compile(r"^[ \t]*`?authorize\s+commit`?[ \t]*$", re.MULTILINE | re.IGNORECASE)

# What a running job, or a future step, will produce is not finished work. The halt this narrows
# fired on "Wave 1 is running as workflow task `wy8txi48y`: 15 batches, each implemented in its own
# worktree and left uncommitted, then adversarially reviewed and fixed up, ...", a description of
# what a background job would hand back. A report is prospective when, earlier in its own
# sentence, one of these governs it:
# - a job in progress: "is running", "are still working", "running as workflow task", "in progress";
# - a future: "will", "'ll", "going to", "is to", except the agent's own ("I'll", "we will");
# - where a job's output lands: "go into <path> and stay uncommitted".
PROSPECTIVE_LEAD_RE = re.compile(
    r"\b(?:is|are|['’](?:s|re))\s+(?:still\s+|now\s+|currently\s+)?"
    r"(?:running|working|in\s+progress|under\s*way|implementing|building|writing|reviewing|porting)\b"
    r"|\bstill\s+running\b"
    r"|\b(?:running|runs|run)\s+(?:as|in)\s+(?:the\s+|a\s+|its\s+)?(?:own\s+)?"
    r"(?:background|workflow|task|agent|subagent|job|batch)"
    # "I'll leave the fix uncommitted" is the agent holding back finished work: not a lead.
    r"|(?<!\bI\s)(?<!\bwe\s)\b(?:will|shall|gonna)\b|(?<!\bI['’]m\s)\bgoing\s+to\b"
    r"|(?<!\bI)(?<!\bwe)['’]ll\b|\b(?:is|are)\s+to\s+(?:be|stay|remain|leave)\b"
    r"|\b(?:go|goes|land|lands)\s+(?:in|into|to)\b",
    re.IGNORECASE,
)
# Between that lead and the report, a clause of its own ("; the fix is uncommitted", ", and the fix
# is uncommitted", "it's done and uncommitted") breaks the link: that report is about something
# already finished, and stays one.
FINITE_BREAK_RE = re.compile(
    r";|\b(?:is|are|was|were|has|have|had|isn['’]t|aren['’]t|wasn['’]t|weren['’]t|hasn['’]t"
    r"|haven['’]t)\b|\b(?:it|that|this|there|what|he|she|which)['’]s\b|\b(?:they|we|you)['’]re\b"
    r"|\b(?:done|finished|ready|complete|tested|passing|pass|passes)\b",
    re.IGNORECASE,
)


def prospective(seg: str, at: int) -> bool:
    """Whether the report at `seg[at:]` describes what a running job or a future step will leave,
    not work already finished: a lead from PROSPECTIVE_LEAD_RE earlier in the sentence, with no
    clause of its own between that lead and the report."""
    head = seg[:at]
    for lead in PROSPECTIVE_LEAD_RE.finditer(head):
        if not FINITE_BREAK_RE.search(head[lead.end():]):
            return True
    return False

FENCE_RE = re.compile(r"```.*?(?:```|\Z)", re.DOTALL)
INLINE_CODE_RE = re.compile(r"`[^`\n]*`")
QUOTED_RE = re.compile(r'"[^"\n]*"|“[^”\n]*”')
BLOCKQUOTE_RE = re.compile(r"(?m)^[ \t]*>.*$")


def _blank(text: str, pattern: re.Pattern) -> str:
    """Replace each match with spaces of the same length, so offsets keep pointing at the raw text."""
    return pattern.sub(lambda m: re.sub(r"[^\n]", " ", m.group(0)), text)


def target_text(closing: str) -> str:
    """The message with what it quotes blanked: fences, double quotes and blockquotes."""
    text = _blank(closing or "", FENCE_RE)
    text = _blank(text, BLOCKQUOTE_RE)
    return _blank(text, QUOTED_RE)


def trigger_text(closing: str) -> str:
    return _blank(target_text(closing), INLINE_CODE_RE)


@dataclass(frozen=True)
class Unit:
    start: int
    end: int
    para: int       # blank-line separated paragraph
    table: bool     # a table row


def units(text: str) -> list[Unit]:
    """Each sentence, or each table row, of `text`, with its paragraph."""
    out: list[Unit] = []
    pos, para = 0, 0
    for line in text.split("\n"):
        start, end = pos, pos + len(line)
        pos = end + 1
        if not line.strip():
            para += 1
            continue
        if line.lstrip().startswith("|"):
            out.append(Unit(start, end, para, True))
            continue
        cut = start
        for m in re.finditer(r"(?<=[.!?])\s+", line):
            out.append(Unit(cut, start + m.start(), para, False))
            cut = start + m.end()
        out.append(Unit(cut, end, para, False))
    return out


def reports(closing: str) -> list[int]:
    """Indexes into `units(closing)` of the units that report work as uncommitted, in order."""
    trig = trigger_text(closing)
    found = []
    for i, u in enumerate(units(trig)):
        seg = trig[u.start:u.end]
        for m in TRIGGER_RE.finditer(seg):
            if m.group(0).lower() == "uncommitted" and NEGATED_BEFORE_RE.search(seg[: m.start()]):
                continue
            if prospective(seg, m.start()):
                continue
            found.append(i)
            break
    return found


def neighbour_text(text: str, us: list[Unit], i: int) -> str:
    """Where a report that names nothing itself finds what it means: the sentence before it in the
    same paragraph ("The fix is in `<path>`. It's uncommitted."), else the table right after it
    ("Nothing is committed yet:" over a table of worktrees), else the sentence after it in the same
    paragraph. Never the whole message: an unrelated path three paragraphs away (a scratchpad
    report) would otherwise answer for it."""
    u = us[i]
    if i > 0 and us[i - 1].para == u.para and not us[i - 1].table and not u.table:
        prev = text[us[i - 1].start:us[i - 1].end]
        if targets_in(prev):
            return prev
    j = i + 1
    # A header row ("| Uncommitted work | Location |") is answered by the rows under it.
    header = u.table and (i == 0 or not us[i - 1].table or us[i - 1].para != u.para)
    if j < len(us) and us[j].table and (header or not u.table):
        rows = []
        while j < len(us) and us[j].table:
            rows.append(text[us[j].start:us[j].end])
            j += 1
        return "\n".join(rows)
    if j < len(us) and us[j].para == u.para and not us[j].table:
        return text[us[j].start:us[j].end]
    return ""


# --- what a report names -------------------------------------------------------------------------

ABS_PATH_RE = re.compile(r"(?<![\w./~-])(~?/[\w.@+-]+(?:/[\w.@+-]*)*(?:…|\.\.\.)?)")
# Branch prefixes this repository's branches use. Directory names (`docs/`, `data/`, `test/`) are
# left out: "docs/planner-issue" in a closer is a path, not a branch.
BRANCH_RE = re.compile(
    r"(?<![\w./-])((?:fix|feat|chore|pr|refactor|perf|wip|exp)/[\w-][\w.-]*(?:/[\w.-]+)*)"
)
FILE_EXT_RE = re.compile(r"\.(?:md|py|rs|sh|rego|toml|json|jsonl|txt|tsv|yml|yaml|js|html)$")
MAIN_TREE_RE = re.compile(r"\bmain\s+(?:tree|checkout|working\s+tree)\b", re.IGNORECASE)
SHORT_NAME_RE = re.compile(r"`([A-Za-z0-9][\w.]*(?:-[\w.]+)+)`")


@dataclass(frozen=True)
class Target:
    label: str          # as the message wrote it
    kind: str           # path, branch, main, short
    value: str          # the path, the branch, or the short name


def _clean_path(p: str) -> str:
    return p.rstrip(".,:;)")


def targets_in(text: str) -> list[Target]:
    out: list[Target] = []

    def add(t: Target) -> None:
        if t not in out:
            out.append(t)

    for m in ABS_PATH_RE.finditer(text):
        raw = m.group(1)
        if raw.endswith("…") or raw.endswith("..."):
            continue  # a base the message completes with short names; see ellipsis_bases
        path = _clean_path(raw)
        if len(path) > 1:
            add(Target(path, "path", path))
    for m in BRANCH_RE.finditer(text):
        branch = m.group(1).rstrip(".,:;")
        if not FILE_EXT_RE.search(branch):
            add(Target(branch, "branch", branch))
    if MAIN_TREE_RE.search(text):
        add(Target("the main tree", "main", ""))
    for m in SHORT_NAME_RE.finditer(text):
        add(Target(m.group(1), "short", m.group(1)))
    return out


def ellipsis_bases(text: str) -> list[str]:
    """Directory prefixes the message completes with short names: `/.../.worktrees/…` heading a
    column of worktree names (2026-12-01: "| PR | Worktree (`/home/banon/projects/er-mods-rs/
    .worktrees/…`) |")."""
    out = []
    for m in ABS_PATH_RE.finditer(text):
        raw = m.group(1)
        for tail in ("…", "..."):
            if raw.endswith(tail):
                base = raw[: -len(tail)].rstrip("/")
                if base and base not in out:
                    out.append(base)
    return out


# --- the measurement -----------------------------------------------------------------------------

DIRTY, CLEAN, ABSENT, UNKNOWN = "dirty", "clean", "absent", "unmeasured"
UNRESOLVED = "unresolved"
PINNED_STATES = (DIRTY, CLEAN, ABSENT)
BUDGET_SECONDS = 3.0
#: One `git` call's cap; a call starts only when this much budget is left.
GIT_CALL_S = 1.5
#: The selftest's throwaway-repo `git` calls.
SELFTEST_GIT_S = 10


class Measurer:
    """Resolves targets to trees and asks git whether they hold uncommitted changes, within one
    budget for the whole message."""

    def __init__(self, repo: str, pinned: str | None = None, budget: float = BUDGET_SECONDS):
        self.repo = repo
        self.pinned = pinned if pinned in PINNED_STATES else None
        self.deadline = time.monotonic() + budget
        self._worktrees: dict[str, dict[str, str]] = {}

    def _git(self, args: list[str], cwd: str) -> subprocess.CompletedProcess | None:
        # A call starts only when a whole one fits before the deadline.
        if self.deadline - time.monotonic() < GIT_CALL_S:
            return None
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env["LC_ALL"] = "C"
        try:
            return subprocess.run(["git", "-C", cwd, *args], capture_output=True, text=True,
                                  timeout=GIT_CALL_S, env=env)
        except (OSError, subprocess.TimeoutExpired):
            return None

    def worktrees(self, repo: str) -> dict[str, str]:
        """branch -> worktree path, for `repo`'s registered worktrees."""
        if repo in self._worktrees:
            return self._worktrees[repo]
        found: dict[str, str] = {}
        proc = self._git(["worktree", "list", "--porcelain"], repo) if os.path.isdir(repo) else None
        if proc is not None and proc.returncode == 0:
            from cupcake_worktree_branches import worktree_entries

            for path, ref in worktree_entries(proc.stdout):
                if path and ref and ref.startswith("refs/heads/"):
                    found[ref[len("refs/heads/"):]] = path
        self._worktrees[repo] = found
        return found

    def path_state(self, path: str) -> str:
        path = os.path.expanduser(path)
        if not os.path.exists(path):
            return ABSENT
        directory = path if os.path.isdir(path) else os.path.dirname(path)
        proc = self._git(["status", "--porcelain", "--", path], directory)
        if proc is None:
            return UNKNOWN
        if proc.returncode != 0:
            return ABSENT  # outside any repository: nothing a commit could take
        return DIRTY if proc.stdout.strip() else CLEAN

    def resolve(self, target: Target, bases: list[str], repos: list[str] = ()) -> str | None:
        """The path a target names, or None when it names none this machine has. A branch is
        looked up among the worktrees of the session's repository and of every repository a path
        in the message lives in (a cupcake-config worktree, 2026-12-02)."""
        if target.kind == "path":
            return os.path.expanduser(target.value)
        if target.kind == "main":
            return self.repo
        if target.kind == "branch":
            for repo in [self.repo, *repos]:
                path = self.worktrees(repo).get(target.value)
                if path:
                    return path
            return None
        if target.kind == "short":
            for base in bases + [os.path.join(self.repo, ".worktrees")]:
                cand = os.path.join(os.path.expanduser(base), target.value)
                if os.path.isdir(cand):
                    return cand
            for path in self.worktrees(self.repo).values():
                if os.path.basename(path) == target.value:
                    return path
        return None

    def state(self, target: Target, bases: list[str], repos: list[str] = ()) -> tuple[str, str | None]:
        """(state, the path measured). A short name that resolves nowhere is no target at all
        (most hyphenated code spans are not worktrees): ("", None). A branch with no worktree here
        is UNRESOLVED: it may live in a repository these lookups did not reach, and a branch with
        no working tree holds nothing uncommitted, so it neither confirms nor refutes the report."""
        path = self.resolve(target, bases, repos)
        if path is None:
            if target.kind == "short":
                return "", None
            return (self.pinned or UNRESOLVED), None
        if self.pinned:
            return self.pinned, path
        return self.path_state(path), path


# --- the turn ------------------------------------------------------------------------------------

COMMIT_CMD_RE = re.compile(
    r"(?:^|[\s;&|(`'\"])git((?:\s+(?:-C|-c)(?:=|\s+)\S+)*)\s+commit(?:\s|$|[;&|)`'\"])"
)
DASH_C_RE = re.compile(r"-C(?:=|\s+)(\S+)")


def _push_auth():
    """The push reader, whose `authorization_lines` the commit and push guards both judge by."""
    here = os.path.dirname(os.path.abspath(__file__))
    if here not in sys.path:
        sys.path.insert(0, here)
    import cupcake_push_authorization
    return cupcake_push_authorization


def _prompt_text(ev: dict) -> str:
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(b.get("text", "") for b in content
                         if isinstance(b, dict) and b.get("type") == "text")
    return ""


def _typed_prompt_index(events: list[dict], is_prompt) -> int:
    """Index of the latest prompt the user typed: not the harness's isMeta events (Stop hook
    feedback, a request for visible output), not a task notification or command markup."""
    for i in range(len(events) - 1, -1, -1):
        ev = events[i]
        if not is_prompt(ev) or ev.get("isMeta") or ev.get("isCompactSummary"):
            continue
        text = _prompt_text(ev)
        if ((text.lstrip().startswith("<") and not text.lstrip().startswith("<pasted_content"))
                or "<task-notification>" in text):
            continue
        return i
    return -1


def spending_dirs(events: list[dict], repo: str, is_prompt) -> list[str] | None:
    """The directories this turn ran `git commit` in, when the user's latest typed prompt is exactly
    `authorize commit`, or only authorization lines one of which is `authorize commit`
    (`cupcake_push_authorization.authorization_lines`); None when it is not, or no commit has run
    since it."""
    i = _typed_prompt_index(events, is_prompt)
    if i < 0:
        return None
    text = _prompt_text(events[i])
    if (text.strip().strip("`").strip().lower() != "authorize commit"
            and not _push_auth().authorizes_commit(text)):
        return None
    cwd = events[i].get("cwd") if isinstance(events[i].get("cwd"), str) else repo
    dirs: list[str] = []
    for ev in events[i + 1:]:
        if ev.get("type") != "assistant":
            continue
        for block in ev.get("message", {}).get("content", []) or []:
            if not (isinstance(block, dict) and block.get("type") == "tool_use"
                    and block.get("name") == "Bash"):
                continue
            cmd = str((block.get("input") or {}).get("command") or "")
            m = COMMIT_CMD_RE.search(cmd)
            if not m:
                continue
            directory = cwd
            for d in DASH_C_RE.findall(m.group(1)):
                directory = os.path.join(directory, d.strip("'\""))
            dirs.append(os.path.realpath(os.path.expanduser(directory)))
    return dirs or None


def _within(path: str | None, dirs: list[str]) -> bool:
    if not path:
        return False
    real = os.path.realpath(path)
    return any(real == d or real.startswith(d.rstrip("/") + "/") for d in dirs)


# --- the verdict ---------------------------------------------------------------------------------

@dataclass
class Pending:
    label: str
    state: str


@dataclass
class Verdict:
    sentence: str
    pending: list[Pending] = field(default_factory=list)


def judge(closing: str, measurer: Measurer, spent_in: list[str] | None = None) -> Verdict | None:
    """The verdict for a closing message, or None when it may stand."""
    if not closing or ASK_LINE_RE.search(closing):
        return None
    found = reports(closing)
    if not found:
        return None
    try:
        import cupcake_one_question as oneq
        if oneq.question_only(closing):
            return None
    except Exception:
        pass
    tgt = target_text(closing)
    bases = ellipsis_bases(tgt)
    repos: list[str] = []
    for t in targets_in(tgt):
        if t.kind == "path":
            p = os.path.expanduser(t.value)
            d = p if os.path.isdir(p) else os.path.dirname(p)
            if os.path.isdir(d) and d not in repos:
                repos.append(d)
    us = units(tgt)
    pending: list[Pending] = []
    first_sentence = ""
    seen: set[str] = set()
    for i in found:
        start, end = us[i].start, us[i].end
        named = targets_in(tgt[start:end]) or targets_in(neighbour_text(tgt, us, i))
        hits: list[Pending] = []
        unresolved: list[Pending] = []
        measured_any = False
        for t in named:
            state, path = measurer.state(t, bases, repos)
            if not state:
                continue
            if state == UNRESOLVED:
                unresolved.append(Pending(t.label, "as reported"))
                continue
            measured_any = True
            if spent_in is not None and _within(path, spent_in):
                continue
            if state in (DIRTY, UNKNOWN):
                hits.append(Pending(t.label, state))
        if not measured_any:
            if spent_in is not None:
                continue  # the report is about the commit being made
            hits = unresolved or [Pending("(no worktree or branch named)", "as reported")]
        for p in hits:
            if p.label in seen:
                continue
            seen.add(p.label)
            pending.append(p)
            if not first_sentence:
                first_sentence = " ".join(closing[start:end].split())
    if not pending:
        return None
    return Verdict(first_sentence, pending)


def _field(s: str) -> str:
    return " ".join(s.replace("|", "/").split())[:400]


def facts_line(verdict: Verdict) -> str:
    """COMMITASK|pending=..|sentence=.. for the policy."""
    listed = "; ".join(f"{i}. {p.label} ({p.state})" for i, p in enumerate(verdict.pending, 1))
    return f"COMMITASK|pending={_field(listed)}|sentence={_field(verdict.sentence)}"


def main_repo(start: str | None = None) -> str:
    """The session's repository: CLAUDE_PROJECT_DIR, else this checkout, then the main worktree of
    whichever that is (a `.worktrees/<name>` checkout's main tree)."""
    start = start or os.environ.get("CLAUDE_PROJECT_DIR") or os.path.dirname(
        os.path.dirname(os.path.abspath(__file__)))
    try:
        proc = subprocess.run(
            ["git", "-C", start, "rev-parse", "--path-format=absolute", "--git-common-dir"],
            capture_output=True, text=True, timeout=1.0)
        if proc.returncode == 0 and proc.stdout.strip():
            common = proc.stdout.strip()
            if os.path.basename(common) == ".git":
                return os.path.dirname(common)
    except (OSError, subprocess.TimeoutExpired):
        pass
    return start.split("/.worktrees/")[0]


def judge_events(events: list[dict], repo: str | None = None) -> Verdict | None:
    """The signal's whole decision, from a transcript's events."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import cupcake_turn_scan as scan

    turn = scan.last_text_turn(scan.split_turns(events))
    if turn is None or not turn.text_runs:
        return None
    if turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
        return None
    closing = turn.text_runs[-1]
    blank = scan.stop_loop_blank_reply(events)
    if blank is not None:
        closing = blank.earlier
    repo = repo or main_repo()
    measurer = Measurer(repo, os.environ.get("CUPCAKE_COMMIT_ASK_TREE_STATE"))
    return judge(closing, measurer, spending_dirs(events, repo, scan.is_real_user_prompt))


# --- selftest ------------------------------------------------------------------------------------

def _ev(kind: str, content, **extra) -> dict:
    return {"type": kind, "message": {"role": kind, "content": content}, **extra}


def selftest() -> int:
    import shutil
    import tempfile

    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import cupcake_turn_scan as scan

    hit = "/home/banon/projects/er-mods-rs/.worktrees/hit-skill-buff"
    # (closing, pinned state, want halt, want pending labels)
    cases = [
        # Verbatim closers of 2026-12-02 (session 9853a628) that reported work uncommitted and
        # asked for nothing.
        ("`hit_skill` now counts what a skill's buff adds, using the ash table's own value for that "
         f"buff. This is uncommitted in `{hit}`, and the selftests pass.", DIRTY, True, [hit]),
        ("The #676 monitor stayed silent because `grep` in Claude Code's own shell is a stand-in. "
         "The fix is uncommitted in `/home/banon/projects/er-mods-rs/.worktrees/split-watch`, and "
         "its tests pass:\n\n- A guard now refuses a Monitor that pipes through a bare `grep`.",
         DIRTY, True, ["/home/banon/projects/er-mods-rs/.worktrees/split-watch"]),
        ("Frida evidence now counts only for the crates it names, uncommitted in "
         "`/home/banon/projects/er-mods-rs/.worktrees/frida-proof-scope`; the policy and "
         "Frida-evidence tests pass. I'm blocked on agents aa27639054d6d9bea and a0141e670f0d580d1.",
         DIRTY, True, ["/home/banon/projects/er-mods-rs/.worktrees/frida-proof-scope"]),
        ("The guard fix is done. All the guard tests pass. It's uncommitted in the main tree, next "
         "to the boards-gate fix, and both go into the next commit.", DIRTY, True, ["the main tree"]),
        ("The stuck-subagent guard fix is done but uncommitted, in `/home/banon/.cache/x/stuck` on "
         "branch `fix/stuck-subagent-progress`.", DIRTY, True,
         ["/home/banon/.cache/x/stuck", "fix/stuck-subagent-progress"]),
        ("All five group 3 PRs are ported onto main in their own worktrees, with tests passing. "
         "Nothing is committed yet.", DIRTY, True, ["(no worktree or branch named)"]),
        ("Both orphaned-shell fixes are written and tested, but not committed or live yet.", DIRTY,
         True, ["(no worktree or branch named)"]),
        ("I haven't committed the guard fix yet, though it's linted and staged.", DIRTY, True,
         ["(no worktree or branch named)"]),
        # The phrase inside a sentence hands nothing; `authorize <sha>` commits nothing.
        ("CI on PR #675 is failing. The reworded comment is in place but uncommitted, and it needs "
         "your `authorize commit` before it can be pushed.", DIRTY, True,
         ["(no worktree or branch named)"]),
        ("The ledger row is fixed but not yet committed.\n\n`authorize ebe2bf9694b06`", DIRTY, True,
         ["(no worktree or branch named)"]),
        # Carries the phrase on its own line.
        (f"The fix is uncommitted in `{hit}`, and its tests pass.\n\nauthorize commit", DIRTY, False, []),
        (f"The fix is uncommitted in `{hit}`.\n\n`authorize commit`", DIRTY, False, []),
        # The tree says nothing is pending.
        (f"This is uncommitted in `{hit}`, and the selftests pass.", CLEAN, False, []),
        (f"This is uncommitted in `{hit}`, and the selftests pass.", ABSENT, False, []),
        # Says there is none.
        ("The cleanup is done: 96 worktrees removed. Nothing removed had uncommitted files.", DIRTY,
         False, []),
        ("It removes only worktrees with no uncommitted files and nothing unmerged.", DIRTY, False, []),
        # Quotes, not reports.
        ('You said "the fix is uncommitted" and the guard now covers it.', DIRTY, False, []),
        ("> uncommitted in `<worktree>`\n\nThat is the shape the guard halts.", DIRTY, False, []),
        ("The signal greps for `uncommitted` in the closer.", DIRTY, False, []),
        # One question and nothing else: the one-question guard refuses the phrase line beside it.
        ("Should I delete the 110 worktrees marked DELETE, uncommitted files included?\n\n"
         "- Delete them (recommended): main loses nothing.\n- Keep them: the ledger keeps flagging "
         "them.", DIRTY, False, []),
        ("Nothing to report about commits.", DIRTY, False, []),
        # What a running job or a future step will leave is not finished work. The closer this
        # guard halted, verbatim:
        ("Wave 1 is running as workflow task `wy8txi48y`: 15 batches, each implemented in its own "
         "worktree and left uncommitted, then adversarially reviewed and fixed up, while a parallel "
         "pass verifies the six planner gaps (dead items across all crates, unreferenced "
         "frida/ghidra helpers, tool crates, CI wiring). Blocked on `wy8txi48y` until it hands back "
         "the worktrees.", DIRTY, False, []),
        (f"The port agent is still running and will leave its fix uncommitted in `{hit}`.", DIRTY,
         False, []),
        # The same session's earlier closer, the one change a replay of 2206 closers found:
        ("Its 15 batches go into separate worktrees and stay uncommitted, and each gets an "
         "adversarial review and fix-up pass.", DIRTY, False, []),
        ("Each batch's edits go into `.worktrees/b1` through `.worktrees/b15` and stay uncommitted "
         "until the review pass ends.", DIRTY, False, []),
        ("Workflow `w7o94dimq` will leave each fix uncommitted in its own worktree for review.",
         DIRTY, False, []),
        ("The workflow is running, so nothing is committed yet.", DIRTY, False, []),
        # ... while finished work beside a running job, or held back by the agent, still halts.
        (f"The review agent is running; the fix is uncommitted in `{hit}`.", DIRTY, True, [hit]),
        (f"The review agent is still running, and the guard fix is done and left uncommitted in "
         f"`{hit}`.", DIRTY, True, [hit]),
        (f"The fix is done and left uncommitted in `{hit}`.", DIRTY, True, [hit]),
        (f"Agent a1 finished: its fix is uncommitted in `{hit}`, while agent b2 is still running.",
         DIRTY, True, [hit]),
        (f"Both fixes are written and tested, left uncommitted in `{hit}`; the CI watcher is running.",
         DIRTY, True, [hit]),
        (f"I'll leave the fix uncommitted in `{hit}` until you reply.", DIRTY, True, [hit]),
        (f"We will keep it uncommitted in `{hit}` for now.", DIRTY, True, [hit]),
        (f"The batch agent is running. The fix it already wrote is uncommitted in `{hit}`.", DIRTY,
         True, [hit]),
    ]
    bad = 0
    total = 0
    for closing, pinned, want, labels in cases:
        total += 1
        v = judge(closing, Measurer("/nonexistent-repo", pinned))
        got = v is not None
        got_labels = [p.label for p in v.pending] if v else []
        if got != want or (want and got_labels != labels):
            bad += 1
            print(f"FAIL want={want} {labels} got={got} {got_labels}: {closing[:120]!r}")

    # Real trees: a scratch repository with one dirty worktree and one clean one, measured live.
    tmp = tempfile.mkdtemp(prefix="commit-ask-selftest-")
    try:
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t",
                   GIT_COMMITTER_EMAIL="t@t", GIT_CONFIG_GLOBAL="/dev/null",
                   GIT_CONFIG_NOSYSTEM="1")

        # Windows of scripts/starved_or_hung.py: a fixture git starved under the check suite's
        # SCHED_IDLE gets more; a hung or spinning one raises.
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
        import starved_or_hung

        def git(*args, cwd=tmp):
            starved_or_hung.run(["git", "-C", cwd, *args], check=True, env=env, window=SELFTEST_GIT_S)

        repo = os.path.join(tmp, "repo")
        os.makedirs(repo)
        git("init", "-q", "-b", "main", cwd=repo)
        with open(os.path.join(repo, ".gitignore"), "w") as fh:
            fh.write(".worktrees/\n")
        git("add", ".gitignore", cwd=repo)
        git("commit", "-q", "--no-verify", "-m", "a", cwd=repo)
        dirty = os.path.join(repo, ".worktrees", "dirty-wt")
        clean = os.path.join(repo, ".worktrees", "clean-wt")
        git("worktree", "add", "-q", "-b", "fix/dirty-wt", dirty, cwd=repo)
        git("worktree", "add", "-q", "-b", "fix/clean-wt", clean, cwd=repo)
        with open(os.path.join(dirty, "b.txt"), "w") as fh:
            fh.write("b\n")
        outside = os.path.join(tmp, "notes")
        os.makedirs(outside)
        live = [
            (f"The fix is uncommitted in `{dirty}`.", True, [dirty]),
            (f"The fix is uncommitted in `{clean}`.", False, []),
            ("The fix is uncommitted on branch `fix/dirty-wt`.", True, ["fix/dirty-wt"]),
            ("The fix is uncommitted on branch `fix/clean-wt`.", False, []),
            ("The fix is uncommitted on branch `fix/no-such-branch`.", True, ["fix/no-such-branch"]),
            ("The fix is uncommitted in `dirty-wt`.", True, ["dirty-wt"]),
            ("The fix is uncommitted in the main tree.", False, []),
            (f"The 110 still hold uncommitted files; the list is `{outside}/delete-list.tsv`.",
             False, []),
            (f"The list is in `{outside}`. The 110 still hold uncommitted files.", False, []),
            ("All five are ported, with tests passing. Nothing is committed yet.\n\n"
             f"| Worktree (`{repo}/.worktrees/…`) |\n|---|\n| `dirty-wt` |\n| `clean-wt` |",
             True, ["dirty-wt"]),
            ("All five are ported, with tests passing. Nothing is committed yet.\n\n"
             f"| Worktree (`{repo}/.worktrees/…`) |\n|---|\n| `clean-wt` |", False, []),
            (f"| Uncommitted work | Location |\n|---|---|\n| guard | `{clean}` |\n| ledger | `{dirty}` |",
             True, [dirty]),
            (f"| Uncommitted work | Location |\n|---|---|\n| guard | `{clean}` |", False, []),
            ("CI on the lint stage is failing. The reworded comment is in place but uncommitted.\n\n"
             f"The tables go to `{outside}/wt-eval-1.md`.", True, ["(no worktree or branch named)"]),
            (f"The fix is uncommitted in `{dirty}` on `fix/dirty-wt`, and `fix/gone` is merged.",
             True, [dirty, "fix/dirty-wt"]),
        ]
        for closing, want, labels in live:
            total += 1
            v = judge(closing, Measurer(repo))
            got_labels = [p.label for p in v.pending] if v else []
            if (v is not None) != want or (want and got_labels != labels):
                bad += 1
                print(f"FAIL live want={want} {labels} got={got_labels}: {closing[:120]!r}")

        # Spending `authorize commit`: the committed tree is not pending, another dirty one is.
        other = os.path.join(repo, ".worktrees", "other-wt")
        git("worktree", "add", "-q", "-b", "fix/other-wt", other, cwd=repo)
        with open(os.path.join(other, "c.txt"), "w") as fh:
            fh.write("c\n")

        def turn(prompt: str, command: str | None, closing: str) -> list[dict]:
            evs = [_ev("user", prompt, cwd=repo)]
            if command:
                evs.append(_ev("assistant", [{"type": "tool_use", "name": "Bash", "id": "t1",
                                              "input": {"command": command}}]))
                evs.append(_ev("user", [{"type": "tool_result", "tool_use_id": "t1",
                                         "content": "[fix/dirty-wt 1a2b3c4] x"}]))
            evs.append(_ev("assistant", [{"type": "text", "text": closing}]))
            return evs

        spend_cases = [
            (turn("authorize commit", f"git -C {dirty} commit -F /tmp/msg",
                  f"The commit hook is still running; the change stays uncommitted in `{dirty}` "
                  "until it lands."), False),
            (turn("authorize commit", f"git -C {dirty} commit -F /tmp/msg",
                  "The commit hook is still running, so nothing is committed yet."), False),
            (turn("authorize commit", f"git -C {dirty} commit -F /tmp/msg",
                  f"Committed `{dirty}`. The next fix is uncommitted in `{other}`."), True),
            (turn("authorize commit", None,
                  f"The change is uncommitted in `{dirty}`."), True),
            (turn("commit it", f"git -C {dirty} commit -F /tmp/msg",
                  f"The change is uncommitted in `{dirty}`."), True),
            # A message of only authorization lines spends its `authorize commit` the same way.
            (turn("authorize e5ae004d6b\nauthorize b222f03e50\n\nauthorize commit",
                  f"git -C {dirty} commit -F /tmp/msg",
                  "The commit hook is still running, so nothing is committed yet."), False),
            (turn('<pasted_content id="p">\nauthorize e5ae004d6b\nauthorize commit\n'
                  '</pasted_content id="p">', f"git -C {dirty} commit -F /tmp/msg",
                  "The commit hook is still running, so nothing is committed yet."), False),
            (turn("authorize e5ae004d6b\nauthorize commit\nthanks",
                  f"git -C {dirty} commit -F /tmp/msg",
                  f"The change is uncommitted in `{dirty}`."), True),
        ]
        for evs, want in spend_cases:
            total += 1
            v = judge_events(evs, repo)
            if (v is not None) != want:
                bad += 1
                print(f"FAIL spend want={want} got={v}: {evs[-1]['message']['content'][0]['text']!r}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    # A blank reply to a Stop hook's halt is judged by the closer before it.
    total += 1
    loop = [
        _ev("user", "go"),
        _ev("assistant", [{"type": "text", "text": "The fix is uncommitted; tests pass."}]),
        _ev("user", [{"type": "text", "text": "Stop hook feedback:\nx"}], isMeta=True),
        _ev("assistant", [{"type": "text", "text": " "}]),
    ]
    if judge_events(loop, "/nonexistent-repo") is None:
        bad += 1
        print("FAIL blank reply to a halt slipped past the guard")
    total += 1
    if (not scan.reply_phrase_only("authorize commit")
            or not scan.reply_phrase_only("\n`authorize commit`\n")
            or scan.reply_phrase_only("x\nauthorize commit")
            or scan.reply_phrase_only("")):
        bad += 1
        print("FAIL reply_phrase_only")

    total += 1
    line = facts_line(Verdict("x | y", [Pending("/a/b", DIRTY), Pending("fix/c", UNKNOWN)]))
    want_line = "COMMITASK|pending=1. /a/b (dirty); 2. fix/c (unmeasured)|sentence=x / y"
    if line != want_line:
        bad += 1
        print(f"FAIL facts line {line!r} != {want_line!r}")
    print(f"selftest {'ok' if not bad else 'FAILED'} ({total - bad}/{total})")
    return 1 if bad else 0


def replay(limit: int) -> int:
    """Judge the closing messages of the `limit` newest transcripts against the trees as they are
    now, printing each that would halt. Trees change after the fact, so this measures how often
    the words fire and how the measurement thins them, not what the guard said at the time."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import cupcake_turn_scan as scan

    hits = []
    repo = main_repo()

    def judge_one(sid, i, stamp, closing):
        v = judge(closing, Measurer(repo, os.environ.get("CUPCAKE_COMMIT_ASK_TREE_STATE")))
        if v is not None:
            hits.append((sid, i, stamp, [p.label for p in v.pending], v.sentence))

    files, judged = scan.replay_closings(limit, scan.default_transcript_dir(), judge_one)
    for sid, i, stamp, labels, sentence in hits:
        print(f"{sid} turn {i} {stamp} {labels}: {sentence[:200]}")
    print(f"replay: {len(hits)} of {judged} closing messages in {files} transcripts would halt")
    return 0


def stop_signal(hook) -> None:
    """The `last_assistant_commit_ask` signal, run by scripts/cupcake_stop_signal.py: the facts line
    for this transcript's closing message, or nothing."""
    verdict = judge_events(hook.events)
    if verdict is None:
        return
    print(facts_line(verdict))


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    if "--replay" in sys.argv[1:]:
        n = sys.argv[sys.argv.index("--replay") + 1:]
        sys.exit(replay(int(n[0]) if n and n[0].isdigit() else 30))
    sys.exit(0)
