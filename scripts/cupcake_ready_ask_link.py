#!/usr/bin/env python3
"""Classifier for the ready_ask_needs_link Stop guard: a closing message that asks the user to mark
a pull request ready, or says it is waiting on them to, must hand them a way to do it.

User correction, 2026-12-01, verbatim: "waiting for you to provide me links to PRs you want made
ready or a kitty tab/split that has the command prefilled and for me to not have to remind you of
this ever again".

What happened that day, read from session 9853a628's transcript: one closer named a draft PR with its
link and said "It needs you to mark it ready". Every later closer about the same PR dropped the link
("<task> is waiting for you to mark <repo> #N ready", and the same words in a table cell), and so did
the closers about a second PR. The user had to find each PR by hand.

The rule, per pull request the message asks to have marked ready:

- the same closing message holds that PR's https://github.com/<owner>/<repo>/pull/<N> link, or
- the session opened a kitty split with scripts/kitty-user-command.py whose command holds
  `gh pr ready <N>` (or the PR's URL after `gh pr ready`), after the PR was created when this
  session created it, and that split has not been consumed (`--consume <window id>`) or closed
  (`kitty @ close-window --match id:<window id>`) since.

What counts as the ask (READY_ASK_RE): a readiness act -- "mark ... ready", "undraft", "ready for
review", "out of draft" -- led by the user: "you to mark", "you marking", "once you mark", "your
undraft", "please mark", "can you mark", or the act opening a sentence or table cell as an
imperative. "you marked #9 ready" narrates what the user did and is no ask; "All nine PRs are
marked ready" has no second person and is no ask. Fenced code, backticked and double-quoted spans are
blanked first, so quoting the correction or the command cannot trip it. Table rows are kept: a
status table's cell said "waiting for you to mark cupcake-config #9 ready" on 2026-12-01.

Which PRs the ask names: the PR references inside the matched act ("mark cupcake-config #9
ready"), else those earlier in the same sentence ("#9 needs you to mark it ready"), else the nearest
earlier sentence that names any ("I opened the fix as draft #N. It needs you to mark it ready."),
else those later in the same sentence. Outside the act, a PR the text names as already merged or
closed is not counted (settled_refs): on 2026-12-04 a closer named one PR as already merged into
main, then said "The other seven are drafts waiting for you to mark them ready." above a table
linking all seven, and the guard halted on the merged one. A reference is "#N", "PR N", "pull N" or
a pull URL, with an optional repository before it ("cupcake-config #9", "Banon-Labs/cupcake-config#9"). When the
message names a repository, a link or a split for the same number in a different repository does
not count. An ask that names no PR anywhere in the message ("I then open the draft PR and arm one
loop that merges it once you mark it ready", 2026-11-28, before the PR existed) has nothing to link
and is left alone.
"""
from __future__ import annotations

import json
import os
import re
import sys
from dataclasses import dataclass, field

import cupcake_turn_scan as scan

USER_WORDS = (
    "waiting for you to provide me links to PRs you want made ready or a kitty tab/split that has "
    "the command prefilled and for me to not have to remind you of this ever again"
)

PULL_URL_RE = re.compile(
    r"https?://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)/pull/(\d+)", re.IGNORECASE
)

# --- the ask ---------------------------------------------------------------------------------------

