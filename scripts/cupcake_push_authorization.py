#!/usr/bin/env python3
"""Decide whether the pending Bash command is a push the user has authorized, for one push.

Read by `.cupcake/signals/push_authorization.sh`, consumed by
`.cupcake/policies/claude/git_block_any_push.rego`. User directive 2026-10-07, verbatim: "update the
git push blocking policy to give you an escape hatch if my last response is the same code word you
provide me, like "authorize <SHA>" so you can push if and only if that's what my message contains".

Input: the PreToolUse event cupcake writes to the signal's stdin (measured 2026-10-07 against
cupcake 0.5.2: it carries `transcript_path`, `tool_use_id`, `agent_id`, `cwd` and `tool_input`
through unchanged). Output: one tab-separated line, or nothing when the command does not mention a
push at all:

    `AUTHORIZED <branch> <tip sha> <message uuid>`
    `DENIED     <branch or -> <tip sha or -> <reason>`

The policy lifts its deny only on `AUTHORIZED`, so a crash, a timeout or empty output keeps every
push denied. Every check below fails closed.

The authorization is the text of the last genuine user prompt on the conversation chain that ends
at this tool call, and nothing else:

1. The pending tool call is located in the transcript by its `tool_use_id`, and the chain is walked
   backwards through `parentUuid` from there. Claude Code writes that link from its own memory, so
   a line appended to the transcript by anyone else is never on the chain. A transcript in which
   any `uuid` occurs twice is refused outright: that is one way an appended line could stand in
   for an entry that is on the chain (none of the 40 newest transcripts in this project had one).
   The other way is a copy of the pending tool call itself, appended after the real one by
   something that read its id there and hung off a forged prompt; a transcript in which a second
   entry holds the pending `tool_use_id` is refused too (no id repeats among the 24,298 tool calls
   in the 80 newest transcripts and subagent transcripts in this project, measured 2026-10-14).
   The tool call's own line can land after this reader has started (see `LOCATE_DEADLINE_SECONDS`),
   so a missing line is looked for again in what gets appended, for a bounded time, and denies
   when it never arrives.
2. A genuine prompt is a `type: user` entry with `origin.kind == "human"` and `promptSource` of
   `typed` or `queued`, not `isMeta`, not `isCompactSummary`, not a sidechain, whose content is a
   string or blocks. Measured over every transcript in this project: tool results,
   task notifications (`origin.kind == "task-notification"`), peer messages, hook and
   system-reminder carriers, compaction summaries and slash-command caveats all fail that test.
   `suggestion_accepted` is refused on purpose: its text was written by the model and the user only
   pressed enter. A message the user types while a turn is running is not written as a `type:
   user` entry at all: it reaches the chain as an `attachment` whose `attachment` is
   `{"type": "queued_command", "commandMode": "prompt", "origin": {"kind": "human"}, ...}`, and
   that is a genuine prompt too, with `attachment.prompt` as its text, when neither the entry nor
   the attachment is `isMeta` and the entry is not a sidechain (`queued_prompt_text`). Queue
   operations and `last-prompt` entries never count. A block that is not text (a pasted image)
   still makes the message the user's last one, but no phrase can match it.
3. The walk stops at the first genuine prompt. Each of its non-blank lines, trimmed, must be
   `authorize <sha>` with 7 to 40 hex digits or `authorize commit` (which the commit reader
   spends), and one of those shas must start the branch tip.
   Anything else in the message denies. A message that is wholly one paste is read inside its
   `<pasted_content id="X">` ... `</pasted_content id="X">` wrapper (user, 2026-12-04, pasting
   seven phrases in one message: "It will work as soon as you fix the push guard to accept
   messages that only contain authorization messages"). See `authorization_lines`.
4. The command must be exactly `git [-C <dir>] push [-u|--set-upstream] <remote> <branch>`: no
   shell operators, no other options, no refspec syntax (`+`, `:`), one branch, not main or master.
   The branch tip is read with `git rev-parse refs/heads/<branch>` in the target repository; the
   command text is never trusted for it. The tip must start with the authorized sha.
5. One authorization line buys one push that ran. The message uuid and the sha are recorded in
   `.cupcake/state/push-authorizations.jsonl` (gitignored) with the tool call holding it. The same
   tool call again is allowed, because more than one hook may evaluate the same event; it is still
   the same push. A different tool call is refused, unless Claude Code recorded that it refused the
   holder before it ran (another policy denied it, the user rejected it, or the auto mode
   classifier blocked it or gave no verdict), or the pre-push hook recorded a refund for it (it
   refused the push for a precondition such as a running game, before any gate judged the content;
   `scripts/er-pre-push-clear.py`): then the new call takes the authorization over and the record
   says which call it replaces. See `spend`.
   The holder's result is read from the chain when it is there. A holder issued in parallel with
   other calls in one reply has its result off the chain: Claude Code hangs each result off its own
   `tool_use` entry and goes on from the result it wrote last (2026-12-04, session 6e062273: the
   push `toolu_012PzD9GGsYo6rAFDqnsEa1k`, the middle of three calls, was refused before it ran with
   `automode-unavailable`, and its retry was refused as held "by another push whose outcome is not
   in the transcript yet"). Such a result counts only when the batch's result on the chain stands
   after it in the file, and it is the only result for that call anywhere in the file. Claude Code
   writes every result of a batch before the one the chain goes on from (measured over 5,762
   batches), so the real result is always there by then, and a line anyone else appends either
   lands after that boundary or makes a second result for the call; both leave the outcome
   unknown. See `side_result`. When the pending call's own line is not on disk yet, the chain is
   walked from the newest entries (`chain_in`), which already trusts what is newest, and this adds
   nothing a forged line could not already do there.

What this cannot stop, stated plainly: the transcript is a file owned by the same user the agent's
shell runs as. Appending to it achieves nothing (point 1), and
`.cupcake/policies/claude/transcript_write_guard.rego` refuses the direct ways of rewriting it, but
an agent determined to rewrite the file in place by some other program could. Deleting the state
file re-arms a spent authorization; it cannot create one.
"""
from __future__ import annotations

import ctypes
import fcntl
import json
import mmap
import os
import re
import select
import shlex
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
STATE_FILE = REPO_ROOT / ".cupcake" / "state" / "push-authorizations.jsonl"

if str(Path(__file__).resolve().parent) not in sys.path:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
from cupcake_git_globals import walk as walk_git_globals  # noqa: E402

AUTH_RE = re.compile(r"authorize ([0-9a-fA-F]{7,40})")
PASTE_RE = re.compile(r'<pasted_content id="([^"\n]*)">\n?(.*)\n?</pasted_content id="\1">', re.S)
PROTECTED_BRANCHES = {"main", "master", "HEAD"}
HUMAN_PROMPT_SOURCES = {"typed", "queued"}
SHELL_META = set(";&|<>()`$\n\r\\*?[]{}~!#")

# How long the locate step watches the transcript for the pending tool call, from this reader's
# start, re-reading on inotify writes. Measured 2026-10-14: cupcake 0.5.2 gives a discovered signal
# 5 s (`default_timeout()` in cupcake-core's `engine/rulebook.rs`), and `push_authorization.sh`
# stops this reader at 4.5 s so it never records a spend for a push cupcake already denied. The rest
# of the decision takes 0.25-0.3 s on an 18 MB transcript (0.24 s on 184 MB, 2026-11-26), and runs
# during the wait rather than after it (`prompt_and_chain`), so a loaded machine's slower decision
# does not end past the cap when the line never lands. A tool_use
# line landed 0.10-0.11 s after its `timestamp` in a subagent transcript, and later than 1.06 s in a
# busy main session (see `last_prompt`).
LOCATE_DEADLINE_SECONDS = 3.0

