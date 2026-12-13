#!/usr/bin/env python3
"""Decide whether the pending Bash command may commit, or may run a lint or formatter.

Read by `.cupcake/signals/commit_authorization.sh`, consumed by
`.cupcake/policies/claude/git_commit_authorization.rego` (commits) and
`.cupcake/policies/claude/no_lint_before_commit.rego` (lints and formatters).

User directive 2026-10-17, verbatim: "Lets have a subagent policy to never run lints or formatting
or perform formatting ourselves until we are just about to commit, and only commit when authorized
instead of what your agent just did which is tank my FPS with a commit to a worktree when the files
wouldn't be lost anyway because we are in a virgin worktree in a persistent drive."

So there are two questions, and one authorization answers both:

* A commit is allowed only when the last message the user typed is exactly `authorize commit`, and
  that message has not already paid for a commit that landed. One message buys one landed commit.
  "Exactly" means every non-blank line of the message is an authorization phrase and one is
  `authorize commit`; the others may be `authorize <sha>` lines, which the push reader spends
  (`cupcake_push_authorization.authorization_lines`, user directive: "accept messages that only
  contain authorization messages"). Any other text authorizes nothing.
* A lint or formatter run is allowed only while such a message is live: the last message the user
  typed is `authorize commit` and no commit it paid for has landed. That is "just about to commit".
  Lint runs do not spend it.

A subagent gets neither, whatever the transcript says.

Output: one tab-separated line, or nothing when stdin is not an event:

    `<commit verdict> <lint verdict> <detail>`

where the commit verdict is `AUTHORIZED`, `DENIED`, or `-` when the command holds no commit, and
the lint verdict is `LIVE` or `DENIED`. Each policy lifts its deny only on its own allowing word,
so a crash, a timeout or empty output keeps both denied.

# Which message is the user's

The transcript is read once, with no waiting. In the main session the pending tool call's own
`tool_use` line is not on disk while PreToolUse hooks run: Claude Code writes it after they return
(measured 2026-10-17 and 2026-10-18; a reader that waited 3 s for it refused
commits that way in sessions a66cf759, 7d2f4a9b and e75d8996). So:

1. When the call's line is there, the conversation chain is walked back from it through
   `parentUuid`, as `cupcake_push_authorization.prompt_and_chain` does. A second entry holding the
   same tool call id is refused.
2. When it is not, the chain is walked back from the newest entry in the file instead: what is on
   disk then is the conversation up to this call, and the call descends from its newest entry. An
   entry whose parent is not in the file yet (written ahead of it) is stepped over, up to
   `HEAD_CANDIDATES` of them.

Either way a transcript repeating an entry uuid is refused, the walk ends at a root or at a
compaction summary (one made inside the turn the walk is in is crossed instead, and the prompt
beyond it counts only when it opened that turn: `cupcake_push_authorization.cross_compaction`), and
it stops at the first genuine typed prompt as `cupcake_push_authorization.prompt_text`
defines one: a `type: user` entry with `origin.kind == "human"`, `promptSource` of `typed` or
`queued`, not meta, not a compaction summary, not a sidechain; or a message the user typed while a
turn was running, which reaches the chain only as an attachment with `attachment.type ==
"queued_command"`, `commandMode == "prompt"` and `origin.kind == "human"` (see
`cupcake_push_authorization.queued_prompt_text`). Nothing else is a prompt. In particular the
harness nudge "The user hasn't heard from you in a while" is a `type: attachment` entry with
`attachment.type == "silent_turn_reminder"` (1,518 of them in the 40 newest transcripts, none ever
recorded any other way), and task notifications, system reminders, hook output, tool results and
peer agents' messages fail the test too. `suggestion_accepted` fails on purpose: the model wrote
that text and the user pressed enter. That, not the nudge, is what refused the 2026-10-21 commit in
session 7d2f4a9b, so a refusal says so when it walked past an accepted `authorize commit`
suggestion. A mid-turn message both authorizes and revokes, like any other the user types: until
2026-11-08 it did neither, and an `authorize <sha>` typed mid-turn was refused for that (session
5f9be448).

What the second path gives up, stated plainly: with no `tool_use_id` to anchor on, an entry
appended to the transcript by something other than Claude Code would be read as the newest one.
`.cupcake/policies/claude/transcript_write_guard.rego` refuses the direct ways of writing it.

# One landed commit per message

The commit itself must be one plain `git [-C <dir>] [-c <k>=<v>] commit ...` with nothing a shell
would run around it: no separators, pipes, redirects, heredocs, comments or command substitutions
outside quotes. A message goes in single quotes or through `-F <file>`.

When a commit is admitted, `.cupcake/state/commit-authorizations.jsonl` (gitignored) records the
message uuid, the tool call, the directory the commit runs in and that repository's state: `HEAD`'s
commit, the size of `HEAD`'s reflog, and a digest of the reflog's last bytes at that size. The last
record for a message names the call holding it. The message is spent once a commit landed, which is
read from the reflog, not from `HEAD`:

* A holder Claude Code refused before it ran (`shared.call_outcome` is False) landed nothing,
  whatever happened to the repository afterwards.
* Otherwise every reflog entry written since admission is read. `git commit` names each entry it
  writes `commit: <subject>` (or `commit (amend|initial|merge|...): `, builtin/commit.c), and the
  entry stays even when the commit is reset away. One such entry, or one line that cannot be read
  as an entry, means a commit landed. A reflog that shrank, whose bytes before the admitted size
  changed, or that cannot be read, cannot say, and counts as landed (the closed way). Only with no
  reflog at admission and none now is `HEAD` compared instead, and any move counts as landed.

Until 2026-12-03 any change to `HEAD` or its reflog counted as a landed commit. That spent the
user's reply on `toolu_01KpMdiYTeEE6Ae5SKusWE15` (session 9853a628): `git_block_main_commit`
refused it in a worktree mid-rebase, then `git rebase --abort` and `git checkout -B` grew the reflog
with `rebase (abort)`, `branch: Reset` and `checkout:` entries, and the retry was refused as
"already spent" though no commit had been made.

A different call is refused while the holder's commit landed (above) and while the holder has not
finished: no result yet, an interrupted result, or a backgrounded run whose task notification has
not arrived. The holder's result is read as the push reader reads it
(`cupcake_push_authorization.tool_result`): from the chain, or, for a holder issued in parallel with
other calls in one reply, off the chain when `side_result` vouches for it. A holder that finished
without landing a commit lets the new call
take the message over, and the record says which call it replaces. That covers a commit another
policy refused before it ran (2026-10-20, and 2026-12-03 above) and one the pre-commit hook rejected
(2026-10-21, session e75d8996: the reply was spent on `toolu_018ZgyazJW1ySE2LDBbg42qd`, whose hook
failed, and no retry could succeed). The same tool call evaluated again, by a second hook, is the
same commit. A directory that is in no repository records that, since no commit can land there,
and counts as landed only if it has become a repository since. A record from before repository
states were kept counts as spent unless Claude Code refused its call before it ran.

`CUPCAKE_COMMIT_AUTHORIZATION_STATE` names a different record file; the policy regression runners
use it so their fixtures never write to this checkout's record. It cannot create an authorization,
only choose where spends are kept, which deleting the file already allows.
"""
from __future__ import annotations

