#!/usr/bin/env python3
"""One definition of "what did the last assistant turn actually do", shared by the Stop-hook signals.

Every `.cupcake/signals/last_assistant_*.sh` that has to answer "did that turn do real work, or did it
just talk?" used to answer it with its own private copy of the same code. Two copies are two rules:
they drift, and then two guards disagree about the same turn. This module is the single owner --
`.cupcake/signals/last_assistant_idle_hold.sh` and `.cupcake/signals/last_assistant_unexecuted_promise.sh`
both import it, so a fix to the peek-command list or the blocked-on-user phrasing lands in both at once.

What lives here (and nowhere else):
  * transcript discovery         -- `hook_transcript`: the hook event's own transcript, never the
                                    newest file in the project directory
  * turn bucketing               -- `split_turns`; a turn is bounded by real user prompts, and a
                                    tool-result carrier "user" event does not split one
  * substantive work vs peeking  -- `bash_is_status_peek`, `Turn.work`
  * blocked-on-the-user prose    -- `USER_WAIT_RE`, `blocked_on_user`; a reply phrase handed on a
                                    line of its own (`HANDED_REPLY_LINE_RE`, `hands_reply_phrase`)
  * live background work         -- `live_background_work`: a backgrounded Bash or an async Agent
                                    launch that has not reported back yet, and whether the current
                                    turn is the one that started it
  * subagents left open          -- `finished_open_agents`: a subagent the main session launched
                                    or Workflow run that finished and was not closed with TaskStop;
                                    every agent's state, waiting ones included, is `subagent_states`,
                                    and every workflow run's is `workflow_states`
  * where a paragraph starts     -- `prose_paragraphs`, and `Turn.text_runs`, the contiguous prose
                                    runs a length rule must measure instead of the whole turn
  * replay of past transcripts   -- `closing_messages`, `replay_closings`: every closing message a
                                    Stop classifier's `--replay` judges, chosen the way its signal
                                    chooses the turn
  * reading a transcript         -- `load_events` (whole, or only the lines a pattern finds, or only
                                    its tail), `load_needle_events`, `last_text_turn_from_end`
  * quoting and sentences        -- `scrub`, `sentence_span`, `clause`, `sentences`, `prompt_text`:
                                    the prose helpers several signals and classifiers shared as
                                    private copies; `--selftest` pins them

Signal-specific prose classification (which phrases are banned, how long is too long) stays in the
individual signal: that is the part each guard genuinely owns.

Import contract: every consumer must fail open (emit nothing) if this module cannot be imported, so a
missing/renamed file can never wedge a session.
"""
from __future__ import annotations

import functools
import json
import mmap
import os
import re
from dataclasses import dataclass, field


# --- transcript discovery ---------------------------------------------------------------------

def hook_transcript(raw_event: str | None = None) -> str | None:
    """The transcript of the session whose hook is running, or None.

    Taken only from the hook event cupcake writes to the signal's stdin, which each signal stashes
    in `CUPCAKE_SIGNAL_EVENT` before its python runs: the event's `transcript_path`, else
    `<session_id>.jsonl` in the project's transcript directory. Nothing else.

    This replaced `latest_transcript`, which returned the newest `*.jsonl` by mtime in the project
    directory. With two sessions open in the same repo that is whichever one wrote last, so a Stop
    guard judged the other session's closing message. Measured 2026-10-20: session f159d78f was
    halted by `no_unexecuted_promise` quoting "I'm building the er-seamless-bugfixes DLL at that
    commit ...", a sentence that exists only in the concurrent session bd9e64a1. No event, an
    unparseable one, or one naming no transcript that exists returns None, and every signal treats
    None as "say nothing": a guard that cannot tell whose turn it is must not halt anyone's.
    """
    raw = os.environ.get("CUPCAKE_SIGNAL_EVENT", "") if raw_event is None else raw_event
    if not raw or not raw.strip():
        return None
    try:
        event = json.loads(raw)
    except ValueError:
        return None
    if not isinstance(event, dict):
        return None
    cand = event.get("transcript_path")
    if isinstance(cand, str) and cand and os.path.isfile(cand):
        return cand
    sid = event.get("session_id")
    if isinstance(sid, str) and re.fullmatch(r"[A-Za-z0-9_-]+", sid):
        cwd = event.get("cwd") if isinstance(event.get("cwd"), str) else None
        cwd = cwd or os.environ.get("CLAUDE_PROJECT_DIR") or os.getcwd()
        tdir = os.path.join(os.path.expanduser("~/.claude/projects"), cwd.replace("/", "-"))
        cand = os.path.join(tdir, f"{sid}.jsonl")
        if os.path.isfile(cand):
            return cand
    return None


# Events about API requests, not the conversation. An `api-request-blob` copies a message already
# logged, after its tool_result, so a file-order scan would see the tool call made twice (measured
# 2026-10-30 on harness 2.1.306).
REPLAY_EVENT_TYPES = ("api-request-blob", "api-request-shape")


#: The harness's request copies name their type near the start of the line; none is a conversation
#: event (`REPLAY_EVENT_TYPES`). A filtered read drops them before parsing.
REQUEST_COPY_RE = re.compile(rb'"type":\s*"api-request')


def load_events(path: str, line_re: re.Pattern | None = None, tail: int = 0) -> list[dict]:
    """Parse a transcript into events, skipping unparseable lines and the harness's request copies
    (`REPLAY_EVENT_TYPES`). Returns [] on any read error.

    `line_re` (a bytes pattern) parses only the lines it finds, and `tail` only the last `tail`
    bytes, the partial first line dropped; either one also skips a line whose first 300 bytes name
    a request copy (`REQUEST_COPY_RE`) without parsing it. Those two were
    `cupcake_session_tasks.read_events` until 2026-12-05, and they read the file as that did: in
    bytes, split at newlines only, a line that is not UTF-8 dropped. The whole read is text with
    universal newlines and UTF-8 replacement, which `last_text_turn_from_end` matches line for line
    (scripts/test-turn-scan-from-end.py), so the two ways are kept apart rather than merged.
    """
    if line_re is not None or tail:
        return _load_filtered(path, line_re, tail)
    events: list[dict] = []
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                line = line.strip()
                if not line:
                    continue
                try:
                    ev = json.loads(line)
                except ValueError:
                    continue
                if isinstance(ev, dict) and ev.get("type") not in REPLAY_EVENT_TYPES:
                    events.append(ev)
    except OSError:
        return []
    return events


def _load_filtered(path: str, line_re: re.Pattern | None, tail: int) -> list[dict]:
    out: list[dict] = []
    try:
        fh = open(path, "rb")
    except OSError:
        return out
    with fh:
        if tail:
            size = fh.seek(0, os.SEEK_END)
            fh.seek(max(0, size - tail))
            if size > tail:
                fh.readline()
        for raw in fh:
            if line_re is not None and not line_re.search(raw):
                continue
            if REQUEST_COPY_RE.search(raw, 0, 300):
                continue
            try:
                ev = json.loads(raw)
            except ValueError:
                continue
            if isinstance(ev, dict) and ev.get("type") not in REPLAY_EVENT_TYPES:
                out.append(ev)
    return out


#: The size from which `load_needle_events` searches the whole file instead of each line.
NEEDLE_SEARCH_MIN_BYTES = 4 << 20


@functools.lru_cache(maxsize=None)
def _needle_re(needles: tuple[bytes, ...]) -> re.Pattern:
    return re.compile(b"|".join(re.escape(n) for n in needles))


def load_needle_events(path: str, needles: tuple[bytes, ...]) -> list[dict]:
    """`load_events(path, <a regex of needles' alternation>)`, found by searching the whole file for
    each needle instead of running the regex over every line (`cupcake_session_tasks`'s
    `read_needle_events` until 2026-12-05).

    Python's `re` tries each alternative at each position, so the per-line search of
    `AGENT_LINE_RE` cost 0.84 s over session 9853a628's 74.8 MB, against 0.27 s for one `find` pass
    per needle (measured 2026-12-02). Below `NEEDLE_SEARCH_MIN_BYTES` the per-line regex is the
    faster one (300 transcripts under 2 MB: 3.2 s by regex, 4.0 s by needle), so a small file is read
    that way. A needle holds no newline, so a hit lies inside one line, and the lines come back in
    file order. [] when the file cannot be read."""
    try:
        fh = open(path, "rb")
    except OSError:
        return []
    with fh:
        try:
            size = os.fstat(fh.fileno()).st_size
            if size == 0:
                return []
            if size < NEEDLE_SEARCH_MIN_BYTES:
                return load_events(path, _needle_re(needles))
            buf = mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ)
        except (OSError, ValueError):
            return []
    with buf:
        starts: set[int] = set()
        for needle in needles:
            i = buf.find(needle)
            while i >= 0:
                starts.add(buf.rfind(b"\n", 0, i) + 1)
                end = buf.find(b"\n", i)
                if end < 0:
                    break
                i = buf.find(needle, end + 1)
        out: list[dict] = []
        for start in sorted(starts):
            end = buf.find(b"\n", start)
            raw = buf[start:] if end < 0 else buf[start:end + 1]
            if REQUEST_COPY_RE.search(raw, 0, 300):
                continue
            try:
                ev = json.loads(raw)
            except ValueError:
                continue
            if isinstance(ev, dict) and ev.get("type") not in REPLAY_EVENT_TYPES:
                out.append(ev)
    return out