# inotify(7) constants from <sys/inotify.h> (x86-64 Linux).
IN_MODIFY = 0x00000002
IN_CLOSE_NOWRITE = 0x00000010
IN_NONBLOCK = 0o4000
IN_CLOEXEC = 0o2000000


def emit(verdict: str, branch: str | None, tip: str | None, detail: str) -> None:
    detail = detail.replace("\t", " ").replace("\n", " ")
    sys.stdout.write(f"{verdict}\t{branch or '-'}\t{tip or '-'}\t{detail}")


def git(args: list[str], cwd: str) -> str | None:
    try:
        proc = subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, timeout=3)
    except (OSError, subprocess.SubprocessError):
        return None
    return proc.stdout.strip() if proc.returncode == 0 else None


# --- the command -------------------------------------------------------------------------------

class Refused(Exception):
    def __init__(self, reason: str, branch: str | None = None, tip: str | None = None):
        super().__init__(reason)
        self.reason, self.branch, self.tip = reason, branch, tip


def parse_push(command: str, cwd: str) -> tuple[str, str, str]:
    """(repo dir, remote, branch) for the one authorizable push shape, or raise Refused."""
    if any(ch in SHELL_META for ch in command):
        raise Refused("the command carries shell syntax; run the push as a single plain "
                      "`git push <remote> <branch>`")
    try:
        tokens = shlex.split(command)
    except ValueError:
        raise Refused("the command could not be tokenized")
    if not tokens or tokens[0] != "git":
        raise Refused("the command does not start with `git`")
    found, repo = walk_git_globals(tokens, 1), cwd
    # No global option, or exactly one `-C <dir>`: not a repeated `-C`, a joined `-C<dir>` or `-c`.
    if len(found.options) == 1 and found.options[0].word == "-C" and found.options[0].value is not None:
        target = found.options[0].value
        repo = target if os.path.isabs(target) else os.path.join(cwd, target)
    elif found.options:
        raise Refused("only `git [-C <dir>] push ...` can be authorized")
    i = found.sub
    if i is None or tokens[i] != "push":
        raise Refused("only `git [-C <dir>] push ...` can be authorized")
    rest = [t for t in tokens[i + 1:] if t not in ("-u", "--set-upstream")]
    if any(t.startswith("-") for t in rest):
        raise Refused("push options other than -u/--set-upstream (force, delete, tags, mirror, "
                      "all, no-verify, ...) are never authorizable")
    if len(rest) != 2:
        raise Refused("name exactly one remote and one branch: `git push <remote> <branch>`")
    remote, branch = rest
    if branch.startswith("+") or ":" in branch or branch.startswith("refs/"):
        raise Refused("refspec syntax is never authorizable; name the branch alone", branch)
    if branch in PROTECTED_BRANCHES:
        raise Refused(f"`{branch}` is never pushed by the agent", branch)
    if git(["check-ref-format", "--branch", branch], repo) is None:
        raise Refused(f"`{branch}` is not a valid branch name", branch)
    remotes = git(["remote"], repo)
    if remotes is None or remote not in remotes.split():
        raise Refused(f"`{remote}` is not a configured remote of {repo}", branch)
    return repo, remote, branch


# --- the transcript ----------------------------------------------------------------------------

def parse_line(raw: bytes) -> dict | None:
    line = raw.decode("utf-8", errors="replace").strip()
    if not line:
        return None
    try:
        entry = json.loads(line)
    except ValueError:
        return None
    return entry if isinstance(entry, dict) else None


class Transcript:
    """The transcript's entries, kept current by reading only the bytes appended since last time.

    Lines are split the way a text-mode read splits them (`\\r\\n`, `\\r` and `\\n` all end a line),
    so the entries are the ones a single whole-file read would have produced. A trailing line with
    no newline yet counts when it already parses, as it would in a whole-file read, and is read
    again once more bytes arrive. A file that shrank or was replaced is read again from its start.
    """

    def __init__(self, path: str) -> None:
        self.path = path
        self.identity: tuple[int, int] | None = None
        self.offset = 0
        self.tail = b""
        self.complete: list[dict] = []

    def refresh(self) -> None:
        with open(self.path, "rb") as fh:
            st = os.fstat(fh.fileno())
            identity = (st.st_dev, st.st_ino)
            if identity != self.identity or st.st_size < self.offset:
                self.identity, self.offset, self.tail, self.complete = identity, 0, b"", []
            fh.seek(self.offset)
            data = fh.read()
        self.offset += len(data)
        data = (self.tail + data).replace(b"\r\n", b"\n").replace(b"\r", b"\n")
        *lines, self.tail = data.split(b"\n")
        self.complete.extend(e for e in map(parse_line, lines) if e is not None)

    def entries(self) -> list[dict]:
        last = parse_line(self.tail)
        return self.complete + ([last] if last is not None else [])


# --- reading a large transcript without parsing all of it -------------------------------------
#
# Parsing every line of a 184 MB transcript took 1.40 s (0.90 s of it `json.loads`, measured
# 2026-11-26) and timed out under load; byte scans of it take 0.02-0.12 s each.
#
# So the file is read (or mapped) once as bytes, and only the lines the decision needs are parsed:
# the lines that can hold the pending tool call, the lines on the chain, and the newest few. Three
# byte scans cover the whole file: `\r` (0.03 s on that file), the literal tool call id (0.02 s)
# and `UUID_KEY_RE` (0.09 s). The scan for `\u` escapes (0.07-0.15 s over the whole file) covers
# only the tail that holds the chain. Every check the whole parse made still holds against an
# appended line, because:
#
# * Claude Code writes a uuid and a tool call id literally: they are ASCII letters, digits, `-`
#   and `_`, which JSON never escapes. The only other spelling that decodes to one of them uses
#   `\uXXXX`, which only a line holding the two bytes `\u` can carry (741 of the 73,403 lines
#   measured). A short escape such as `\/` or `\"` decodes to none of those characters.
# * A `"uuid"` key match in a line that is valid JSON is always a real key, because a quote
#   inside a string is always escaped. So every line Claude Code wrote with uuid X is among the
#   `UUID_KEY_RE` matches with value X (measured on the same file: 40,922 matches, 40,922 entries
#   with a uuid, no line with two), and a copy anyone else wrote is either a match too or a `\u`
#   line.
# * A copy of an entry, or of the pending tool call, can only be appended after the original:
#   both ids are random, and nobody knows one before Claude Code has written it. So a copy of an
#   entry the walk used is either a literal match (seen wherever it is) or a `\u` line after that
#   entry, and the `\u` scan covers everything from the oldest entry the walk used to the end
#   (`TranscriptIndex.covers`). A uuid with two owners refuses, as before. What the narrower scan
#   no longer sees is a `\u`-spelled line older than every entry the walk used. It cannot be a
#   copy of one of them (a copy comes after its original), so it changes no walk; the one thing
#   it could have done is stand in for a parent Claude Code has not written yet, which a whole
#   parse would have followed and this walk stops at instead.
UUID_KEY_RE = re.compile(rb'"uuid"[ \t]*:[ \t]*"([^"\\\n]*(?:\\.[^"\\\n]*)*)"')
ESCAPE = b"\\u"
TOOL_USE_ID_RE = re.compile(r"[A-Za-z0-9_-]+")
REPEATED_UUID = "the transcript repeats an entry uuid, so it cannot be trusted"

# How much of the transcript's end the `\u` scan covers before any walk: the chain the readers
# walk is the conversation since the user's last message, and in the 183 MB transcript of
# 2026-11-26 that was the last 174 entries. A walk that reaches further back extends it.
TAIL_BYTES = 16 * 1024 * 1024