_ACT = (
    r"(?:mark(?:s|ing)?\s+(?:[^\s.!?;:]+\s+){0,6}?(?:as\s+)?(?:ready\b|out\s+of\s+draft\b)"
    r"|(?:mov(?:e|es|ing)|tak(?:e|es|ing)|flip(?:s|ping)?|get(?:s|ting)?)\s+(?:[^\s.!?;:]+\s+){0,6}?"
    r"out\s+of\s+draft\b"
    r"|undraft(?:s|ing)?\b(?:\s+(?:[^\s.!?;:,]+\s+){0,5}?[^\s.!?;:,]+)?"
    r"|(?:mark|flag)(?:s|ing)?\s+(?:[^\s.!?;:]+\s+){0,6}?(?:as\s+)?ready\s+for\s+review\b)"
)
# Who does it: the user. "you marked" (bare simple past) narrates and is left out. A noun after
# "your" ("waiting on your undraft of the PR") is covered by `undraft`, and a gerund after "you"
# ("blocked on you marking it ready") by `marking`.
_LEAD = (
    r"(?:\byou(?:'ve|\s+have|'ll|\s+will|\s+can|\s+could|\s+to)?\s+(?:to\s+)?(?:just\s+)?"
    r"|\byour\s+(?:own\s+)?"
    r"|\bplease\s+(?:just\s+)?"
    r"|(?:^|(?<=\|))[\s*•>_-]*(?:then\s+|now\s+|just\s+)?"
    r")"
)
READY_ASK_RE = re.compile(r"(?i)(?:" + _LEAD + r")(?P<act>" + _ACT + r")", re.MULTILINE)
# A past perception verb before the lead reports what the user already did: "The watcher did catch
# your undraft, 14 s after you made it." and "The loop saw you mark it ready" (2026-11-28 closers).
PAST_PERCEPTION_RE = re.compile(
    r"(?i)\b(?:saw|seen|caught|noticed|detected|registered|watched|did\s+\w+)\s*$"
)