import fcntl
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import time
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import cupcake_push_authorization as shared  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_STATE_FILE = REPO_ROOT / ".cupcake" / "state" / "commit-authorizations.jsonl"

AUTH_PHRASE = "authorize commit"

# How many newest entries the head walk may try when the walk from one runs into a parent the file
# does not hold yet: room for the few hook attachments a call could collect before its own line.
HEAD_CANDIDATES = 16

# Each git read is one `rev-parse`, a few milliseconds; the signal script stops the whole reader
# at 4.5 s.
GIT_SECONDS = 1.5

# Variables that would point git somewhere other than the directory the commit runs in. The
# agent's shell does not keep exported state between calls, so the commit sees none of them.
GIT_LOCATION_VARIABLES = ("GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE",
                          "GIT_OBJECT_DIRECTORY", "GIT_NAMESPACE")

NO_REPOSITORY = {"repository": False}

# `<status>` values a task notification carries once its task has ended, measured over the 60
# newest transcripts on 2026-10-21: completed, failed, killed, stopped.
TASK_ENDED = {"completed", "failed", "killed", "stopped"}
BACKGROUND_RE = re.compile(r"running in background with ID: ([A-Za-z0-9_-]+)")
TASK_NOTIFICATION_RE = re.compile(r"<task-notification>(.*?)</task-notification>", re.S)