# --- reading a transcript from its end ----------------------------------------------------------
#
# A signal that judges only the last turn that said something does not need the rest of the file.
# Measured 2026-12-02 on session 9853a628 (74.8 MB, 620 prompts): `load_events` took 0.45 s, and the
# last three prompts lay 0.4 MB, 0.31 MB and 0.2 MB from the end. Four UserPromptSubmit signals each
# parsed the whole file for that one turn, at once, on every prompt. `last_text_turn_from_end` reads
# backwards one turn at a time and stops at the first that said something.

#: How much `reverse_lines` reads per step.
REVERSE_CHUNK = 1 << 20


def reverse_lines(path: str, chunk: int = REVERSE_CHUNK):
    """The lines `open(path, encoding="utf-8", errors="replace")` iterates, last to first, without
    their line endings.

    The file is split at b"\\n" and each physical line decoded on its own: "\\n" and "\\r" never sit
    inside a UTF-8 sequence, so a bad sequence decodes to the same replacement either way. Text mode
    also ends a line at a lone "\\r" and folds "\\r\\n", so each physical line is split there too.
    Only the bytes present when the read starts are read. Raises OSError as `open` does."""
    with open(path, "rb") as fh:
        end = fh.seek(0, os.SEEK_END)
        carry = b""
        pos = end
        while pos > 0:
            step = min(chunk, pos)
            pos -= step
            fh.seek(pos)
            block = fh.read(step) + carry
            parts = block.split(b"\n")
            # parts[0] may continue in the previous block; keep it unless the file starts here.
            carry = parts[0]
            for raw in reversed(parts[1:]):
                yield from _text_lines_reversed(raw)
        yield from _text_lines_reversed(carry)


def _text_lines_reversed(raw: bytes):
    text = raw.decode("utf-8", errors="replace")
    pieces = text.split("\r")
    if len(pieces) > 1 and pieces[-1] == "":
        pieces.pop()  # "\r\n": the "\r" ended the line, it does not start another
    return reversed(pieces)


def turn_events_from_end(path: str):
    """Each turn's events, the last turn first, as `split_turns` buckets them: the events after a
    real user prompt up to the next one, in file order, and last of all the events before the first
    prompt. Lines are parsed as `load_events` parses them. Yields nothing when the file cannot be
    read."""
    bucket: list[dict] = []
    try:
        for line in reverse_lines(path):
            line = line.strip()
            if not line:
                continue
            try:
                ev = json.loads(line)
            except ValueError:
                continue
            if not isinstance(ev, dict) or ev.get("type") in REPLAY_EVENT_TYPES:
                continue
            if is_real_user_prompt(ev):
                bucket.reverse()
                yield bucket
                bucket = []
            else:
                bucket.append(ev)
    except OSError:
        return
    bucket.reverse()
    yield bucket


def last_text_turn_from_end(path: str) -> Turn | None:
    """`last_text_turn(split_turns(load_events(path)))`, reading only as far back as that turn's
    opening prompt."""
    for events in turn_events_from_end(path):
        turn = Turn()
        for ev in events:
            _add_to_turn(turn, ev)
        if turn.texts:
            return turn
    return None


# --- turn bucketing ---------------------------------------------------------------------------

def is_real_user_prompt(ev: dict) -> bool:
    """A genuine user prompt starts a new turn. Tool-result 'user' events do not (they are the harness
    handing tool output back mid-turn), so they must not split the assistant turn."""
    if ev.get("type") != "user":
        return False
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content.strip() != ""
    if isinstance(content, list):
        for block in content:
            if isinstance(block, dict) and block.get("type") == "tool_result":
                return False  # tool-result carrier, not a prompt
        return True
    return False


def assistant_text(ev: dict) -> str:
    """All text blocks of one assistant event, joined."""
    out = []
    for block in ev.get("message", {}).get("content", []) or []:
        if isinstance(block, dict) and block.get("type") == "text" and block.get("text"):
            out.append(block["text"])
    return "\n".join(out)


# Command names that make a Bash call a mere "status peek" (looking at a log/output), not real work.
PEEK_CMDS = {"tail", "cat", "head", "wc", "grep", "ls", "echo", "less", "more"}


def bash_is_status_peek(cmd) -> bool:
    """True when every command in the (possibly piped/chained) Bash invocation is a peek command.
    Any non-peek command (cargo, python, bd remember, a build, ...) makes the call substantive."""
    if not isinstance(cmd, str) or not cmd.strip():
        return False  # empty command -> not a peek (but also handled as non-substantive by caller)
    # Strip quoted spans so a quoted pipe/pattern (grep "a|b") does not desync the segment split.
    stripped = re.sub(r'"[^"]*"', " ", cmd)
    stripped = re.sub(r"'[^']*'", " ", stripped)
    segments = re.split(r"\|\||&&|[|;\n]", stripped)
    names = []
    for seg in segments:
        toks = seg.strip().split()
        i = 0
        while i < len(toks) and re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", toks[i]):
            i += 1  # skip leading FOO=bar env assignments
        if i < len(toks):
            names.append(toks[i].split("/")[-1])  # basename of the command
    if not names:
        return False
    return all(n in PEEK_CMDS for n in names)


# Tool names that change something on disk / spawn real work, as opposed to reading state.
SUBSTANTIVE_TOOLS = ("Edit", "Write", "Agent", "Task")


def block_is_substantive(block: dict) -> bool:
    """A single tool_use block that constitutes real work: an Edit/Write/Agent, or a Bash call that is
    not a pure status/log peek."""
    if not isinstance(block, dict) or block.get("type") != "tool_use":
        return False
    name = block.get("name")
    if name in SUBSTANTIVE_TOOLS:
        return True
    if name == "Bash":
        cmd = (block.get("input") or {}).get("command", "")
        return isinstance(cmd, str) and bool(cmd.strip()) and not bash_is_status_peek(cmd)
    return False


@dataclass
class Turn:
    """One assistant turn: its text blocks and tool_use blocks, in order.

    `blocks` is the ordered stream, each entry ("text", str) or ("tool", block-dict). Order is what
    lets a caller ask the question that separates a kept promise from a broken one: was there a tool
    call after the sentence that promised one?
    """

    blocks: list[tuple] = field(default_factory=list)

    @property
    def texts(self) -> list[str]:
        return [b[1] for b in self.blocks if b[0] == "text"]

    @property
    def text(self) -> str:
        """The turn's prose. Identical to joining each event's `assistant_text` with a newline."""
        return "\n".join(self.texts)

    @property
    def work(self) -> bool:
        return any(b[0] == "tool" and block_is_substantive(b[1]) for b in self.blocks)

    @property
    def text_runs(self) -> list[str]:
        """The turn's prose split into contiguous runs -- consecutive text blocks with no tool call
        between them.

        This is the unit a length rule has to measure, and measuring the whole turn instead is what
        made the old wall-of-text guard fire on work it should never have touched. A tool-heavy turn
        emits a one-line preamble before each call ("Now the disassembly.", "Reading the policy.");
        eleven of those are eleven runs of one line, not an eleven-paragraph wall, and the user reads
        them one at a time interleaved with tool activity. Summing them scored that turn identical to
        an eleven-paragraph essay.
        """
        runs: list[str] = []
        current: list[str] = []
        for kind, value in self.blocks:
            if kind == "text":
                current.append(value)
            elif current:
                runs.append("\n\n".join(current))
                current = []
        if current:
            runs.append("\n\n".join(current))
        return runs

    @property
    def last_text_index(self) -> int:
        for i in range(len(self.blocks) - 1, -1, -1):
            if self.blocks[i][0] == "text":
                return i
        return -1

    def tool_after(self, index: int) -> bool:
        """Any tool_use block after `index` -- i.e. the turn kept going after that prose."""
        return any(b[0] == "tool" for b in self.blocks[index + 1:])

    def tools(self, name: str | None = None) -> list[dict]:
        out = [b[1] for b in self.blocks if b[0] == "tool"]
        if name is not None:
            out = [b for b in out if b.get("name") == name]
        return out


def split_turns(events: list[dict]) -> list[Turn]:
    """Bucket events into turns delimited by real user prompts."""
    turns = [Turn()]
    for ev in events:
        if is_real_user_prompt(ev):
            turns.append(Turn())
            continue
        _add_to_turn(turns[-1], ev)
    return turns


def _add_to_turn(turn: Turn, ev: dict) -> None:
    """An event's prose and tool calls, appended to `turn`; anything but an assistant event adds
    nothing. Shared by `split_turns` and `last_text_turn_from_end`."""
    if ev.get("type") != "assistant":
        return
    for block in ev.get("message", {}).get("content", []) or []:
        if not isinstance(block, dict):
            continue
        if block.get("type") == "text" and block.get("text"):
            turn.blocks.append(("text", block["text"]))
        elif block.get("type") == "tool_use":
            turn.blocks.append(("tool", block))


def last_text_turn(turns: list[Turn]) -> Turn | None:
    """The last turn that actually said something -- the turn whose end the Stop hook is judging."""
    for turn in reversed(turns):
        if turn.texts:
            return turn
    return None