REPO_TOKEN = r"(?:[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+|[A-Za-z0-9_.]+(?:-[A-Za-z0-9_.]+)+)"
PR_REF_RE = re.compile(
    PULL_URL_RE.pattern
    + r"|(?:(?P<repo>" + REPO_TOKEN + r")\s*)?#(?P<num>\d+)\b"
    + r"|\b(?:PR|pull(?:\s+request)?)\s*#?(?P<num2>\d+)\b",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class Ref:
    number: str
    repo: str | None = None  # "cupcake-config" or "Banon-Labs/cupcake-config", as written

    def label(self) -> str:
        return f"{self.repo} #{self.number}" if self.repo else f"#{self.number}"

    def repo_matches(self, owner: str | None, repo: str | None) -> bool:
        """Whether a link or command in `owner/repo` can be this PR's. Unknown on either side passes."""
        if not self.repo or not repo:
            return True
        parts = self.repo.lower().split("/")
        if parts[-1] != repo.lower():
            return False
        return len(parts) == 1 or not owner or parts[0] == owner.lower()


@dataclass
class Ask:
    sentence: str
    refs: list[Ref] = field(default_factory=list)


def refs_in(text: str) -> list[Ref]:
    out: list[Ref] = []
    for m in PR_REF_RE.finditer(text):
        if m.group(3):
            ref = Ref(m.group(3), f"{m.group(1)}/{m.group(2)}")
        elif m.group("num"):
            ref = Ref(m.group("num"), m.group("repo"))
        else:
            ref = Ref(m.group("num2"))
        if ref not in out:
            out.append(ref)
    return out


# A PR the message says is already merged or closed is not one it asks to have marked ready, so it
# never stands in for a pronoun ("them") or an unnamed subject. On 2026-12-04 (session 6e062273) a
# closer named one PR as already merged into main, then said "The other seven are drafts waiting for
# you to mark them ready" above a table linking all seven, and the merged one was halted as unlinked.
_SETTLED_STATE = (
    r"(?:merged|closed|landed|abandoned|superseded|withdrawn|done|in\s+(?:main|master)\b)"
)
SETTLED_AFTER_RE = re.compile(
    r"^\s*(?:\([^)]*\)\s*)?,?\s*(?:which\s+|that\s+)?"
    r"(?:is|was|are|were|'s|has\s+been|have\s+been|got)\s+"
    r"(?:(?:already|now|just|since|also|both|all)\s+)*(?:been\s+)?" + _SETTLED_STATE,
    re.IGNORECASE,
)
SETTLED_BEFORE_RE = re.compile(
    r"\b(?:already[\s-]+)?(?:merged|closed|landed|abandoned|superseded|shipped|finished|completed)"
    r"\s*:?\s+(?:(?:PRs?|pull\s+requests?|the)\s*)?$",
    re.IGNORECASE,
)
# What joins the PRs of one list: a comma, "and", "or", "plus", "&" or "/".
LIST_JOIN_RE = re.compile(r"^\s*(?:,\s*(?:and\s+|or\s+|plus\s+)?|and\s+|or\s+|plus\s+|&\s*|/\s*)$",
                          re.IGNORECASE)
# What may follow the last PR of a list a verb before it settles without that PR opening a clause of
# its own: the end, punctuation, a conjunction or a preposition ("I merged #12 and #13 into main").
LIST_TAIL_RE = re.compile(
    r"^\s*(?:$|[.,;:!?)\]|\-–—(]|(?:and|or|but|then|so|into|to|onto|on|in|for|after|before|with|"
    r"from|via|as|today|yesterday|earlier|already|too|also|both|all)\b)",
    re.IGNORECASE,
)


def _ref_lists(text: str) -> list[list[re.Match]]:
    """The PR references of `text`, grouped into lists: consecutive references joined only by a
    comma, "and", "or", "plus", "&" or "/" form one group."""
    groups: list[list[re.Match]] = []
    for m in PR_REF_RE.finditer(text):
        if groups and LIST_JOIN_RE.match(text[groups[-1][-1].end(): m.start()]):
            groups[-1].append(m)
        else:
            groups.append([m])
    return groups


def settled_refs(text: str) -> list[Ref]:
    """The PRs `text` names as already merged or closed: "#12 (the fix) is already merged",
    "#12 was closed", "I merged #12". A settled state before or after a list covers every PR in it:
    "I merged #12, #13 and #14" settles all three. Judged one reference at a time, only the first
    (right after the verb) was settled, so the other two stood in for the next sentence's "mark it
    ready" and the guard halted on PRs the closer had reported merged."""
    text = text or ""
    out: list[Ref] = []
    for group in _ref_lists(text):
        after = SETTLED_AFTER_RE.search(text[group[-1].end():])
        before = SETTLED_BEFORE_RE.search(text[: group[0].start()])
        # "I merged #12, and #13 needs you to mark it ready": a reference followed by its own verb
        # opens a new clause, so the list the verb before it settles ends one reference earlier.
        members = group
        if before and not after and len(group) > 1 and not LIST_TAIL_RE.match(
                text[group[-1].end():]):
            members = group[:-1]
        for m in group:
            whole = after or (before and m in members)
            if not (whole or SETTLED_AFTER_RE.search(text[m.end():])
                    or SETTLED_BEFORE_RE.search(text[: m.start()])):
                continue
            for ref in refs_in(m.group(0)):
                if ref not in out:
                    out.append(ref)
    return out


def settled_numbers(text: str) -> set[str]:
    """PR numbers `text` names as already merged or closed (see settled_refs)."""
    return {r.number for r in settled_refs(text)}


def open_refs(text: str) -> list[Ref]:
    """refs_in(text) without the PRs it names as already merged or closed."""
    settled = settled_refs(text)
    return [r for r in refs_in(text) if r not in settled]


def scrub(text: str) -> str:
    """Blank what the message quotes rather than says: fenced code, backticked and double-quoted
    spans. Spans are replaced by a space so sentence and cell boundaries stay put."""
    return scan.scrub(text, curly=True, newline=True).replace("’", "'")


def _sentences(text: str) -> list[str]:
    out = []
    for line in text.split("\n"):
        out += [s for s in re.split(r"(?<=[.!?])\s+", line.strip()) if s.strip()]
    return out


def ready_asks(closing: str) -> list[Ask]:
    """Every sentence of `closing` that asks the user to mark a PR ready, with the PRs it names."""
    sentences = _sentences(scrub(closing or ""))
    asks: list[Ask] = []
    for i, s in enumerate(sentences):
        m = next((m for m in READY_ASK_RE.finditer(s)
                  if not PAST_PERCEPTION_RE.search(s[: m.start()])), None)
        if m is None:
            continue
        # Outside the act itself, a PR named as merged or closed is not the one asked about. The
        # nearest earlier sentence that names a PR still ends the search when every PR it names is
        # settled: the pronoun then points at PRs the message does not number.
        refs = refs_in(m.group("act")) or open_refs(s[: m.start("act")])
        if not refs:
            for earlier in reversed(sentences[:i]):
                if refs_in(earlier):
                    refs = open_refs(earlier)
                    break
        if not refs:
            refs = open_refs(s[m.end("act"):])
        asks.append(Ask(s.strip(), refs))
    return asks


def linked(ref: Ref, closing: str) -> bool:
    for m in PULL_URL_RE.finditer(closing or ""):
        if m.group(3) == ref.number and ref.repo_matches(m.group(1), m.group(2)):
            return True
    return False


# --- the split -------------------------------------------------------------------------------------

READY_CMD_RE = re.compile(
    r"\bgh\s+pr\s+ready\s+(?:(?:-R|--repo)[\s=]+(?P<pre>\S+)\s+)?"
    r"(?:" + PULL_URL_RE.pattern + r"|(?P<num>\d+))"
    r"(?:[^\n;&|]*?(?:-R|--repo)[\s=]+(?P<post>[^\s'\"]+))?",
    re.IGNORECASE,
)
CONSUME_RE = re.compile(r"kitty-user-command\.py\b[^\n]*--consume[\s=]+(\d+)")
CLOSE_WINDOW_RE = re.compile(r"\bkitty\s+@\s+close-window\b[^\n]*--match[\s=]+['\"]?id:(\d+)")
CREATE_RE = re.compile(r"\bgh\s+pr\s+create\b")
WINDOW_ID_RE = re.compile(r'"window_id"\s*:\s*(\d+)')


@dataclass
class Split:
    index: int
    number: str
    owner: str | None
    repo: str | None
    window_id: str | None
    open: bool = True


def _ready_targets(text: str) -> list[tuple[str, str | None, str | None]]:
    out = []
    for m in READY_CMD_RE.finditer(text or ""):
        if m.group(3):
            out.append((m.group(3), m.group(1), m.group(2)))
            continue
        slug = m.group("pre") or m.group("post") or ""
        slug = slug.strip("'\"")
        owner, _, repo = slug.rpartition("/") if "/" in slug else ("", "", slug)
        out.append((m.group("num"), owner or None, repo or None))
    return out


def _command_file_text(cmd: str, writes: dict[str, str]) -> str:
    m = re.search(r"--command-file[\s=]+(['\"]?)([^\s'\"]+)\1", cmd)
    if not m:
        return ""
    path = m.group(2)
    if path in writes:
        return writes[path]
    try:
        with open(os.path.expanduser(path), encoding="utf-8", errors="replace") as fh:
            return fh.read(65536)
    except OSError:
        return ""


def scan_session(events: list[dict]) -> tuple[list[Split], dict[str, int]]:
    """(the `gh pr ready` splits this session opened, with whether each is still open;
    PR number -> event index of the last `gh pr create` result that printed its link)."""
    uses: dict[str, tuple[int, dict]] = {}
    writes: dict[str, str] = {}
    splits: list[Split] = []
    created: dict[str, int] = {}
    for i, ev in enumerate(events):
        content = ev.get("message", {}).get("content")
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                inp = block.get("input") or {}
                if block.get("name") == "Write" and isinstance(inp.get("file_path"), str):
                    writes[inp["file_path"]] = str(inp.get("content") or "")
                if block.get("name") != "Bash":
                    continue
                cmd = str(inp.get("command") or "")
                uses[block.get("id", "")] = (i, inp)
                for wid in CONSUME_RE.findall(cmd) + CLOSE_WINDOW_RE.findall(cmd):
                    for sp in splits:
                        if sp.window_id == wid:
                            sp.open = False
            elif block.get("type") == "tool_result":
                use = uses.get(block.get("tool_use_id", ""))
                if use is None:
                    continue
                cmd = str(use[1].get("command") or "")
                text = scan._result_text(block)
                if CREATE_RE.search(cmd):
                    for m in PULL_URL_RE.finditer(text):
                        created[m.group(3)] = i
                if "kitty-user-command.py" not in cmd or block.get("is_error"):
                    continue
                if re.search(r"--(?:consume|selftest|live-selftest|dry-run)\b", cmd):
                    continue
                wid = WINDOW_ID_RE.search(text)
                if wid is None:
                    continue
                pasted = cmd + "\n" + _command_file_text(cmd, writes) + "\n" + text
                seen = set()
                for number, owner, repo in _ready_targets(pasted):
                    if (number, owner, repo) in seen:
                        continue
                    seen.add((number, owner, repo))
                    splits.append(Split(i, number, owner, repo, wid.group(1)))
    # A split opened before this session created the PR it names was for some other PR.
    for sp in splits:
        at = created.get(sp.number)
        if at is not None and sp.index < at:
            sp.open = False
    return splits, created


# --- hand-over splits that change GitHub (used by last_assistant_ask_without_receiver) ------------

GH_CHANGE_CMD_RE = re.compile(
    r"\bgh\s+pr\s+(?P<verb>ready|merge|close|reopen)\s+(?:(?:-R|--repo)[\s=]+\S+\s+)?"
    r"(?:" + PULL_URL_RE.pattern + r"|(?P<num>\d+))",
    re.IGNORECASE,
)
STATUS_FILE_ARG_RE = re.compile(r"--status-file[\s=]+(['\"]?)([^\s'\"]+)\1")
TITLE_ARG_RE = re.compile(r"--title[\s=]+(?:'([^']*)'|\"([^\"]*)\"|(\S+))")


@dataclass
class ChangeSplit:
    """A kitty-user-command.py split whose pasted command changes a pull request on GitHub."""
    window_id: str
    title: str
    numbers: list[str]
    verbs: list[str]
    status_file: str | None
    open: bool = True

    def finished(self) -> bool:
        """Its status file holds an `exit=` line: the command ran to its end. kitty-user-command.py
        empties the file when it opens the split, so the line is this run's."""
        if not self.status_file:
            return False
        try:
            with open(os.path.expanduser(self.status_file), encoding="utf-8", errors="replace") as fh:
                return any(line.startswith("exit=") for line in fh)
        except OSError:
            return False


def github_change_splits(events: list[dict]) -> list[ChangeSplit]:
    """The hand-over splits this session opened whose command runs `gh pr ready|merge|close|reopen`,
    each with whether it is still open (not consumed with --consume, not closed by kitty @)."""
    uses: dict[str, dict] = {}
    writes: dict[str, str] = {}
    splits: list[ChangeSplit] = []
    for ev in events:
        content = ev.get("message", {}).get("content")
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                inp = block.get("input") or {}
                if block.get("name") == "Write" and isinstance(inp.get("file_path"), str):
                    writes[inp["file_path"]] = str(inp.get("content") or "")
                if block.get("name") != "Bash":
                    continue
                cmd = str(inp.get("command") or "")
                uses[block.get("id", "")] = inp
                for wid in CONSUME_RE.findall(cmd) + CLOSE_WINDOW_RE.findall(cmd):
                    for sp in splits:
                        if sp.window_id == wid:
                            sp.open = False
            elif block.get("type") == "tool_result":
                inp = uses.get(block.get("tool_use_id", ""))
                if inp is None or block.get("is_error"):
                    continue
                cmd = str(inp.get("command") or "")
                if "kitty-user-command.py" not in cmd or re.search(
                        r"--(?:consume|selftest|live-selftest|dry-run|watch-command|follow)\b", cmd):
                    continue
                text = scan._result_text(block)
                wid = WINDOW_ID_RE.search(text)
                if wid is None:
                    continue
                pasted = cmd + "\n" + _command_file_text(cmd, writes)
                # Group 4 is the pull URL's number (group 1 is the verb, 2-3 the URL's repository).
                found = [(m.group("verb").lower(), m.group(4) or m.group("num"))
                         for m in GH_CHANGE_CMD_RE.finditer(pasted)]
                if not found:
                    continue
                status = STATUS_FILE_ARG_RE.search(cmd)
                title = TITLE_ARG_RE.search(cmd)
                splits.append(ChangeSplit(
                    window_id=wid.group(1),
                    title=next((g for g in title.groups() if g), "") if title else "",
                    numbers=sorted({n for _, n in found}),
                    verbs=[v for v, _ in found],
                    status_file=status.group(2) if status else None,
                ))
    return splits


def has_split(ref: Ref | None, splits: list[Split]) -> bool:
    for sp in splits:
        if not sp.open:
            continue
        if ref is None or (sp.number == ref.number and ref.repo_matches(sp.owner, sp.repo)):
            return True
    return False


# --- the verdict -----------------------------------------------------------------------------------

def known_link(ref: Ref, events: list[dict]) -> str | None:
    """The newest pull link for `ref` anywhere in the session, to hand back in the halt."""
    found = None
    for ev in events:
        try:
            blob = json.dumps(ev.get("message", {}).get("content", ""))
        except (TypeError, ValueError):
            continue
        for m in PULL_URL_RE.finditer(blob):
            if m.group(3) == ref.number and ref.repo_matches(m.group(1), m.group(2)):
                found = f"https://github.com/{m.group(1)}/{m.group(2)}/pull/{m.group(3)}"
    return found


@dataclass
class Verdict:
    sentence: str
    missing: list[Ref]


def judge(closing: str, events: list[dict]) -> Verdict | None:
    """The first ask in `closing` that leaves a PR without a link or an open split, or None."""
    asks = ready_asks(closing)
    if not asks:
        return None
    splits, _ = scan_session(events)
    for ask in asks:
        missing = [r for r in ask.refs if not linked(r, closing) and not has_split(r, splits)]
        if missing:
            return Verdict(ask.sentence, missing)
    return None


def _field(s: str) -> str:
    return " ".join(s.replace("|", "/").split())[:300]


def facts_line(verdict: Verdict, events: list[dict]) -> str:
    """READYASK|prs=..|links=..|sentence=.. for the policy."""
    prs = ", ".join(r.label() for r in verdict.missing)
    found = []
    for r in verdict.missing:
        url = known_link(r, events)
        found.append(f"{r.label()}: {url}" if url else f"{r.label()}: no link seen in this session")
    links = "; ".join(found)
    return "READYASK|prs={}|links={}|sentence={}".format(
        _field(prs), _field(links), _field(verdict.sentence)
    )


# --- selftest --------------------------------------------------------------------------------------

def _bash(tid: str, command: str, result: str, is_error: bool = False) -> list[dict]:
    return [
        {"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "name": "Bash", "id": tid, "input": {"command": command}}]}},
        {"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": tid, "content": result, "is_error": is_error}]}},
    ]