# A git commit invocation anywhere in the text, global options allowed between `git` and `commit`.
# Broad on purpose: this only chooses whether the commit verdict is computed, and the policy, not
# this, decides whether the command commits.
COMMIT_RE = re.compile(
    r"(?:^|[\s;&|(`'\"])git(?:\s+(?:-C|-c|--git-dir|--work-tree)(?:=|\s+)\S+|\s+--[\w-]+(?:=\S+)?)*"
    r"\s+commit(?:\s|$|[;&|)`'\"])"
)

UNQUOTED_REFUSED = set(";&|<>()`#\n\r")

# The words `commit_authorization.sh` filters on, applied to the command alone: the signal script
# can only test the whole event, whose transcript path or cwd may hold one of them by accident.
# A command naming none of them is neither a commit nor a lint, and gets no line.
TRIGGER_WORDS = ("commit", "fmt", "clippy", "shellcheck", "ruff", "black", "prettier", "eslint",
                 "isort", "flake8", "pylint", "mypy", "taplo", "dprint", "clang-format", "yamllint",
                 "markdownlint", "stylua", "biome", "comment-caps", "lossy-utf8", "check.sh", "--fix")


class Refused(Exception):
    pass


def state_file() -> Path:
    override = os.environ.get("CUPCAKE_COMMIT_AUTHORIZATION_STATE")
    return Path(override) if override else DEFAULT_STATE_FILE


def emit(commit: str, lint: str, detail: str) -> None:
    detail = detail.replace("\t", " ").replace("\n", " ")
    sys.stdout.write(f"{commit}\t{lint}\t{detail}")


# --- the commit command ------------------------------------------------------------------------

def check_shell_shape(command: str) -> None:
    """Refuse anything a shell would run besides the one command: operators, substitutions."""
    state, i = None, 0
    while i < len(command):
        c = command[i]
        if state == "'":
            if c == "'":
                state = None
        elif state == '"':
            if c == "\\":
                i += 1
            elif c == '"':
                state = None
            elif c == "`" or command.startswith("$(", i):
                raise Refused("the commit message holds a command substitution")
        else:
            if c == "\\":
                i += 1
            elif c in "'\"":
                state = c
            elif c in UNQUOTED_REFUSED or command.startswith("$(", i):
                raise Refused("the commit carries shell syntax around it (a separator, pipe, "
                              "redirect, heredoc, comment or substitution); run it alone as "
                              "`git commit -F <file>` or with a single-quoted `-m`")
        i += 1
    if state is not None:
        raise Refused("the commit command has an unclosed quote")