# --- a Stop loop answered with a blank reply --------------------------------------------------
#
# ~/AGENTS.md, "Retrospectives And Blockers" (user directive 2026-11-17): when a Stop hook halts
# again with the same feedback and nothing new can be done this turn, the reply is exactly one
# no-break space (U+00A0) and nothing else. A guard whose demand is that the closing message name
# something finds nothing to read in that reply and halts it again. Measured in session 9853a628 on
# 2026-11-30: the reply was halted by `ER-EFFECTS-NO-UNEXPLAINED-RUNNING-TASKS` and
# `ER-EFFECTS-PAUSE-NAMES-BLOCKER`, turn after turn.
#
# Blank means whitespace only, of any kind. Every whitespace-only reply in the 250 newest
# transcripts under ~/.claude/projects (13, surveyed 2026-11-30) is stored as one U+0020, and no
# assistant text in them holds a U+00A0, so the transcript does not keep the no-break space the
# instruction asks for. str.strip() removes both.
#
# The stop loop. The harness opens the turn after a halt with the Stop hook's feedback, an `isMeta`
# user event "Stop hook feedback:\n...", and answers a blank reply it did not halt with another
# `isMeta` one, "[Your previous response had no visible output. Please continue and produce a
# user-visible response.]" (both measured in session 9853a628). A turn opened by either belongs to
# the same loop as the turn before it; the loop's first turn is the one opened by anything else.
STOP_LOOP_OPENER_RE = re.compile(
    r"\A\s*(?:Stop hook feedback:|\[Your previous response had no visible output\b)"
)


def is_blank_reply(text: str) -> bool:
    """Non-empty text that is whitespace only (U+00A0 and U+0020 alike)."""
    return bool(text) and not text.strip()


def opens_stop_loop_turn(ev: dict | None) -> bool:
    """The harness's own `isMeta` prompt that continues a stop loop: a Stop hook's feedback, or its
    request for visible output after a blank reply."""
    if not isinstance(ev, dict) or not ev.get("isMeta"):
        return False
    content = ev.get("message", {}).get("content")
    if isinstance(content, list):
        content = "\n".join(
            b.get("text", "") for b in content if isinstance(b, dict) and b.get("type") == "text"
        )
    return isinstance(content, str) and bool(STOP_LOOP_OPENER_RE.match(content))


@dataclass
class StopLoopReply:
    """A blank reply ending a turn of a stop loop, and what the loop said before it."""

    earlier: str     # the loop's latest closing message that is not blank
    earlier_at: int  # event index of that message's last text block


def stop_loop_blank_reply(events: list[dict]) -> StopLoopReply | None:
    """When the transcript's last turn ends on a blank reply and was opened by a Stop hook's
    feedback (or the harness's request for visible output), return the latest closing message of an
    earlier turn of the same stop loop that is not blank. None otherwise: the last turn did not end
    on a blank reply, it is not part of a stop loop, or nothing in the loop said anything.

    A guard that halts a closing message for not naming something judges `earlier` in place of the
    blank reply, and still halts for anything that started after `earlier_at`: the earlier message
    cannot have named it. A blank reply to the user's own prompt is never admitted this way.
    """
    # Each turn: [opening event, runs, ends on text]; a run is [text, index of its last block].
    turns: list[list] = [[None, [], False]]
    for index, ev in enumerate(events):
        if is_real_user_prompt(ev):
            turns.append([ev, [], False])
            continue
        if ev.get("type") != "assistant":
            continue
        for block in ev.get("message", {}).get("content", []) or []:
            if not isinstance(block, dict):
                continue
            cur = turns[-1]
            if block.get("type") == "text" and block.get("text"):
                if cur[2]:
                    cur[1][-1][0] += "\n\n" + block["text"]
                    cur[1][-1][1] = index
                else:
                    cur[1].append([block["text"], index])
                    cur[2] = True
            elif block.get("type") == "tool_use":
                cur[2] = False
    last = turns[-1]
    if not last[2] or not is_blank_reply(last[1][-1][0]) or not opens_stop_loop_turn(last[0]):
        return None
    for j in range(len(turns) - 2, -1, -1):
        opener, runs, _ = turns[j]
        if runs and not is_blank_reply(runs[-1][0]):
            return StopLoopReply(runs[-1][0], runs[-1][1])
        if not opens_stop_loop_turn(opener):
            break
    return None


# --- replay over past transcripts -------------------------------------------------------------
#
# A Stop classifier's `--replay` judges every closing message of the newest transcripts, to find
# the false positives and misses its cases do not hold. The turn it judges is chosen here, once,
# so every classifier replays the same turns its signal would have judged.

def closing_messages(path: str):
    """(turn index, timestamp, closing message) for every turn of `path` that ended on prose, chosen
    the way the signal chooses the turn it judges."""
    turns, stamps = [Turn()], [""]
    for ev in load_events(path):
        if is_real_user_prompt(ev):
            turns.append(Turn())
            stamps.append("")
            continue
        if ev.get("type") != "assistant":
            continue
        for block in ev.get("message", {}).get("content", []) or []:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "text" and block.get("text"):
                turns[-1].blocks.append(("text", block["text"]))
                stamps[-1] = ev.get("timestamp", stamps[-1])
            elif block.get("type") == "tool_use":
                turns[-1].blocks.append(("tool", block))
    for i, turn in enumerate(turns):
        if not turn.texts or turn.last_text_index < 0 or turn.tool_after(turn.last_text_index):
            continue
        yield i, stamps[i], turn.text_runs[-1]


def default_transcript_dir() -> str:
    """The main checkout's Claude Code project directory. Claude Code names it after the project's
    path with every character that is not a letter or digit turned into "-"; a worktree's own
    directory holds only its own sessions, so a worktree replays the main checkout's."""
    repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    # Hand-made worktrees live under `.worktrees/`, the Agent tool's under `.claude/worktrees/`.
    main_repo = repo.split("/.worktrees/")[0].split("/.claude/worktrees/")[0]
    return os.path.expanduser("~/.claude/projects/" + re.sub(r"[^A-Za-z0-9]", "-", main_repo))


def replay_closings(limit: int, tdir: str, judge) -> tuple[int, int]:
    """Call `judge(session, turn_index, timestamp, closing)` for every closing message of the
    `limit` newest transcripts in `tdir`; `session` is the transcript's first 8 characters. Returns
    (transcripts read, closing messages judged)."""
    import glob

    files = sorted(glob.glob(os.path.join(tdir, "*.jsonl")), key=os.path.getmtime, reverse=True)[:limit]
    judged = 0
    for path in files:
        sid = os.path.basename(path)[:8]
        for i, stamp, closing in closing_messages(path):
            judged += 1
            judge(sid, i, stamp, closing)
    return len(files), judged


# --- prose segmentation -----------------------------------------------------------------------

# Where a paragraph starts and stops, shared by the wall_of_text signal, its test and its audit so
# they count the same; how many is too many stays the signal's call.

_FENCED_RE = re.compile(r"```.*?```", re.DOTALL)
# A fence opened and never closed (a truncated/interrupted turn). Without this the whole remaining
# message counts as prose, and an interrupted code dump reads as a dozen paragraphs.
_OPEN_FENCE_RE = re.compile(r"```.*\Z", re.DOTALL)

_TABLE_ROW_RE = re.compile(r"^\|")
_LIST_ITEM_RE = re.compile(r"^([-*+]|\d+[.)])\s")
_HEADING_RE = re.compile(r"^#{1,6}\s")
_RULE_RE = re.compile(r"^([-*_])\1{2,}\s*$")
# A caption introduces the structure under it ("Findings:", "**Root cause:**") -- a label, not a
# paragraph to read. Only counted as a caption when structure actually follows it in the same block.
_CAPTION_RE = re.compile(r":\**\s*$")


def _is_structure_line(line: str) -> bool:
    """True for a line that is scannable structure rather than prose to read."""
    if line != line.lstrip() and len(line) - len(line.lstrip()) >= 2:
        return True  # indented: list continuation or an indented code block
    stripped = line.strip()
    if not stripped:
        return True
    return bool(
        _TABLE_ROW_RE.match(stripped)
        or _LIST_ITEM_RE.match(stripped)
        or _HEADING_RE.match(stripped)
        or _RULE_RE.match(stripped)
    )


# Public alias, added 2026-09-06. `_is_structure_line` was private because only `prose_paragraphs`
# needed it; the unscoped-state-claim guard needs the same answer one line at a time (a universal
# claim inside a bullet is scanned structure, not prose the user reads). Exporting the existing
# definition is the point of this module -- a second private copy is how two guards start disagreeing
# about what a table row is.
def is_structure_line(line: str) -> bool:
    """True for a line that is scannable structure rather than prose to read."""
    return _is_structure_line(line)