SPLIT_9 = _bash(
    "t_split",
    "python3 scripts/kitty-user-command.py --title 'mark cupcake-config #9 ready' --why 'undraft' "
    "-- 'gh pr ready 9 --repo Banon-Labs/cupcake-config'",
    '{"window_id": 1590, "window_type": "split", "pre_pasted": "bash -c \'gh pr ready 9 --repo '
    'Banon-Labs/cupcake-config\'", "on_screen": "whole"}',
)
CONSUME_1590 = _bash("t_consume", "python3 scripts/kitty-user-command.py --consume 1590",
                     "--- closed window 1590 after printing it")
CREATE_9 = _bash("t_create", "gh pr create --draft --repo Banon-Labs/cupcake-config --title x",
                 "https://github.com/Banon-Labs/cupcake-config/pull/9")
SPLIT_FILE = [
    {"type": "assistant", "message": {"role": "assistant", "content": [
        {"type": "tool_use", "name": "Write", "id": "t_w",
         "input": {"file_path": "/tmp/x/ready.sh", "content": "gh pr ready 667\n"}}]}},
    *_bash("t_split2", "python3 scripts/kitty-user-command.py --title r --command-file /tmp/x/ready.sh",
           '{"window_id": 1600, "window_type": "split", "on_screen": "whole"}'),
]
SPLIT_FAILED = _bash(
    "t_split3", "python3 scripts/kitty-user-command.py --title r -- 'gh pr ready 9'",
    "kitty @ launch did not return a window id", is_error=True,
)