def map_file(path: str):
    """The file's bytes, mapped rather than copied (an empty file is `b""`).

    For a reader that looks once. A mapping keeps the file open until it is closed, so a reader
    that waits for inotify close events on its own reads (`prompt_and_chain`) reads instead.
    """
    with open(path, "rb") as fh:
        try:
            return mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ)
        except ValueError:  # an empty file cannot be mapped
            return b""


def plain_tool_use_id(tool_use_id: str) -> bytes:
    if not TOOL_USE_ID_RE.fullmatch(tool_use_id):
        raise Refused("the event's tool call id is not one Claude Code writes")
    return tool_use_id.encode("ascii")


def _json_string(raw: bytes) -> str | None:
    text = raw.decode("utf-8", errors="replace")
    if "\\" not in text:
        return text
    try:
        value = json.loads('"' + text + '"')
    except ValueError:
        return None  # only an invalid line holds an undecodable string, and it is no entry
    return value if isinstance(value, str) else None


class TranscriptIndex:
    """One snapshot of the transcript that parses a line only when a question needs it.

    The entries it gives are the ones `Transcript.entries()` gives for the same bytes: a line is a
    run between `\\n`s of the normalized bytes, and the last one counts when it parses. The `\\u`
    lines are known from `self.region` to the end; a caller calls `check_unique_uuids`, takes the
    holders, walks with `get`, then asks `covers(chain)`, and walks again when that says so (the
    comment above `UUID_KEY_RE` says why that is enough).
    """

    def __init__(self, data, tail_bytes: int = TAIL_BYTES, carriage: bool | None = None,
                 plain_hits: dict[str, list[int]] | None = None) -> None:
        """`carriage` and `plain_hits` pass on what a `Snapshot` already knows about `data`:
        whether it holds a `\\r`, and where each tool call id it looked for occurs."""
        if carriage is None:
            carriage = data.find(b"\r") >= 0
        if carriage:
            data = bytes(data).replace(b"\r\n", b"\n").replace(b"\r", b"\n")
            plain_hits = None  # positions in the bytes before the line endings changed
        self.plain_hits = plain_hits or {}
        self.data = data
        self.size = len(data)
        self.parsed: dict[int, dict | None] = {}
        self.start_of: dict[int, int] = {}  # id(entry) -> its line's start
        self.region = self.size
        self.escaped: list[int] = []
        self.escaped_owners: dict[str, list[int]] = {}
        self.asked: dict[str, int | None] = {}  # uuid `get` was asked for -> the line it gave
        self.asked_tools: dict[str, set[int]] = {}  # tool call id -> the lines `holders` read
        self.stale = False  # `extend` found a line one of those lookups did not see
        self.keys: set[str] | None = None  # the value of every plain `"uuid"` key in the file
        self.repeated: set[str] = set()  # values found under more than one such key
        self.spelled: dict[str, list[bytes]] = {}  # raw spellings of values that are not plain
        self.extend(max(0, self.size - tail_bytes))

    def bounds(self, pos: int) -> tuple[int, int]:
        start = self.data.rfind(b"\n", 0, pos) + 1
        end = self.data.find(b"\n", pos)
        return start, self.size if end < 0 else end

    def entry(self, start: int) -> dict | None:
        if start not in self.parsed:
            _, end = self.bounds(start)
            entry = parse_line(self.data[start:end])
            self.parsed[start] = entry
            if entry is not None:
                self.start_of[id(entry)] = start
        return self.parsed[start]

    def extend(self, pos: int) -> None:
        """Scan for `\\u` lines from the line holding `pos` up to where the scan already reached."""
        start = self.bounds(pos)[0] if pos < self.size else self.size
        if start >= self.region:
            return
        found, at = [], start
        while (i := self.data.find(ESCAPE, at, self.region)) >= 0:
            line, end = self.bounds(i)
            found.append(line)
            at = end + 1
        for line in found:
            e = self.entry(line)
            if e is None:
                continue
            uid = e.get("uuid")
            if isinstance(uid, str):
                self.escaped_owners.setdefault(uid, []).append(line)
                if uid in self.asked and self.asked[uid] != line:
                    self.stale = True
            if any(line not in seen and holds_tool_use(e, t)
                   for t, seen in self.asked_tools.items()):
                self.stale = True
        self.escaped = found + self.escaped
        self.region = start

    def covers(self, chain: list[dict]) -> bool:
        """Whether the answer walked to `chain` stands.

        True when every entry of `chain` lies in the scanned region. Otherwise the region is
        extended back to the oldest of them; True again when that found no line any lookup made
        so far would have used (the uuid check is run once more over what it did find), and False
        when it found one, so that the caller walks again.
        """
        oldest = min(self.start_of[id(e)] for e in chain)
        if oldest >= self.region:
            return True
        self.stale = False
        self.extend(oldest)
        if self.stale:
            return False
        self.check_unique_uuids()
        return True

    def _lines_naming(self, tool_use_id: str) -> set[int]:
        """The start of every line that can name that tool call id: each line spelling it plainly,
        and each `\\u` line scanned so far."""
        needle, starts = plain_tool_use_id(tool_use_id), set(self.escaped)
        if tool_use_id in self.plain_hits:
            starts.update(self.bounds(i)[0] for i in self.plain_hits[tool_use_id])
        else:
            pos = 0
            while (i := self.data.find(needle, pos)) >= 0:
                start, end = self.bounds(i)
                starts.add(start)
                pos = end + 1
        return starts

    def holders(self, tool_use_id: str) -> list[dict]:
        """Every entry holding that tool call, in file order."""
        starts = self._lines_naming(tool_use_id)
        self.asked_tools[tool_use_id] = starts
        return [e for s in sorted(starts)
                if (e := self.entry(s)) is not None and holds_tool_use(e, tool_use_id)]

    def naming(self, tool_use_id: str, test) -> list[dict]:
        """Every entry for which `test(entry, tool_use_id)` holds, in file order.

        For questions asked once the walk is final (`side_result`): unlike `holders`, nothing
        here can send the caller to walk again.
        """
        return [e for s in sorted(self._lines_naming(tool_use_id))
                if (e := self.entry(s)) is not None and test(e, tool_use_id)]

    def start(self, entry: dict) -> int | None:
        """Where `entry`'s line starts, for an entry this index parsed."""
        return self.start_of.get(id(entry))

    def _index_keys(self) -> set[str]:
        """Every plain `"uuid"` key's value, from one C-level scan (no per-match Python)."""
        if self.keys is None:
            raws = UUID_KEY_RE.findall(self.data)
            joined = b"".join(raws)
            if joined.isascii() and b"\\" not in joined:
                values = [r.decode("ascii") for r in raws]
            else:
                values = []
                for raw in raws:
                    value = _json_string(raw)
                    if value is None:
                        continue
                    values.append(value)
                    if raw != value.encode("utf-8", "surrogatepass"):
                        self.spelled.setdefault(value, []).append(raw)
            self.keys = set(values)
            if len(self.keys) != len(values):
                self.repeated = {v for v, n in Counter(values).items() if n > 1}
        return self.keys

    def _owns(self, start: int, uid: str) -> bool:
        e = self.entry(start)
        return e is not None and e.get("uuid") == uid

    def _needles(self, uid: str) -> list[bytes]:
        try:
            plain = [uid.encode("utf-8")]
        except UnicodeEncodeError:
            plain = []
        return plain + [r for r in dict.fromkeys(self.spelled.get(uid, ())) if r not in plain]

    def _plain_owner(self, uid: str, near: int, skip: int | None = None) -> int | None:
        """A line other than `skip` whose entry has uuid `uid`, looked for among the lines that
        spell it, back from `near` and then forward from it. None when there is none.

        Claude Code writes a parent before its child (no entry of the 2026-11-26 file came before
        its parent, and the furthest parent was 355,302 bytes back), so from the child's line
        this reads a few lines, not the file.
        """
        for needle in self._needles(uid):
            end = near
            while (i := self.data.rfind(needle, 0, end)) >= 0:
                start = self.bounds(i)[0]
                if start != skip and self._owns(start, uid):
                    return start
                end = start
            pos = near
            while (i := self.data.find(needle, pos)) >= 0:
                start, stop = self.bounds(i)
                if start != skip and self._owns(start, uid):
                    return start
                pos = stop + 1
        return None

    def _owners_of(self, uids: set[str]) -> dict[str, set[int]]:
        """Every owner line of each of `uids`: one more scan, made only when a key repeats."""
        out = {u: set(self.escaped_owners.get(u, ())) for u in uids}
        for m in UUID_KEY_RE.finditer(self.data):
            value = _json_string(m.group(1))
            if value in out:
                out[value].add(self.bounds(m.start())[0])
        return {u: {s for s in starts if self._owns(s, u)} for u, starts in out.items()}

    def check_unique_uuids(self) -> None:
        """Refuse a transcript in which an entry uuid occurs twice."""
        keys = self._index_keys()
        if self.repeated and any(len(o) > 1 for o in self._owners_of(self.repeated).values()):
            raise Refused(REPEATED_UUID)
        for uid, lines in self.escaped_owners.items():
            if len(lines) > 1:
                raise Refused(REPEATED_UUID)
            if uid not in keys or uid in self.repeated:
                continue
            # The file spells this uuid's key plainly exactly once. When that is not in this line,
            # the line holding it may be a second owner.
            line = lines[0]
            text = self.data[line:self.bounds(line)[1]]
            here = {_json_string(r) for r in UUID_KEY_RE.findall(text)}
            if uid not in here and self._plain_owner(uid, line, skip=line) is not None:
                raise Refused(REPEATED_UUID)

    def get(self, uid: object, child: dict | None = None) -> dict | None:
        """The entry with that uuid, looked for near `child`'s line; `check_unique_uuids` first."""
        if not isinstance(uid, str):
            return None
        if uid in self.escaped_owners:
            start = self.escaped_owners[uid][0]
        elif uid in self._index_keys():
            near = self.start_of.get(id(child), self.size) if child is not None else self.size
            start = self._plain_owner(uid, near)
        else:
            start = None
        self.asked[uid] = start
        return self.entry(start) if start is not None else None

    def newest(self, count: int) -> list[dict]:
        """The newest `count` entries with a uuid that are not on a sidechain, newest first."""
        out, end = [], len(self.data)
        while len(out) < count:
            start = self.data.rfind(b"\n", 0, end) + 1
            e = self.entry(start)
            if e is not None and isinstance(e.get("uuid"), str) and not e.get("isSidechain"):
                out.append(e)
            if start == 0:
                break
            end = start - 1
        return out