def prose_paragraphs(text: str) -> list[str]:
    """The blank-line-delimited blocks of the text that are prose the user has to read.

    Structure is not prose and never counts: fenced code (closed or left open), tables, list items
    and their indented continuations, headings, horizontal rules, a caption line that introduces
    structure in the same block, and a line holding nothing but a handed reply phrase
    (`HANDED_REPLY_LINE_RE`). The objection this serves is to reading, and those are scanned.

    Classification is per line, not per block, which is the fix for the shape that used to inflate
    the count most: the old rule exempted a block only when every line was a table row (or every line
    a list item), so the ordinary "Findings:\n| a | b |" -- a caption with its table -- was scored as
    a prose paragraph, and three tables with three captions read as three paragraphs of prose.
    """
    text = _FENCED_RE.sub("\n", text)
    text = _OPEN_FENCE_RE.sub("\n", text)
    # A handed reply phrase on its own line costs no paragraph; it goes with its newline, so prose
    # around it stays one block. A phrase inside a sentence is still prose.
    text = "\n".join(l for l in text.split("\n") if not HANDED_REPLY_LINE_RE.match(l))
    out: list[str] = []
    for block in re.split(r"\n\s*\n", text):
        if not block.strip():
            continue
        lines = [l for l in block.splitlines() if l.strip()]
        if not lines:
            continue
        prose = [l for l in lines if not _is_structure_line(l)]
        if not prose:
            continue
        if len(prose) == 1 and len(lines) > 1 and prose[0] == lines[0] and _CAPTION_RE.search(prose[0]):
            continue  # a caption introducing the structure beneath it
        out.append(block.strip())
    return out


# --- quoting, sentences and the prompt's text, for the Stop signals' prose rules ---------------
#
# Each of these was a private copy in several `.cupcake/signals/last_assistant_*.sh` heredocs until
# 2026-12-05; only copies whose code was identical (docstrings aside) were folded, and a variant
# kept its own body unless one keyword reproduces it exactly. Folded since: merged_worktree's and
# ready_ask_link's scrub (`curly=True, newline=True`; ready_ask_link still folds the curly
# apostrophe itself), fix_claim's (`quote_cap=400`), and the `_result_text` copies in
# future_commitment, ready_ask_link and task_stop_waiting_agent. The ones left alone, and why:
#   * ask_without_receiver's scrub stops quoted spans at a newline, folds curly quotes, keeps a
#     backticked task id and folds the curly apostrophe: a different rule.
#   * idle_hold's scrub drops only double-quoted spans, unbounded; no keyword here reproduces it.
#   * stall_on_friction's event_text drops empty text blocks and bare strings, and its closing
#     bucket clears at every tool call and joins with one newline: neither prompt_text nor
#     Turn.text_runs. Only its transcript read became the runner's `HOOK.events`.
#   * deferred_evidence_read's sentence_span finds boundaries with its own BOUNDARY_RE over the
#     whole run (an abbreviation-aware split), not at every `.`, `!`, `?` or newline.
#   * unexecuted_promise's clause quotes a span of its own scrubbed text by offsets.
#   * idle_hold's prompt_text drops bare string blocks and reads a non-list content as "".
#   * cupcake_user_own_rule's strip_quoted stops backticked and quoted spans at a newline, with no
#     length cap; cupcake_ci_running_claim's fold_quotes keeps placeholders and drops `> ` quote
#     lines; its sentences and cupcake_unmeasured_estimate's split on other boundaries.


def scrub(text: str | None, repl=" ", quote_cap: int | None = None, open_fence: bool = False,
          curly: bool = False, newline: bool = False) -> str:
    """`text` with fenced code, backticked spans and double-quoted spans replaced by `repl`.

    Quoting a banned phrase is not saying it, so a prose rule matches the scrubbed text. `repl` is
    " " (each span becomes one space), or a function of the match, such as one that blanks the span
    to whitespace of the same length so offsets into the raw text stay valid. The closing-message
    classifiers (`cupcake_*_claim.py` and kin, their `strip_quoted`) pass the rest: `quote_cap`
    bounds a double-quoted span's length (400 for them, so a stray quote mark cannot swallow the
    message), `open_fence` also drops a fence left open to the end, and `curly` also drops a
    “curly-quoted” span under the same cap. `newline` stops a backticked, double-quoted or curly
    span at a newline, so an unmatched mark cannot reach into the next line (merged_worktree and
    ready_ask_link). None reads as "".
    """
    text = re.sub(r"```.*?```", repl, text or "", flags=re.DOTALL)
    if open_fence:
        text = re.sub(r"```.*\Z", repl, text, flags=re.DOTALL)
    nl = "\\n" if newline else ""
    text = re.sub(r"`[^`%s]*`" % nl, repl, text)
    span = "*" if quote_cap is None else "{0,%d}" % quote_cap
    text = re.sub(r'"[^"%s]%s"' % (nl, span), repl, text)
    if curly:
        text = re.sub(r"“[^”%s]%s”" % (nl, span), repl, text)
    return text


def sentences(text: str | None) -> list[str]:
    """Sentences, whitespace collapsed: split after `.`, `!`, `?` or `;` and whitespace, and at
    every run of newlines. The semicolon is a boundary because a closer often hangs a second clause
    off one ("...; the one thing I need from you is X"), and each classifier quotes its clause back
    on its own."""
    out = []
    for chunk in re.split(r"(?<=[.!?;])\s+|\n+", text or ""):
        collapsed = " ".join(chunk.split())
        if collapsed:
            out.append(collapsed)
    return out


def sentence_span(text: str, pos: int, skip_space: bool = False) -> tuple[int, int]:
    """(start, end) of the sentence holding offset `pos`: from just past the last `.`, `!`, `?` or
    newline before it, through the first one at or after it (or the end). `skip_space` moves the
    start past leading whitespace, never beyond `pos`."""
    start = 0
    for m in re.finditer(r"[.!?\n]", text[:pos]):
        start = m.end()
    if skip_space:
        while start < pos and text[start].isspace():
            start += 1
    end = len(text)
    for m in re.finditer(r"[.!?\n]", text[pos:]):
        end = pos + m.start() + 1
        break
    return start, end


def clause(text: str, m: re.Match) -> str:
    """The sentence holding match `m`, collapsed and clipped, for quoting back at the agent.

    Clipped around the match rather than from the start of the sentence. A long markdown line, or a
    sentence whose start was misplaced by an abbreviation such as `AGENTS.md`, otherwise produces a
    120-character quote that stops before the phrase it is quoting. Pipes are replaced, because the
    facts lines are pipe-delimited and a sentence lifted out of a markdown table carries them.
    """
    start, end = sentence_span(text, m.start())
    collapsed = " ".join(text[start:end].split())
    if len(collapsed) <= 120:
        return collapsed.replace("|", "/")
    # Keep a little of the run-up so the sentence reads, then the phrase and what follows it.
    window_start = max(start, m.start() - 40)
    clipped = " ".join(text[window_start:window_start + 130].split())
    prefix = "..." if window_start > start else ""
    return (prefix + clipped + " ...").replace("|", "/")


def prompt_text(ev: dict) -> str:
    """A user event's text: the string content, or its text blocks and bare string blocks joined by
    newlines."""
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content
    parts = []
    for block in content or []:
        if isinstance(block, dict) and block.get("type") == "text":
            parts.append(block.get("text") or "")
        elif isinstance(block, str):
            parts.append(block)
    return "\n".join(parts)


# --- blocked on the user ----------------------------------------------------------------------

# Phrases that mean the turn is legitimately blocked on the user (awaiting their answer/drive). Kept
# specific so an incidental "you"/"your" in ordinary prose does not over-exempt.
USER_WAIT_RE = re.compile(
    r"\bwait(?:ing)?\s+for\s+(?:the\s+)?(?:user|you)\b"
    r"|\bblocked\s+on\s+(?:the\s+)?(?:user|you)\b"
    r"|\b(?:awaiting|await)\s+(?:the\s+)?(?:user'?s?|your)\b"
    r"|\bneed\s+(?:the\s+)?(?:user|you)\s+to\b"
    r"|\b(?:for|until)\s+you\s+to\b"
    r"|\bi'?ll\s+wait\s+for\s+you\b"
    r"|\bover\s+to\s+you\b"
    r"|\bhand(?:ing)?\s+(?:it\s+|this\s+)?(?:back\s+|off\s+)?to\s+you\b",
    re.IGNORECASE,
)


# A line holding only `authorize commit` or `authorize <7-40 hex sha>` (backticks optional) hands the
# user the reply the commit and push guards wait for. Shared with
# last_assistant_ask_without_receiver.sh. Inside a sentence or a table row it hands nothing.
HANDED_REPLY_LINE_RE = re.compile(
    r"^[ \t]*`?authorize\s+(?:commit|[0-9a-f]{7,40})`?[ \t]*$", re.MULTILINE
)


def hands_reply_phrase(text: str) -> bool:
    return HANDED_REPLY_LINE_RE.search(text) is not None


def reply_phrase_only(text: str) -> bool:
    """The message is reply phrase lines and nothing else (`authorize commit` alone, as
    uncommitted_needs_commit_ask asks for once the work was reported). Like a question-only closer
    it ends the turn on the user's typed reply, so the running-task guard accepts it."""
    lines = [line for line in (text or "").splitlines() if line.strip()]
    return bool(lines) and all(HANDED_REPLY_LINE_RE.fullmatch(line) for line in lines)


# Not part of `blocked_on_user`, which also excuses unfixed diagnoses and unexecuted promises: a
# commit reply waited on blocks no fix. Only the idle-hold signal reads `hands_reply_phrase` too.
def blocked_on_user(text: str) -> bool:
    return bool(USER_WAIT_RE.search(text))


# --- live background work ---------------------------------------------------------------------