INCIDENT_699 = (
    "All eight branches are on GitHub, and #699 (the DllMain SteamAPI fix) is already merged into "
    "main. The other seven are drafts waiting for you to mark them ready. bo6xnq7qp is polling them "
    "and will tell me as soon as one comes out of draft, so I can start its merge.\n\n"
    "| PR | Change |\n|---|---|\n"
    + "".join(f"| https://github.com/Banon-Labs/er-mods-rs/pull/{n} | change {n} |\n"
              for n in (693, 694, 695, 696, 697, 698, 700))
)
# Three PRs named in one list as merged, then an ask whose pronoun points at the seven linked below.
INCIDENT_761 = (
    "I merged #761, #762 and #763 and cleaned up their worktrees. These seven are still drafts, and "
    "each one merges once you mark it ready and its CI passes:\n\n"
    "| PR | Change |\n|---|---|\n"
    + "".join(f"| https://github.com/Banon-Labs/er-mods-rs/pull/{n} | change {n} |\n"
              for n in range(764, 771))
)


def selftest() -> int:
    cases = [
        # (closing, events, halts, missing labels)
        ("b7ml62pxe is waiting for you to mark cupcake-config #9 ready.", [], True,
         ["cupcake-config #9"]),
        ("I opened the frida fix as draft #667. It needs you to mark it ready, and bk2kbut7f will "
         "notice when you do.", [], True, ["#667"]),
        ("Split 1578 now tails b7ml62pxe, which watches for you to mark cupcake-config #9 ready.",
         [], True, ["cupcake-config #9"]),
        ("| b7ml62pxe | waiting for you to mark cupcake-config #9 ready | — |", [], True,
         ["cupcake-config #9"]),
        ("Please mark #663 ready. It fixes the flake.", [], True, ["#663"]),
        ("I'm blocked on you marking #663 ready, which bp4lvyfyr is watching for.", [], True, ["#663"]),
        ("CI passed on both #642 and #643, and both are still drafts. Once you mark them ready, I'll "
         "merge them, along with cupcake-config #6 and #7.", [], True, ["#642", "#643"]),
        ("Mark #9 ready when CI is green.", [], True, ["#9"]),
        ("Waiting on your undraft of #12.", [], True, ["#12"]),
        ("Can you mark it ready?", [], False, []),
        ("I then open the draft PR and arm one loop that merges it once you mark it ready.", [], False, []),
        ("The watcher did catch your undraft of #644, 14 s after you made it.", [], False, []),
        ("The loop saw you mark #645 ready, waited for CI to pass, and merged it.", [], False, []),
        ("I merge each one after you mark #643 ready.", [], True, ["#643"]),
        # 2026-12-04, session 6e062273, verbatim but for the table's change column: one PR is named
        # only as merged, and the seven the pronoun points at are linked in the table below it.
        (INCIDENT_699, [], False, []),
        ("#699 is already merged. The other seven are drafts waiting for you to mark them ready.",
         [], False, []),
        ("I merged #699. Please mark the rest ready.", [], False, []),
        # Every PR of a list a settled state governs is settled, not only the one beside the verb.
        (INCIDENT_761, [], False, []),
        ("I merged #761, #762 and #763. Please mark them ready.", [], False, []),
        ("#761, #762 and #763 are merged. Please mark the rest ready.", [], False, []),
        ("Merged: #761, #762, #763. These seven need you to mark them ready.", [], False, []),
        # ...but a PR after the list that opens its own clause is not part of it.
        ("I merged #761, and #762 needs you to mark it ready.", [], True, ["#762"]),
        ("I merged #761 and #762 into main. #764 needs you to mark it ready.", [], True, ["#764"]),
        # The same closer with an open PR named and not linked still halts on that PR alone.
        ("I merged #761, #762 and #763 and cleaned up their worktrees. #764 is still a draft and "
         "merges once you mark it ready.", [], True, ["#764"]),
        # A settled PR beside an open one: the open one still needs its link.
        ("#699 is merged, and #700 is waiting for you to mark it ready.", [], True, ["#700"]),
        ("#699 (the SteamAPI fix) was closed. #700 needs you to mark it ready.", [], True, ["#700"]),
        # Named in the act itself, a PR is asked about whatever else the message says of it.
        ("#699 is merged. Please mark #699 ready.", [], True, ["#699"]),
        # "merge" in the future is no settled state.
        ("I'll merge #643 as soon as you mark it ready.", [], True, ["#643"]),
        # A link in the same message, verbatim from 2026-12-01 20:30:57Z.
        ("The tail-guard fix is pushed and open as draft cupcake-config #9 "
         "(https://github.com/Banon-Labs/cupcake-config/pull/9). It needs you to mark it ready, and "
         "b7ml62pxe will notice when you do.", [], False, []),
        ("b7ml62pxe is waiting for you to mark [#667](https://github.com/Banon-Labs/er-mods-rs/pull/667) "
         "ready.", [], False, []),
        # A link to the same number in another repository is not this PR's.
        ("b7ml62pxe is waiting for you to mark cupcake-config #9 ready: "
         "https://github.com/Banon-Labs/er-mods-rs/pull/9", [], True, ["cupcake-config #9"]),
        # Two PRs, one linked: the other still halts.
        ("Once you mark #642 and #643 ready, I'll merge them. "
         "https://github.com/Banon-Labs/er-mods-rs/pull/642", [], True, ["#643"]),
        # An open split with the command typed in.
        ("b7ml62pxe is waiting for you to mark cupcake-config #9 ready.", SPLIT_9, False, []),
        ("b7ml62pxe is waiting for you to mark cupcake-config #9 ready.", CREATE_9 + SPLIT_9, False, []),
        # ...consumed, or opened before the PR existed, or for another repository, or never opened.
        ("b7ml62pxe is waiting for you to mark cupcake-config #9 ready.", SPLIT_9 + CONSUME_1590, True,
         ["cupcake-config #9"]),
        ("b7ml62pxe is waiting for you to mark cupcake-config #9 ready.", SPLIT_9 + CREATE_9, True,
         ["cupcake-config #9"]),
        ("b7ml62pxe is waiting for you to mark er-mods-rs #9 ready.", SPLIT_9, True, ["er-mods-rs #9"]),
        ("b7ml62pxe is waiting for you to mark #9 ready.", SPLIT_FAILED, True, ["#9"]),
        # A split whose command came from --command-file.
        ("bk2kbut7f watches for you to mark #667 ready.", SPLIT_FILE, False, []),
        # No readiness asked of the user.
        ("#658 is merged, and the classifier fix push failed on the frida opa cases.", [], False, []),
        ("All nine PRs are marked ready. The auto-mode classifier refused my merge.", [], False, []),
        ("You marked #9 ready, so I merged it.", [], False, []),
        ("Split 1537 has the #650 merge ready for Enter.", [], False, []),
        ("The ready PRs need you to merge them or allow it in settings.", [], False, []),
        ("Your words were `waiting for you to mark #9 ready`, and the guard now covers it.", [], False, []),
        ('The guard quotes "please mark #9 ready" as its example.', [], False, []),
        ("```\nplease mark #9 ready\n```\nNothing to do.", [], False, []),
    ]
    bad = 0
    for closing, events, want, labels in cases:
        v = judge(closing, events)
        got = v is not None
        got_labels = [r.label() for r in v.missing] if v else []
        if got != want or (want and got_labels != labels):
            bad += 1
            print(f"FAIL want={want} {labels} got={got} {got_labels}: {closing!r}")
    line = facts_line(Verdict("x | y", [Ref("9", "cupcake-config")]), CREATE_9)
    want_line = ("READYASK|prs=cupcake-config #9|links=cupcake-config #9: "
                 "https://github.com/Banon-Labs/cupcake-config/pull/9|sentence=x / y")
    if line != want_line:
        bad += 1
        print(f"FAIL facts line {line!r} != {want_line!r}")
    total = len(cases) + 1
    print(f"selftest {'ok' if not bad else 'FAILED'} ({total - bad}/{total})")
    return 1 if bad else 0