class Snapshot:
    """The transcript's bytes, kept current by reading only what was appended since last time.

    One `refresh` is one open and close of the file, as `Transcript.refresh` was. A file that
    shrank or was replaced is read again from its start.
    """

    def __init__(self, path: str) -> None:
        self.path = path
        self.identity: tuple[int, int] | None = None
        self.data = b""
        self.carriage = False
        self.scanned = 0
        self.hits: list[int] = []

    def refresh(self) -> None:
        with open(self.path, "rb") as fh:
            st = os.fstat(fh.fileno())
            identity = (st.st_dev, st.st_ino)
            if identity != self.identity or st.st_size < len(self.data):
                self.identity, self.data, self.carriage = identity, b"", False
                self.scanned, self.hits = 0, []
            fh.seek(len(self.data))
            more = fh.read()
        if more:
            self.data += more
            self.carriage = self.carriage or b"\r" in more

    def line(self, pos: int) -> bytes:
        """The line holding byte `pos`, with `\\r` ending a line too when the file has one."""
        ends = (b"\n", b"\r") if self.carriage else (b"\n",)
        start = max(self.data.rfind(e, 0, pos) for e in ends) + 1
        stops = [i for i in (self.data.find(e, pos) for e in ends) if i >= 0]
        return self.data[start:min(stops) if stops else len(self.data)]

    def holds(self, tool_use_id: str) -> bool:
        """Whether a line holding that tool call, spelled plainly, is on disk now."""
        needle = plain_tool_use_id(tool_use_id)
        pos = max(0, self.scanned - len(needle) + 1)
        while (i := self.data.find(needle, pos)) >= 0:
            self.hits.append(i)
            pos = i + 1
        self.scanned = len(self.data)
        for i in self.hits:
            entry = parse_line(self.line(i))
            if entry is not None and holds_tool_use(entry, tool_use_id):
                return True
        return False


class FileEvents:
    """inotify on one file, through libc: `wait(seconds)` is true once an event in `mask` arrives.

    Raises `OSError` when inotify is unavailable. Add the watch before the read it guards, so a
    write landing between the two still wakes the next `wait`.
    """

    def __init__(self, path: str, mask: int) -> None:
        libc = ctypes.CDLL(None, use_errno=True)
        self.fd = libc.inotify_init1(IN_NONBLOCK | IN_CLOEXEC)
        if self.fd < 0:
            raise OSError(ctypes.get_errno(), "inotify_init1")
        if libc.inotify_add_watch(self.fd, os.fsencode(path), mask) < 0:
            err = ctypes.get_errno()
            os.close(self.fd)
            raise OSError(err, "inotify_add_watch")

    def wait(self, seconds: float) -> bool:
        ready, _, _ = select.select([self.fd], [], [], max(0.0, seconds))
        if not ready:
            return False
        try:
            os.read(self.fd, 65536)  # drain, so the next wait blocks until a new event
        except BlockingIOError:
            pass
        return True

    def close(self) -> None:
        os.close(self.fd)

    def __enter__(self) -> FileEvents:
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()


def holds_tool_use(entry: dict, tool_use_id: str) -> bool:
    if entry.get("type") != "assistant":
        return False
    content = (entry.get("message") or {}).get("content")
    return isinstance(content, list) and any(
        isinstance(b, dict) and b.get("type") == "tool_use" and b.get("id") == tool_use_id
        for b in content
    )


def tool_result_blocks(entry: dict) -> list[dict]:
    """The tool_result blocks of a `type: user` entry (none for any other entry)."""
    if entry.get("type") != "user" or not isinstance(entry.get("message"), dict):
        return []
    content = entry["message"].get("content")
    if not isinstance(content, list):
        return []
    return [b for b in content if isinstance(b, dict) and b.get("type") == "tool_result"]


def holds_tool_result(entry: dict, tool_use_id: str) -> bool:
    return any(b.get("tool_use_id") == tool_use_id for b in tool_result_blocks(entry))


def message_id(entry: dict) -> str | None:
    """The API message id an assistant entry belongs to: one reply's blocks share it."""
    message = entry.get("message")
    mid = message.get("id") if isinstance(message, dict) else None
    return mid if isinstance(mid, str) and mid else None