# A foreground Bash call can still leave a process running after it returns. These are the forms that
# deliberately detach one.
DETACHED_RE = re.compile(
    r"\bnohup\b|\bsetsid\b|\bdisown\b|\bsystemd-run\b"
    r"|\bscreen\s+-d\b|\btmux\s+new(?:-session)?\s+-d\b"
    r"|&\s*(?:$|\n)",
)

# How many turns back a background launch still counts as live (live_background_work): generous for
# long jobs, while a launch whose completion never reached the transcript once covered 46 turns.
RECENT_TURNS = 10

# The harness's acknowledgement of a launched, not awaited, call (a backgrounded Bash or an async
# subagent), which reports later through a `<task-notification>`; it is not the result. It opens the
# result ("Command ..." or "Async agent ..."), so it is matched there only: a foreground `sed`
# printing this regex is no launch.
BACKGROUND_LAUNCH_RE = re.compile(
    r"\A\s*(?=(?:command|async\s+agent)\b)[^\n]{0,200}?"
    r"(?:async agent launched|agentId:"
    r"|running in background|running in background with id"
    r"|moved to the background|manually backgrounded"
    r"|you will be notified when it completes)",
    re.IGNORECASE,
)

# The task id a launch acknowledgement names: "with ID: bx1" for a backgrounded call, "(ID: bx1)" for
# a foreground Bash the harness moved to the background after its timeout. A TaskStop names the task
# only by this id, so it has to be tied back to the tool_use that started it.
LAUNCH_TASK_ID_RE = re.compile(r"\bID:\s*([A-Za-z0-9_-]+)")

# The harness injects these when a background task stops. `<status>` distinguishes a finished task
# from a progress ping.
TASK_NOTIFICATION_RE = re.compile(r"<task-notification>", re.IGNORECASE)
TASK_NOTIFICATION_BLOCK_RE = re.compile(
    r"<task-notification>(.*?)(?:</task-notification>|\Z)", re.IGNORECASE | re.DOTALL
)
TASK_TOOL_USE_ID_RE = re.compile(r"<tool-use-id>\s*([^<\s]+)\s*</tool-use-id>", re.IGNORECASE)
TASK_ID_RE = re.compile(r"<task-id>\s*([^<\s]+)\s*</task-id>", re.IGNORECASE)
TASK_STATUS_RE = re.compile(r"<status>\s*([^<\s]+)\s*</status>", re.IGNORECASE)
FINISHED_STATUSES = {
    "completed", "complete", "failed", "error", "killed", "cancelled", "canceled", "stopped",
}

# Tools that end a background task, naming it by its task id.
STOP_TOOLS = ("TaskStop", "KillShell", "KillBash")


def _notification_carriers(ev: dict) -> list[str]:
    """Every string in one transcript event that can carry a `<task-notification>`.

    A notification does not only arrive as a user event. When the task finishes while a turn is still
    running, the harness delivers it mid-turn as an `attachment` of type `queued_command` (the text in
    `prompt`), and logs it beforehand as a `queue-operation` (the text in `content`). Reading only the
    user-event form left every mid-turn completion pending forever, so a task that had finished and
    been read kept the next long answer flagged as a pause -- measured 2026-10-04, four halts in a row
    on a turn that was delivering its final report with nothing running.
    """
    out: list[str] = []
    msg = ev.get("message")
    if isinstance(msg, dict):
        content = msg.get("content")
        if isinstance(content, str):
            out.append(content)
        elif isinstance(content, list):
            for block in content:
                if isinstance(block, dict) and block.get("type") == "text" and block.get("text"):
                    out.append(block["text"])
    attachment = ev.get("attachment")
    if isinstance(attachment, dict):
        for key in ("prompt", "content"):
            value = attachment.get(key)
            if isinstance(value, str):
                out.append(value)
    if isinstance(ev.get("content"), str):
        out.append(ev["content"])
    return [s for s in out if TASK_NOTIFICATION_RE.search(s)]


def finished_notifications(ev: dict) -> list[tuple[str, str]]:
    """(tool_use_id, task_id) for every finished-task notification the event carries; either half may
    be empty. A progress ping, with no finished `<status>`, is not included."""
    found: list[tuple[str, str]] = []
    for text in _notification_carriers(ev):
        for m in TASK_NOTIFICATION_BLOCK_RE.finditer(text):
            body = m.group(1)
            status = TASK_STATUS_RE.search(body)
            if not status or status.group(1).lower() not in FINISHED_STATUSES:
                continue
            tool_id = TASK_TOOL_USE_ID_RE.search(body)
            task_id = TASK_ID_RE.search(body)
            found.append((tool_id.group(1) if tool_id else "", task_id.group(1) if task_id else ""))
    return found


def _result_text(block: dict) -> str:
    content = block.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts = []
        for sub in content:
            if isinstance(sub, dict) and sub.get("type") == "text":
                parts.append(sub.get("text") or "")
            elif isinstance(sub, str):
                parts.append(sub)
        return "\n".join(parts)
    return ""


def _user_content_string(ev: dict) -> str:
    content = ev.get("message", {}).get("content")
    if isinstance(content, str):
        return content
    return ""


@dataclass
class BackgroundWork:
    """Background work still running at turn-end. Falsy when there is none.

    `watcher` marks the kinds whose entire purpose is work continuing past this turn -- a Monitor, a
    SendMessage to a running agent, a shell the turn deliberately detached. Those cover a promise on
    their own. A plain background job does not: see live_background_work.
    """

    description: str = ""
    watcher: bool = False

    def __bool__(self) -> bool:
        return bool(self.description)


def live_background_work(events: list[dict]) -> BackgroundWork:
    """What work is still running at turn-end.

    A caller must not read "something is running" as "the promise is covered". An Elden Ring session
    the user is inspecting stays up for an hour; a promise to go fix an unrelated file is not being
    carried by it, it is being deferred behind it -- the exact disappearance the promise guard exists
    to stop, and measured on the real transcript that prompted the guard, where a game launch two
    lines earlier would otherwise have excused it. Live work covers a promise only when the promise
    waits on that work ("once it lands", "whatever it finds", "if it flags") or when the live thing is
    a `watcher`.

    Otherwise deliberately generous -- every branch here suppresses a halt, so a false "something is running" is
    a quiet non-event while a false "nothing is running" would accuse an agent that did cover itself.
    Three sources, all read straight out of the transcript:

      * a Bash tool_use with `run_in_background: true`, or a foreground one the harness moved to the
        background, for which no finished `<task-notification>` (in any carrier, see
        `_notification_carriers`), finished `task_status`, or successful TaskStop of its task id has
        arrived;
      * an Agent tool_use whose result said "Async agent launched" and for which no
        `<task-notification>` with a finished `<status>` has arrived;
      * a foreground Bash call in the last turn that detached a process itself (nohup/setsid/`&`), or
        a Monitor/SendMessage call, which wake or watch work that outlives the turn.

    But only recently launched work counts (RECENT_TURNS). A launch whose completion never made it
    into the transcript -- the notification was dropped, the session was resumed into a new file, the
    task was killed -- would otherwise stay "pending" forever and silently exempt every turn after it
    for the rest of the session. Measured on real transcripts: One subagent launched at line 658 and
    never notified suppressed the guard across the remaining 2,800 lines, including the exact turn the
    guard exists to catch. A guard that quietly stops firing is worse than one that never shipped, so
    a launch older than RECENT_TURNS turns is treated as finished. Genuine long-running work is
    re-covered every turn it is still waited on in prose, and ten turns of conversation is far longer
    than a background job normally survives without its result landing.
    """
    pending_bg: dict[str, tuple[int, str]] = {}   # tool_use_id -> (event index, description)
    agent_uses: dict[str, int] = {}
    pending_agents: dict[str, tuple[int, str]] = {}
    # A foreground Bash the harness may move to the background after its timeout ("moved to the
    # background (ID: ...)"). Only its result says so, so every foreground Bash is remembered until
    # that result arrives.
    foreground_bash: dict[str, int] = {}
    task_to_tool: dict[str, str] = {}             # harness task id -> launching tool_use_id
    stop_uses: dict[str, str] = {}                # TaskStop tool_use_id -> task id it stops

    def close(tool_id: str, task_id: str) -> None:
        for key in (tool_id, task_to_tool.get(task_id, "")):
            if key:
                pending_bg.pop(key, None)
                pending_agents.pop(key, None)

    # Everything before this event index is too old to still be running (see RECENT_TURNS above).
    prompt_indices = [i for i, ev in enumerate(events) if is_real_user_prompt(ev)]
    cutoff = prompt_indices[-RECENT_TURNS] if len(prompt_indices) >= RECENT_TURNS else 0

    for index, ev in enumerate(events):
        # Harness-injected completion notice for a background task, in whichever carrier it came:
        # a user event, a mid-turn queued_command attachment, or a queue-operation. One notification
        # shape closes both kinds of launch: a backgrounded Bash and an async subagent.
        for tool_id, task_id in finished_notifications(ev):
            close(tool_id, task_id)

        # The harness's own task bookkeeping, when it records a task as finished.
        attachment = ev.get("attachment")
        if isinstance(attachment, dict) and attachment.get("type") == "task_status":
            if str(attachment.get("status") or "").lower() in FINISHED_STATUSES:
                close("", str(attachment.get("taskId") or ""))

        msg = ev.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                name = block.get("name") or ""
                inp = block.get("input") or {}
                bid = block.get("id") or ""
                if isinstance(inp, dict) and inp.get("run_in_background"):
                    pending_bg[bid] = (index, "backgrounded %s" % (name or "tool"))
                elif name in ("Agent", "Task"):
                    agent_uses[bid] = index
                elif name == "Bash":
                    foreground_bash[bid] = index
                elif name in STOP_TOOLS and isinstance(inp, dict):
                    stop_uses[bid] = str(inp.get("task_id") or inp.get("shell_id") or "")
            elif block.get("type") == "tool_result":
                tid = block.get("tool_use_id") or ""
                text = _result_text(block)
                launched = bool(BACKGROUND_LAUNCH_RE.search(text))
                task_id = LAUNCH_TASK_ID_RE.search(text) if launched else None
                if task_id:
                    task_to_tool[task_id.group(1)] = tid
                if tid in pending_bg and not launched:
                    # A real result (output, exit status) -- the job is done. A "running in
                    # background" acknowledgement is not a result and leaves it pending.
                    pending_bg.pop(tid, None)
                if tid in foreground_bash:
                    if launched:
                        pending_bg[tid] = (foreground_bash[tid], "Bash moved to the background")
                    foreground_bash.pop(tid, None)
                if tid in agent_uses:
                    if launched:
                        pending_agents[tid] = (agent_uses[tid], "async subagent")
                    agent_uses.pop(tid, None)
                if tid in stop_uses:
                    # A stop that succeeded ends the task; a refused one ("no such task") leaves the
                    # bookkeeping as it was.
                    if not block.get("is_error"):
                        close("", stop_uses[tid])
                    stop_uses.pop(tid, None)

    candidates = [
        (at, desc)
        for at, desc in list(pending_bg.values()) + list(pending_agents.values())
        if at >= cutoff
    ]
    if candidates:
        # Report the most recent live job; with several in flight the newest is the representative one.
        _launched_at, description = max(candidates)
        return BackgroundWork(description)

    # Last-turn-only signals: a detached process, or a tool whose whole point is work that outlives
    # the turn. Scoped to the last turn so a long-dead `nohup` from an hour ago cannot exempt forever.
    turn = last_text_turn(split_turns(events))
    if turn is not None:
        for block in turn.tools():
            name = block.get("name")
            if name in ("Monitor", "SendMessage"):
                return BackgroundWork("a %s call (work continues outside this turn)" % name, True)
            if name == "Bash":
                cmd = (block.get("input") or {}).get("command", "")
                if isinstance(cmd, str) and DETACHED_RE.search(cmd):
                    return BackgroundWork("a detached shell command", True)
    return BackgroundWork()