def parse_commit(command: str, cwd: str | None) -> str:
    """The absolute directory the commit runs in, or raise Refused."""
    check_shell_shape(command)
    try:
        tokens = shlex.split(command)
    except ValueError:
        raise Refused("the commit command could not be tokenized")
    if not tokens or tokens[0] != "git":
        raise Refused("the command does not start with `git`")
    directory = cwd
    found = shared.walk_git_globals(tokens, 1)
    for option in found.options:
        # `-C <dir>` and `-c <value>` only: not a joined `-C<dir>`, which git refuses, nor any
        # other option.
        if option.word not in ("-C", "-c"):
            raise Refused("only `git [-C <dir>] commit ...` can be authorized")
        if option.value is None:
            raise Refused(f"`{option.word}` has no value")
        if option.word == "-C":
            # git resolves each `-C` against the one before it, as os.path.join does.
            target = option.value
            if not os.path.isabs(target) and directory is None:
                raise Refused("the event names no working directory to resolve `-C` against")
            directory = os.path.join(directory or "", target)
    i = found.sub
    if i is None or tokens[i] != "commit":
        raise Refused("only `git [-C <dir>] commit ...` can be authorized")
    if directory is None:
        raise Refused("the event names no working directory, so the repository is unknown")
    return os.path.abspath(directory)


# --- the repository a commit lands in ----------------------------------------------------------

def git_run(args: list[str], cwd: str) -> subprocess.CompletedProcess | None:
    env = {k: v for k, v in os.environ.items() if k not in GIT_LOCATION_VARIABLES}
    env["LC_ALL"] = "C"
    try:
        return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True,
                              timeout=GIT_SECONDS, env=env)
    except (OSError, subprocess.SubprocessError):
        return None


# How many bytes before the admitted reflog size are digested, so a reflog rewritten since (expired,
# truncated and regrown) is told apart from one that only grew.
TAIL_BYTES = 4096

# The reflog message `git commit` writes: `commit`, `commit (amend)`, `commit (initial)`,
# `commit (merge)`, `commit (cherry-pick)`, then `: <subject>` (builtin/commit.c, git 2.56).
COMMIT_ENTRY_RE = re.compile(r"commit(?: \([^)]*\))?: ")

# One reflog line: `<old oid> <new oid> <ident> <time> <zone>`, then `\t<message>` unless the
# message is empty (refs/files-backend.c), which a commit's never is.
REFLOG_LINE_RE = re.compile(r"[0-9a-f]{40,64} [0-9a-f]{40,64} [^\t]*(?:\t(.*))?")


def reflog_file(directory: str) -> str | None:
    """The absolute path of `HEAD`'s reflog for `directory`, or None when git cannot say."""
    proc = git_run(["rev-parse", "--git-path", "logs/HEAD"], directory)
    if proc is None or proc.returncode != 0:
        return None
    return os.path.join(directory, proc.stdout.strip())  # an absolute path stays as it is


def tail_digest(fh, size: int) -> str:
    """sha256 of the `TAIL_BYTES` of the open reflog `fh` that end at byte `size`."""
    start = max(0, size - TAIL_BYTES)
    fh.seek(start)
    return hashlib.sha256(fh.read(size - start)).hexdigest()


def repo_state(directory: str) -> dict | None:
    """What a commit landing in `directory` changes, or None when that cannot be read.

    `{"head": <head's commit, "" while unborn>, "reflog": <bytes in head's reflog, -1 for none>,
    "tail": <tail_digest at that size, while there is a reflog>}`, or `NO_REPOSITORY` when the
    directory does not exist or is in no repository, where git refuses to commit at all.
    """
    if not os.path.isdir(directory):
        return dict(NO_REPOSITORY)
    proc = git_run(["rev-parse", "--git-path", "logs/HEAD"], directory)
    if proc is None:
        return None
    if proc.returncode != 0:
        return dict(NO_REPOSITORY) if "not a git repository" in proc.stderr else None
    log = os.path.join(directory, proc.stdout.strip())
    head = git_run(["rev-parse", "-q", "--verify", "HEAD^{commit}"], directory)
    if head is None or head.returncode not in (0, 1):
        return None
    state = {"head": head.stdout.strip() if head.returncode == 0 else "", "reflog": -1}
    try:
        with open(log, "rb") as fh:
            size = os.fstat(fh.fileno()).st_size
            state["reflog"] = size
            state["tail"] = tail_digest(fh, size)
    except FileNotFoundError:
        pass
    except OSError:
        return None
    return state