def prompt_text(entry: dict) -> str | None:
    """The text of a genuine user prompt, or None when the entry is anything else.

    The user's own typing reaches the transcript in two shapes (point 2 of the module docstring):
    a `type: user` entry, and a `queued_command` attachment for a message typed while a turn was
    running (`queued_prompt_text`).
    """
    if entry.get("isMeta") or entry.get("isCompactSummary") or entry.get("isSidechain"):
        return None
    if entry.get("type") == "attachment":
        return queued_prompt_text(entry.get("attachment"))
    if entry.get("type") != "user":
        return None
    origin = entry.get("origin")
    if not isinstance(origin, dict) or origin.get("kind") != "human":
        return None
    if entry.get("promptSource") not in HUMAN_PROMPT_SOURCES:
        return None
    message = entry.get("message")
    return typed_text(message.get("content") if isinstance(message, dict) else None)


def queued_prompt_text(attachment: object) -> str | None:
    """The text of a message the user typed while a turn was running, or None.

    Claude Code writes no `type: user` entry for such a message. It logs a `queue-operation`
    `enqueue` when the user sends it and a `remove` when the running turn takes it, then puts it on
    the chain as an attachment `{"type": "queued_command", "commandMode": "prompt", "origin":
    {"kind": "human"}, "prompt": <text>}`. On 2026-11-08 (session 5f9be448) the user's
    `authorize 8bf1941e` reached the transcript only that way, and the push it paid for was refused
    against the older `authorize bd7bd1eb` before it.

    Only that attachment counts. A queue operation is off the chain, and an enqueued message can be
    removed without being delivered; the `last-prompt` entry written after it still named the older
    reply. The same attachment type carries other senders, told apart by these fields (measured
    over the 200 newest transcripts and subagent transcripts in this project): peer agents'
    messages are `commandMode: prompt` with `origin.kind == "peer"`, the coordinator's have
    `isMeta` and `origin.kind == "coordinator"`, and task notifications are `commandMode:
    task-notification`. All 54 with `origin.kind == "human"` were the user's typing.
    """
    if not isinstance(attachment, dict) or attachment.get("type") != "queued_command":
        return None
    if attachment.get("commandMode") != "prompt" or attachment.get("isMeta"):
        return None
    origin = attachment.get("origin")
    if not isinstance(origin, dict) or origin.get("kind") != "human":
        return None
    return typed_text(attachment.get("prompt"))


# Stands in for a block of a typed message that is not text, such as a pasted image (7 queued
# messages in this project's transcripts carry one). The message still ends the walk as the user's
# last one, and with this in its text no reply phrase can match it.
NON_TEXT_BLOCK = "\n[a block that is not text]"


def typed_text(content: object) -> str | None:
    """A typed message's text: a string, or its blocks' text joined. None for anything else."""
    if isinstance(content, str):
        return content
    if not isinstance(content, list) or not content:
        return None
    return "".join(b["text"] if isinstance(b, dict) and b.get("type") == "text"
                   and isinstance(b.get("text"), str) else NON_TEXT_BLOCK for b in content)


def last_prompt(path: str, tool_use_id: str, deadline: float) -> tuple[str, str]:
    """(message uuid, text) of the last genuine prompt on the chain ending at this tool call."""
    message_uuid, text, _chain = prompt_and_chain(path, tool_use_id, deadline)
    return message_uuid, text


def prompt_at_head(path: str) -> tuple[str, str]:
    """(uuid, text) of the last genuine prompt on the chain ending at the newest main-chain entry.

    For a reader whose own tool call is not on disk yet: in the main session Claude Code writes a
    call's tool_use line only after every PreToolUse hook has returned, and the pending call descends
    from the newest main-chain entry. The walk keeps `last_prompt`'s rules: only an entry
    `prompt_text` accepts counts, a compaction summary ends the walk unless it was made inside the
    turn of the prompt beyond it (`cross_compaction`), and a repeated uuid refuses.
    Moved here 2026-12-05 from `cupcake_tool_miss_report`, so every "last typed prompt" read of a
    tool call (tool_miss_report, task_stop_waiting_agent) comes from this module.
    """
    transcript = Transcript(path)
    transcript.refresh()
    entries = transcript.entries()
    by_uuid: dict[str, dict] = {}
    for e in entries:
        uid = e.get("uuid")
        if isinstance(uid, str):
            if uid in by_uuid:
                raise Refused("the transcript repeats an entry uuid, so it cannot be trusted")
            by_uuid[uid] = e
    node = next((e for e in reversed(entries)
                 if isinstance(e.get("uuid"), str) and not e.get("isSidechain")), None)
    lookup = _DictLookup(by_uuid)
    seen: set = set()
    chain: list[dict] = []
    crossed = False
    while node is not None:
        uid = node["uuid"]
        if uid in seen:
            break
        seen.add(uid)
        chain.append(node)
        text = prompt_text(node)
        if text is not None:
            if crossed:
                same_turn_or_refuse(node, chain, lookup, COMPACTED)
            return uid, text
        if node.get("type") == "user" and node.get("isCompactSummary"):
            # Crossed only inside the turn the compaction was made in (`cross_compaction`).
            node = cross_compaction(node, chain, seen, lookup)
            crossed = True
            continue
        parent = node.get("parentUuid")
        node = by_uuid.get(parent) if isinstance(parent, str) else None
    raise Refused("no message typed by the user precedes this tool call")


class _DictLookup:
    """A uuid -> entry dict read through `TranscriptIndex.get`'s signature (the child is unused)."""

    def __init__(self, by_uuid: dict[str, dict]) -> None:
        self.by_uuid = by_uuid

    def get(self, uid: object, child: dict | None = None) -> dict | None:
        return self.by_uuid.get(uid) if isinstance(uid, str) else None


def prompt_for_call(path: str, tool_use_id: str, deadline: float) -> tuple[str, str]:
    """The prompt a pending tool call answers: from its own line when that lands by `deadline`,
    else from the chain's head (`prompt_at_head`). Every refusal other than the line being missing
    stands."""
    try:
        return last_prompt(path, tool_use_id, deadline)
    except Refused as r:
        if "not in the transcript" not in r.reason:
            raise
    return prompt_at_head(path)


def prompt_and_chain(path: str, tool_use_id: str, deadline: float) -> tuple[str, str, list[dict]]:
    """`last_prompt`, plus every entry on the chain from this tool call back to that prompt."""
    message_uuid, text, chain, _index = prompt_chain_index(path, tool_use_id, deadline)
    return message_uuid, text, chain


def prompt_chain_index(path: str, tool_use_id: str,
                       deadline: float) -> tuple[str, str, list[dict], TranscriptIndex]:
    """`prompt_and_chain`, plus the index of the snapshot it was read from (`side_result`)."""
    # The tool_use line and the PreToolUse hook race: measured 2026-10-14 on Claude Code 2.1.281, a
    # subagent's lines landed 0.10-0.11 s after their `timestamp` while its hooks started within
    # 10 ms, and the main session can be later still. So a missing line is looked for in what gets
    # appended, on each inotify write, until `deadline` (one read without inotify); a line that never
    # arrives still denies. The wait looks for the plain spelling; holders are then counted over the
    # whole snapshot, every spelling included (`TranscriptIndex.holders`).
    #
    # The answer from the bytes on disk is worked out before the wait, not after it. In the main
    # session the line is never on disk while this hook runs, so every push waited the whole
    # `deadline` and only then started work that costs 1.4-1.5 s on a 256 MiB transcript when the
    # machine is loaded: 3.0 + 1.5 s ran past the signal's 4.5 s cap and the push was denied
    # (`test-push-authorization-signal.py`, "answers inside the signal's cap (the call's line
    # absent)", 2026-11-29). Now the wait and the work overlap, and the work is done again only
    # when bytes landed during the wait.
    plain_tool_use_id(tool_use_id)
    try:
        writes: FileEvents | None = FileEvents(path, IN_MODIFY)
    except OSError:
        writes = None
    early: tuple[tuple, tuple | Refused] | None = None  # (what it was read from, its answer)
    try:
        snapshot = Snapshot(path)
        snapshot.refresh()
        while (not snapshot.holds(tool_use_id) and writes is not None
               and time.monotonic() < deadline):
            if early is None:
                early = (_read_from(snapshot), _answer_or_refusal(snapshot, tool_use_id))
            if not writes.wait(deadline - time.monotonic()):
                break
            snapshot.refresh()
    finally:
        if writes is not None:
            writes.close()
    if early is not None and early[0] == _read_from(snapshot):
        answer = early[1]
    else:
        answer = _answer_or_refusal(snapshot, tool_use_id)
    if isinstance(answer, Refused):
        raise answer
    return answer