# --- background tasks still running ----------------------------------------------------------

# A launch acknowledgement that names a task id: a backgrounded Bash ("running in background with
# ID: bx1"), a foreground Bash the harness moved after its timeout ("moved to the background (ID:
# bx1)"), one the user backgrounded by hand ("manually backgrounded by user with ID: bx1"), and a
# Monitor ("Monitor started (task bm1, ...").
#
# Anchored to the start of the result, as BACKGROUND_LAUNCH_RE is.
RUNNING_TASK_LAUNCH_RE = re.compile(
    r"\A\s*(?:(?=command\b)[^\n]*?(?:running in background|moved to the background|backgrounded by user)"
    r"[^\n]*?\bID:\s*([A-Za-z0-9_-]+)"
    r"|monitor\s+started\s*\(\s*task\s+([A-Za-z0-9_-]+))",
    re.IGNORECASE,
)

# A Monitor that ran out its timeout sends no finished `<status>`; it sends one last event,
# "[Monitor expired after 30m with 1 event delivered. ...]" or "[Monitor timed out -- re-arm if
# needed.]" (both measured in this repo's transcripts).
MONITOR_END_EVENT_RE = re.compile(r"<event>\s*\[Monitor (?:expired|timed out)\b", re.IGNORECASE)


# Where the harness writes a background task's output, as its launch acknowledgement names it:
# "Output is being written to: /tmp/claude-1000/<project>/<session>/tasks/bx1.output."
TASK_OUTPUT_FILE_RE = re.compile(r"Output is being written to:\s*(\S+)")


@dataclass
class RunningTask:
    task_id: str
    kind: str        # "bash" or "monitor"
    command: str
    launched_at: int  # event index
    # The task's output file from its launch acknowledgement, "" when the result named none (a
    # Monitor's acknowledgement does not).
    output: str = ""


def running_background_tasks(events: list[dict]) -> list[RunningTask]:
    """Every Bash or Monitor task this session started that is, as far as the transcript shows,
    still running: its launch acknowledgement named a task id, and since then no finished
    `<task-notification>` (in any carrier), no finished `task_status` attachment and no TaskStop
    naming that id has arrived.

    Unlike `live_background_work` this is not generous and has no recency cutoff. It feeds a guard
    that halts when a task is left running unexplained, so a task must leave the list only on
    evidence that it ended. A TaskStop counts whatever its result says: a successful stop ended the
    task, and a refused one ("no such task", "not running") is the harness saying it had already
    ended -- either way the agent has asked, and nothing is left to stop. Async subagents are not
    counted: the guard is about monitors and shell loops, and a subagent's own completion always
    reports back.
    """
    candidates: dict[str, tuple[str, str, int]] = {}  # tool_use_id -> (kind, command, index)
    running: dict[str, RunningTask] = {}               # task id -> task
    tool_to_task: dict[str, str] = {}

    def close(tool_id: str, task_id: str) -> None:
        if task_id:
            running.pop(task_id, None)
        if tool_id and tool_id in tool_to_task:
            running.pop(tool_to_task[tool_id], None)

    for index, ev in enumerate(events):
        for tool_id, task_id in finished_notifications(ev):
            close(tool_id, task_id)
        for text in _notification_carriers(ev):
            for m in TASK_NOTIFICATION_BLOCK_RE.finditer(text):
                body = m.group(1)
                if MONITOR_END_EVENT_RE.search(body):
                    tool_id = TASK_TOOL_USE_ID_RE.search(body)
                    task_id = TASK_ID_RE.search(body)
                    close(tool_id.group(1) if tool_id else "", task_id.group(1) if task_id else "")
        attachment = ev.get("attachment")
        if isinstance(attachment, dict) and attachment.get("type") == "task_status":
            if str(attachment.get("status") or "").lower() in FINISHED_STATUSES:
                close("", str(attachment.get("taskId") or ""))

        msg = ev.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                name = block.get("name") or ""
                inp = block.get("input") or {}
                if not isinstance(inp, dict):
                    continue
                cmd = inp.get("command") if isinstance(inp.get("command"), str) else ""
                if name in ("Bash", "Monitor"):
                    candidates[block.get("id") or ""] = (name.lower(), cmd, index)
                elif name in STOP_TOOLS:
                    close("", str(inp.get("task_id") or inp.get("shell_id") or ""))
            elif block.get("type") == "tool_result":
                uid = block.get("tool_use_id") or ""
                if uid not in candidates:
                    continue
                kind, cmd, at = candidates.pop(uid)
                if block.get("is_error"):
                    continue  # refused by a hook or failed to start
                m = RUNNING_TASK_LAUNCH_RE.search(_result_text(block))
                if not m:
                    continue  # a foreground Bash that finished, or a Monitor that never started
                task_id = m.group(1) or m.group(2)
                out = TASK_OUTPUT_FILE_RE.search(_result_text(block))
                output = out.group(1).rstrip(".") if out else ""
                running[task_id] = RunningTask(task_id, kind, cmd, at, output)
                tool_to_task[uid] = task_id
    return sorted(running.values(), key=lambda t: t.launched_at)


# --- subagents finished and not closed --------------------------------------------------------

# The `<summary>` of a subagent's `<task-notification>`. Surveyed 2026-11-11 over every transcript
# under ~/.claude/projects (1,942 agent notifications), it took exactly three shapes:
#   <status>completed</status>  Agent "<description>" finished                               1,558
#   <status>completed</status>  Agent "<description>" is waiting on its own background work    337
#   <status>killed</status>     Agent "<description>" was stopped by Claude                     47
# Only the first is an agent that finished. The second stopped with background jobs of its own still
# running and notifies again when it stops for good; the third answers a TaskStop.
TASK_SUMMARY_RE = re.compile(r"<summary>(.*?)</summary>", re.IGNORECASE | re.DOTALL)
AGENT_SUMMARY_RE = re.compile(r'\A\s*Agent\s+(?:"|&quot;)(.*)(?:"|&quot;)\s+(\S.*?)\s*\Z', re.DOTALL)

# A "finished" notification whose `<note>` says the run goes on: a SendMessage queued while the agent
# ran ("Message queued for delivery ... If it finishes first, it is resumed with the message and
# notifies again") reached it after its last step, and the harness resumes it with that message.
# Surveyed 2026-11-29 over every transcript under ~/.claude/projects: one wording, in the copies of
# two notifications of session 9853a628 (a4a085eae33bae384 at event 371, adbff4ec069f94cc0 at 6751,
# whose own transcript shows it working on the queued messages from 03:39Z on):
#   ... One or more messages sent to this agent arrived after this run's last step, too late for the
#   result below. The agent is being resumed with them and will notify again. Wait for that
#   notification before resending.
# Neither phrase is in any other note surveyed (the waiting note says "notifies again if it does").
TASK_NOTE_RE = re.compile(r"<note>(.*?)</note>", re.IGNORECASE | re.DOTALL)
AGENT_RESUMING_NOTE_RE = re.compile(r"\bis\s+being\s+resumed\b|\bwill\s+notify\s+again\b", re.IGNORECASE)