def replay(limit: int) -> int:
    """Judge the closing messages of the `limit` newest transcripts on their text alone (no split
    is credited), printing each that would halt. For measuring how often the guard would fire."""
    hits = []

    def judge_one(sid, i, stamp, closing):
        v = judge(closing, [])
        if v is not None:
            hits.append((sid, i, stamp, [r.label() for r in v.missing], v.sentence))

    files, judged = scan.replay_closings(limit, scan.default_transcript_dir(), judge_one)
    for sid, i, stamp, labels, sentence in hits:
        print(f"{sid} turn {i} {stamp} {labels}: {sentence[:200]}")
    print(f"replay: {len(hits)} of {judged} closing messages in {files} transcripts would halt "
          f"(text only; an open split would excuse some)")
    return 0


def stop_signal(hook) -> None:
    """The `last_assistant_ready_ask_link` signal, run by scripts/cupcake_stop_signal.py: the facts
    line for the closing prose run of a turn that ended on it, or nothing."""
    turn = hook.closing_turn()
    if turn is None or not turn.text_runs:
        return
    verdict = judge(turn.text_runs[-1], hook.events)
    if verdict is None:
        return
    print(facts_line(verdict, hook.events))


if __name__ == "__main__":
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    if "--replay" in sys.argv[1:]:
        n = sys.argv[sys.argv.index("--replay") + 1:]
        sys.exit(replay(int(n[0]) if n and n[0].isdigit() else 30))
    sys.exit(0)