def _read_from(snapshot: Snapshot) -> tuple:
    """What an answer from `snapshot` was worked out from: the file, and how much of it."""
    return snapshot.identity, len(snapshot.data)


def _answer_or_refusal(snapshot: Snapshot,
                       tool_use_id: str) -> tuple[str, str, list[dict], TranscriptIndex] | Refused:
    """`prompt_chain_index`'s answer from the bytes `snapshot` holds now, or the refusal it raised."""
    index = TranscriptIndex(snapshot.data, carriage=snapshot.carriage,
                            plain_hits={tool_use_id: list(snapshot.hits)})
    try:
        while True:
            found = chain_in(index, tool_use_id)
            if index.covers(found[2]):
                return (*found, index)
    except Refused as r:
        return r


def chain_in(by_uuid: TranscriptIndex, tool_use_id: str) -> tuple[str, str, list[dict]]:
    """`prompt_and_chain`'s answer from one snapshot, read as far as the index has scanned."""
    holders = by_uuid.holders(tool_use_id)
    # The id is unknown to anyone until Claude Code writes it, so the first entry holding it is
    # Claude Code's. A second one can only be a copy appended by whoever read the first, and if it
    # were taken as the start it would carry its own forged parent onto the chain.
    if len(holders) > 1:
        raise Refused("the transcript holds this tool call more than once, so it cannot be trusted")
    by_uuid.check_unique_uuids()
    if holders:
        found = walk_back(holders[0], by_uuid)
        if found is None:
            raise Refused(NO_PROMPT)
        return found
    # In the main session the line is written only after the PreToolUse hooks return (2026-10-22),
    # so the chain is walked back from the newest entries, as `cupcake_commit_authorization.locate`
    # does, stepping over up to `HEAD_CANDIDATES` whose parent is not written yet.
    for head in by_uuid.newest(HEAD_CANDIDATES):
        found = walk_back(head, by_uuid)
        if found is not None:
            return found
    raise Refused("this tool call is not in the transcript, and its newest entries do not link back "
                  "to a message the user typed")


NO_PROMPT = "no message typed by the user precedes this tool call"

# How many newest entries the fallback walk may try when the walk from one runs into a parent the
# file does not hold yet: room for the few hook attachments a call could collect before its line.
HEAD_CANDIDATES = 16


def walk_back(start: dict, by_uuid) -> tuple[str, str, list[dict]] | None:
    """(uuid, text, chain) of the first genuine prompt back from `start`, the chain newest first.

    None when the walk reaches a parent the transcript does not hold yet. Raises Refused at a root,
    a loop or a compaction summary, where the conversation ends without one; at a root or a summary
    the refusal names an accepted `authorize <sha>` suggestion the walk passed (`suggestion_reason`).
    A summary made inside the turn the walk is in is crossed instead, and the prompt found beyond it
    counts only when it opened that turn (`cross_compaction`, `same_turn_or_refuse`); the chain then
    holds the entries on both sides of the compaction.
    """
    node, seen, chain, crossed = start, set(), [], False
    while True:
        uid = node.get("uuid")
        if uid in seen:
            raise Refused("the transcript's conversation chain loops, so it cannot be trusted")
        seen.add(uid)
        chain.append(node)
        text = prompt_text(node)
        if text is not None and isinstance(uid, str):
            if crossed:
                same_turn_or_refuse(node, chain, by_uuid, COMPACTED)
            return uid, text, chain
        if node.get("type") == "user" and node.get("isCompactSummary"):
            node = cross_compaction(node, chain, seen, by_uuid)
            if node is None:
                raise Refused(suggestion_reason(chain) or NO_PROMPT)
            crossed = True
            continue
        parent = node.get("parentUuid")
        if not isinstance(parent, str):
            raise Refused(suggestion_reason(chain) or NO_PROMPT)
        node = by_uuid.get(parent, node)
        if node is None:
            return None


# A compaction made inside a turn (measured over the 74 compactions in this project's 60 newest
# transcripts, session 1c016547 among them): Claude Code writes a root `system` entry with
# `subtype: compact_boundary`, no `parentUuid` and a `logicalParentUuid` naming the entry the
# conversation had reached, then a run of `attachment` entries (`compact_file_reference`,
# `instructions`, `session_context`, `date`), then the `isCompactSummary` user entry. The summary
# carries the `promptId` of the turn it was made in; every turn's opening entry (a typed prompt, a
# task notification, a peer message) and every tool result in it carry that turn's own `promptId`,
# while a `/compact` the user runs is a turn of its own with a new one. So a summary whose
# `promptId` is that of the typed prompt the walk reaches beyond it, with every entry carrying a
# `promptId` in between on the same turn, was made inside the turn that prompt opened, and the
# prompt is still the user's last message. Anything else -- a summary with no `promptId`, another
# turn in between, a `/compact`, a boundary of any other shape -- ends the walk, as every
# compaction did before (session 1c016547: the user's `authorize commit` opened a turn, the harness
# compacted at once, and the commit it paid for was refused as "no message typed by the user since
# the conversation was last compacted").
COMPACTED = ("no message typed by the user since the conversation was last compacted in an "
             "earlier turn")
COMPACTION_PREAMBLE_LIMIT = 256
TURN_LOOKBACK_LIMIT = 4096


def turn_of(entry: dict) -> str | None:
    """The `promptId` of the turn an entry was written in, when it carries one."""
    pid = entry.get("promptId")
    return pid if isinstance(pid, str) and pid else None


def chain_turns(chain: list[dict]) -> set[str]:
    return {t for e in chain if (t := turn_of(e)) is not None}


def cross_compaction(summary: dict, chain: list[dict], seen: set, by_uuid) -> dict | None:
    """The entry the conversation had reached before the compaction `summary` ends, when the walk
    may go on to it (the comment above), else None. The entries from the summary back to its
    boundary are added to `chain` and `seen`."""
    turn = turn_of(summary)
    if turn is None or chain_turns(chain) != {turn}:
        return None
    node = summary
    for _ in range(COMPACTION_PREAMBLE_LIMIT):
        parent = node.get("parentUuid")
        if not isinstance(parent, str):
            return None
        node = by_uuid.get(parent, node)
        if node is None or node.get("uuid") in seen:
            return None
        if node.get("type") == "system" and node.get("subtype") == "compact_boundary":
            logical = node.get("logicalParentUuid")
            if node.get("parentUuid") is not None or not isinstance(logical, str):
                return None
            seen.add(node.get("uuid"))
            chain.append(node)
            return by_uuid.get(logical, node)
        if node.get("type") != "attachment" or turn_of(node) not in (None, turn):
            return None
        seen.add(node.get("uuid"))
        chain.append(node)
    return None