def agent_notification_state(body: str) -> tuple[str, str] | None:
    """(state, description) an agent's `<task-notification>` body moves it to, or None when the body
    is not one of the shapes surveyed above. A finished one whose note says the agent is being
    resumed leaves it "running": the resumed run notifies again when it ends."""
    summary = TASK_SUMMARY_RE.search(body)
    parsed = AGENT_SUMMARY_RE.match(summary.group(1)) if summary else None
    if parsed is None:
        return None
    verb = parsed.group(2).lower()
    if verb == "finished":
        notes = " ".join(n.group(1) for n in TASK_NOTE_RE.finditer(body))
        state = "running" if AGENT_RESUMING_NOTE_RE.search(notes) else "finished"
    elif verb.startswith("is waiting on its own background work"):
        state = "waiting"
    elif verb.startswith("was stopped"):
        state = "closed"
    else:
        return None  # a wording the 2026-11-11 survey never saw changes nothing
    return state, parsed.group(1)

# An Agent launch names its agent once: "agentId: a4d14f2d4d71a5ba0 (internal ID ...". A SendMessage
# that woke a finished agent answers `{"success":true,"message":"Resuming agent a4d14f2",
# "resumedAgentId":"a4d14f2d4d71a5ba0",...}`; one sent to an agent still running answers "Message
# queued for delivery to ... at its next tool round" and changes nothing.
AGENT_ID_RE = re.compile(r"\bagentId:\s*([A-Za-z0-9_-]+)")
RESUMED_AGENT_RE = re.compile(r'"resumedAgentId"\s*:\s*"([A-Za-z0-9_-]+)"')
RESUMING_AGENT_RE = re.compile(r"\bResuming agent\b")

# The events an agent's life is written in: the main session's tool calls and their results, and the
# notifications the harness delivers (a user event, a queued_command attachment, a queue-operation).
# Request copies (`api-request-blob`) repeat messages after the fact and could reopen a closed agent,
# so they are never read here.
_AGENT_EVENT_TYPES = ("user", "assistant", "attachment", "queue-operation")


def _notification_key(body: str) -> str:
    """One notification's identity across its carriers.

    The harness writes a notification up to three times: the `queue-operation` enqueue, then the
    `remove` and the `queued_command` attachment (or a user event) when it is delivered, which can be
    after the main session has acted on the first copy. In session 9853a628 agent adbff4ec069f94cc0's
    finished notification was enqueued at event 5944, the main session resumed the agent at 5964, and
    the remove (5969) and the attachment (5971) of the same notification then read as a second finish
    while the agent was working on the resumed message. All three bodies were byte-identical. A real
    later stop differs: its `<usage>` is cumulative (tool_uses and duration_ms grow across resumes),
    and of 297 finished notifications after a resume in every transcript under ~/.claude/projects
    (2026-11-29) only those two repeated a body seen before the resume.
    """
    return " ".join(body.split())


@dataclass
class Subagent:
    agent_id: str
    description: str
    state: str        # "running", "waiting", "finished" or "closed"
    changed_at: int   # event index of the last state change
    kind: str = "agent"  # "agent" (Agent tool) or "workflow" (Workflow tool); see workflow_states


def finished_open_agents(events: list[dict]) -> list[Subagent]:
    """Every subagent or Workflow run the main session launched that has finished and that the main
    session has not closed. User directive 2026-11-11, verbatim, one quoted line at a time:
      "If I ever see a subagent that is finished but hasn't been closed, I always have VERY HIGH"
      "concerns that you consumed its results. I'm VERY WORRIED that you missed the changes UNTIL"
      "you close it"

    An agent is known only from the main session's own Agent call, whose result names its `agentId`.
    An agent a subagent launched gets no such result here, though its notifications can reach this
    transcript's queue (session 5ec7b779: "Survey charged skill AtkParams", a8d369a23e434bf65, was
    enqueued and removed with no launch in the main transcript), so those notifications change
    nothing. Sidechain events are skipped for the same reason.

    Each agent moves through these states in transcript order:
      * running  -- an async launch, a SendMessage answered "Resuming agent" (resumedAgentId), or a
                    finished notification whose note says "The agent is being resumed with them and
                    will notify again" (`AGENT_RESUMING_NOTE_RE`);
      * finished -- a notification whose summary is `Agent "<description>" finished`;
      * waiting  -- "is waiting on its own background work": parked with jobs of its own, not done;
      * closed   -- a TaskStop (or KillShell) naming its id, whatever the result says: on an agent
                    that already completed the harness refuses the stop ("is not running (status:
                    completed)", "No task found with ID"), and the call is still the main session
                    closing it. Also the "was stopped by Claude" notification that answers a stop,
                    and a foreground Agent call, whose whole result came back inline.
    Each notification acts once: a later copy of it (the harness's remove or delivery of one it had
    enqueued) changes nothing, so a copy delivered after a resume does not finish the resumed run.
    An agent is returned when it is `finished` at the end of the transcript. There is no recency
    cutoff: an agent left open twenty turns ago is as open as one that finished in this turn.

    Workflow runs are read by `workflow_states` and returned alongside, oldest state change first.
    Session 5ec7b779 launched w7o94dimq (run wf_015a442b-193) on 2026-11-18, read its completed
    notification 13 s after it arrived and never named it in a TaskStop; its pill stayed in the
    status bar for days, and the user asked on 2026-11-29: "Who was responsible for closing it?"
    """
    open_runs = [a for a in subagent_states(events) if a.state == "finished"]
    open_runs += [w for w in workflow_states(events) if w.state == "finished"]
    return sorted(open_runs, key=lambda a: a.changed_at)


# A Workflow launch answers "Workflow launched in background. Task ID: w7o94dimq\nSummary: <what it
# does>\n...\nRun ID: wf_015a442b-193\n..." (session 5ec7b779, every one of the ten launches surveyed
# 2026-11-29 under ~/.claude/projects). Its notification's summary is `Dynamic workflow "<summary>"
# completed` (all 39 surveyed workflow notifications had status completed), so the run's state is read
# from `<status>`, not from the summary wording.
WORKFLOW_LAUNCH_RE = re.compile(r"\A\s*Workflow launched in background\.\s*Task ID:\s*([A-Za-z0-9_-]+)")
WORKFLOW_SUMMARY_RE = re.compile(r"^Summary:[ \t]*(\S.*?)\s*$", re.MULTILINE)
WORKFLOW_RUN_ID_RE = re.compile(r"^Run ID:[ \t]*(\S+)", re.MULTILINE)
WORKFLOW_FINISHED_STATUSES = {"completed", "complete", "failed", "error"}
WORKFLOW_ENDED_STATUSES = {"killed", "cancelled", "canceled", "stopped"}


def workflow_states(events: list[dict]) -> list[Subagent]:
    """Every Workflow run the main session launched, in the state the transcript leaves it, oldest
    state change first. Kept out of `subagent_states` so the guards that read only agents (the
    TaskStop-on-a-waiting-agent guard, the untailed-agent guard, the session task report) do not
    change. Each run's `agent_id` is its task id, the id TaskStop takes; its description carries the
    run id the status bar shows.

    States, in transcript order:
      * running  -- the Workflow tool's result "Workflow launched in background. Task ID: <id>";
      * finished -- a notification for that task id whose `<status>` is completed or failed;
      * closed   -- a TaskStop (or KillShell) naming the task id, whatever the result says (on a run
                    that already ended the harness answers "No task found with ID: <id>", measured
                    on wx1r7woo8 in session 5ec7b779, and the call is still the close), or a
                    killed/cancelled notification.
    The same carriers and skips as `subagent_states`: sidechain events and request copies are not read.
    """
    runs: dict[str, Subagent] = {}
    launches: set[str] = set()   # Workflow tool_use ids awaiting their result
    applied: set[tuple[str, str]] = set()  # (task id, `_notification_key`) already acted on

    def mark(task_id: str, state: str, index: int) -> None:
        run = runs.get(task_id)
        if run is not None:
            run.state = state
            run.changed_at = index

    for index, ev in enumerate(events):
        kind = ev.get("type")
        if kind not in _AGENT_EVENT_TYPES or ev.get("isSidechain"):
            continue
        if kind != "assistant":
            for text in _notification_carriers(ev):
                for m in TASK_NOTIFICATION_BLOCK_RE.finditer(text):
                    body = m.group(1)
                    task_id = TASK_ID_RE.search(body)
                    status = TASK_STATUS_RE.search(body)
                    if not task_id or not status or task_id.group(1) not in runs:
                        continue
                    key = (task_id.group(1), _notification_key(body))
                    if key in applied:
                        continue  # a later copy of one already acted on (`_notification_key`)
                    applied.add(key)
                    value = status.group(1).lower()
                    if value in WORKFLOW_FINISHED_STATUSES:
                        mark(task_id.group(1), "finished", index)
                    elif value in WORKFLOW_ENDED_STATUSES:
                        mark(task_id.group(1), "closed", index)

        msg = ev.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                name = block.get("name") or ""
                inp = block.get("input") if isinstance(block.get("input"), dict) else {}
                if name == "Workflow":
                    launches.add(block.get("id") or "")
                elif name in STOP_TOOLS:
                    mark(str(inp.get("task_id") or inp.get("shell_id") or ""), "closed", index)
            elif block.get("type") == "tool_result":
                uid = block.get("tool_use_id") or ""
                if uid not in launches:
                    continue
                launches.discard(uid)
                text = _result_text(block)
                launched = WORKFLOW_LAUNCH_RE.search(text)
                if block.get("is_error") or not launched:
                    continue
                summary = WORKFLOW_SUMMARY_RE.search(text)
                run_id = WORKFLOW_RUN_ID_RE.search(text)
                description = " ".join(part for part in (
                    "workflow %s:" % run_id.group(1) if run_id else "workflow:",
                    summary.group(1) if summary else "",
                ) if part)
                task_id = launched.group(1)
                runs[task_id] = Subagent(task_id, description, "running", index, "workflow")
    return sorted(runs.values(), key=lambda a: a.changed_at)