def reflog_since(directory: str, then: dict) -> list[str] | None:
    """The reflog lines `HEAD` gained in `directory` since `then` was read, or None when the reflog
    cannot be followed back to that point: unreadable, shrunk, or rewritten before it."""
    size = then.get("reflog")
    if not isinstance(size, int) or isinstance(size, bool):
        return None
    path = reflog_file(directory)
    if path is None:
        return None
    try:
        with open(path, "rb") as fh:
            now = os.fstat(fh.fileno()).st_size
            start = max(size, 0)
            if now < start:
                return None
            tail = then.get("tail")
            if size > 0 and tail is not None and tail_digest(fh, size) != tail:
                return None
            fh.seek(start)
            data = fh.read(now - start)
    except FileNotFoundError:
        return [] if size == -1 else None
    except OSError:
        return None
    return data.decode("utf-8", "replace").splitlines()


def commit_entry(line: str) -> bool:
    """Whether a reflog line records a commit, counting a line that is not an entry as one."""
    m = REFLOG_LINE_RE.fullmatch(line)
    return m is None or COMMIT_ENTRY_RE.match(m.group(1) or "") is not None


# --- the transcript ----------------------------------------------------------------------------

def message_text(entry: dict) -> str | None:
    content = (entry.get("message") or {}).get("content") if isinstance(entry.get("message"), dict) else None
    if isinstance(content, str):
        return content
    if isinstance(content, list) and content and all(
            isinstance(b, dict) and b.get("type") == "text" and isinstance(b.get("text"), str)
            for b in content):
        return "".join(b["text"] for b in content)
    return None


NO_PROMPT = "no message typed by the user precedes this tool call"


def walk(start: dict, by_uuid) -> tuple[str, str, list[dict]] | None:
    """(uuid, text, chain) of the first genuine prompt back from `start`, the chain newest first.

    None when the walk reaches a parent the transcript does not hold yet. Raises Refused at a root
    or a compaction summary, where the conversation legitimately ends without one; when the walk
    passed an accepted `authorize commit` suggestion on the way, the refusal says so, since that is
    the reply the user will think they gave (session 5ec7b779, 2026-11-11: a lint after a compaction
    was refused as "no message typed by the user since the conversation was last compacted", and the
    accepted suggestion right after the summary went unmentioned).
    """
    node, seen, chain, crossed = start, set(), [], False
    while True:
        uid = node.get("uuid")
        if uid in seen:
            raise Refused("the transcript's conversation chain loops, so it cannot be trusted")
        seen.add(uid)
        chain.append(node)
        text = shared.prompt_text(node)
        if text is not None and isinstance(uid, str):
            if crossed:
                # Session 1c016547: the user's `authorize commit` opened a turn, the
                # harness compacted at its start, and the commit it paid for was refused.
                shared.same_turn_or_refuse(node, chain, by_uuid, shared.COMPACTED)
            return uid, text, chain
        if node.get("type") == "user" and node.get("isCompactSummary"):
            after = shared.cross_compaction(node, chain, seen, by_uuid)
            if after is not None:
                node, crossed = after, True
                continue
            raise Refused(suggestion_reason(chain)
                          or "no message typed by the user since the conversation was last compacted")
        parent = node.get("parentUuid")
        if not isinstance(parent, str):
            raise Refused(suggestion_reason(chain) or NO_PROMPT)
        node = by_uuid.get(parent, node)
        if node is None:
            return None