def same_turn_or_refuse(prompt: dict, chain: list[dict], by_uuid, reason: str) -> None:
    """Refuse unless the walk that crossed a compaction found a prompt of the summary's turn.

    A `type: user` prompt carries its turn's `promptId`. A message typed while a turn ran reaches
    the chain as a `queued_command` attachment with none (50 of 50 measured), so its turn is that of
    the nearest older entry carrying one; those entries are added to `chain`, so that
    `TranscriptIndex.covers` judges them too.
    """
    own = turn_of(prompt)
    if own is None and prompt.get("type") == "attachment":
        node, seen = prompt, {prompt.get("uuid")}
        for _ in range(TURN_LOOKBACK_LIMIT):
            parent = node.get("parentUuid")
            if not isinstance(parent, str):
                break
            node = by_uuid.get(parent, node)
            if node is None or node.get("uuid") in seen:
                break
            seen.add(node.get("uuid"))
            chain.append(node)
            own = turn_of(node)
            if own is not None:
                break
    if own is None or chain_turns(chain) != {own}:
        raise Refused(reason)


def suggestion_reason(chain: list[dict]) -> str | None:
    """The refusal naming an accepted `authorize <sha>` suggestion on `chain`, or None.

    `suggestion_accepted` is refused on purpose (point 2 of the module docstring), but a refusal
    that does not say so leaves the user unable to tell that typing the same phrase would have
    worked. The commit reader names its suggestion the same way (session 5ec7b779, 2026-11-11, where
    a refusal after a compaction said only that nothing had been typed).
    """
    for e in chain:
        origin = e.get("origin")
        if (e.get("type") == "user" and isinstance(origin, dict) and origin.get("kind") == "human"
                and e.get("promptSource") == "suggestion_accepted"):
            content = (e.get("message") or {}).get("content") if isinstance(e.get("message"), dict) else None
            if isinstance(content, list) and content and all(
                    isinstance(b, dict) and b.get("type") == "text" and isinstance(b.get("text"), str)
                    for b in content):
                content = "".join(b["text"] for b in content)
            text = content.strip() if isinstance(content, str) else ""
            if AUTH_RE.fullmatch(text):
                return (f"the user's `{text}` was an accepted prompt suggestion, text the model wrote "
                        "and the user only sent, and only a reply the user typed counts")
    return None


# --- one push per authorization ----------------------------------------------------------------

# `toolDenialKind` values for a call refused before it ran. Measured 2026-12-04 over all 304
# transcripts and subagent transcripts in this project: `permission-rule` (870, a hook or a
# permission rule), `user-rejected` (10, the user's no at the prompt), `automode-blocked` (9, "Permission
# for this action was denied by the Claude Code auto mode classifier") and `automode-unavailable` (3,
# "The server-side auto mode classifier gave no verdict for Bash ... Issue the Bash call again"):
# each is a permission decision, made before the call starts. Not `cancelled` (3, "The user doesn't
# want to take this action right now"): an interrupt can land on a push already running.
NOT_RUN_DENIAL_KINDS = {"permission-rule", "user-rejected", "automode-blocked", "automode-unavailable"}


def tool_result(chain: list[dict], tool_use_id: str,
                index: TranscriptIndex | None = None) -> tuple[int, dict] | None:
    """(position in `chain`, entry) of the result Claude Code wrote for that call, or None.

    The result is read from the chain when it is there. Otherwise, given the `index` the chain was
    walked in, a result off the chain counts when `side_result` can vouch for it; the position is
    then that of the chain entry that vouches for it, and every chain entry before that position is
    newer than the result.
    """
    if any(holds_tool_use(e, tool_use_id) for e in chain):
        for i, e in enumerate(chain):
            if holds_tool_result(e, tool_use_id):
                return i, e
    return side_result(index, chain, tool_use_id) if index is not None else None


def side_result(index: TranscriptIndex, chain: list[dict], tool_use_id: str) -> tuple[int, dict] | None:
    """(position of the boundary in `chain`, entry) of a parallel call's result off the chain.

    When one reply holds several tool calls, Claude Code writes their `tool_use` entries one after
    another, each the parent of the next, then each call's result as a child of its own `tool_use`
    entry, in the order the calls end; the conversation goes on from the result written last. So
    the chain passes the batch's `tool_use` entries up to the call that ended last, then its result,
    and the other results, with any `tool_use` entry after that call's, hang off it. Measured
    2026-12-04 over all 304 transcripts in this project: every one of 56,411 results is the child of
    its own `tool_use` entry, and in each of 5,762 batches whose conversation went on, no result of
    the batch lies in the file after the batch's result on the chain (in 203 of them the call that
    ended last was not the batch's last, which put later `tool_use` entries off the chain too).

    That result on the chain is the boundary. Every result Claude Code wrote for the batch lies
    before it, so the call's own result is there when the boundary is. The off-chain result counts
    when the call's `tool_use` entry is the only one in the file, its reply is on the chain, the
    chain entry after that reply's newest chain entry is a result of the batch (the boundary), and
    exactly one entry in the whole file holds a result for the call: it lies between the call's
    `tool_use` entry and the boundary, and is that entry's child. A result anyone else appended can
    only add a second one, which leaves the outcome unknown, or lie after the boundary, which
    leaves it unknown too. Without the boundary on the chain (this call is in the same reply, or the
    reply's results are not all written) nothing off the chain is read.

    2026-12-04, session 6e062273: three Bash calls in one reply, the middle one a push this signal
    had admitted; Claude Code refused it before it ran (`automode-unavailable`), its result hung off
    its own `tool_use` entry, and the retry was refused as held "by another push whose outcome is not
    in the transcript yet".
    """
    uses = index.naming(tool_use_id, holds_tool_use)
    if len(uses) != 1:
        return None
    use = uses[0]
    reply = message_id(use)
    if reply is None:
        return None
    newest = next((i for i, e in enumerate(chain)
                   if e.get("type") == "assistant" and message_id(e) == reply), None)
    if not newest:  # the reply is not on the chain, or nothing on the chain is newer than it
        return None
    boundary = chain[newest - 1]
    batch = [b.get("id") for b in (chain[newest].get("message") or {}).get("content") or []
             if isinstance(b, dict) and b.get("type") == "tool_use"]
    if not any(isinstance(t, str) and holds_tool_result(boundary, t) for t in batch):
        return None
    use_at, boundary_at = index.start(use), index.start(boundary)
    if use_at is None or boundary_at is None or use_at < index.region:
        return None
    results = index.naming(tool_use_id, holds_tool_result)
    if len(results) != 1:
        return None
    result = results[0]
    at = index.start(result)
    if at is None or not use_at < at < boundary_at or result.get("parentUuid") != use.get("uuid"):
        return None
    return newest - 1, result


def call_outcome(chain: list[dict], tool_use_id: str,
                 index: TranscriptIndex | None = None) -> bool | None:
    """Whether `tool_use_id` ran, read from the result Claude Code wrote for it (`tool_result`).

    True: it ran (it has a result that is not a refusal). False: Claude Code refused it before it
    ran. None: no result Claude Code wrote can be found yet -- still running, or issued in parallel
    with this one -- which the caller treats as having run. A refusal appended to the transcript by
    anyone but Claude Code is never read (point 1 of the module docstring; `side_result` says why
    that holds for a result off the chain).
    """
    found = tool_result(chain, tool_use_id, index)
    if found is None:
        return None
    _, entry = found
    results = tool_result_blocks(entry)
    # `toolDenialKind` belongs to the entry, so it can only describe a result that is alone.
    refused = (len(results) == 1 and results[0].get("is_error") is True
               and entry.get("toolDenialKind") in NOT_RUN_DENIAL_KINDS)
    return not refused


COMMIT_PHRASE = "authorize commit"