def subagent_states(events: list[dict]) -> list[Subagent]:
    """Every subagent the main session launched, in the state the transcript leaves it (the states
    and transitions `finished_open_agents` documents), oldest state change first.

    `finished_open_agents` keeps the finished ones for the Stop guard that says "close it". The
    PreToolUse guard that refuses a TaskStop on an agent still running or waiting on its own
    background work (`scripts/cupcake_task_stop_waiting_agent.py`) reads the working ones. One reader, so the two
    guards cannot disagree about which state an agent is in.
    """
    agents: dict[str, Subagent] = {}
    launches: dict[str, str] = {}   # Agent tool_use id -> its description
    resumes: dict[str, str] = {}    # SendMessage tool_use id -> its `to`
    applied: set[tuple[str, str]] = set()  # (agent id, `_notification_key`) already acted on

    def mark(agent_id: str, state: str, index: int, description: str = "") -> None:
        agent = agents.get(agent_id)
        if agent is None:
            return
        agent.state = state
        agent.changed_at = index
        if description and not agent.description:
            agent.description = description

    for index, ev in enumerate(events):
        kind = ev.get("type")
        if kind not in _AGENT_EVENT_TYPES or ev.get("isSidechain"):
            continue
        if kind != "assistant":
            for text in _notification_carriers(ev):
                for m in TASK_NOTIFICATION_BLOCK_RE.finditer(text):
                    body = m.group(1)
                    task_id = TASK_ID_RE.search(body)
                    if not task_id or task_id.group(1) not in agents:
                        continue
                    # A later copy of a notification already acted on refers to the run it ended,
                    # not to a run a resume or a stop started since (`_notification_key`).
                    key = (task_id.group(1), _notification_key(body))
                    if key in applied:
                        continue
                    applied.add(key)
                    moved = agent_notification_state(body)
                    if moved is not None:
                        mark(task_id.group(1), moved[0], index, moved[1])

        msg = ev.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        if not isinstance(content, list):
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                name = block.get("name") or ""
                inp = block.get("input") if isinstance(block.get("input"), dict) else {}
                bid = block.get("id") or ""
                if name in ("Agent", "Task"):
                    launches[bid] = str(inp.get("description") or "")
                elif name == "SendMessage":
                    resumes[bid] = str(inp.get("to") or "")
                elif name in STOP_TOOLS:
                    mark(str(inp.get("task_id") or inp.get("shell_id") or ""), "closed", index)
            elif block.get("type") == "tool_result":
                uid = block.get("tool_use_id") or ""
                if uid in launches:
                    description = launches.pop(uid)
                    text = _result_text(block)
                    ids = AGENT_ID_RE.findall(text)
                    if block.get("is_error") or not ids:
                        continue
                    if BACKGROUND_LAUNCH_RE.search(text):
                        agents.setdefault(ids[0], Subagent(ids[0], description, "running", index))
                    else:
                        agents.setdefault(ids[-1], Subagent(ids[-1], description, "closed", index))
                elif uid in resumes:
                    to = resumes.pop(uid)
                    if block.get("is_error"):
                        continue
                    text = _result_text(block)
                    resumed = RESUMED_AGENT_RE.search(text)
                    if resumed:
                        mark(resumed.group(1), "running", index)
                    elif RESUMING_AGENT_RE.search(text):
                        mark(to, "running", index)
    return sorted(agents.values(), key=lambda a: a.changed_at)


# --- selftest -----------------------------------------------------------------------------------


def selftest() -> int:
    """The shared readers and prose helpers. The turn and agent logic is tested through the signals
    that use it (scripts/test-*-signal.py, scripts/test-cupcake-stop-guards.py)."""
    import tempfile

    failures: list[str] = []

    def case(label: str, got: object, want: object) -> None:
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    def blank(match: re.Match) -> str:
        return re.sub(r"[^\n]", " ", match.group(0))

    text = 'Run `x y` then "quoted words" and\n```\ncode\n```\nend.'
    case("scrub", scrub(text), "Run   then   and\n \nend.")
    blanked = scrub(text, blank)
    case("scrub keeps offsets with a blanking repl", (len(blanked), blanked.index("end.")), (len(text), text.index("end.")))
    case("scrub keeps newlines inside a blanked fence", blanked.count("\n"), text.count("\n"))
    case("scrub None", scrub(None), "")
    stray = 'He said "' + "x" * 500 + '" and ' + "“short”" + " then ```open"
    case("scrub without a cap takes a long quote", scrub(stray).startswith("He said   and"), True)
    case("scrub quote_cap leaves a long quote", '"' in scrub(stray, quote_cap=400), True)
    case("scrub curly", "short" in scrub(stray, quote_cap=400, curly=True), False)
    case("scrub keeps curly quotes by default", "short" in scrub(stray, quote_cap=400), True)
    case("scrub open_fence", scrub(stray, open_fence=True).endswith("then  "), True)
    case("scrub leaves an open fence's text by default", scrub(stray).endswith("open"), True)
    case("sentences", sentences("One. Two;  three!\n\nFour?five\n"), ["One.", "Two;", "three!", "Four?five"])
    case("sentences None", sentences(None), [])

    s = "First one. Second  sentence here! Third"
    case("sentence_span", sentence_span(s, s.index("sentence")), (10, 33))
    case("sentence_span skip_space", sentence_span(s, s.index("sentence"), skip_space=True), (11, 33))
    case("sentence_span runs to the end", sentence_span(s, s.index("Third")), (33, len(s)))
    case("sentence_span skip_space stops at pos", sentence_span("a.   b", 4, skip_space=True), (4, 6))
    case("clause short", clause(s, re.search("Second", s)), "Second sentence here!")
    long = "Intro. " + "word " * 40 + "TARGET | rest " + "more " * 30 + "."
    got = clause(long, re.search("TARGET", long))
    case("clause clips around the match", (got.startswith("..."), "TARGET / rest" in got, got.endswith(" ...")),
         (True, True, True))

    case("prompt_text string", prompt_text({"message": {"content": "hi"}}), "hi")
    case("prompt_text blocks", prompt_text({"message": {"content": [
        {"type": "text", "text": "a"}, "b", {"type": "image"}, {"type": "text", "text": None}]}}), "a\nb\n")
    case("prompt_text nothing", prompt_text({"message": {}}), "")

    with tempfile.TemporaryDirectory(prefix="turn-scan-") as tmp:
        path = os.path.join(tmp, "t.jsonl")
        lines = [
            {"type": "user", "message": {"content": "one"}},
            {"type": "api-request-blob", "message": {"content": "Agent"}},
            {"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Agent"}]}},
            {"type": "user", "message": {"content": "café"}},
        ]
        with open(path, "w", encoding="utf-8") as fh:
            fh.write("\n".join(json.dumps(x) for x in lines) + "\nnot json\n\n")
        case("load_events skips request copies and bad lines", load_events(path), [lines[0], lines[2], lines[3]])
        agent = re.compile(rb'"Agent"')
        case("load_events line_re", load_events(path, agent), [lines[2]])
        last = (json.dumps(lines[3]) + "\nnot json\n\n").encode()
        case("load_events tail drops the partial first line", load_events(path, tail=len(last) + 3), [lines[3]])
        case("load_events missing file", load_events(path + ".absent"), [])
        global NEEDLE_SEARCH_MIN_BYTES
        saved = NEEDLE_SEARCH_MIN_BYTES
        try:
            for floor in (1, saved):
                NEEDLE_SEARCH_MIN_BYTES = floor
                case(f"load_needle_events (floor {floor})", load_needle_events(path, (b'"Agent"',)), [lines[2]])
        finally:
            NEEDLE_SEARCH_MIN_BYTES = saved
        case("load_needle_events missing file", load_needle_events(path + ".absent", (b"x",)), [])

    for failure in failures:
        print(f"FAIL {failure}")
    print("cupcake_turn_scan selftest: " + ("ok" if not failures else f"{len(failures)} failure(s)"))
    return 1 if failures else 0


if __name__ == "__main__":
    import sys

    if sys.argv[1:] == ["--selftest"]:
        raise SystemExit(selftest())
    print("usage: cupcake_turn_scan.py --selftest   (the module is imported by the cupcake signals)")
    raise SystemExit(2)