def locate(path: str, tool_use_id: str) -> tuple[str, str, list[dict], shared.TranscriptIndex]:
    """(uuid, text, chain, index) of the last prompt the user typed before this tool call, with
    the index the chain was walked in (a holder's result off the chain is read through it).

    The file is mapped once and only the lines the answer needs are parsed
    (`cupcake_push_authorization.TranscriptIndex`): parsing all of a 183 MB transcript is what ran
    past the signal's 4.5 s under load on 2026-11-26. The walk is repeated when the index had to
    scan further back to cover the chain it found (`TranscriptIndex.covers`).
    """
    index = shared.TranscriptIndex(shared.map_file(path))
    while True:
        found = chain_in(index, tool_use_id)
        if index.covers(found[2]):
            return (*found, index)


def chain_in(by_uuid, tool_use_id: str) -> tuple[str, str, list[dict]]:
    """`locate`'s answer from the index, read as far as it has scanned."""
    by_uuid.check_unique_uuids()
    holders = by_uuid.holders(tool_use_id)
    if len(holders) > 1:
        raise Refused("the transcript holds this tool call more than once, so it cannot be trusted")
    if holders:
        found = walk(holders[0], by_uuid)
        if found is None:
            raise Refused(NO_PROMPT)
        return found
    for head in by_uuid.newest(HEAD_CANDIDATES):
        found = walk(head, by_uuid)
        if found is not None:
            return found
    raise Refused("the newest transcript entries do not link back to a message the user typed")


def suggestion_reason(chain: list[dict]) -> str | None:
    """The refusal naming an accepted `authorize commit` suggestion on `chain`, or None."""
    for e in chain:
        origin = e.get("origin")
        if (e.get("type") == "user" and isinstance(origin, dict) and origin.get("kind") == "human"
                and e.get("promptSource") == "suggestion_accepted"
                and (message_text(e) or "").strip() == AUTH_PHRASE):
            return ("the user's `authorize commit` was an accepted prompt suggestion, text the "
                    "model wrote and the user only sent, and only a reply the user typed counts")
    return None


def not_phrase_reason(chain: list[dict]) -> str:
    return suggestion_reason(chain) or "the user's last message is not `authorize commit`"


def result_entry(chain: list[dict], tool_use_id: str,
                 index=None) -> tuple[int, dict, dict] | None:
    """(position in `chain`, entry, block) of that call's tool_result, or None.

    Read by `shared.tool_result`: from the chain, or, for a call issued in parallel with others in
    one reply, off the chain when `shared.side_result` vouches for it (2026-12-04, session
    6e062273); the position is then that of the chain entry that vouches for it.
    """
    found = shared.tool_result(chain, tool_use_id, index)
    if found is None:
        return None
    position, entry = found
    block = next(b for b in shared.tool_result_blocks(entry) if b.get("tool_use_id") == tool_use_id)
    return position, entry, block


def block_text(block: dict) -> str:
    content = block.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(b.get("text", "") for b in content if isinstance(b, dict) and isinstance(b.get("text"), str))
    return ""


def notification_texts(entry: dict) -> list[str]:
    origin = entry.get("origin")
    if entry.get("type") == "user" and isinstance(origin, dict) and origin.get("kind") == "task-notification":
        text = message_text(entry)
        return [text] if text else []
    attachment = entry.get("attachment")
    if (entry.get("type") == "attachment" and isinstance(attachment, dict)
            and attachment.get("type") == "queued_command"
            and attachment.get("commandMode") == "task-notification"
            and isinstance(attachment.get("prompt"), str)):
        return [attachment["prompt"]]
    return []


def task_ended(newer: list[dict], tool_use_id: str, task_id: str | None) -> bool:
    """Whether a notification in `newer` says that background task has ended."""
    for e in newer:
        for text in notification_texts(e):
            for block in TASK_NOTIFICATION_RE.findall(text):
                ours = (f"<tool-use-id>{tool_use_id}</tool-use-id>" in block
                        or (task_id is not None and f"<task-id>{task_id}</task-id>" in block))
                status = re.search(r"<status>([^<]*)</status>", block)
                if ours and status and status.group(1).strip() in TASK_ENDED:
                    return True
    return False