def authorization_lines(text: str) -> tuple[list[str], bool] | None:
    """(the lowercase shas, whether a commit is authorized) a message names, or None when the
    message is not only authorization phrases.

    Every non-blank line, trimmed, must be `authorize <sha>` or `authorize commit` on its own
    (user directive: "accept messages that only contain authorization messages"). A paste of two
    `authorize <sha>` lines and one `authorize commit` line was refused by both readers, each of
    which accepted only its own phrase. Any other text, anywhere, makes the whole message
    authorize nothing. A message that is one paste and nothing else is judged by what was pasted:
    Claude Code stores it wrapped in a `<pasted_content>` tag pair whose ids match. Each distinct
    sha pays for one push of a tip it starts; `authorize commit` pays for one commit
    (`cupcake_commit_authorization`: one landed commit per message), however often it repeats.
    """
    text = text.strip()
    pasted = PASTE_RE.fullmatch(text)
    if pasted:
        text = pasted.group(2)
    shas: list[str] = []
    commit = False
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        if line == COMMIT_PHRASE:
            commit = True
            continue
        m = AUTH_RE.fullmatch(line)
        if m is None:
            return None
        if m.group(1).lower() not in shas:
            shas.append(m.group(1).lower())
    if not shas and not commit:
        return None
    return shas, commit


def authorized_shas(text: str) -> list[str] | None:
    """The lowercase shas a message authorizes, in order, or None when it is not only phrases or
    names no sha (`authorization_lines`)."""
    found = authorization_lines(text)
    return (found[0] or None) if found else None


def authorizes_commit(text: str) -> bool:
    """The message is only authorization phrases, and one of them is `authorize commit`."""
    found = authorization_lines(text)
    return bool(found and found[1])


def same_authorization(rec: dict, message_uuid: str, sha: str) -> bool:
    """`rec` holds this message's authorization of `sha`. A record from before a message could
    carry several phrases has no `sha`, and its message carried only one."""
    return rec.get("message_uuid") == message_uuid and rec.get("sha", sha) == sha


def spend(message_uuid: str, tool_use_id: str, branch: str, tip: str,
          ran=lambda _tool_use_id: True, sha: str | None = None) -> str | None:
    """Record the spend; None when this push may go, else the reason it may not.

    A spend is recorded at PreToolUse, before the push runs, so that two pushes can never both
    hold one authorization. But a PreToolUse spend also lands for a push that another policy then
    denies (2026-10-20: the runtime-evidence guard denied `toolu_012cvxhZQpvkTq2UtRzsQwVy` after
    this signal had spent the user's authorization on it, and the user had to type it again). So
    the last record for a message names the call currently holding it, and a different call may
    take it over only when `ran(holder)` is False, meaning Claude Code recorded the holder as
    refused before it ran. A holder that ran, or whose outcome is not known yet, keeps it: one
    authorization still pays for exactly one push that ran. With several phrases in one message,
    each `sha` is its own authorization.
    """
    sha = sha or tip
    STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
    with open(STATE_FILE, "a+", encoding="utf-8") as fh:
        fcntl.flock(fh, fcntl.LOCK_EX)
        fh.seek(0)
        holders: list[str] = []
        refunded = False
        for line in fh:
            try:
                rec = json.loads(line)
            except ValueError:
                continue
            if isinstance(rec, dict) and same_authorization(rec, message_uuid, sha):
                holders.append(rec.get("tool_use_id"))
                refunded = bool(rec.get("refunded"))
        record = {"message_uuid": message_uuid, "sha": sha, "tool_use_id": tool_use_id,
                  "branch": branch, "tip": tip, "at": time.time()}
        if holders:
            holder = holders[-1]
            if holder == tool_use_id:
                return None  # the same call evaluated again, by a second hook
            if refunded:
                # The pre-push hook refused the holder's push for a precondition the agent can
                # clear (game running, dirty tree, ...) before any gate judged the content, and
                # recorded that with `scripts/er-pre-push-clear.py refund`. Nothing reached the
                # remote, so the reply is still the user's one push of this tip.
                record["replaces"] = holder
                fh.seek(0, os.SEEK_END)
                fh.write(json.dumps(record) + "\n")
                return None
            if tool_use_id in holders:
                return "that authorization has moved on from this tool call to a later one"
            outcome = ran(holder) if isinstance(holder, str) else True
            if outcome is None:
                return ("that authorization is held by another push whose outcome is not in the "
                        "transcript yet")
            if outcome:
                return "that authorization was already spent on another push"
            record["replaces"] = holder
        fh.seek(0, os.SEEK_END)
        fh.write(json.dumps(record) + "\n")
        return None


# --- the decision ------------------------------------------------------------------------------

def branch_tip(repo: str, branch: str) -> str | None:
    tip = git(["rev-parse", "--verify", "--quiet", f"refs/heads/{branch}^{{commit}}"], repo)
    return tip if tip and re.fullmatch(r"[0-9a-f]{40}", tip) else None


def decide(event: dict, started: float) -> None:
    tool_input = event.get("tool_input") if isinstance(event.get("tool_input"), dict) else {}
    command = tool_input.get("command") if isinstance(tool_input.get("command"), str) else ""
    if "push" not in command:
        return
    if event.get("agent_id"):
        raise Refused("only the main session can push on the user's authorization, never a subagent")
    cwd = event.get("cwd") if isinstance(event.get("cwd"), str) else os.getcwd()
    repo, _remote, branch = parse_push(command.strip(), cwd)
    tip = branch_tip(repo, branch)
    if tip is None:
        raise Refused(f"no local branch `{branch}` in {repo}", branch)
    path, tool_use_id = event.get("transcript_path"), event.get("tool_use_id")
    if not isinstance(path, str) or not os.path.isfile(path):
        raise Refused("the session transcript is not readable", branch, tip)
    if not isinstance(tool_use_id, str) or not tool_use_id:
        raise Refused("the event names no tool call", branch, tip)
    try:
        message_uuid, text, chain, index = prompt_chain_index(path, tool_use_id,
                                                              started + LOCATE_DEADLINE_SECONDS)
    except Refused as r:
        raise Refused(r.reason, branch, tip)
    # Read the tip again: the transcript step may have waited seconds, and the tip compared with
    # the authorization must be the one the push is about to send, not the one from before.
    tip = branch_tip(repo, branch)
    if tip is None:
        raise Refused(f"no local branch `{branch}` in {repo}", branch)
    shas = authorized_shas(text)
    if shas is None:
        reason = suggestion_reason(chain) or (
            "the user's last message authorizes a commit but no push" if authorizes_commit(text)
            else "the user's last message is not an authorization")
        raise Refused(reason, branch, tip)
    sha = next((s for s in shas if tip.startswith(s)), None)
    if sha is None:
        which = "which is not" if len(shas) == 1 else "none of which is"
        raise Refused(f"the user authorized {', '.join(shas)}, {which} the tip of `{branch}`",
                      branch, tip)
    refusal = spend(message_uuid, tool_use_id, branch, tip,
                    ran=lambda holder: call_outcome(chain, holder, index), sha=sha)
    if refusal is not None:
        raise Refused(refusal, branch, tip)
    emit("AUTHORIZED", branch, tip, message_uuid)


def main() -> int:
    started = time.monotonic()
    try:
        event = json.loads(sys.stdin.read() or "{}")
    except ValueError:
        return 0
    if not isinstance(event, dict):
        return 0
    try:
        decide(event, started)
    except Refused as r:
        emit("DENIED", r.branch, r.tip, r.reason)
    except Exception as exc:  # noqa: BLE001 -- any failure must deny, and say so
        emit("DENIED", None, None, f"the authorization reader failed: {type(exc).__name__}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