def holder_finished(chain: list[dict], tool_use_id: str, index=None) -> bool:
    """Whether that tool call has finished, read from the result Claude Code wrote for it.

    Finished: it has a result that is not an interrupt and not a background launch, or it was
    launched in the background and a later notification says the task ended. Anything else -- no
    result yet, an interrupt (the process may still be finishing), a background task with no
    notification -- is not known to have finished.
    """
    found = result_entry(chain, tool_use_id, index)
    if found is None:
        return False
    position, entry, block = found
    if entry.get("toolDenialKind") == "cancelled":
        return False
    meta = entry.get("toolUseResult")
    meta = meta if isinstance(meta, dict) else {}
    if meta.get("interrupted") is True:
        return False
    m = BACKGROUND_RE.search(block_text(block))
    task_id = meta.get("backgroundTaskId") if isinstance(meta.get("backgroundTaskId"), str) else None
    if m or task_id:
        return task_ended(chain[:position], tool_use_id, task_id or m.group(1))
    return True


# --- the record of admitted commits ------------------------------------------------------------

def records_for(lines, message_uuid: str) -> list[dict]:
    out = []
    for line in lines:
        try:
            rec = json.loads(line)
        except ValueError:
            continue
        if isinstance(rec, dict) and rec.get("message_uuid") == message_uuid:
            out.append(rec)
    return out


def landed(rec: dict) -> str | None:
    """Why the commit `rec` admitted counts as landed, or None while no commit landed in its
    repository since (the module docstring, "One landed commit per message")."""
    directory, then = rec.get("repo"), rec.get("state")
    if not isinstance(directory, str) or not isinstance(then, dict):
        return "that `authorize commit` was already spent on a commit"
    if then.get("repository") is False:
        now = repo_state(directory)
        if now is not None and now.get("repository") is False:
            return None
        return (f"that `authorize commit` paid for a commit in {directory}, which was in no "
                "repository then and is in one now (or cannot be read), so it counts as spent")
    lines = reflog_since(directory, then)
    if lines is None:
        return (f"that `authorize commit` paid for a commit in {directory}, whose reflog can no "
                "longer be read back to when it was admitted, so it counts as spent")
    if any(commit_entry(line) for line in lines):
        return (f"that `authorize commit` was already spent: a commit landed in {directory} after "
                "the one it paid for was admitted")
    if then.get("reflog") == -1 and not lines:
        # No reflog then or now, so nothing records what moved `HEAD`: any move counts.
        now = repo_state(directory)
        if now is None or now.get("head") != then.get("head"):
            return (f"that `authorize commit` was already spent: HEAD in {directory}, which keeps no "
                    "reflog, has moved since the commit it paid for was admitted")
    return None


def spent_reason(rec: dict, chain: list[dict], index=None) -> str | None:
    """Why the message `rec` holds can pay for no more commits or lints, or None while it is live."""
    holder = rec.get("tool_use_id")
    # Claude Code refused the holder before it ran (`shared.call_outcome` is False only then), so it
    # landed nothing, whatever moved `HEAD` since (2026-12-03, see the module docstring).
    if isinstance(holder, str) and shared.call_outcome(chain, holder, index) is False:
        return None
    if "state" not in rec:
        # Written before commits were judged by their repository.
        return "that `authorize commit` was already spent on a commit"
    return landed(rec)


def take_over_refusal(rec: dict, chain: list[dict], index=None) -> str | None:
    """Why another call may not take the message from `rec`'s holder, or None when it may."""
    reason = spent_reason(rec, chain, index)
    if reason is not None:
        return reason
    holder = rec.get("tool_use_id")
    if "state" in rec and not holder_finished(chain, str(holder), index):
        return (f"that `authorize commit` is held by commit {holder}, which has not finished or "
                "was interrupted, so whether it lands is not known yet")
    return None


def live_reason(message_uuid: str, chain: list[dict], index=None) -> str | None:
    """None while the message can still pay for a commit (lints may run), else why it cannot."""
    try:
        with open(state_file(), encoding="utf-8") as fh:
            records = records_for(fh, message_uuid)
    except OSError:
        return None
    return spent_reason(records[-1], chain, index) if records else None


def spend(message_uuid: str, tool_use_id: str, directory: str, state: dict,
          chain: list[dict], index=None) -> str | None:
    """Record this commit against the message: None when it may go, else why it may not."""
    path = state_file()
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "a+", encoding="utf-8") as fh:
        fcntl.flock(fh, fcntl.LOCK_EX)
        fh.seek(0)
        records = records_for(fh, message_uuid)
        record = {"message_uuid": message_uuid, "tool_use_id": tool_use_id, "repo": directory,
                  "state": state, "at": time.time()}
        if records:
            holder = records[-1].get("tool_use_id")
            if holder == tool_use_id:
                return None  # the same call evaluated again, by a second hook
            if any(r.get("tool_use_id") == tool_use_id for r in records):
                return "that `authorize commit` has moved on from this tool call to a later one"
            refusal = take_over_refusal(records[-1], chain, index)
            if refusal is not None:
                return refusal
            record["replaces"] = holder
        fh.seek(0, os.SEEK_END)
        fh.write(json.dumps(record) + "\n")
        return None


# --- the decision ------------------------------------------------------------------------------

def decide(event: dict) -> tuple[str, str, str] | None:
    tool_input = event.get("tool_input") if isinstance(event.get("tool_input"), dict) else {}
    command = tool_input.get("command") if isinstance(tool_input.get("command"), str) else ""
    if not any(word in command for word in TRIGGER_WORDS):
        return None
    is_commit = COMMIT_RE.search(command) is not None
    commit_denied = "DENIED" if is_commit else "-"

    if event.get("agent_id"):
        return (commit_denied, "DENIED",
                "a subagent never commits and never runs lints or formatters; the main session "
                "does both, and only after the user's `authorize commit`")

    path, tool_use_id = event.get("transcript_path"), event.get("tool_use_id")
    if not isinstance(path, str) or not os.path.isfile(path):
        return commit_denied, "DENIED", "the session transcript is not readable"
    if not isinstance(tool_use_id, str) or not tool_use_id:
        return commit_denied, "DENIED", "the event names no tool call"
    try:
        message_uuid, text, chain, index = locate(path, tool_use_id)
    except (Refused, shared.Refused) as r:
        return commit_denied, "DENIED", str(r)

    if not shared.authorizes_commit(text):
        return commit_denied, "DENIED", not_phrase_reason(chain)

    previous = live_reason(message_uuid, chain, index)
    lint = "LIVE" if previous is None else "DENIED"
    if not is_commit:
        return "-", lint, message_uuid if previous is None else previous
    if previous is not None:
        return "DENIED", "DENIED", previous

    cwd = event.get("cwd") if isinstance(event.get("cwd"), str) and event.get("cwd") else None
    try:
        directory = parse_commit(command.strip(), cwd)
    except Refused as r:
        return "DENIED", lint, str(r)
    state = repo_state(directory)
    if state is None:
        return "DENIED", lint, (f"the repository at {directory} could not be read, so whether "
                                "the commit lands could not be checked")
    refusal = spend(message_uuid, tool_use_id, directory, state, chain, index)
    if refusal is not None:
        return "DENIED", "DENIED", refusal
    return "AUTHORIZED", lint, message_uuid


def main() -> int:
    try:
        event = json.loads(sys.stdin.read() or "{}")
    except ValueError:
        return 0
    if not isinstance(event, dict):
        return 0
    try:
        verdict = decide(event)
        if verdict is not None:
            emit(*verdict)
    except Exception as exc:  # noqa: BLE001 -- any failure must deny, and say so
        emit("DENIED", "DENIED", f"the authorization reader failed: {type(exc).__name__}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
