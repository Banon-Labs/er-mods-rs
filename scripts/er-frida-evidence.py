#!/usr/bin/env python3
"""Record and judge Frida evidence, so a Rust edit has to be preceded by a measurement.

# Why this exists

User directive 2026-09-16, after the agent tore the game down twice and ran two build/relaunch
cycles to land a change whose mechanism was never measured: "why would you build, if you haven't
proven you can do it with Frida yet?" AGENTS.md already said it -- "The order is Frida, then Frida,
then Frida, and only then a DLL ... Build a DLL when the mechanism is already known and the code is
the product, never to find something out" -- and the agent did it anyway. A note that is ignored is
not a rule, so this is the executable half.

`.cupcake/policies/claude/no_rust_edit_without_frida_proof.rego` refuses a Write/Edit under
`crates/**/*.rs` unless this says `PROVEN`, and the `--check` verdict is the only thing that opens
that door.

# What counts as evidence

A record is appended by the Frida entry points themselves when a session ends, carrying what that
session actually did: the agent file, the pid it attached to, how many `send()` messages came back,
how long it ran, and the crates it was taken for. A session that attached and observed nothing
reports `messages=0` and does not count -- the point is going and looking, and a watcher that saw
nothing did not look at anything.

The log lives under `XDG_STATE_HOME` (default `~/.local/state/er-mods-rs/`), not in the repo, and
the policy refuses a Write, Edit, MultiEdit or NotebookEdit whose target is `frida-evidence.jsonl`,
so the gate's evidence is not a file the gated write tools can create.

# Every record names the crates it is evidence for

A record licenses edits to the crates it names and to no other. A Frida session names them when it
starts (`er-frida-watch.py --crate <crate>`, repeatable, and the same flag on every proof script
that records a session); a session started without one is evidence for no crate.

Measured 2026-12-02, the failure this exists for. Until then a Frida record named no crate and
opened every crate at once. The newest record in the log was a session of
`scripts/frida/fp-regen.js` (pid 364, 55 messages), which measured FP regeneration, and it let a
subagent edit `crates/er-npc-summons/src/addr.rs` and `mimic_hooks.rs` to add a new GetSpawnPos
address: an edit no part of that session had looked at. So one measurement of anything licensed a
change to everything, which is the "I looked once" excuse this gate was written to refuse.

The crate is named, not derived from the addresses an agent hooks. Deriving it was considered and
rejected on that very session: `fp-regen.js` reads `WorldChrMan` at `0x143d6d018`, and
`crates/er-npc-summons/build.rs` declares the same global, so a rule that licensed every crate
sharing an address with the agent would have licensed the edit above. The game's globals are
shared by most crates; a shared address says nothing about what was measured.

A check with no crate to judge -- a Bash command that names no crate path, such as a teardown --
reports the newest record as before, with the crates it names, because
`teardown_must_relaunch.rego` asks only whether a measurement was taken. That verdict opens no
crate path, because no crate path is being written.

# The second instrument, and the blind spot it closes

Frida reaches the game. It does not reach our own DLLs. A release `cdylib` in this workspace
exports `DllMain` and nothing else, so an unexported Rust static, a `pub(crate)` seam, or the
question "which of our functions calls which of our setters" has no address for `Interceptor` to
attach to and no name for `DebugSymbol` to resolve. For that class of change the gate used to
demand an instrument which physically cannot see the subject, and an agent facing it either stalls
or reaches for the forgery routes named below -- neither of which is the behaviour this was written
to get.

Measured 2026-09-19, which is the run this section exists for. `er-save-game-row` opened its
destination browser undressed because `gfx_swap::set_profile_05_010_edit_armed` has exactly one
caller, in `arm::arm_standalone`, and that shell hand-rolled its arm instead. (It merged into
`er-quit-menu` on 2026-09-20 and `arm_standalone` took over its installs; the example below names
the crate as it was measured.) The defect was already measured -- by our own code, at the branch,
in a live run:

    05_010 stats-panel edit not armed -- no browse row and no host that dresses a character row
    served 05_010_profileselect (the picker's own cache key) ... memory_replacement=false

That is not weaker than a Frida hook. At a branch it is stronger: a hook outside the module has to
infer which way the branch went from its effects, while the branch itself says so. So in-process
telemetry from a live run is admitted as evidence -- under three conditions that keep it a
measurement rather than an assertion:

  * the quoted line must be present verbatim in the named log, so it comes off a run rather than
    out of an argument;
  * the log must be newer than the last committed Rust change, the same staleness rule Frida
    evidence lives under;
  * it licenses one crate -- the shell whose telemetry it is -- and not the tree.

    python3 scripts/er-frida-evidence.py --record-telemetry \
        --crate er-save-game-row \
        --log "$GAME/er-save-game-row.log" \
        --line "05_010 stats-panel edit not armed"

# The third instrument: a function matched by its bytes across builds

The repo prefers static RE to a runtime trace, and a new game address is
usually grounded that way: the function's opening bytes in the installed build's flat image,
branch targets and rip-relative displacements wildcarded, found once in an older build where Ghidra
names and decompiles it. GetSpawnPos in `er-npc-summons` was grounded so (2.7.2.0 `0x4bca30`,
1.16.2 `0x1404bc430`). No Frida session is needed to know which function an address is, so the
gate admits that match as evidence -- performed here, by the recorder, not quoted from elsewhere:

    python3 scripts/er-frida-evidence.py --record-static --crate er-npc-summons \
        --rva 0x4bca30 --reference-image eldenring-deobf.bin --reference-va 0x1404bc430 \
        --pattern '48 89 5c 24 08 55 48 8d 6c 24 e0 48 81 ec 20 01 00 00 48 8b 05 ?? ?? ?? ?? ...'

It records only when every one of these holds, each read off the two images:

  * the installed build's image (`eldenring-deobf-1.17.2.bin`, the repo's or the main checkout's
    copy) and the reference image are different files, so the match is across builds;
  * both addresses are function entries, a `BeginAddress` in that image's `.pdata`;
  * the pattern has at least `MIN_STATIC_CONCRETE` bytes that are not wildcards;
  * the pattern matches each image exactly once, at the address claimed for it.

The record names the crate, the address, both images with their sha256, the pattern, and the
command that reproduces the match. It is scoped and spent like telemetry: one crate, until the next
Rust commit to that crate. It proves which function an address is; it does not prove what the
function does at runtime, and an edit that needs that still needs a Frida session.

# How far that goes, honestly

This heading used to read "and why it cannot be written by hand", which was false, and a false claim
here is worse than the hole it papers over -- the next agent believes it. Measured against the live
engine 2026-09-16, with no evidence present, every one of these was allowed:

    python3 scripts/er-frida-evidence.py --record --agent x --pid 1 --messages 12 --seconds 9
    echo '{"at": 9999999999, "messages": 12}' >> ~/.local/state/er-mods-rs/frida-evidence.jsonl
    an Edit to this file, to `.cupcake/signals/frida_evidence.sh`, or to the policy itself
    a Bash `cat > crates/<crate>/src/lib.rs <<EOF`, which is not an Edit and is not routed

The last one has since been routed (2026-09-22), and a Write or Edit to the log itself is refused
(2026-12-02). The first two still go through, now with a `--crate` or a `"crates"` key added, and
so does a Frida session started with `--crate` naming a crate it never looks at: the crate a
session names is the agent's declaration, made before the session and printed in every verdict,
not something the recorder can check.
Each of those is one command. So this is a gate against an agent that reaches for a build when it
should reach for a hook -- the failure it was written for -- and not against one that has decided to
get around it. Treat the two differently: the first is what the refusal text talks to, and the
second is a choice no amount of rego reaches.

# What makes a record stale

Evidence is spent by a commit. A record counts only if it is newer than the newest committed Rust
change, so one measurement licenses the edits of one change and the next change needs its own.
Without that the first Frida run of a session would license every edit after it forever, which is
the same "I looked once" excuse in a machine-readable costume.

Only a commit to the crate being edited spends it. The signal hands `--check` the pending event on
stdin (`--event -`), and the reader maps each edit target to its crate directory under `crates/` or
`third_party/`; the spending commit is then the newest `*.rs` commit inside those directories. A
target outside any crate, or an event with no target at all, falls back to every `crates/**/*.rs`
commit, which is the rule as it stood before. Measured 2026-10-02: an `er-r3-view` measurement was
spent by `54943582` (er-gfx) and `4839ac39` (overlay), neither of which touched `er-r3-view`, and
the next `er-r3-view` edit was refused for a change that could not have used the measurement.

    python3 scripts/er-frida-evidence.py --record --agent scripts/frida/x.js --pid 388 --messages 12 \
        --crate er-npc-summons
    python3 scripts/er-frida-evidence.py --check --target crates/er-npc-summons/src/addr.rs
    python3 scripts/er-frida-evidence.py --selftest
"""

from __future__ import annotations

import argparse
import bisect
import difflib
import hashlib
import itertools
import json
import os
import pathlib
import re
import shlex
import struct
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import pe_image  # noqa: E402 - repo-local, found through the sys.path line above

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent


def state_dir() -> pathlib.Path:
    """Where the evidence log lives: user state, deliberately outside the repo."""
    root = os.environ.get("XDG_STATE_HOME") or os.path.join(
        os.path.expanduser("~"), ".local", "state"
    )
    return pathlib.Path(root) / "er-mods-rs"


def log_path() -> pathlib.Path:
    override = os.environ.get("ER_FRIDA_EVIDENCE_LOG")
    if override:
        return pathlib.Path(override)
    return state_dir() / "frida-evidence.jsonl"


def head_commit_time(repo: pathlib.Path, pathspecs: list[str] | None = None) -> int | None:
    """When the newest committed Rust change landed, or `None` outside a repo.

    A record older than this is spent: the change it measured has been committed, and the next
    change needs its own measurement.

    "Rust change" and not "commit". The gate this feeds exists to stop a `.rs` file under
    `crates/` being written without somebody going and looking first, so the thing that consumes
    a measurement is a committed Rust change -- and only that. Keying on plain `HEAD` made every
    commit spend it, including ones that cannot possibly have used it: on 2026-09-17 a
    `scripts/`-only commit (`a8c11bb1`, the launch-gate cache) spent a live measurement taken
    minutes earlier, and the next Rust edit was refused with `spent-by-commit` for a reason that
    had nothing to do with Rust. That is a false refusal, not a strict one, and a gate that
    refuses for the wrong reason teaches the next agent to look for a way around it.

    The pathspec is the same shape the policy uses to decide what it guards: `*.rs` under
    `crates/`. A commit that touches both is still a Rust commit and still spends.

    `pathspecs` narrows that to the crates an edit actually targets (see `spending_pathspecs`).
    """
    specs = pathspecs if pathspecs else ["crates/**/*.rs"]
    try:
        out = subprocess.run(
            [
                "git",
                "-C",
                str(repo),
                "log",
                "-1",
                "--format=%ct",
                "--",
                *specs,
            ],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if out.returncode != 0:
        return None
    try:
        return int(out.stdout.strip())
    except ValueError:
        return None


# The directories a crate lives under. The component after one of them names the crate.
CRATE_ROOTS = ("crates", "third_party")

# A `.rs` path under one of those roots, as it can appear inside a Bash command's text.
RUST_TARGET_IN_TEXT = re.compile(r"(?:crates|third_party)/[A-Za-z0-9_.-]+/[^\s'\"<>|;&()]*\.rs\b")


def crate_dir_of(path: str, repo: pathlib.Path) -> str | None:
    """`crates/<name>` or `third_party/<name>` for a target path, or `None` outside any crate.

    An absolute path is taken relative to the repo when it is inside it. A path in another checkout
    of this repo (a worktree) is matched on its last `crates/<name>/` segment, which names the same
    crate. A file sitting directly in a root (`crates/foo.rs`) belongs to no crate.
    """
    candidate = pathlib.PurePosixPath(path)
    if candidate.is_absolute():
        try:
            candidate = candidate.relative_to(repo.as_posix())
        except ValueError:
            pass
    parts = candidate.parts
    for index in range(len(parts) - 3, -1, -1):
        if parts[index] in CRATE_ROOTS and CRATE_NAME.match(parts[index + 1]):
            return f"{parts[index]}/{parts[index + 1]}"
    return None


# A crate directory as it can appear inside a Bash command's text, with or without a file after it:
# `cd crates/<name> && sed -i ... src/lib.rs`, `git mv crates/<name>/src/dir ...`, `W=crates/<name>`.
CRATE_DIR_IN_TEXT = re.compile(r"(?<![A-Za-z0-9_.-])((?:crates|third_party)/[A-Za-z0-9_-]+)(?![A-Za-z0-9_.-])")


def targets_from_event(event: dict) -> list[str]:
    """The Rust files a pending tool call would touch, as far as the event names them.

    For the write tools that is `tool_input.file_path`. For Bash it is every `.rs` path under a
    crate root mentioned anywhere in the command, reads included, plus a stand-in file for every
    crate directory the command names without a `.rs` path in it and for the crate the command
    runs in (`cwd`). The policy resolves a Bash write the way the shell would -- a directory that
    `git mv` moves, a relative path after a `cd`, a variable assigned in the command -- and judges
    it against the crates the verdict lists, so every crate it could resolve to has to be judged
    here. Measured: while only literal `crates/<c>/**.rs` paths were, a `git mv` of a directory of
    er-quickload named none, so the check reported the newest record in the log, a waiver for
    er-quit-menu-core recorded a second after er-quickload's, and the policy refused the
    er-quickload write that the Edit tool was admitted for. Each crate is judged against its own
    newest record (`check`), so a crate named only by a read opens nothing but itself.
    """
    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        return []
    file_path = tool_input.get("file_path")
    if isinstance(file_path, str) and file_path:
        return [file_path]
    command = tool_input.get("command")
    if not isinstance(command, str):
        return []
    targets = RUST_TARGET_IN_TEXT.findall(command)
    named = set(CRATE_DIR_IN_TEXT.findall(command))
    cwd = event.get("cwd")
    if isinstance(cwd, str) and cwd:
        in_cwd = CRATE_DIR_IN_TEXT.findall(cwd)
        if in_cwd:
            named.add(in_cwd[-1])
    covered = {crate_dir_of(target, REPO_ROOT) for target in targets}
    targets += [f"{crate}/src/lib.rs" for crate in sorted(named) if crate not in covered]
    return targets


def spending_pathspecs(targets: list[str], repo: pathlib.Path) -> list[str] | None:
    """The pathspecs whose newest commit spends a measurement for these targets.

    `None` means the whole tree (`crates/**/*.rs`): no targets, or any target outside a crate. That
    fallback is the rule as it was before, so a case this cannot map is judged no more leniently
    than it used to be.
    """
    if not targets:
        return None
    dirs: list[str] = []
    for target in targets:
        crate = crate_dir_of(target, repo)
        if crate is None:
            return None
        if crate not in dirs:
            dirs.append(crate)
    return [f"{crate}/**/*.rs" for crate in dirs]


def read_event(source: str) -> dict:
    """The pending event from a file, or from stdin for `-`; `{}` for anything unreadable."""
    try:
        text = sys.stdin.read() if source == "-" else pathlib.Path(source).read_text("utf-8")
        event = json.loads(text) if text.strip() else {}
    except (OSError, ValueError):
        return {}
    return event if isinstance(event, dict) else {}


# The tools that carry a single `file_path`. Only these are admitted for conflict resolution: a
# Bash command names its targets in free text, and a `git checkout --theirs` or a `sed` over a
# conflicted file is not distinguishable here from a write that merely happens to land on one.
CONFLICT_RESOLUTION_TOOLS = ("Edit", "Write", "MultiEdit")

# What git leaves in the git dir while each operation is stopped. A stash apply also leaves
# unmerged entries but none of these, and it is deliberately not admitted: a stash is uncommitted
# work, so resolving it is not combining changes that are each already committed.
OPERATION_MARKERS = (
    ("rebase", "rebase-merge"),
    ("rebase", "rebase-apply"),
    ("merge", "MERGE_HEAD"),
    ("cherry-pick", "CHERRY_PICK_HEAD"),
    ("revert", "REVERT_HEAD"),
)


def git_output(directory: pathlib.Path, *argv: str) -> str | None:
    """`git -C <directory> <argv>` stdout, or `None` on any failure."""
    try:
        out = subprocess.run(
            ["git", "-C", str(directory), *argv],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    return out.stdout if out.returncode == 0 else None


def conflict_operation(target: pathlib.Path) -> str | None:
    """The stopped operation `target` is conflicted in, or `None`.

    Two facts, both read from git and neither from the edit: the checkout holding the file has a
    rebase, merge, cherry-pick or revert stopped in it, and the index holds unmerged stages for
    this very file. Resolving that conflict combines changes that are each already committed, so
    there is no new behaviour for an instrument to measure.

    Measured 2026-10-07: `git rebase --onto <branch> <base> HEAD` in the
    worktree `.worktrees/ledge-reveal-check` stopped on `crates/er-npc-summons/src/addr.rs`, and
    the Edit that removed the conflict markers was refused with `UNPROVEN spent-by-commit`.

    Git is asked from the file's own directory, so a target in a linked worktree is judged by that
    worktree's state and not by the main checkout's.
    """
    directory = target.parent
    if not directory.is_dir():
        return None
    git_dir = git_output(directory, "rev-parse", "--absolute-git-dir")
    if not git_dir or not git_dir.strip():
        return None
    git_dir_path = pathlib.Path(git_dir.strip())
    operation = next(
        (name for name, marker in OPERATION_MARKERS if (git_dir_path / marker).exists()), None
    )
    if operation is None:
        return None
    unmerged = git_output(directory, "ls-files", "--unmerged", "--", target.name)
    if not unmerged or not unmerged.strip():
        return None
    return operation


def conflict_resolution_verdict(event: dict) -> str | None:
    """`CONFLICT-RESOLUTION op=<op> path=<file_path>` when the event resolves a conflict.

    `None` otherwise. `path=` is the event's `file_path` exactly as given and sits last, because
    the policy compares it with the path it is judging: a verdict about one file must not open
    another.
    """
    if event.get("tool_name") not in CONFLICT_RESOLUTION_TOOLS:
        return None
    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        return None
    file_path = tool_input.get("file_path")
    if not isinstance(file_path, str) or not file_path.endswith(".rs") or "\n" in file_path:
        return None
    target = pathlib.Path(file_path)
    if not target.is_absolute():
        cwd = event.get("cwd")
        target = (pathlib.Path(cwd) if isinstance(cwd, str) and cwd else REPO_ROOT) / target
    operation = conflict_operation(target)
    if operation is None:
        return None
    return f"CONFLICT-RESOLUTION op={operation} path={file_path}"


RAW_STRING_START = re.compile(r'(?:b|c)?r(#*)"')
IDENT_CHAR = re.compile(r"[A-Za-z0-9_]")


def rust_code_words(text: str) -> list[str] | None:
    """`text` with its comments removed, as whitespace-separated words; `None` if it cannot be lexed.

    A comment, doc comments included, counts as whitespace, as it does to rustc. String, byte,
    raw and char literals are kept whole, so a `//` inside one is never read as a comment, and a
    lifetime is told from a char literal by its missing closing quote. Two sources with equal
    words compile to the same program; only `line!()`, `column!()` and doctests can tell them apart.
    """
    words: list[str] = []
    word: list[str] = []
    i, n = 0, len(text)

    def end_word() -> None:
        if word:
            words.append("".join(word))
            word.clear()

    while i < n:
        ch = text[i]
        if text.startswith("//", i):
            end = text.find("\n", i)
            i = n if end < 0 else end
            end_word()
        elif text.startswith("/*", i):
            depth, i = 1, i + 2
            while depth:
                if i >= n:
                    return None
                if text.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif text.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
            end_word()
        elif ch.isspace():
            end_word()
            i += 1
        elif (raw := RAW_STRING_START.match(text, i)) and not (
            i and IDENT_CHAR.match(text[i - 1])
        ):
            closing = '"' + raw.group(1)
            end = text.find(closing, raw.end())
            if end < 0:
                return None
            word.append(text[i : end + len(closing)])
            i = end + len(closing)
        elif ch == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            if j >= n:
                return None
            word.append(text[i : j + 1])
            i = j + 1
        elif ch == "'":
            if text.startswith("\\", i + 1):
                end = text.find("'", i + 3)
                if end < 0:
                    return None
            elif i + 2 < n and text[i + 2] == "'":
                end = i + 2
            else:
                end = i
            word.append(text[i : end + 1])
            i = end + 1
        else:
            word.append(ch)
            i += 1
    end_word()
    return words


def text_after_event(event: dict, current: str) -> str | None:
    """The file text an Edit, MultiEdit or Write would leave, or `None` if it would not apply."""
    tool_input = event.get("tool_input") or {}
    tool = event.get("tool_name")
    if tool == "Write":
        content = tool_input.get("content")
        return content if isinstance(content, str) else None
    edits = tool_input.get("edits") if tool == "MultiEdit" else [tool_input]
    if not isinstance(edits, list):
        return None
    text = current
    for edit in edits:
        old, new = edit.get("old_string"), edit.get("new_string")
        if not isinstance(old, str) or not isinstance(new, str) or not old or old not in text:
            return None
        text = text.replace(old, new) if edit.get("replace_all") else text.replace(old, new, 1)
    return text


def comment_only_verdict(event: dict) -> str | None:
    """`COMMENT-ONLY path=<file_path>` when the event changes only comments and whitespace.

    The measurement this gate asks for is of a change to what the game runs, and an edit that
    leaves every code word of an existing file as it was changes nothing the game runs. A new
    file, a Bash write, and anything the lexer cannot read are left to the ordinary verdict.
    """
    if event.get("tool_name") not in CONFLICT_RESOLUTION_TOOLS:
        return None
    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        return None
    file_path = tool_input.get("file_path")
    if not isinstance(file_path, str) or not file_path.endswith(".rs") or "\n" in file_path:
        return None
    target = pathlib.Path(file_path)
    if not target.is_absolute():
        cwd = event.get("cwd")
        target = (pathlib.Path(cwd) if isinstance(cwd, str) and cwd else REPO_ROOT) / target
    try:
        current = target.read_text("utf-8")
    except (OSError, UnicodeDecodeError):
        return None
    after = text_after_event(event, current)
    if after is None:
        return None
    before_words = rust_code_words(current)
    if before_words is None or before_words != rust_code_words(after):
        return None
    return f"COMMENT-ONLY path={file_path}"


# --- an edit that only deletes code nothing references ----------------------------------------
#
# User decision: an agent was refused when it tried to delete 106 constants, statics, functions
# and a struct from `crates/er-quickload/src` whose names each appeared only at their own
# definition. A deleted item that nothing names changes nothing the game runs, so there is nothing
# for Frida to measure; the proof is a search, and this reader runs it.
#
# Admitted only when all of this holds, decided from the file and the tracked tree, not from the
# agent's account of its edit:
#   * an Edit, MultiEdit or Write of an existing `.rs` file whose result is the file with lines
#     removed: no non-blank line is added or changed, and a blank line is added only outside any
#     token that spans lines;
#   * no string literal or comment that spans lines is cut part-way, so no kept text changes
#     meaning;
#   * every run of removed lines, with its comments dropped, is one or more whole items of the
#     kinds in `DEAD_CODE_ITEM_KINDS`, or `use` items, carrying only the attributes in
#     `DEAD_CODE_ATTRIBUTES`. A removed statement, field, variant or match arm is not an item, so
#     a deletion inside a function body that changes its logic is refused;
#   * no removed item's name appears as a word in the file after the edit, nor in any other
#     tracked file of the repository (`git grep -w`), docs and scripts included.
#
# A `use` item is admitted on the same terms, the names it imports (the last segment, or the `as`
# alias) standing for the item's name: a private `use` is checked against the file only, because
# nothing outside the file can name what it imports, and a `pub use` against the whole tree. That
# lets a deletion carry the import it leaves unused, which the workspace's `deny(warnings)` would
# otherwise turn into a build error. A glob, `self` or `as _` import is refused, because what it
# brings in has no name to search for. In the file, an import's name counts only where code can
# resolve it through the import (see `names_resolved_in_code`), not in a comment or a qualified
# path; a re-export is any visibility but `pub(self)`. Narrowing an import rather than deleting
# it whole is judged by `import_narrowing_judgement`, below.
#
# Residue, stated rather than hidden: a name built by a macro (`paste!`, `concat_idents!`) is not
# found by a word search, so such a deletion is admitted and then fails to compile rather than
# changing behaviour silently. `impl` blocks, traits, unions, `macro_rules!` and `mod name;` (which
# drops a whole file) are not admitted kinds and keep the ordinary refusal.
DEAD_CODE_ITEM_KINDS = ("const", "static", "fn", "struct", "enum", "type", "mod")

# Attributes that make nothing outside Rust depend on the item. `no_mangle`, `export_name`,
# `link_section`, `used`, `test`, `ctor` and every attribute not listed here can keep an item live
# for something a word search cannot see (a loader, the test harness, a constructor table), so an
# item carrying one is refused. Matched on the attribute's path, the text before its first `(` or
# `=`; an attribute anywhere inside the removed lines counts, a nested item's included.
DEAD_CODE_ATTRIBUTES = frozenset({
    "allow", "expect", "warn", "deny", "cfg", "doc", "inline", "cold", "must_use", "derive",
    "repr", "rustfmt::skip", "track_caller", "non_exhaustive",
})

RUST_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
RUST_NUMBER = re.compile(r"[0-9][A-Za-z0-9_]*(?:\.[0-9][A-Za-z0-9_]*)?")
CLOSERS = {"(": ")", "[": "]", "{": "}"}


def rust_tokens(
    text: str, offsets: list[tuple[int, int]] | None = None
) -> list[tuple[str, str, int, int]] | None:
    """`(kind, text, first_line, last_line)` for every token of `text`, comments included.

    Kinds: `ident`, `number`, `literal` (string, byte, raw, char), `comment`, and `punct` (one
    character). Lexed as `rust_code_words` lexes; `None` when it cannot be. Lines count from 0.
    When `offsets` is given, each token's `(start, end)` character span is appended to it.
    """
    tokens: list[tuple[str, str, int, int]] = []
    i, n, line = 0, len(text), 0

    def add(kind: str, end: int) -> None:
        nonlocal i, line
        piece = text[i:end]
        last = line + piece.count("\n")
        tokens.append((kind, piece, line, last))
        if offsets is not None:
            offsets.append((i, end))
        line, i = last, end

    while i < n:
        ch = text[i]
        if text.startswith("//", i):
            end = text.find("\n", i)
            add("comment", n if end < 0 else end)
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while depth:
                if j >= n:
                    return None
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            add("comment", j)
        elif ch.isspace():
            line += ch == "\n"
            i += 1
        elif (raw := RAW_STRING_START.match(text, i)) and not (
            i and IDENT_CHAR.match(text[i - 1])
        ):
            closing = '"' + raw.group(1)
            end = text.find(closing, raw.end())
            if end < 0:
                return None
            add("literal", end + len(closing))
        elif ch == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            if j >= n:
                return None
            add("literal", j + 1)
        elif ch == "'":
            if text.startswith("\\", i + 1):
                end = text.find("'", i + 3)
                if end < 0:
                    return None
                add("literal", end + 1)
            elif i + 2 < n and text[i + 2] == "'":
                add("literal", i + 3)
            else:
                add("punct", i + 1)
        elif match := RUST_IDENT.match(text, i):
            add("ident", match.end())
        elif match := RUST_NUMBER.match(text, i):
            add("number", match.end())
        else:
            add("punct", i + 1)
    return tokens


def balanced_end(tokens: list[tuple[str, str]], start: int) -> int | None:
    """Index past the bracket group opening at `tokens[start]`, or `None` if it never closes."""
    stack: list[str] = []
    for k in range(start, len(tokens)):
        kind, text = tokens[k]
        if kind != "punct":
            continue
        if text in CLOSERS:
            stack.append(CLOSERS[text])
        elif text in (")", "]", "}"):
            if not stack or stack.pop() != text:
                return None
            if not stack:
                return k + 1
    return None


def item_end(tokens: list[tuple[str, str]], k: int, brace_ends: bool, semicolon_ends: bool) -> int | None:
    """Index past the item that continues at `tokens[k]`, or `None` if it is not whole.

    Bracket groups are skipped whole. A `{ ... }` group at depth 0 ends the item when
    `brace_ends`, and a `;` at depth 0 when `semicolon_ends`; a stray closer means the run of
    removed lines started or ended inside something.
    """
    while k < len(tokens):
        kind, text = tokens[k]
        if kind == "punct" and text in CLOSERS:
            end = balanced_end(tokens, k)
            if end is None:
                return None
            if text == "{" and brace_ends:
                return end
            k = end
            continue
        if kind == "punct" and text in (")", "]", "}"):
            return None
        if kind == "punct" and text == ";":
            return k + 1 if semicolon_ends else None
        k += 1
    return None


def use_names(tokens: list[tuple[str, str]]) -> list[str] | None:
    """The names a `use` item (from `use` to `;`) imports, or `None` for a glob, `self` or `as _`."""
    names: list[str] = []
    for k in range(1, len(tokens)):
        kind, text = tokens[k]
        if kind == "punct" and text == "*":
            return None
        if kind != "ident" or text == "as":
            continue
        following = tokens[k + 1][1] if k + 1 < len(tokens) else ""
        if tokens[k - 1] == ("ident", "as"):
            if text == "_":
                return None
            names.append(text)
        elif following in (",", "}", ";"):
            if text in ("self", "crate", "super"):
                return None
            names.append(text)
    return names or None


def parse_dead_items(tokens: list[tuple[str, str]]) -> tuple[list[tuple[str, str, bool]], str | None]:
    """Split comment-free tokens into whole items: `([(kind, name, public)], error)`."""
    for k, token in enumerate(tokens):
        if token == ("punct", "#"):
            bang = k + 1 < len(tokens) and tokens[k + 1] == ("punct", "!")
            opening = k + 2 if bang else k + 1
            if opening >= len(tokens) or tokens[opening] != ("punct", "["):
                continue
            end = balanced_end(tokens, opening)
            if end is None:
                return [], "an attribute that never closes"
            path = []
            for kind, text in tokens[opening + 1 : end - 1]:
                if kind == "punct" and text in ("(", "="):
                    break
                path.append(text)
            name = "".join(path)
            if bang or name not in DEAD_CODE_ATTRIBUTES:
                spelled = f"#{'!' if bang else ''}[{name}]"
                return [], f"{spelled}, which can keep an item live for something outside Rust"

    items: list[tuple[str, str, bool]] = []
    k, n = 0, len(tokens)
    while k < n:
        while k + 1 < n and tokens[k] == ("punct", "#") and tokens[k + 1] == ("punct", "["):
            end = balanced_end(tokens, k + 1)
            if end is None:
                return items, "an attribute that never closes"
            k = end
        public = False
        if k < n and tokens[k] == ("ident", "pub"):
            public = True
            k += 1
            if k < n and tokens[k] == ("punct", "("):
                end = balanced_end(tokens, k)
                if end is None:
                    return items, "a visibility that never closes"
                # `pub(crate)`, `pub(super)` and `pub(in ..)` still let other files name a
                # re-export (`crate::m::Name`), so only `pub(self)` keeps it to this file.
                inner = [text for _, text in tokens[k + 1 : end - 1]]
                public = inner != ["self"]
                k = end
        if k >= n:
            return items, "attributes with no item after them"
        if tokens[k] == ("ident", "use"):
            end = item_end(tokens, k, brace_ends=False, semicolon_ends=True)
            if end is None:
                return items, "a `use` that is not whole in the removed lines"
            names = use_names(tokens[k:end])
            if names is None:
                return items, "a glob, `self` or `as _` import, which has no name to search for"
            items.extend(("use", name, public) for name in names)
            k = end
            continue
        # Function qualifiers. `const` is also an item of its own, told apart by what follows it.
        while k < n and tokens[k][0] == "ident" and (
            tokens[k][1] in ("async", "unsafe", "extern")
            or (
                tokens[k][1] == "const"
                and k + 1 < n
                and tokens[k + 1][1] in ("fn", "unsafe", "async", "extern")
            )
        ):
            k += 1
            if tokens[k - 1][1] == "extern" and k < n and tokens[k][0] == "literal":
                k += 1
        if k >= n or tokens[k][0] != "ident" or tokens[k][1] not in DEAD_CODE_ITEM_KINDS:
            word = tokens[k][1] if k < n else "the end of the removed lines"
            return items, f"`{word}` does not start a const, static, fn, struct, enum, type, mod or use item"
        item_kind = tokens[k][1]
        k += 1
        if item_kind == "static" and k < n and tokens[k] == ("ident", "mut"):
            k += 1
        if k >= n or tokens[k][0] != "ident" or tokens[k][1] == "_":
            return items, f"a `{item_kind}` with no name to search for"
        name = tokens[k][1]
        k += 1
        if item_kind in ("const", "static", "type"):
            end = item_end(tokens, k, brace_ends=False, semicolon_ends=True)
        elif item_kind == "struct":
            end = item_end(tokens, k, brace_ends=True, semicolon_ends=True)
        else:  # fn, enum, mod: a body is required, so `mod name;` is not admitted
            end = item_end(tokens, k, brace_ends=True, semicolon_ends=False)
        if end is None:
            return items, f"`{item_kind} {name}` is not whole in the removed lines"
        items.append((item_kind, name, public))
        k = end
    return items, None


def tree_references(file_path: pathlib.Path, names: list[str]) -> dict[str, str] | None:
    """`{name: "path:line"}` for each name `git grep -w` finds in a tracked file other than this one.

    `None` when git cannot answer, which the caller takes as a refusal: a tree nobody read proves
    nothing unused.
    """
    top = git_output(file_path.parent, "rev-parse", "--show-toplevel")
    if top is None:
        return None
    if not names:
        return {}
    root = pathlib.Path(top.strip())
    argv = ["git", "-C", str(root), "grep", "-I", "-n", "-w", "-F"]
    for name in names:
        argv += ["-e", name]
    argv += ["--", "."]
    try:
        relative = file_path.resolve().relative_to(root.resolve())
        argv.append(f":(exclude,literal){relative.as_posix()}")
    except ValueError:
        pass
    try:
        out = subprocess.run(argv, capture_output=True, text=True, timeout=10, check=False)
    except (OSError, subprocess.SubprocessError):
        return None
    if out.returncode not in (0, 1):
        return None
    found: dict[str, str] = {}
    patterns = {
        name: re.compile(rf"(?<![A-Za-z0-9_]){re.escape(name)}(?![A-Za-z0-9_])") for name in names
    }
    for hit in out.stdout.splitlines():
        where, _, rest = hit.partition(":")
        number, _, text = rest.partition(":")
        for name, pattern in patterns.items():
            if name not in found and pattern.search(text):
                found[name] = f"{where}:{number}"
    return found


def dead_code_deletion_verdict(event: dict) -> tuple[str | None, str | None]:
    """`(verdict, refusal)` for an edit that deletes only items nothing references.

    `verdict` is `DEAD-CODE-DELETION items=<names> path=<file_path>` when the edit is admitted.
    `refusal` says why not when the edit removes a non-blank line but is not admitted, so the
    policy's refusal names the item still referenced. Both are `None` for any other edit.
    """
    if event.get("tool_name") not in CONFLICT_RESOLUTION_TOOLS:
        return None, None
    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        return None, None
    file_path = tool_input.get("file_path")
    if not isinstance(file_path, str) or not file_path.endswith(".rs") or "\n" in file_path:
        return None, None
    target = pathlib.Path(file_path)
    if not target.is_absolute():
        cwd = event.get("cwd")
        target = (pathlib.Path(cwd) if isinstance(cwd, str) and cwd else REPO_ROOT) / target
    try:
        current = target.read_text("utf-8")
    except (OSError, UnicodeDecodeError):
        return None, None
    after = text_after_event(event, current)
    if after is None:
        return None, None
    names, refusal = deletion_items(current, after, target, file_path)
    if names is None:
        narrowed = import_narrowing_judgement(current, after, target, file_path)
        if narrowed is not None:
            names, refusal = narrowed
    if names is None:
        return None, refusal
    return f"DEAD-CODE-DELETION items={','.join(sorted(set(names)))} path={file_path}", None


def deletion_items(
    current: str, after: str, target: pathlib.Path, file_path: str
) -> tuple[list[str] | None, str | None]:
    """`(names, refusal)` for turning `current` into `after` by deleting whole unreferenced items.

    `names` lists the deleted items when admitted; `refusal` says why not when a non-blank line
    is removed. Both are `None` when the change removes nothing.
    """
    import difflib

    before_lines, after_lines = current.split("\n"), after.split("\n")
    removed: set[int] = set()
    blank_inserted_at: set[int] = set()  # before-lines that a blank line was added in front of
    changed = False
    matcher = difflib.SequenceMatcher(None, before_lines, after_lines, autojunk=False)
    opcodes = matcher.get_opcodes()
    for op, i1, i2, j1, j2 in opcodes:
        if op in ("delete", "replace"):
            removed.update(range(i1, i2))
        if op in ("insert", "replace"):
            changed = changed or any(line.strip() for line in after_lines[j1:j2])
            blank_inserted_at.add(i1)
    if not any(before_lines[i].strip() for i in removed):
        return None, None
    if changed:
        return None, "the edit adds or changes a non-blank line, so it is not only a deletion"

    tokens = rust_tokens(current)
    if tokens is None or rust_tokens(after) is None:
        return None, "the file cannot be lexed before or after the edit"
    by_line: dict[int, list[tuple[str, str]]] = {}
    for kind, text, first, _ in tokens:
        if kind != "comment":
            by_line.setdefault(first, []).append((kind, text))

    def judge(cut_lines: set[int]) -> tuple[list[tuple[str, str, bool]], str | None]:
        """The items one alignment of the removed lines deletes, or why they are not whole items."""
        for kind, _, first, last in tokens:
            cut = sum(1 for i in range(first, last + 1) if i in cut_lines)
            if 0 < cut < last - first + 1:
                return [], f"the edit cuts part of a {kind} spanning lines {first + 1}-{last + 1}"
            if any(first < i <= last for i in blank_inserted_at):
                return [], f"the edit adds a line inside a {kind} spanning lines {first + 1}-{last + 1}"
        # Runs of removed lines, joined across kept blank lines: a blank line holds no token, so
        # where it ends up cannot split an item.
        runs: list[list[tuple[str, str]]] = [[]]
        for index, line in enumerate(before_lines):
            if index in cut_lines:
                runs[-1].extend(by_line.get(index, []))
            elif line.strip() and runs[-1]:
                runs.append([])
        found_items: list[tuple[str, str, bool]] = []
        for run in runs:
            found, error = parse_dead_items(run)
            if error is not None:
                return [], f"the removed lines are not whole items: {error}"
            found_items.extend(found)
        return found_items, None

    # A deleted block whose edge lines equal the kept lines beside it can slide: deleting lines
    # a..b-1 leaves the same text as deleting a-1..b-2 when line a-1 equals line b-1. difflib picks
    # one of those alignments, not always the one that follows item boundaries (two items that open
    # with the same attribute line), so every alignment that leaves the same text is judged. Only
    # pure deletions slide, and only over the kept lines of the neighboring `equal` blocks.
    shifts: list[tuple[int, int, list[int]]] = []  # (start, end, offsets) of each slidable block
    for index, (op, i1, i2, _, _) in enumerate(opcodes):
        if op != "delete":
            continue
        left = opcodes[index - 1] if index > 0 else None
        right = opcodes[index + 1] if index + 1 < len(opcodes) else None
        offsets = [0]
        s = 1
        while left and left[0] == "equal" and i1 - s >= left[1] and before_lines[i1 - s] == before_lines[i2 - s]:
            offsets.append(-s)
            s += 1
        s = 0
        while right and right[0] == "equal" and i2 + s < right[2] and before_lines[i1 + s] == before_lines[i2 + s]:
            offsets.append(s + 1)
            s += 1
        if len(offsets) > 1:
            shifts.append((i1, i2, offsets))
    first_error: str | None = None
    items: list[tuple[str, str, bool]] = []
    alignments = itertools.islice(itertools.product(*(o for _, _, o in shifts)), 256)
    for choice in alignments:
        cut_lines = set(removed)
        for (i1, i2, _), offset in zip(shifts, choice):
            cut_lines.difference_update(range(i1, i2))
            cut_lines.update(range(i1 + offset, i2 + offset))
        items, error = judge(cut_lines)
        if error is None:
            first_error = None
            break
        if first_error is None:
            first_error = error
    if first_error is not None:
        return None, first_error
    if not items:
        return None, None  # comments only: the comment-only verdict's case, not this one

    # An item's name anywhere in the file, comments included, keeps it (a macro can build a use
    # from text); an import's name counts only where code resolves it through the import.
    after_words = set(RUST_IDENT.findall(after))
    import_users = names_resolved_in_code(after, [name for kind, name, _ in items if kind == "use"])
    if import_users is None:
        return None, "the file cannot be lexed after the edit"
    in_file = sorted(
        {name for kind, name, _ in items if (name in import_users if kind == "use" else name in after_words)}
    )
    if in_file:
        return None, f"`{in_file[0]}` is still referenced in {file_path}"
    tree_names = sorted({name for kind, name, public in items if kind != "use" or public})
    found = tree_references(target, tree_names)
    if found is None:
        return None, "git could not search the tracked tree for the removed names"
    if found:
        name = sorted(found)[0]
        return None, f"`{name}` is still referenced at {found[name]}"
    return [name for _, name, _ in items], None


# Narrowing a `use` declaration: the import-only half of a deletion. When a deletion leaves an
# import partly unused, the repair is to cut a name out of a brace list or collapse it
# (`use std::{fs, sync::atomic::Ordering};` to `use std::sync::atomic::Ordering;`), which rewrites
# a line and so is not a deletion of whole lines. It is admitted when all of this holds:
#   * the `use` declarations after the edit pair, in order, with declarations before it, and each
#     imports a subset of its partner's entries. An entry is a full path with its `as` alias, a
#     glob (`a::*`) or `self` (`a::{self}`) kept as written, so a changed alias, a glob replaced by
#     names, a swapped path or an added name is not a subset;
#   * with the narrowed declarations put back in place, what is left of the edit is admitted by
#     `deletion_items` (whole unreferenced items deleted) or changes nothing, so a narrowing joined
#     to a code change elsewhere is refused;
#   * no name a removed entry bound is still resolved by code in the file (an identifier not
#     after `::` or `.`, or an inline format argument `{name}`), unless another import still binds
#     it. The compiler would usually refuse that edit, but a glob or the prelude can bind the same
#     name and compile to something else;
#   * a re-export (`pub use`, any visibility but `pub(self)`) gives up a name no other tracked file
#     names, as an item deletion does, and gives up no glob or `as _` entry, which has no name to
#     search for.
def use_declarations(text: str) -> list[tuple[int, int, list[tuple[str, str]], bool]] | None:
    """`(start, end, tokens, exported)` of each `use ...;` in `text`, `None` if it cannot be lexed.

    The span runs from the `use` keyword to its `;`, comments inside it included; `tokens` are the
    comment-free tokens of that span. `exported` is a visibility other than none or `pub(self)`.
    """
    offsets: list[tuple[int, int]] = []
    tokens = rust_tokens(text, offsets)
    if tokens is None:
        return None
    code = [k for k, token in enumerate(tokens) if token[0] != "comment"]
    pairs = [(tokens[k][0], tokens[k][1]) for k in code]
    found: list[tuple[int, int, list[tuple[str, str]], bool]] = []
    m = 0
    while m < len(pairs):
        if pairs[m] != ("ident", "use") or (m and pairs[m - 1] == ("punct", "#")):
            m += 1
            continue
        end = item_end(pairs, m + 1, brace_ends=False, semicolon_ends=True)
        if end is None:
            m += 1
            continue
        exported = False
        if m and pairs[m - 1] == ("ident", "pub"):
            exported = True
        elif m and pairs[m - 1] == ("punct", ")"):
            depth, j = 0, m - 1
            while j >= 0:
                if pairs[j] == ("punct", ")"):
                    depth += 1
                elif pairs[j] == ("punct", "("):
                    depth -= 1
                    if not depth:
                        break
                j -= 1
            if j > 0 and pairs[j - 1] == ("ident", "pub"):
                exported = [text for _, text in pairs[j + 1 : m - 1]] != ["self"]
        found.append((offsets[code[m]][0], offsets[code[end - 1]][1], pairs[m:end], exported))
        m = end
    return found


UseEntry = tuple[tuple[str, ...], str | None]


def use_entries(tokens: list[tuple[str, str]]) -> frozenset[UseEntry] | None:
    """The entries a `use ...;` imports: `(path, alias)`, a glob ending its path in `*`.

    `None` when the tree does not parse or imports nothing.
    """
    toks = tokens[1:-1]
    entries: set[UseEntry] = set()

    def colons(i: int) -> bool:
        return i + 1 < len(toks) and toks[i] == ("punct", ":") and toks[i + 1] == ("punct", ":")

    def tree(i: int, prefix: tuple[str, ...]) -> int | None:
        path = list(prefix)
        if colons(i):
            path.append("::")
            i += 2
        while i < len(toks):
            token = toks[i]
            if token == ("punct", "*"):
                entries.add((tuple(path) + ("*",), None))
                return i + 1
            if token == ("punct", "{"):
                i += 1
                while i < len(toks) and toks[i] != ("punct", "}"):
                    i = tree(i, tuple(path))
                    if i is None:
                        return None
                    if i < len(toks) and toks[i] == ("punct", ","):
                        i += 1
                    elif i >= len(toks) or toks[i] != ("punct", "}"):
                        return None
                return i + 1 if i < len(toks) else None
            if token[0] != "ident" or token[1] == "as":
                return None
            path.append(token[1])
            i += 1
            if colons(i):
                i += 2
                continue
            alias = None
            if i < len(toks) and toks[i] == ("ident", "as"):
                if i + 1 >= len(toks) or toks[i + 1][0] != "ident":
                    return None
                alias = toks[i + 1][1]
                i += 2
            entries.add((tuple(path), alias))
            return i
        return None

    if tree(0, ()) != len(toks) or not entries:
        return None
    return frozenset(entries)


def entry_binding(entry: UseEntry) -> str | None:
    """The name an entry brings into scope; `None` for a glob or `as _`."""
    path, alias = entry
    if alias is not None:
        return None if alias == "_" else alias
    if path[-1] == "*":
        return None
    if path[-1] == "self":
        return path[-2] if len(path) > 1 and path[-2] != "::" else None
    return path[-1]


def entry_label(entry: UseEntry) -> str:
    """A word naming a removed entry in the verdict, which allows only `[A-Za-z0-9_]`."""
    bound = entry_binding(entry)
    if bound is not None:
        return bound
    for segment in reversed(entry[0]):
        if RUST_IDENT.fullmatch(segment) and segment not in ("self", "_"):
            return segment
    return "glob"


def names_resolved_in_code(text: str, names: list[str]) -> set[str] | None:
    """Which of `names` code in `text` may resolve through an import, `None` if it cannot be lexed.

    An identifier counts outside `use` declarations unless a `::` or `.` comes before it (a
    qualified path or a field resolves nothing through an import); a string literal counts when
    it holds `{name}` or `{name:`, an inline format argument.
    """
    wanted = set(names)
    if not wanted:
        return set()
    offsets: list[tuple[int, int]] = []
    tokens = rust_tokens(text, offsets)
    declarations = use_declarations(text)
    if tokens is None or declarations is None:
        return None
    inside = [(start, end) for start, end, _, _ in declarations]
    found: set[str] = set()
    previous: list[tuple[str, str]] = []
    for (kind, piece, _, _), (start, _) in zip(tokens, offsets):
        if kind == "comment":
            continue
        if not any(s <= start < e for s, e in inside):
            if kind == "ident" and piece in wanted:
                qualified = previous[-1:] == [("punct", ".")] or previous[-2:] == [
                    ("punct", ":"),
                    ("punct", ":"),
                ]
                if not qualified:
                    found.add(piece)
            elif kind == "literal":
                found.update(name for name in wanted if re.search(r"\{" + re.escape(name) + r"[}:]", piece))
        previous.append((kind, piece))
    return found


def import_narrowing_judgement(
    current: str, after: str, target: pathlib.Path, file_path: str
) -> tuple[list[str] | None, str | None] | None:
    """`(names, refusal)` when the edit changes a `use` declaration; `None` when it changes none."""
    before_uses = use_declarations(current)
    after_uses = use_declarations(after)
    if before_uses is None or after_uses is None:
        return None
    texts_before = [[text for _, text in tokens] for _, _, tokens, _ in before_uses]
    texts_after = [[text for _, text in tokens] for _, _, tokens, _ in after_uses]
    entries_before = [use_entries(tokens) for _, _, tokens, _ in before_uses]
    entries_after = [use_entries(tokens) for _, _, tokens, _ in after_uses]

    def fits(i: int, j: int) -> int:
        """2 for the same declaration, 1 for a narrowing of it, 0 for neither."""
        if texts_before[i] == texts_after[j]:
            return 2
        b, a = entries_before[i], entries_after[j]
        return 1 if b is not None and a is not None and a <= b else 0

    # Pair the declarations in order, most pairs first and then most unchanged pairs.
    n, m = len(before_uses), len(after_uses)
    best = [[(0, 0)] * (m + 1) for _ in range(n + 1)]
    for i in range(n - 1, -1, -1):
        for j in range(m - 1, -1, -1):
            options = [best[i + 1][j], best[i][j + 1]]
            score = fits(i, j)
            if score:
                pairs, same = best[i + 1][j + 1]
                options.append((pairs + 1, same + (score == 2)))
            best[i][j] = max(options)
    pairing: list[tuple[int, int]] = []
    i = j = 0
    while i < n and j < m:
        score = fits(i, j)
        if score and best[i][j] == (best[i + 1][j + 1][0] + 1, best[i + 1][j + 1][1] + (score == 2)):
            pairing.append((i, j))
            i, j = i + 1, j + 1
        elif best[i][j] == best[i + 1][j]:
            i += 1
        else:
            j += 1
    narrowed = [(i, j) for i, j in pairing if texts_before[i] != texts_after[j]]
    paired_after = {j for _, j in pairing}
    unpaired = [j for j in range(m) if j not in paired_after]
    if not narrowed and not unpaired:
        return None
    if unpaired:
        text = " ".join(texts_after[unpaired[0]])
        return None, f"the edit adds or changes an import, `{text}`, rather than only narrowing one"

    removed: list[UseEntry] = []
    exported_names: list[str] = []
    for i, j in narrowed:
        gone = sorted(entries_before[i] - entries_after[j])
        removed.extend(gone)
        if before_uses[i][3]:
            unnamed = [entry for entry in gone if entry_binding(entry) is None]
            if unnamed:
                return None, (
                    "the edit removes a re-exported glob or `as _` import, which has no name to"
                    " search for"
                )
            exported_names.extend(entry_binding(entry) for entry in gone)
    still_bound = {
        entry_binding(entry) for entries in entries_after if entries is not None for entry in entries
    }
    removed_names = sorted({entry_binding(entry) for entry in removed} - still_bound - {None})
    resolved = names_resolved_in_code(after, removed_names)
    if resolved is None:
        return None, "the file cannot be lexed after the edit"
    if resolved:
        name = sorted(resolved)[0]
        return None, f"`{name}` is still used in {file_path}, so its import is not unused"
    found = tree_references(target, sorted(set(exported_names)))
    if found is None:
        return None, "git could not search the tracked tree for the removed names"
    if found:
        name = sorted(found)[0]
        return None, f"`{name}` is still referenced at {found[name]}"

    # Put each narrowed declaration in place; what remains must be a plain deletion, or nothing.
    middle = current
    for i, j in sorted(narrowed, reverse=True):
        start, end = before_uses[i][0], before_uses[i][1]
        middle = middle[:start] + after[after_uses[j][0] : after_uses[j][1]] + middle[end:]
    names, refusal = deletion_items(middle, after, target, file_path)
    if refusal is not None:
        return None, refusal
    labels = sorted({entry_label(entry) for entry in removed}) + (names or [])
    if not labels:
        return None, "the edit rewrites an import without removing any entry from it"
    return labels, None


# Outside any quotes, a character that makes the shell do something other than pass a literal word
# to one program: a separator, a redirect, an expansion, a glob, a comment, a subshell. Inside
# double quotes only the expansions and the escape stay special.
SHELL_ACTIVE_UNQUOTED = set("$`\\;&|<>(){}*?[]~#!")
SHELL_ACTIVE_DOUBLE_QUOTED = set("$`\\")
SED_FLAG_LETTERS = set("nErsuz")
SED_LONG_FLAGS = {
    "--quiet",
    "--silent",
    "--regexp-extended",
    "--separate",
    "--null-data",
    "--posix",
    "--unbuffered",
}


def literal_shell_words(command: str) -> list[str] | None:
    """The words bash passes for `command`, or `None` unless it is one plain literal command.

    Plain means bash does nothing to it but split words and strip quotes: no separator, redirect,
    expansion, substitution, glob, brace, tilde, comment or control character outside single
    quotes, and no `$`, backtick or backslash inside double quotes. Then `shlex` and bash agree on
    the words exactly.
    """
    if any(ord(c) < 0x20 or c == "\x7f" for c in command):
        return None
    quote = ""
    for c in command:
        if quote == "'":
            quote = "" if c == "'" else quote
        elif quote == '"':
            if c == '"':
                quote = ""
            elif c in SHELL_ACTIVE_DOUBLE_QUOTED:
                return None
        elif c in "'\"":
            quote = c
        elif c in SHELL_ACTIVE_UNQUOTED:
            return None
    if quote:
        return None
    try:
        return shlex.split(command)
    except ValueError:
        return None


def sed_in_place_plan(words: list[str]) -> tuple[list[str], list[str]] | None:
    """`(sed arguments before the files, files)` for a plain GNU `sed -i`, else `None`.

    Admitted: `-i`/`--in-place` with no backup suffix, `-e`/`--expression`, the flags in
    `SED_FLAG_LETTERS`/`SED_LONG_FLAGS`, a positional script when no `-e` is given, and `--`.
    Refused: a backup suffix, `-f` (a script file this reader would have to trust), `-l`,
    `--follow-symlinks`, `--debug`, and anything unknown.
    """
    if not words or words[0] != "sed":
        return None
    args: list[str] = []
    operands: list[str] = []
    in_place = has_script = False
    i, options_done = 1, False
    while i < len(words):
        word = words[i]
        i += 1
        if options_done or word == "-" or not word.startswith("-"):
            operands.append(word)
            continue
        if word == "--":
            options_done = True
            continue
        if word.startswith("--"):
            if word == "--in-place":
                in_place = True
                args.append(word)
            elif word.startswith("--expression="):
                has_script = True
                args.append(word)
            elif word == "--expression":
                if i >= len(words):
                    return None
                has_script = True
                args += [word, words[i]]
                i += 1
            elif word in SED_LONG_FLAGS:
                args.append(word)
            else:
                return None
            continue
        letters = word[1:]
        for k, letter in enumerate(letters):
            if letter in SED_FLAG_LETTERS:
                continue
            if letter == "i":
                if k != len(letters) - 1:
                    return None
                in_place = True
                continue
            if letter == "e":
                rest = letters[k + 1 :]
                if rest:
                    args += [f"-{letters[:k]}" if k else None, "-e", rest]
                elif i < len(words):
                    args += [f"-{letters[:k]}" if k else None, "-e", words[i]]
                    i += 1
                else:
                    return None
                has_script = True
                break
            return None
        else:
            args.append(word)
    args = [a for a in args if a is not None]
    if not in_place:
        return None
    if not has_script:
        if not operands:
            return None
        args.append(operands.pop(0))
    if not operands or any(not op.endswith(".rs") for op in operands):
        return None
    return args, operands


def sed_result(args: list[str], text: str, name: str) -> str | None:
    """What `sed --sandbox <args>` leaves in a copy of `text`, or `None` if sed refused or hung.

    `--sandbox` makes GNU sed refuse its `e`, `r`, `R`, `w` and `W` commands and the `e` and `w`
    flags of `s` (measured 2026-12-05 against sed 4.10), so the script can touch no file but the
    copy, and it runs in a scratch directory with a timeout because `:a;ba` loops forever.
    """
    import tempfile

    with tempfile.TemporaryDirectory(prefix="frida-evidence-sed-") as scratch:
        copy = pathlib.Path(scratch) / name
        copy.write_text(text, "utf-8")
        try:
            done = subprocess.run(
                ["sed", "--sandbox", *args, "--", str(copy)],
                cwd=scratch,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=5,
            )
            if done.returncode != 0:
                return None
            return copy.read_text("utf-8")
        except (OSError, subprocess.TimeoutExpired, UnicodeDecodeError):
            return None


def bash_comment_only_verdict(event: dict) -> str | None:
    """`COMMENT-ONLY bash command=<command>` when a plain `sed -i` changes only Rust comments.

    The Bash spelling of `comment_only_verdict`. The command must be one literal `sed -i` with no
    shell syntax around it (`literal_shell_words`) over existing `.rs` files only. The reader runs
    the same script, sandboxed, on a copy of each file and lexes the copy before and after with
    `rust_code_words`, so a `//` inside a string literal is code here as it is for an Edit. The
    verdict repeats the whole command, and the policy admits only a Bash call whose command is
    that text exactly, so one verdict cannot open another command. Anything else -- a chain, a
    redirect, a loop, a heredoc, `perl -pi`, a variable -- keeps the ordinary verdict.
    """
    if str(event.get("tool_name", "")).lower() != "bash":
        return None
    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        return None
    command = tool_input.get("command")
    if not isinstance(command, str) or not command.startswith("sed") or ".rs" not in command:
        return None
    words = literal_shell_words(command)
    plan = sed_in_place_plan(words) if words is not None else None
    if plan is None:
        return None
    args, files = plan
    cwd = event.get("cwd")
    base = pathlib.Path(cwd) if isinstance(cwd, str) and cwd else REPO_ROOT
    for operand in files:
        target = pathlib.Path(operand)
        target = target if target.is_absolute() else base / target
        if target.is_symlink() or not target.is_file():
            return None
        try:
            current = target.read_text("utf-8")
        except (OSError, UnicodeDecodeError):
            return None
        before_words = rust_code_words(current)
        if before_words is None:
            return None
        after = sed_result(args, current, target.name)
        if after is None or rust_code_words(after) != before_words:
            return None
    return f"COMMENT-ONLY bash command={command}"


# --- putting a Rust file, or part of one, back to its committed content -------------------------
#
# Refused in another worktree: `git checkout -- crates/er-loading-portrait-core/src/resource_readback.rs`
# (the Bash spelling of this gate), and an Edit re-adding a just-deleted static byte-identical to
# head ("UNPROVEN spent-by-commit ..."). Content that is committed already passed this gate when it
# was committed, so undoing an uncommitted change adds nothing for an instrument to measure.
#
# The judgement for a write tool: diff head (H) against the current file (C). Each run of lines
# both sides share is kept; each hunk is H's lines `Hk` replaced by C's lines `Ck`. The result (R)
# is a revert when it keeps every shared run and, in place of each hunk, holds an interleaving of a
# subsequence of `Hk` and a subsequence of `Ck`. So every line R adds relative to H is one C added
# at that place (an uncommitted addition kept), and every line it lacks relative to H is one C also
# lacks (an uncommitted deletion kept): R's diff against H is part of C's, never a new change.
# R == H is the whole revert; re-adding one deleted item restores part of a deletion hunk.

REVERT_WORK_CAP = 2_000_000


def git_text(directory: pathlib.Path, *argv: str) -> tuple[int, str] | None:
    """`(exit code, stdout)` of `git -C <directory> <argv>`, or `None` when git cannot run."""
    try:
        out = subprocess.run(
            ["git", "-C", str(directory), *argv],
            capture_output=True,
            timeout=10,
            check=False,
        )
        return out.returncode, out.stdout.decode("utf-8")
    except (OSError, subprocess.SubprocessError, UnicodeDecodeError):
        return None


def hunk_ends(
    result: list[str], start: int, head_side: list[str], current_side: list[str], work: list[int]
) -> set[int]:
    """Every `end` for which `result[start:end]` interleaves a subsequence of each side in order."""
    def positions(side: list[str]) -> dict[str, list[int]]:
        table: dict[str, list[int]] = {}
        for index, line in enumerate(side):
            table.setdefault(line, []).append(index)
        return table

    def next_at(table: dict[str, list[int]], line: str, at: int) -> int | None:
        found = table.get(line)
        if not found:
            return None
        k = bisect.bisect_left(found, at)
        return found[k] if k < len(found) else None

    head_at, current_at = positions(head_side), positions(current_side)
    # A state is (next unused index of the head side, of the current side). Taking the earliest
    # match keeps the most of each side for later lines, so only the Pareto-minimal states matter.
    frontier = [(0, 0)]
    ends = {start}
    i = start
    while frontier and i < len(result):
        line = result[i]
        grown: set[tuple[int, int]] = set()
        for a, b in frontier:
            work[0] += 1
            na = next_at(head_at, line, a)
            if na is not None:
                grown.add((na + 1, b))
            nb = next_at(current_at, line, b)
            if nb is not None:
                grown.add((a, nb + 1))
        if work[0] > REVERT_WORK_CAP:
            raise OverflowError("revert judgement too large")
        frontier = []
        least_b = None
        for a, b in sorted(grown):
            if least_b is None or b < least_b:
                frontier.append((a, b))
                least_b = b
        i += 1
        if frontier:
            ends.add(i)
    return ends


def is_partial_revert(head: str, current: str, result: str) -> bool:
    """Whether `result` only undoes changes `current` makes to `head` (see the block above)."""
    if result == head:
        return True
    h = head.splitlines(keepends=True)
    c = current.splitlines(keepends=True)
    r = result.splitlines(keepends=True)
    work = [0]
    reached = {0}
    try:
        for tag, i1, i2, j1, j2 in difflib.SequenceMatcher(None, h, c, autojunk=False).get_opcodes():
            if tag == "equal":
                run = h[i1:i2]
                reached = {p + len(run) for p in reached if r[p : p + len(run)] == run}
            else:
                ends: set[int] = set()
                for p in reached:
                    ends |= hunk_ends(r, p, h[i1:i2], c[j1:j2], work)
                reached = ends
            if not reached or len(reached) > 4096:
                return False
    except OverflowError:
        return False
    return len(r) in reached


def revert_to_head_verdict(event: dict) -> str | None:
    """`REVERT-TO-HEAD path=<file_path>` when an Edit, MultiEdit or Write only undoes uncommitted
    changes to a file tracked at head (`is_partial_revert`). A missing file counts as empty, so a
    Write restoring a deleted tracked file is a revert; a file head lacks is never one."""
    if event.get("tool_name") not in CONFLICT_RESOLUTION_TOOLS:
        return None
    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        return None
    file_path = tool_input.get("file_path")
    if not isinstance(file_path, str) or not file_path.endswith(".rs") or "\n" in file_path:
        return None
    target = pathlib.Path(file_path)
    if not target.is_absolute():
        cwd = event.get("cwd")
        target = (pathlib.Path(cwd) if isinstance(cwd, str) and cwd else REPO_ROOT) / target
    if target.is_symlink() or not target.parent.is_dir():
        return None
    shown = git_text(target.parent, "show", f"HEAD:./{target.name}")
    if shown is None or shown[0] != 0:
        return None
    head = shown[1]
    if target.exists():
        try:
            current = target.read_text("utf-8")
        except (OSError, UnicodeDecodeError):
            return None
    else:
        current = ""
    result = text_after_event(event, current)
    if result is None or not is_partial_revert(head, current, result):
        return None
    return f"REVERT-TO-HEAD path={file_path}"


RESTORE_FLAGS = {"--worktree": "W", "-W": "W", "--staged": "S", "-S": "S", "-SW": "SW", "-WS": "SW"}


def git_revert_plan(words: list[str]) -> tuple[str | None, list[str], bool] | None:
    """`(-C directory or None, pathspecs, restores from the index)` for a plain revert, else `None`.

    Admitted: `git [-C <dir>] checkout [HEAD] -- <paths>` and `git [-C <dir>] restore [--worktree]
    [--staged] [--source=head] [--] <paths>`. No other ref, option or global flag: `-c` could set a
    hook path, `--pathspec-from-file` computes its paths, `--ours`, `-p`, `--merge` are not reverts.
    """
    if not words or words[0] != "git":
        return None
    rest = words[1:]
    directory = None
    if len(rest) >= 2 and rest[0] == "-C":
        directory, rest = rest[1], rest[2:]
    if not rest:
        return None
    command, rest = rest[0], rest[1:]
    if command == "checkout":
        if rest[:1] == ["HEAD"]:
            from_index, rest = False, rest[1:]
        else:
            from_index = True
        if rest[:1] != ["--"] or len(rest) < 2:
            return None
        return directory, rest[1:], from_index
    if command != "restore":
        return None
    modes = ""
    source = None
    paths: list[str] = []
    i = 0
    while i < len(rest):
        word = rest[i]
        if word == "--":
            paths += rest[i + 1 :]
            break
        if word in RESTORE_FLAGS:
            modes += RESTORE_FLAGS[word]
        elif word in ("--source", "-s"):
            if i + 1 >= len(rest):
                return None
            source = rest[i + 1]
            i += 1
        elif word.startswith("--source="):
            source = word[len("--source=") :]
        elif word.startswith("-s") and len(word) > 2:
            source = word[2:]
        elif word.startswith("-"):
            return None
        else:
            paths.append(word)
        i += 1
    if source is not None and source != "HEAD":
        return None
    if not paths or any(not path for path in paths):
        return None
    worktree = "W" in modes or "S" not in modes
    staged = "S" in modes
    # Without --source, --worktree alone restores from the index, which may hold staged changes.
    return directory, paths, source is None and worktree and not staged


def bash_revert_to_head_verdict(event: dict) -> str | None:
    """`REVERT-TO-HEAD bash command=<command>` for one literal `git checkout [HEAD] -- <paths>` or
    `git restore ... <paths>` (`git_revert_plan`) run in a git checkout. A restore from the index
    is admitted only when the index matches head for those paths, so the result is head's content.
    The verdict repeats the whole command; the policy admits only that command."""
    if str(event.get("tool_name", "")).lower() != "bash":
        return None
    tool_input = event.get("tool_input")
    if not isinstance(tool_input, dict):
        return None
    command = tool_input.get("command")
    if not isinstance(command, str) or not command.startswith("git "):
        return None
    words = literal_shell_words(command)
    plan = git_revert_plan(words) if words is not None else None
    if plan is None:
        return None
    directory, paths, from_index = plan
    cwd = event.get("cwd")
    base = pathlib.Path(cwd) if isinstance(cwd, str) and cwd else REPO_ROOT
    if directory is not None:
        base = base / directory
    if not base.is_dir():
        return None
    inside = git_text(base, "rev-parse", "--is-inside-work-tree")
    if inside is None or inside[0] != 0 or inside[1].strip() != "true":
        return None
    if from_index:
        staged = git_text(base, "diff", "--cached", "--quiet", "--no-ext-diff", "--", *paths)
        if staged is None or staged[0] != 0:
            return None
    return f"REVERT-TO-HEAD bash command={command}"


def crate_error(repo: pathlib.Path, crate: str) -> str | None:
    """Why `crate` cannot be named by a record, or `None` when it can."""
    if not CRATE_NAME.match(crate):
        return f"crate name {crate!r} is not a bare `[A-Za-z0-9_-]+` directory name"
    if not (repo / "crates" / crate).is_dir():
        return f"{repo / 'crates' / crate} is not a crate in this workspace"
    return None


def crates_error(crates, repo: pathlib.Path = REPO_ROOT) -> str | None:
    """The first reason one of `crates` cannot be named, or `None`.

    The Frida entry points call this before they attach, so a misspelt `--crate` fails in a second
    rather than after a session whose record would then be refused.
    """
    for crate in crates or ():
        error = crate_error(repo, crate)
        if error is not None:
            return error
    return None


def record(
    agent: str,
    pid: int,
    messages: int,
    seconds: float,
    crates=(),
    repo: pathlib.Path = REPO_ROOT,
) -> int:
    """Append one Frida session's record.

    `crates` are the crates the session was taken for, and the only ones it licenses. A session
    with none is still written, because `teardown_must_relaunch.rego` reads any measurement as a
    reason to end a run, but it opens no crate.
    """
    names = sorted({str(crate) for crate in crates or ()})
    error = crates_error(names, repo)
    if error is not None:
        raise ValueError(error)
    path = log_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    row = {
        "at": int(time.time()),
        "agent": agent,
        "pid": pid,
        "messages": messages,
        "seconds": round(seconds, 2),
        "crates": names,
    }
    with path.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(row) + "\n")
    print(f"frida-evidence: recorded {row}")
    if not names:
        print(
            "frida-evidence: this session names no crate, so it licenses no Rust edit; "
            "start the watch with --crate <crate> to take one for a crate"
        )
    return 0


CRATE_NAME = re.compile(r"\A[A-Za-z0-9_-]+\Z")

# Short enough to quote comfortably, long enough that no single word passes. A one-word `--line`
# would match somewhere in almost any log, which turns the verbatim check into a formality.
MIN_TELEMETRY_LINE = 20


def record_telemetry(repo: pathlib.Path, crate: str, log: str, line: str) -> int:
    """Append an in-process-telemetry record, after proving it describes a real run.

    Every refusal below is the difference between a measurement and a claim, so each prints what
    it wanted rather than a bare failure.
    """
    if not CRATE_NAME.match(crate):
        print(f"refused: crate name {crate!r} is not a bare `[A-Za-z0-9_-]+` directory name")
        return 2
    crate_dir = repo / "crates" / crate
    if not crate_dir.is_dir():
        print(f"refused: {crate_dir} is not a crate in this workspace")
        return 2
    if len(line.strip()) < MIN_TELEMETRY_LINE:
        print(
            f"refused: the quoted line is {len(line.strip())} characters, "
            f"under the {MIN_TELEMETRY_LINE} a verbatim check needs to mean anything"
        )
        return 2

    log_file = pathlib.Path(log).expanduser()
    try:
        body = log_file.read_text(encoding="utf-8", errors="replace")
    except OSError as err:
        print(f"refused: cannot read {log_file}: {err}")
        return 2
    if line.strip() not in body:
        print(f"refused: {log_file} does not contain that line, so it is not what the run said")
        return 2

    # The log has to come from a run that happened after the last committed Rust change, or it
    # describes code that is already in. Same rule the Frida path lives under, read off the file
    # the game wrote rather than off a timestamp handed in on the command line.
    try:
        written = int(log_file.stat().st_mtime)
    except OSError as err:
        print(f"refused: cannot stat {log_file}: {err}")
        return 2
    head = head_commit_time(repo)
    if head is not None and written <= head:
        print(
            f"refused: {log_file} was last written before the newest committed Rust change, "
            f"so it measured code that is already committed"
        )
        return 2

    path = log_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    row = {
        "at": int(time.time()),
        "kind": "telemetry",
        "crate": crate,
        "log": str(log_file),
        # Flattened, because the verdict line this ends up in is parsed by the policy and a
        # newline in the middle of it would split the verdict in half.
        "line": " ".join(line.split()),
        "written": written,
    }
    with path.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(row) + "\n")
    print(f"frida-evidence: recorded {row}")
    return 0


# A waiver has to say what it is for, and a reason that fits in a word does not.
MIN_WAIVER_REASON = 20


def record_waiver(repo: pathlib.Path, crate: str, reason: str) -> int:
    """Append the user's waiver for one crate, for a change no instrument can measure.

    Added 2026-10-22 for dissolving `crates/er-quickload/src/experiments/` into `src/`: a module
    move has no mechanism for Frida to hook and no branch for telemetry to report, so neither
    instrument could ever say yes to it. The user issues this from their own shell -- the policy
    refuses it from the agent's Bash -- and it is scoped and spent like telemetry evidence: it opens
    one crate, until the next commit to that crate.
    """
    if not CRATE_NAME.match(crate):
        print(f"refused: crate name {crate!r} is not a bare `[A-Za-z0-9_-]+` directory name")
        return 2
    crate_dir = repo / "crates" / crate
    if not crate_dir.is_dir():
        print(f"refused: {crate_dir} is not a crate in this workspace")
        return 2
    reason = " ".join(reason.split())
    if len(reason) < MIN_WAIVER_REASON:
        print(
            f"refused: the reason is {len(reason)} characters, under the {MIN_WAIVER_REASON} "
            "it takes to say what the waiver is for"
        )
        return 2

    path = log_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    row = {"at": int(time.time()), "kind": "waiver", "crate": crate, "reason": reason}
    with path.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(row) + "\n")
    print(f"frida-evidence: recorded {row}")
    return 0


# The installed build's flat image (eldenring.exe 2.7.2.0), the one a crate's address constant
# is an rva into. Gitignored, so a linked worktree reads the main checkout's copy.
INSTALLED_IMAGE_NAME = "eldenring-deobf-1.17.2.bin"
IMAGE_BASE = 0x140000000

# Bytes of a static pattern that are not wildcards. A prologue alone (`48 89 5c 24 08 55 48 8d 6c
# 24 e0 48 81 ec ...`, 18 bytes) is shared by many functions; uniqueness in both images is the real
# test, and this floor keeps a pattern from being a few bytes that happen to be unique.
MIN_STATIC_CONCRETE = 24

# How many hits a uniqueness scan collects before it stops. Two already say "not unique"; the rest
# are only for the refusal to name.
STATIC_HIT_CAP = 8


def main_checkout(repo: pathlib.Path) -> pathlib.Path | None:
    """The main checkout's root when `repo` is a linked worktree, else `None`."""
    common = git_output(repo, "rev-parse", "--path-format=absolute", "--git-common-dir")
    if not common or not common.strip():
        return None
    root = pathlib.Path(common.strip()).parent
    return None if root.resolve() == repo.resolve() else root


def resolve_image(repo: pathlib.Path, name: str) -> pathlib.Path:
    """An image path as given, else under the repo, else under the main checkout."""
    given = pathlib.Path(name).expanduser()
    if given.is_absolute() or given.is_file():
        return given
    for root in (repo, main_checkout(repo)):
        if root is not None and (root / given).is_file():
            return root / given
    return given


def parse_pattern(text: str) -> list[int | None] | None:
    """Hex bytes with `??` wildcards, spaced or not; `None` for anything else."""
    compact = "".join(text.split())
    if not compact or len(compact) % 2:
        return None
    tokens: list[int | None] = []
    for index in range(0, len(compact), 2):
        pair = compact[index : index + 2]
        if pair == "??":
            tokens.append(None)
        elif re.fullmatch(r"[0-9A-Fa-f]{2}", pair):
            tokens.append(int(pair, 16))
        else:
            return None
    return tokens


def pattern_hits(data: bytes, tokens: list[int | None]) -> list[int]:
    """Offsets where `tokens` match `data`, up to `STATIC_HIT_CAP` of them."""
    regex = re.compile(
        b"".join(b"." if token is None else re.escape(bytes([token])) for token in tokens), re.S
    )
    hits = []
    for match in regex.finditer(data):
        hits.append(match.start())
        if len(hits) >= STATIC_HIT_CAP:
            break
    return hits


def function_entries(data: bytes) -> set[int] | None:
    """Every `.pdata` `BeginAddress` of a flat PE32+ image, or `None` if it is not one.

    The image is flat (file offset == rva), so the exception directory's
    rva is also where its table sits in the file.
    """
    try:
        if data[:2] != b"MZ":
            return None
        pe = struct.unpack_from("<I", data, 0x3C)[0]
        if data[pe : pe + 4] != b"PE\0\0":
            return None
        if struct.unpack_from("<H", data, pe + 24)[0] != pe_image.MAGIC_PE32_PLUS:
            return None
        # `data_directory`, not `PeImage`: the selftest images carry only MZ, e_lfanew, the
        # signature, the magic and this directory, with no valid section table.
        table, size = pe_image.data_directory(data, pe_image.DIR_EXCEPTION)
    except struct.error:
        return None
    if not table or size < 12 or table + size > len(data):
        return None
    usable = size - size % 12
    return {begin for begin, _end, _unwind in struct.iter_unpack("<III", data[table : table + usable])}


def sha256_of(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def record_static(
    repo: pathlib.Path,
    crate: str,
    rva: int,
    reference_image: str,
    reference_va: int,
    pattern: str,
    image: pathlib.Path | None = None,
) -> int:
    """Append a static-match record, after matching the function in both images itself.

    Every refusal is the difference between a match and a claim, so each says what it wanted.
    `image` is for the selftest; the command line always uses the installed build's image.
    """
    error = crate_error(repo, crate)
    if error is not None:
        print(f"refused: {error}")
        return 2
    tokens = parse_pattern(pattern)
    if tokens is None:
        print("refused: the pattern is not hex bytes with `??` wildcards")
        return 2
    concrete = sum(token is not None for token in tokens)
    if concrete < MIN_STATIC_CONCRETE:
        print(
            f"refused: the pattern has {concrete} concrete bytes, under the {MIN_STATIC_CONCRETE} "
            "a cross-build match needs to say which function it is"
        )
        return 2

    installed = image if image is not None else resolve_image(repo, INSTALLED_IMAGE_NAME)
    reference = resolve_image(repo, reference_image)
    images = {}
    for role, path in (("installed", installed), ("reference", reference)):
        try:
            images[role] = path.read_bytes()
        except OSError as err:
            print(f"refused: cannot read the {role} image {path}: {err}")
            return 2
    if sha256_of(images["installed"]) == sha256_of(images["reference"]):
        print(
            f"refused: {installed} and {reference} are the same image, so a match between them "
            "says nothing about another build"
        )
        return 2

    reference_rva = reference_va - IMAGE_BASE if reference_va >= IMAGE_BASE else reference_va
    for role, data, offset in (
        ("installed", images["installed"], rva),
        ("reference", images["reference"], reference_rva),
    ):
        entries = function_entries(data)
        if entries is None:
            print(f"refused: the {role} image is not a flat PE32+ image with a .pdata table")
            return 2
        if offset not in entries:
            print(
                f"refused: 0x{IMAGE_BASE + offset:x} is not a function entry (.pdata BeginAddress) "
                f"in the {role} image"
            )
            return 2
        hits = pattern_hits(data, tokens)
        if hits != [offset]:
            shown = ", ".join(f"0x{IMAGE_BASE + hit:x}" for hit in hits) or "nowhere"
            more = "+" if len(hits) >= STATIC_HIT_CAP else ""
            print(
                f"refused: in the {role} image the pattern matches {shown}{more}; it has to match "
                f"0x{IMAGE_BASE + offset:x} and nowhere else"
            )
            return 2

    command = shlex.join(
        [
            "python3",
            "scripts/er-frida-evidence.py",
            "--record-static",
            "--crate",
            crate,
            "--rva",
            f"0x{rva:x}",
            "--reference-image",
            reference.name,
            "--reference-va",
            f"0x{IMAGE_BASE + reference_rva:x}",
            "--pattern",
            " ".join("??" if token is None else f"{token:02x}" for token in tokens),
        ]
    )
    path = log_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    row = {
        "at": int(time.time()),
        "kind": "static",
        "crate": crate,
        "rva": f"0x{rva:x}",
        "image": installed.name,
        "image_sha256": sha256_of(images["installed"]),
        "reference_image": reference.name,
        "reference_sha256": sha256_of(images["reference"]),
        "reference_va": f"0x{IMAGE_BASE + reference_rva:x}",
        "concrete_bytes": concrete,
        "pattern_bytes": len(tokens),
        "command": command,
    }
    with path.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(row) + "\n")
    print(f"frida-evidence: recorded {row}")
    return 0


PER_CRATE_KINDS = ("telemetry", "waiver", "static")


def licensed_crates(row: dict) -> set[str]:
    """The crates a record is evidence for. A record that names none is evidence for none."""
    if row.get("kind") in PER_CRATE_KINDS:
        crate = row.get("crate")
        return {crate} if isinstance(crate, str) and CRATE_NAME.match(crate) else set()
    crates = row.get("crates")
    if not isinstance(crates, list):
        return set()
    return {crate for crate in crates if isinstance(crate, str) and CRATE_NAME.match(crate)}


def read_records(path: pathlib.Path) -> list[dict]:
    """Every well-formed record, newest first. A malformed line is skipped, never fatal."""
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return []
    rows = []
    for line in reversed(lines):
        line = line.strip()
        if not line:
            continue
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if isinstance(row, dict) and "at" in row:
            rows.append(row)
    return rows


def newest_record(path: pathlib.Path, crates: set[str] | None = None) -> dict | None:
    """The last well-formed record that licenses one of `crates`, or `None`.

    Without `crates` it is the last record of any kind, which is what a check with no crate to
    judge reports. With `crates`, a record for other crates, or for none, is passed over rather than
    allowed to hide an older one for these: two waivers recorded in one go used to leave only the
    second crate open, and a Frida session that names no crate used to open them all.

    This runs in front of every edit and the log grows without bound, so a malformed line is
    skipped rather than fatal -- a broken log must not take the policy down with it.
    """
    for row in read_records(path):
        if not crates or licensed_crates(row) & crates:
            return row
    return None


def describe(row: dict) -> str:
    """One clause naming a record and the crates it is evidence for."""
    named = ",".join(sorted(licensed_crates(row))) or "no crate"
    kind = row.get("kind")
    if kind in PER_CRATE_KINDS:
        return f"a {kind} record for {named}"
    return (
        f"a Frida session on {row.get('agent', '?')} (pid {row.get('pid', '?')}, "
        f"{row.get('messages', '?')} messages) for {named}"
    )


SPENT_VERDICT = (
    "UNPROVEN spent-by-commit the last measurement predates a Rust commit to the crate being "
    "edited, so it belongs to a change that is already committed"
)


def crate_targets(crates) -> list[str]:
    """A target inside each named crate, so `--check --crate <c>` judges that crate.

    `--check` used to read only `--target` and `--event`, so `--check --crate er-game-base` judged
    no crate at all and printed the newest record in the log, a waiver for er-telemetry-core,
    as `PROVEN`, while the guard refused every edit to er-game-base as `spent-by-commit`.
    """
    return [f"crates/{crate}/src/lib.rs" for crate in crates or ()]


def judge(row: dict, head: int | None, scope: set[str]) -> tuple[int, str]:
    """`(exit code, verdict line)` for one record against the newest commit that spends it.

    `scope` is what a Frida verdict's `crate=` field lists; the per-crate kinds list their own.
    """
    spent = head is not None and int(row.get("at", 0)) <= head
    if row.get("kind") == "static":
        if spent:
            return 1, SPENT_VERDICT
        # Anchored like the telemetry verdict: `crate=` straight after the two fixed words.
        return 0, (
            f"PROVEN static crate={row.get('crate', '?')} rva={row.get('rva', '?')} "
            f"reference={row.get('reference_image', '?')}@{row.get('reference_va', '?')} "
            f"concrete_bytes={row.get('concrete_bytes', '?')}"
        )

    if row.get("kind") == "telemetry":
        if spent:
            return 1, SPENT_VERDICT
        # `crate=` sits directly after the two fixed words because the policy anchors its match
        # there: everything to the right of it is free text that must not be able to impersonate
        # the field that decides which crate this opens.
        return 0, (
            f"PROVEN telemetry crate={row.get('crate', '?')} "
            f"log={row.get('log', '?')} line={row.get('line', '?')!r}"
        )

    if row.get("kind") == "waiver":
        if spent:
            return 1, SPENT_VERDICT
        # Same anchoring as the telemetry verdict: the policy reads `crate=` straight after the
        # two fixed words, and the user's reason to the right of it is free text.
        return 0, f"PROVEN waiver crate={row.get('crate', '?')} reason={row.get('reason', '?')!r}"

    messages = int(row.get("messages", 0) or 0)
    if messages <= 0:
        return 1, (
            f"UNPROVEN silent-session the last watch on {row.get('agent', '?')} "
            f"reported {messages} messages, so it observed nothing"
        )

    if spent:
        return 1, SPENT_VERDICT

    # `crate=` sits straight after the two fixed words, as in the other verdicts, and is empty for a
    # session that names no crate: the policy's match needs at least one name, so that opens none.
    return 0, (
        f"PROVEN frida crate={','.join(sorted(scope))} agent={row.get('agent', '?')} "
        f"pid={row.get('pid', '?')} messages={messages} seconds={row.get('seconds', '?')}"
    )


def check(repo: pathlib.Path, targets: list[str] | None = None) -> int:
    """Print one verdict line. `PROVEN` is the only one the policy opens on.

    `targets` are the files the pending edit touches. Each of their crates is judged on its own:
    only a record naming that crate counts for it, and only a commit to that crate spends it. The
    verdict's `crate=` field lists every crate of the edit that its own record opens -- the policy
    opens those and nothing else -- and the crates left shut follow as free text. Without targets
    every committed Rust change spends, and the verdict lists the newest record's own crates.

    Measured, the failure this shape closes: with one newest record across all the crates of an
    edit, a Bash command that named er-quickload and er-quit-menu-core opened only the crate whose
    waiver was a second newer, and the write to the other was refused although its own waiver
    stood.
    """
    dirs: dict[str, str] = {}
    outside_any_crate = not targets
    for target in targets or []:
        crate_dir = crate_dir_of(target, repo)
        if crate_dir is None:
            outside_any_crate = True
        else:
            dirs.setdefault(crate_dir.rsplit("/", 1)[-1], crate_dir)

    if not dirs:
        row = newest_record(log_path())
        if row is None:
            print("UNPROVEN no-frida-evidence nothing has attached to the game and reported back")
            return 1
        code, line = judge(row, head_commit_time(repo, None), licensed_crates(row))
        print(line)
        return code

    # A target outside any crate spends on every Rust commit, the rule as it stood before targets
    # were mapped; `spending_pathspecs` makes the same choice.
    whole_tree_head = head_commit_time(repo, None) if outside_any_crate else None
    proven: list[tuple[str, dict, str]] = []
    shut: list[tuple[str, str]] = []
    newest_any = newest_record(log_path())
    for crate in sorted(dirs):
        row = newest_record(log_path(), {crate})
        if row is None:
            if newest_any is None:
                line = "UNPROVEN no-frida-evidence nothing has attached to the game and reported back"
            else:
                line = (
                    f"UNPROVEN no-evidence-for-crate crate={crate} no record names it; the newest "
                    f"is {describe(newest_any)}"
                )
            shut.append((crate, line))
            continue
        if outside_any_crate:
            head = whole_tree_head
        else:
            head = head_commit_time(repo, [f"{dirs[crate]}/**/*.rs"])
        code, line = judge(row, head, {crate})
        if code == 0:
            proven.append((crate, row, line))
        else:
            shut.append((crate, line))

    if not proven:
        if len(shut) == 1:
            print(shut[0][1])
        elif newest_any is not None and all(
            line.startswith("UNPROVEN no-evidence-for-crate ") for _, line in shut
        ):
            names = ",".join(crate for crate, _ in shut)
            print(
                f"UNPROVEN no-evidence-for-crate crate={names} no record names them; the newest "
                f"is {describe(newest_any)}"
            )
        else:
            print(" | ".join(f"{crate}: {line}" for crate, line in shut))
        return 1

    # One record that opens all of these crates (a Frida session naming them) prints once, with
    # every one of them in its `crate=` field.
    first_row, first_line = proven[0][1], proven[0][2]
    if all(row == first_row for _, row, _ in proven):
        line = first_line
        if len(proven) > 1:
            line = judge(first_row, None, {crate for crate, _, _ in proven})[1]
    else:
        # A record per crate. The `crate=` field lists every crate that is open; each record's
        # own verdict follows as free text, which the policy never reads.
        kind = first_line.split(" ", 2)[1]
        names = ",".join(crate for crate, _, _ in proven)
        line = f"PROVEN {kind} crate={names} per-crate: " + " | ".join(text for _, _, text in proven)
    if shut:
        line += " ; still shut: " + " | ".join(f"{crate}: {text}" for crate, text in shut)
    print(line)
    return 0


def check_with_note(repo: pathlib.Path, targets: list[str], note: str) -> int:
    """`check`, with `note` appended to an `UNPROVEN` verdict so the refusal can quote it.

    A `PROVEN` verdict is printed as it stands: the gate opens on it, and the note explains a
    refusal that is not going to happen.
    """
    import contextlib
    import io

    said = io.StringIO()
    with contextlib.redirect_stdout(said):
        code = check(repo, targets)
    line = said.getvalue().rstrip("\n")
    print(line if code == 0 else f"{line} ; {note}")
    return code


def selftest() -> int:
    import contextlib
    import io
    import tempfile

    failures = 0

    def ok(label: str, condition: bool) -> None:
        nonlocal failures
        print(f"  {'ok  ' if condition else 'FAIL'}  {label}")
        failures += 0 if condition else 1

    with tempfile.TemporaryDirectory() as tmp:
        log = pathlib.Path(tmp) / "frida-evidence.jsonl"
        os.environ["ER_FRIDA_EVIDENCE_LOG"] = str(log)
        empty = pathlib.Path(tmp) / "norepo"
        empty.mkdir()

        ok("an absent log is unproven", check(empty) == 1)

        record("scripts/frida/x.js", 388, 0, 3.0)
        ok("a silent session is unproven", check(empty) == 1)

        def verdict_of(repo: pathlib.Path, targets: list[str] | None = None) -> tuple[int, str]:
            said = io.StringIO()
            with contextlib.redirect_stdout(said):
                code = check(repo, targets)
            return code, said.getvalue().strip()

        fake_repo = pathlib.Path(tmp) / "repo"
        (fake_repo / "crates" / "demo-crate").mkdir(parents=True)

        record("scripts/frida/x.js", 388, 12, 4.0)
        ok("a session that observed something is proven", check(empty) == 0)
        code, said = verdict_of(empty)
        ok(
            "with no crate to judge, the verdict lists the session's crates, here none",
            code == 0 and said.startswith("PROVEN frida crate= agent=scripts/frida/x.js "),
        )

        ok(
            "a malformed trailing line does not take the log down",
            (log.open("a", encoding="utf-8").write("{not json\n") or True)
            and check(empty) == 0,
        )

        # --- a session licenses only the crates it names ---------------------------------
        #
        # The failure this is for, 2026-12-02: a session of `fp-regen.js` that named no crate
        # opened `crates/er-npc-summons/src/addr.rs` to an edit it never measured.
        code, said = verdict_of(empty, ["crates/er-npc-summons/src/addr.rs"])
        ok(
            "a session that names no crate opens no crate",
            code == 1
            and said.startswith("UNPROVEN no-evidence-for-crate crate=er-npc-summons ")
            and "for no crate" in said,
        )
        try:
            record("scripts/frida/x.js", 388, 12, 4.0, ["not-a-crate"], repo=fake_repo)
            refused = False
        except ValueError:
            refused = True
        ok("a session naming a crate this workspace does not have is refused", refused)
        ok("so is a misspelt --crate before a watch attaches", crates_error(["x y"], fake_repo) is not None)
        record("scripts/frida/x.js", 388, 12, 4.0, ["demo-crate"], repo=fake_repo)
        code, said = verdict_of(empty, ["crates/demo-crate/src/lib.rs"])
        ok(
            "a session opens the crate it names",
            code == 0 and said.startswith("PROVEN frida crate=demo-crate agent=scripts/frida/x.js "),
        )
        code, said = verdict_of(empty, ["crates/er-npc-summons/src/addr.rs"])
        ok(
            "and no other",
            code == 1 and "the newest is a Frida session on scripts/frida/x.js" in said
            and "for demo-crate" in said,
        )
        code, said = verdict_of(
            empty, ["crates/demo-crate/src/lib.rs", "crates/er-npc-summons/src/addr.rs"]
        )
        ok(
            "an edit naming two crates is opened only for the one the session names",
            code == 0 and said.startswith("PROVEN frida crate=demo-crate "),
        )

        # --- the second instrument -------------------------------------------------------
        #
        # A telemetry record has to describe a real run of a real crate, so every way of
        # handing it something else is a refusal rather than a weaker record.
        run_log = fake_repo / "run.log"
        quoted = "05_010 stats-panel edit not armed -- no browse row"
        run_log.write_text(f"demo: attached\ndemo: {quoted}\n", encoding="utf-8")

        ok(
            "a crate this workspace does not have is refused",
            record_telemetry(fake_repo, "not-a-crate", str(run_log), quoted) == 2,
        )
        ok(
            "a one-word quote is refused",
            record_telemetry(fake_repo, "demo-crate", str(run_log), "armed") == 2,
        )
        ok(
            "a line the log does not contain is refused",
            record_telemetry(fake_repo, "demo-crate", str(run_log), "a line nobody ever printed")
            == 2,
        )
        ok(
            "a verbatim line from a real log is recorded",
            record_telemetry(fake_repo, "demo-crate", str(run_log), quoted) == 0,
        )

        verdict = io.StringIO()
        with contextlib.redirect_stdout(verdict):
            code = check(empty)
        said = verdict.getvalue().strip()
        ok("telemetry evidence is proven", code == 0)
        # The policy anchors `^PROVEN telemetry crate=<name>` and reads nothing to the right of
        # it, so this prefix is a contract between the two files rather than a format detail.
        ok(
            "the verdict opens with the field the policy anchors on",
            said.startswith("PROVEN telemetry crate=demo-crate "),
        )

        # --- the user's waiver -------------------------------------------------------------
        ok(
            "a waiver for a crate this workspace does not have is refused",
            record_waiver(fake_repo, "not-a-crate", "pure move, no behaviour change at all") == 2,
        )
        ok(
            "a waiver whose reason is one word is refused",
            record_waiver(fake_repo, "demo-crate", "refactor") == 2,
        )
        ok(
            "a waiver for a real crate with a reason is recorded",
            record_waiver(fake_repo, "demo-crate", "pure move, no behaviour change at all") == 0,
        )
        verdict = io.StringIO()
        with contextlib.redirect_stdout(verdict):
            code = check(empty)
        ok("a waiver is proven", code == 0)
        ok(
            "the waiver verdict opens with the field the policy anchors on",
            verdict.getvalue().strip().startswith("PROVEN waiver crate=demo-crate "),
        )
        (fake_repo / "crates" / "other-crate").mkdir()
        ok(
            "a second waiver, for another crate, is recorded",
            record_waiver(fake_repo, "other-crate", "comment-only, names what a comment refers to")
            == 0,
        )
        for crate in ("demo-crate", "other-crate"):
            verdict = io.StringIO()
            with contextlib.redirect_stdout(verdict):
                code = check(fake_repo, [f"crates/{crate}/src/lib.rs"])
            ok(
                f"each of two waivers recorded together still opens its own crate ({crate})",
                code == 0 and verdict.getvalue().strip().startswith(f"PROVEN waiver crate={crate} "),
            )

        # The same two waivers, judged from a Bash event the way the signal hands it over. The
        # failure: an er-quickload waiver and an er-quit-menu-core waiver recorded a second apart,
        # Edit on er-quickload admitted, while `git mv` of an er-quickload directory was refused
        # with `PROVEN waiver crate=er-quit-menu-core`: it named no `.rs` path, so the check judged
        # no crate and reported the newest record in the log.
        def bash_verdict(command: str, cwd: str = "") -> tuple[int, str]:
            event = {"tool_name": "Bash", "tool_input": {"command": command}}
            if cwd:
                event["cwd"] = cwd
            return verdict_of(fake_repo, targets_from_event(event))

        for label, command, cwd in (
            ("a `sed -i` on a file", "sed -i 's/a/b/' crates/demo-crate/src/lib.rs", ""),
            ("a `git mv` of a file", "git mv crates/demo-crate/src/a.rs crates/demo-crate/src/b.rs", ""),
            ("a `git mv` of a directory", "git mv crates/demo-crate/src/exp crates/demo-crate/src/x", ""),
            ("a `sed -i` after a `cd`", "cd crates/demo-crate && sed -i 's/a/b/' src/lib.rs", ""),
            ("a `sed -i` run inside the crate", "sed -i 's/a/b/' src/lib.rs", "/w/crates/demo-crate"),
            (
                "a `sed -i` that also reads the other crate",
                "sed -i 's/a/b/' crates/demo-crate/src/lib.rs crates/other-crate/src/lib.rs",
                "",
            ),
        ):
            code, said = bash_verdict(command, cwd)
            ok(
                f"two waivers recorded together: {label} of the older one's crate opens it",
                code == 0
                and re.match(r"PROVEN waiver crate=([A-Za-z0-9_,-]+)", said) is not None
                and "demo-crate"
                in re.match(r"PROVEN waiver crate=([A-Za-z0-9_,-]+)", said).group(1).split(","),
            )
        code, said = bash_verdict("sed -i 's/a/b/' crates/third-crate/src/lib.rs")
        ok(
            "and a Bash write to a crate neither waiver names stays shut",
            code == 1 and said.startswith("UNPROVEN no-evidence-for-crate crate=third-crate "),
        )
        code, said = verdict_of(fake_repo, crate_targets(["third-crate"]))
        ok(
            "--check --crate judges that crate, not the newest record for another",
            code == 1 and "third-crate" in said,
        )
        code, said = verdict_of(fake_repo, ["crates/third-crate/src/lib.rs"])
        ok(
            "a crate no record names is unproven, whatever the log holds for others",
            code == 1 and said.startswith("UNPROVEN no-evidence-for-crate crate=third-crate "),
        )
        (fake_repo / "crates" / "third-crate").mkdir()
        record("scripts/frida/x.js", 388, 12, 4.0, ["third-crate"], repo=fake_repo)
        record_waiver(fake_repo, "demo-crate", "pure move, no behaviour change at all")
        code, said = verdict_of(fake_repo, ["crates/third-crate/src/lib.rs"])
        ok(
            "a newer waiver for another crate does not hide an older Frida session for this one",
            code == 0 and said.startswith("PROVEN frida crate=third-crate agent=scripts/frida/x.js "),
        )

        # --- a commit spends evidence only for the crates it touched ---------------------
        #
        # A real repository with commit times set by hand, so the ordering is a fact of the
        # fixture rather than of how fast this ran.
        git_repo = pathlib.Path(tmp) / "git"
        git_repo.mkdir()
        now = int(time.time())

        def git(*argv: str, at: int | None = None) -> None:
            env = dict(os.environ)
            if at is not None:
                env["GIT_COMMITTER_DATE"] = env["GIT_AUTHOR_DATE"] = f"{at} +0000"
            # A fixture, never the hook's path: windows of scripts/starved_or_hung.py, so a git
            # starved under the check suite's SCHED_IDLE gets more and a hung one still raises.
            import starved_or_hung

            starved_or_hung.run(
                [
                    "git",
                    "-c", "user.name=selftest",
                    "-c", "user.email=selftest@invalid",
                    "-c", "commit.gpgsign=false",
                    "-c", "core.hooksPath=/dev/null",
                    "-C", str(git_repo),
                    *argv,
                ],
                env=env,
                check=True,
                window=10,
            )

        def commit_rust(crate_path: str, at: int) -> None:
            source = git_repo / crate_path
            source.parent.mkdir(parents=True, exist_ok=True)
            source.write_text(f"// {at}\n", encoding="utf-8")
            git("add", "--", crate_path)
            git("commit", "-q", "-m", crate_path, at=at)

        git("init", "-q")
        commit_rust("crates/measured/src/board.rs", now - 1000)
        log.write_text(
            json.dumps(
                {
                    "at": now - 500,
                    "agent": "x.js",
                    "pid": 1,
                    "messages": 9,
                    "crates": ["brand-new", "measured", "other"],
                }
            )
            + "\n",
            encoding="utf-8",
        )
        commit_rust("crates/other/src/ttf.rs", now - 100)

        ok(
            "a commit to another crate does not spend the measurement",
            check(git_repo, ["crates/measured/src/board.rs"]) == 0,
        )
        ok(
            "an absolute target path maps to its crate the same way",
            check(git_repo, [str(git_repo / "crates/measured/src/board.rs")]) == 0,
        )
        ok(
            "a crate no commit has touched yet is not spent",
            check(git_repo, ["crates/brand-new/src/lib.rs"]) == 0,
        )
        ok(
            "a commit to the edited crate after the measurement spends it",
            check(git_repo, ["crates/other/src/ttf.rs"]) == 1,
        )
        # Each crate is judged on its own: the spent one stays shut, which the policy enforces by
        # finding it missing from `crate=`, and the unspent one is not shut along with it.
        code, said = verdict_of(
            git_repo, ["crates/measured/src/board.rs", "crates/other/src/ttf.rs"]
        )
        ok(
            "an edit naming both crates opens only the one whose measurement is unspent",
            code == 0
            and said.startswith("PROVEN frida crate=measured agent=x.js ")
            and "still shut: other: UNPROVEN spent-by-commit" in said,
        )
        ok("no target at all falls back to every Rust commit", check(git_repo, []) == 1)
        ok(
            "a target outside any crate falls back to every Rust commit",
            check(git_repo, ["crates/stray.rs"]) == 1,
        )
        ok(
            "a Bash event is scoped by the crate paths its command names",
            check(
                git_repo,
                targets_from_event(
                    {"tool_input": {"command": "sed -i s/a/b/ crates/measured/src/board.rs"}}
                ),
            )
            == 0
            and check(
                git_repo,
                targets_from_event(
                    {"tool_input": {"command": "sed -i s/a/b/ 'crates/other/src/ttf.rs'"}}
                ),
            )
            == 1,
        )
        commit_rust("crates/measured/src/board.rs", now - 50)
        ok(
            "the same crate committed after the measurement is spent",
            check(git_repo, ["crates/measured/src/board.rs"]) == 1,
        )
        log.write_text(
            json.dumps({"at": now - 20, "kind": "waiver", "crate": "measured", "reason": "x" * 20})
            + "\n",
            encoding="utf-8",
        )
        ok(
            "a waiver after the crate's last commit is proven",
            check(git_repo, ["crates/measured/src/board.rs"]) == 0,
        )
        commit_rust("crates/measured/src/board.rs", now - 10)
        ok(
            "a commit to the waived crate spends the waiver",
            check(git_repo, ["crates/measured/src/board.rs"]) == 1,
        )
        log.write_text(
            json.dumps({"at": now - 5, "kind": "static", "crate": "measured", "rva": "0x1200"})
            + "\n",
            encoding="utf-8",
        )
        ok(
            "a static match after the crate's last commit is proven",
            check(git_repo, ["crates/measured/src/board.rs"]) == 0,
        )
        commit_rust("crates/measured/src/board.rs", now - 3)
        ok(
            "a commit to the crate spends the static match",
            check(git_repo, ["crates/measured/src/board.rs"]) == 1,
        )
        log.write_text("", encoding="utf-8")
        ok(
            "no measurement at all is unproven whatever the target",
            check(git_repo, ["crates/brand-new/src/lib.rs"]) == 1,
        )

        # --- resolving a conflict of a stopped merge is not a new change ------------------
        #
        # A real conflict: two branches change the same line of one crate source and the
        # second is merged into the first.
        conflicted = "crates/measured/src/board.rs"
        absolute = str(git_repo / conflicted)
        git("checkout", "-q", "-b", "side")
        commit_rust(conflicted, now - 40)
        git("checkout", "-q", "-")
        commit_rust(conflicted, now - 30)

        def edit(path: str, tool: str = "Edit", cwd: str | None = None) -> dict:
            event: dict = {"tool_name": tool, "tool_input": {"file_path": path}}
            if cwd is not None:
                event["cwd"] = cwd
            return event

        ok(
            "an edit with no operation in progress is not conflict resolution",
            conflict_resolution_verdict(edit(absolute)) is None,
        )
        try:
            git("merge", "-q", "side")
        except subprocess.CalledProcessError:
            pass  # the conflict is the point; a clean merge fails the next check
        ok(
            "an edit to the conflicted file of a stopped merge is conflict resolution",
            conflict_resolution_verdict(edit(absolute))
            == f"CONFLICT-RESOLUTION op=merge path={absolute}",
        )
        ok(
            "a relative path resolves against the event's cwd",
            conflict_resolution_verdict(edit(conflicted, "Write", str(git_repo)))
            == f"CONFLICT-RESOLUTION op=merge path={conflicted}",
        )
        ok(
            "a Bash call is never admitted as conflict resolution",
            conflict_resolution_verdict(
                {"tool_name": "Bash", "tool_input": {"command": f"sed -i d {absolute}"}}
            )
            is None,
        )
        ok(
            "a file that is not conflicted is not admitted during the same merge",
            conflict_resolution_verdict(edit(str(git_repo / "crates/other/src/ttf.rs"))) is None,
        )
        git("add", "--", conflicted)
        ok(
            "the file stops being admitted once it is resolved and staged",
            conflict_resolution_verdict(edit(absolute)) is None,
        )

        # --- an edit that changes only comments changes nothing the game runs ------------
        source = git_repo / "crates/measured/src/comments.rs"
        source.write_text(
            "//! Module doc.\n"
            "/* outer /* nested */ still */\n"
            'const URL: &str = "http://x"; // trailing\n'
            "const RAW: &str = r#\"a // b \"# ;\n"
            "fn f<'a>(s: &'a str) -> char { let _ = s; '/' }\n",
            "utf-8",
        )

        def change(old: str, new: str, tool: str = "Edit") -> dict:
            if tool == "Write":
                text = source.read_text("utf-8").replace(old, new)
                return {"tool_name": "Write", "tool_input": {"file_path": str(source), "content": text}}
            return {
                "tool_name": tool,
                "tool_input": {"file_path": str(source), "old_string": old, "new_string": new},
            }

        def admitted(event: dict) -> bool:
            return comment_only_verdict(event) == f"COMMENT-ONLY path={source}"

        ok("deleting a line comment is comment-only", admitted(change(" // trailing", "")))
        ok("deleting a doc comment is comment-only", admitted(change("//! Module doc.\n", "")))
        ok(
            "deleting a nested block comment is comment-only",
            admitted(change("/* outer /* nested */ still */\n", "")),
        )
        ok("a Write that only cuts comments is comment-only", admitted(change(" // trailing", "", "Write")))
        ok(
            "a MultiEdit that only cuts comments is comment-only",
            comment_only_verdict(
                {
                    "tool_name": "MultiEdit",
                    "tool_input": {
                        "file_path": str(source),
                        "edits": [
                            {"old_string": " // trailing", "new_string": ""},
                            {"old_string": "//! Module doc.\n", "new_string": ""},
                        ],
                    },
                }
            )
            == f"COMMENT-ONLY path={source}",
        )
        ok("a rename is not comment-only", not admitted(change("fn f<", "fn g<")))
        ok("a changed literal is not comment-only", not admitted(change('"http://x"', '"http://y"')))
        ok(
            "a // inside a string is code, not a comment",
            not admitted(change('"http://x"', '"http:"')),
        )
        ok(
            "a // inside a raw string is code, not a comment",
            not admitted(change("a // b ", "a ")),
        )
        ok(
            "turning code into a comment is not comment-only",
            not admitted(change("const URL", "// const URL")),
        )
        ok("joining two words is not comment-only", not admitted(change("let _", "let_")))
        ok("an Edit whose old_string is absent is not admitted", not admitted(change("nowhere", "")))
        ok(
            "a Bash write is never comment-only",
            comment_only_verdict(
                {"tool_name": "Bash", "tool_input": {"command": f"sed -i '/^\\/\\//d' {source}"}}
            )
            is None,
        )
        ok(
            "a new file is never comment-only",
            comment_only_verdict(
                {
                    "tool_name": "Write",
                    "tool_input": {"file_path": str(source) + ".new.rs", "content": "// x\n"},
                }
            )
            is None,
        )
        ok("an unterminated block comment cannot be lexed", rust_code_words("a /* b") is None)

        # --- the same, typed as a plain `sed -i` (2026-12-05) ------------------------------
        #
        # A subagent rewrote the name of a deleted script inside a `//!` comment of
        # `crates/er-npc-possess/src/camera/geometry.rs` with `sed -i`, and was refused.
        original = source.read_text("utf-8")

        def sed(command: str, cwd: pathlib.Path | None = None) -> str | None:
            event = {"tool_name": "Bash", "tool_input": {"command": command}}
            if cwd is not None:
                event["cwd"] = str(cwd)
            return bash_comment_only_verdict(event)

        def sed_admitted(command: str, cwd: pathlib.Path | None = None) -> bool:
            return sed(command, cwd) == f"COMMENT-ONLY bash command={command}"

        rel = source.relative_to(git_repo)
        ok(
            "a sed rewording a doc comment is comment-only",
            sed_admitted(f"sed -i 's|Module doc|Module docs, see x.py|' {source}"),
        )
        ok(
            "the verdict repeats the command and leaves the file as it was",
            source.read_text("utf-8") == original,
        )
        ok(
            "a relative path is read against the event's cwd",
            sed_admitted(f"sed -i -e 's/trailing/trailing note/' {rel}", git_repo),
        )
        ok(
            "a sed cutting a nested block comment is comment-only",
            sed_admitted(f"sed -E -i '/^\\/\\* outer/d' {source}"),
        )
        ok("a sed renaming code is not comment-only", not sed_admitted(f"sed -i 's/fn f</fn g</' {source}"))
        ok(
            "a sed changing a // inside a string literal is not comment-only",
            not sed_admitted(f"sed -i 's|http://x|http://y|' {source}"),
        )
        ok(
            "a sed changing a // inside a raw string is not comment-only",
            not sed_admitted(f"sed -i 's|a // b|a // c|' {source}"),
        )
        ok(
            "a sed turning code into a comment is not comment-only",
            not sed_admitted(f"sed -i 's|^const URL|// const URL|' {source}"),
        )
        ok("sed without -i writes nothing and gets no verdict", sed(f"sed 's/doc/docs/' {source}") is None)
        ok("a backup suffix is refused", sed(f"sed -i.bak 's/doc/docs/' {source}") is None)
        ok("a script file is refused", sed(f"sed -i -f x.sed {source}") is None)
        ok(
            "a sandboxed w command is refused and writes nothing",
            sed(f"sed -i 's/doc/docs/w {git_repo}/leak' {source}") is None
            and not (git_repo / "leak").exists(),
        )
        ok("a chained command is refused", sed(f"sed -i 's/doc/docs/' {source} && true") is None)
        ok("a redirect is refused", sed(f"sed -i 's/doc/docs/' {source} 2>/dev/null") is None)
        ok("a variable is refused", sed(f'sed -i "s/doc/$X/" {source}') is None)
        ok("a non-Rust operand is refused", sed(f"sed -i 's/doc/docs/' {source} README.md") is None)
        ok("a missing file is refused", sed(f"sed -i 's/doc/docs/' {source}.gone.rs") is None)
        ok("a sed that never ends is refused", sed(f"sed -i ':a;ba' {source}") is None)
        ok("an Edit gets no Bash verdict", bash_comment_only_verdict(change(" // trailing", "")) is None)
        ok("the file is untouched by every case above", source.read_text("utf-8") == original)

        # --- an edit that only deletes items nothing references --------------------------
        #
        # Its own repository, so the names below are searched in tracked files this fixture
        # controls: `user.rs` names `USED`, and nothing else names the rest.
        dead_repo = pathlib.Path(tmp) / "dead"
        dead_source = dead_repo / "crates/dead/src/lib.rs"
        dead_source.parent.mkdir(parents=True)
        dead_source.write_text(
            "use std::fmt::Debug;\n"
            "\n"
            "/// Nothing reads this.\n"
            "#[allow(dead_code)]\n"
            "pub(crate) const UNUSED: u32 = 0x10;\n"
            "\n"
            "pub const USED: u32 = 2;\n"
            "\n"
            "#[allow(dead_code)] // twice\n"
            "#[allow(dead_code)] // twice\n"
            "pub(crate) const TWICE: u32 = 1;\n"
            "\n"
            "static mut LONELY: [u8; 2] = [0; 2];\n"
            "\n"
            "fn helper<T: Debug>(t: T) -> String {\n"
            "    format!(\"{t:?} {{ }}\")\n"
            "}\n"
            "\n"
            "#[no_mangle]\n"
            "pub extern \"C\" fn exported() {}\n"
            "\n"
            "pub fn kept() -> u32 {\n"
            "    let a = 1;\n"
            "    let b = a + 1;\n"
            "    b\n"
            "}\n"
            "\n"
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    #[test]\n"
            "    fn checks() {\n"
            "        assert_eq!(super::kept(), 2);\n"
            "        assert_eq!(1 + 1, 2);\n"
            "    }\n"
            "}\n"
            "\n"
            "pub const TEXT: &str = \"a\n"
            "const INSIDE: u32 = 1;\n"
            "b\";\n",
            "utf-8",
        )
        (dead_repo / "crates/dead/src/user.rs").write_text("fn f() -> u32 { super::USED }\n", "utf-8")
        # Items that open with the same attribute line, with less kept text after the deleted one
        # than before it: difflib then aligns a deletion of SHARED_C as `const SHARED_C` plus
        # SHARED_D's attribute line, the shape of a real refusal in er-quickload's anti_debug.rs.
        shared_source = dead_repo / "crates/dead/src/shared.rs"
        shared_source.write_text(
            "pub const SHARED_BASE: usize = 0;\n"
            "pub const SHARED_SIZE: usize = 0x98;\n"
            "#[allow(dead_code)] // shared\n"
            "pub(crate) const SHARED_B: usize = 0x38;\n"
            "#[allow(dead_code)] // shared\n"
            "pub(crate) const SHARED_C: usize = 0x40;\n"
            "#[allow(dead_code)] // shared\n"
            "pub(crate) const SHARED_D: usize = 0x48;\n",
            "utf-8",
        )
        # Imports left partly unused by a deletion, the shapes of three refusals in er-quickload.
        # `reexport_user.rs` names `Exported` through the re-export; nothing names `Private`.
        imports_source = dead_repo / "crates/dead/src/imports.rs"
        imports_source.write_text(
            "use std::{fs, sync::atomic::Ordering};\n"
            "use std::sync::{\n"
            "    atomic::AtomicU32,\n"
            "    Mutex,\n"
            "    OnceLock,\n"
            "};\n"
            "use eldenring::cs::{EquipGameData, GameDataMan, WorldChrMan};\n"
            "use std::io::{self as stdio, Read};\n"
            "pub use crate::reexport::{Exported, Private};\n"
            "\n"
            "static COUNT: AtomicU32 = AtomicU32::new(0);\n"
            "static CELL: OnceLock<u32> = OnceLock::new();\n"
            "\n"
            "// Mutex and fs are named in this comment, which resolves nothing.\n"
            "pub fn bump() -> u32 {\n"
            "    let _ = std::fs::metadata(\".\");\n"
            "    COUNT.fetch_add(1, Ordering::Relaxed)\n"
            "}\n"
            "\n"
            "fn world(_: &WorldChrMan, _: &GameDataMan, _: &mut dyn Read, _: stdio::Stdin) {}\n"
            "\n"
            "#[allow(dead_code)]\n"
            "fn idle_helper() {}\n",
            "utf-8",
        )
        (dead_repo / "crates/dead/src/reexport_user.rs").write_text(
            "use crate::imports::Exported;\n", "utf-8"
        )
        import starved_or_hung

        for argv in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "fixture"]):
            starved_or_hung.run(
                [
                    "git",
                    "-c", "user.name=selftest",
                    "-c", "user.email=selftest@invalid",
                    "-c", "commit.gpgsign=false",
                    "-c", "core.hooksPath=/dev/null",
                    "-C", str(dead_repo),
                    *argv,
                ],
                check=True,
                window=10,
            )
        dead_original = dead_source.read_text("utf-8")

        def cut(old: str, new: str = "", tool: str = "Edit") -> tuple[str | None, str | None]:
            if tool == "Write":
                event = {
                    "tool_name": "Write",
                    "tool_input": {
                        "file_path": str(dead_source),
                        "content": dead_original.replace(old, new, 1),
                    },
                }
            else:
                event = {
                    "tool_name": tool,
                    "tool_input": {"file_path": str(dead_source), "old_string": old, "new_string": new},
                }
            return dead_code_deletion_verdict(event)

        unused = "/// Nothing reads this.\n#[allow(dead_code)]\npub(crate) const UNUSED: u32 = 0x10;\n"
        ok(
            "deleting an unreferenced const with its doc and attribute is admitted",
            cut(unused) == (f"DEAD-CODE-DELETION items=UNUSED path={dead_source}", None),
        )
        ok(
            "the same deletion by Write is admitted",
            cut(unused, "", "Write")[0] == f"DEAD-CODE-DELETION items=UNUSED path={dead_source}",
        )
        helper = (
            "fn helper<T: Debug>(t: T) -> String {\n    format!(\"{t:?} {{ }}\")\n}\n"
        )
        ok(
            "deleting an unreferenced fn, a static and the import only it used is admitted",
            dead_code_deletion_verdict(
                {
                    "tool_name": "MultiEdit",
                    "tool_input": {
                        "file_path": str(dead_source),
                        "edits": [
                            {"old_string": "use std::fmt::Debug;\n", "new_string": ""},
                            {"old_string": "static mut LONELY: [u8; 2] = [0; 2];\n", "new_string": ""},
                            {"old_string": helper, "new_string": ""},
                        ],
                    },
                }
            )[0]
            == f"DEAD-CODE-DELETION items=Debug,LONELY,helper path={dead_source}",
        )
        shared_original = shared_source.read_text("utf-8")
        shared_c = "#[allow(dead_code)] // shared\npub(crate) const SHARED_C: usize = 0x40;\n"
        shared_verdict = f"DEAD-CODE-DELETION items=SHARED_C path={shared_source}"
        for tool in ("Edit", "Write"):
            if tool == "Write":
                tool_input = {"file_path": str(shared_source), "content": shared_original.replace(shared_c, "", 1)}
            else:
                tool_input = {"file_path": str(shared_source), "old_string": shared_c, "new_string": ""}
            ok(
                f"deleting an item whose neighbor opens with the same attribute line is admitted ({tool})",
                dead_code_deletion_verdict({"tool_name": tool, "tool_input": tool_input})
                == (shared_verdict, None),
            )
        verdict, refusal = cut("#[allow(dead_code)] // twice\n")
        ok(
            "deleting one of two identical attribute lines is refused in every alignment",
            verdict is None and refusal is not None and "attributes with no item" in refusal,
        )
        ok("the shared-attribute fixture is untouched", shared_source.read_text("utf-8") == shared_original)
        verdict, refusal = cut("pub const USED: u32 = 2;\n")
        ok(
            "deleting a const another tracked file names is refused, naming the file",
            verdict is None and refusal is not None and "`USED`" in refusal and "user.rs:1" in refusal,
        )
        verdict, refusal = cut("use std::fmt::Debug;\n")
        ok(
            "deleting an import the file still uses is refused",
            verdict is None and refusal is not None and "`Debug`" in refusal,
        )
        verdict, refusal = cut(unused, "pub(crate) const OTHER: u32 = 0x10;\n")
        ok(
            "deleting an item and adding a line is refused",
            verdict is None and refusal is not None and "adds or changes" in refusal,
        )
        verdict, refusal = cut("        assert_eq!(1 + 1, 2);\n")
        ok(
            "deleting a statement from a #[test] fn body is refused",
            verdict is None and refusal is not None and "not whole items" in refusal,
        )
        verdict, refusal = cut("    let b = a + 1;\n    b\n", "    a\n")
        ok("rewriting a body to fewer lines is refused", verdict is None and refusal is not None)
        verdict, refusal = cut("#[no_mangle]\npub extern \"C\" fn exported() {}\n")
        ok(
            "deleting a #[no_mangle] fn is refused",
            verdict is None and refusal is not None and "no_mangle" in refusal,
        )
        verdict, refusal = cut("    #[test]\n    fn checks() {\n")
        ok("deleting a fn's header without its body is refused", verdict is None and refusal is not None)
        verdict, refusal = cut('    format!("{t:?} {{ }}")\n')
        ok("deleting a fn's return expression is refused", verdict is None and refusal is not None)
        ok(
            "a Bash write is never a dead-code deletion",
            dead_code_deletion_verdict(
                {"tool_name": "Bash", "tool_input": {"command": f"sed -i 5d {dead_source}"}}
            )
            == (None, None),
        )
        ok(
            "an edit that removes nothing gets neither a verdict nor a refusal",
            cut("0x10", "0x11") == (None, "the edit adds or changes a non-blank line, so it is not only a deletion")
            and cut("\n\npub const USED", "\npub const USED") == (None, None),
        )
        verdict, refusal = cut("const INSIDE: u32 = 1;\n")
        ok(
            "deleting an item-shaped line inside a string literal spanning lines is refused",
            verdict is None and refusal is not None and "cuts part of a literal" in refusal,
        )
        ok("the dead-code fixture is untouched", dead_source.read_text("utf-8") == dead_original)

        # --- narrowing a `use` declaration -------------------------------------------------
        imports_original = imports_source.read_text("utf-8")

        def narrow(*edits: tuple[str, str], tool: str = "Edit") -> tuple[str | None, str | None]:
            if tool == "Write":
                text = imports_original
                for old, new in edits:
                    text = text.replace(old, new, 1)
                tool_input: dict = {"file_path": str(imports_source), "content": text}
            elif len(edits) == 1:
                tool_input = {"file_path": str(imports_source), "old_string": edits[0][0], "new_string": edits[0][1]}
            else:
                tool = "MultiEdit"
                tool_input = {
                    "file_path": str(imports_source),
                    "edits": [{"old_string": old, "new_string": new} for old, new in edits],
                }
            return dead_code_deletion_verdict({"tool_name": tool, "tool_input": tool_input})

        def narrowed(names: str) -> tuple[str, None]:
            return (f"DEAD-CODE-DELETION items={names} path={imports_source}", None)

        collapse = ("use std::{fs, sync::atomic::Ordering};", "use std::sync::atomic::Ordering;")
        ok("collapsing a brace list to the one name still used is admitted", narrow(collapse) == narrowed("fs"))
        ok("the same collapse by Write is admitted", narrow(collapse, tool="Write") == narrowed("fs"))
        mutex = ("    Mutex,\n", "")
        ok("deleting one name's line from a multi-line import is admitted", narrow(mutex) == narrowed("Mutex"))
        equip = ("{EquipGameData, GameDataMan", "{GameDataMan")
        ok("removing a name from a crate's import list is admitted", narrow(equip) == narrowed("EquipGameData"))
        ok(
            "removing a re-exported name nothing else names is admitted",
            narrow(("{Exported, Private}", "{Exported}")) == narrowed("Private"),
        )
        idle = ("#[allow(dead_code)]\nfn idle_helper() {}\n", "")
        ok(
            "a narrowing joined to an unreferenced item's deletion is admitted",
            narrow(mutex, idle) == narrowed("Mutex,idle_helper"),
        )
        verdict, refusal = narrow(("{fs, sync", "{fs, path::Path, sync"))
        ok(
            "adding an import is refused",
            verdict is None and refusal is not None and "adds or changes an import" in refusal,
        )
        verdict, refusal = narrow(("self as stdio", "self as sio"))
        ok(
            "changing an alias is refused",
            verdict is None and refusal is not None and "adds or changes an import" in refusal,
        )
        verdict, refusal = narrow(("{EquipGameData, GameDataMan", "{EquipParamWeapon, GameDataMan"))
        ok(
            "swapping one imported path for another is refused",
            verdict is None and refusal is not None and "adds or changes an import" in refusal,
        )
        verdict, refusal = narrow(("{Exported, Private}", "{Private}"))
        ok(
            "removing a re-export another tracked file names is refused, naming the file",
            verdict is None
            and refusal is not None
            and "`Exported`" in refusal
            and "reexport_user.rs:1" in refusal,
        )
        verdict, refusal = narrow(mutex, ("Ordering::Relaxed", "Ordering::SeqCst"))
        ok(
            "a narrowing joined to a code change is refused",
            verdict is None and refusal is not None and "adds or changes a non-blank line" in refusal,
        )
        verdict, refusal = narrow(("    atomic::AtomicU32,\n", ""))
        ok(
            "removing an import code in the file still resolves is refused",
            verdict is None and refusal is not None and "`AtomicU32` is still used" in refusal,
        )
        verdict, refusal = narrow(("{self as stdio, Read}", "{self as stdio}"))
        ok(
            "removing a trait import the file still names is refused",
            verdict is None and refusal is not None and "`Read` is still used" in refusal,
        )
        ok("the import fixture is untouched", imports_source.read_text("utf-8") == imports_original)

        # --- the third instrument: a function matched across two builds ------------------
        #
        # Two small flat PE32+ images built here, with a `.pdata` table, random filler, and one
        # function that moved and whose rel32 changed -- the shape a real port has.
        import random

        def flat_image(functions: dict[int, bytes], seed: int) -> bytes:
            rng = random.Random(seed)
            data = bytearray(rng.getrandbits(8) for _ in range(0x4000))
            data[0:2] = b"MZ"
            struct.pack_into("<I", data, 0x3C, 0x80)
            data[0x80:0x84] = b"PE\0\0"
            optional = 0x80 + 24
            struct.pack_into("<H", data, optional, 0x20B)
            table = 0x3000
            struct.pack_into("<II", data, optional + 112 + 3 * 8, table, 12 * len(functions))
            for index, start in enumerate(sorted(functions)):
                body = functions[start]
                struct.pack_into("<III", data, table + 12 * index, start, start + len(body), 0)
                data[start : start + len(body)] = body
            return bytes(data)

        prologue = bytes.fromhex("48895c240855488d6c24e04881ec20010000488b05")
        tail = bytes.fromhex("4833c4488945d0410f2800488d4c24680f294580498bd9")
        body_new = prologue + bytes.fromhex("d7537a03") + tail
        body_old = prologue + bytes.fromhex("67e97903") + tail
        pattern = " ".join(f"{b:02x}" for b in prologue) + " ?? ?? ?? ?? " + " ".join(
            f"{b:02x}" for b in tail
        )
        installed = pathlib.Path(tmp) / "installed.bin"
        installed.write_bytes(flat_image({0x1200: body_new, 0x1800: b"\xcc" * 8}, 1))
        reference = pathlib.Path(tmp) / "reference.bin"
        reference.write_bytes(flat_image({0x1100: body_old}, 2))
        twice = pathlib.Path(tmp) / "twice.bin"
        twice.write_bytes(flat_image({0x1200: body_new, 0x1800: body_new}, 3))
        changed = pathlib.Path(tmp) / "changed.bin"
        changed.write_bytes(flat_image({0x1100: body_old[:-1] + b"\x00"}, 4))
        not_pe = pathlib.Path(tmp) / "not-pe.bin"
        not_pe.write_bytes(b"\x00" * 0x4000)

        def static(**overrides) -> int:
            args = {
                "repo": fake_repo,
                "crate": "demo-crate",
                "rva": 0x1200,
                "reference_image": str(reference),
                "reference_va": IMAGE_BASE + 0x1100,
                "pattern": pattern,
                "image": installed,
            }
            args.update(overrides)
            quiet = io.StringIO()
            with contextlib.redirect_stdout(quiet):
                return record_static(**args)

        ok("a static match for a crate this workspace lacks is refused", static(crate="nope") == 2)
        ok("a pattern that is not hex is refused", static(pattern="48 zz") == 2)
        ok(
            "a pattern of a few concrete bytes is refused",
            static(pattern=" ".join(pattern.split()[:12])) == 2,
        )
        ok(
            "the same image on both sides is refused: that is no other build",
            static(reference_image=str(installed), reference_va=IMAGE_BASE + 0x1200) == 2,
        )
        ok("an address that is not a function entry is refused", static(rva=0x1204) == 2)
        ok(
            "a reference address that is not a function entry is refused",
            static(reference_va=IMAGE_BASE + 0x1104) == 2,
        )
        ok("a pattern that matches twice in the installed image is refused", static(image=twice) == 2)
        ok(
            "a pattern the reference function does not carry is refused",
            static(reference_image=str(changed)) == 2,
        )
        ok("an image with no .pdata is refused", static(reference_image=str(not_pe)) == 2)
        ok("a pattern at a different function's entry is refused", static(rva=0x1800) == 2)
        ok("the match itself is recorded", static() == 0)
        rows = read_records(log)
        ok(
            "the record names the crate, the address, both images and the command",
            rows[0].get("kind") == "static"
            and rows[0].get("crate") == "demo-crate"
            and rows[0].get("rva") == "0x1200"
            and rows[0].get("reference_va") == "0x140001100"
            and rows[0].get("image_sha256") == sha256_of(installed.read_bytes())
            and rows[0].get("reference_sha256") == sha256_of(reference.read_bytes())
            and "--record-static --crate demo-crate --rva 0x1200" in rows[0].get("command", ""),
        )
        code, said = verdict_of(empty, ["crates/demo-crate/src/lib.rs"])
        ok(
            "a static match opens its crate, with the field the policy anchors on",
            code == 0 and said.startswith("PROVEN static crate=demo-crate rva=0x1200 "),
        )
        ok(
            "and no other crate",
            verdict_of(empty, ["crates/er-npc-summons/src/addr.rs"])[0] == 1,
        )

        # --- putting a file, or part of one, back to its committed content ------------------
        revert_repo = pathlib.Path(tmp) / "revert"
        revert_source = revert_repo / "crates/rev/src/lib.rs"
        revert_source.parent.mkdir(parents=True)
        revert_head = (
            "use std::sync::atomic::AtomicU32;\n"
            "\n"
            "/// Counts frames.\n"
            "static FRAMES: AtomicU32 = AtomicU32::new(0);\n"
            "\n"
            "pub const LIMIT: u32 = 4;\n"
            "\n"
            "pub fn limit() -> u32 {\n"
            "    LIMIT\n"
            "}\n"
        )
        revert_source.write_text(revert_head, "utf-8")

        def revert_git(*argv: str) -> None:
            starved_or_hung.run(
                [
                    "git",
                    "-c", "user.name=selftest",
                    "-c", "user.email=selftest@invalid",
                    "-c", "commit.gpgsign=false",
                    "-c", "core.hooksPath=/dev/null",
                    "-C", str(revert_repo),
                    *argv,
                ],
                check=True,
                window=10,
            )

        for argv in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "head"]):
            revert_git(*argv)
        revert_git("commit", "-q", "--allow-empty", "-m", "second")
        # Uncommitted: the static deleted, limit changed, a new fn added.
        revert_current = (
            "use std::sync::atomic::AtomicU32;\n"
            "\n"
            "pub const LIMIT: u32 = 8;\n"
            "\n"
            "pub fn limit() -> u32 {\n"
            "    LIMIT\n"
            "}\n"
            "\n"
            "pub fn twice() -> u32 {\n"
            "    LIMIT * 2\n"
            "}\n"
        )
        revert_source.write_text(revert_current, "utf-8")
        revert_admitted = f"REVERT-TO-HEAD path={revert_source}"

        def revert_edit(old: str, new: str) -> str | None:
            return revert_to_head_verdict(
                {
                    "tool_name": "Edit",
                    "tool_input": {"file_path": str(revert_source), "old_string": old, "new_string": new},
                }
            )

        def revert_write(content: str, path: pathlib.Path = revert_source) -> str | None:
            return revert_to_head_verdict(
                {"tool_name": "Write", "tool_input": {"file_path": str(path), "content": content}}
            )

        ok("a Write of the HEAD content is a revert", revert_write(revert_head) == revert_admitted)
        readd = (
            "use std::sync::atomic::AtomicU32;\n\npub const",
            "use std::sync::atomic::AtomicU32;\n\n/// Counts frames.\n"
            "static FRAMES: AtomicU32 = AtomicU32::new(0);\n\npub const",
        )
        ok("an Edit re-adding a deleted static as committed is a revert", revert_edit(*readd) == revert_admitted)
        ok("an Edit putting one changed line back is a revert", revert_edit("= 8;", "= 4;") == revert_admitted)
        ok(
            "an Edit dropping an uncommitted addition is a revert",
            revert_edit("\npub fn twice() -> u32 {\n    LIMIT * 2\n}\n", "") == revert_admitted,
        )
        ok("an Edit adding a line HEAD lacks is not a revert", revert_edit("= 8;", "= 16;") is None)
        ok(
            "re-adding a deleted static with a changed body is not a revert",
            revert_edit(readd[0], readd[1].replace("new(0)", "new(1)")) is None,
        )
        ok(
            "re-adding a committed line at a different place is not a revert",
            revert_edit("    LIMIT * 2\n", "    LIMIT * 2\n/// Counts frames.\n") is None,
        )
        ok(
            "deleting a line HEAD and the file share is not a revert",
            revert_edit("pub fn limit() -> u32 {\n    LIMIT\n}\n", "") is None,
        )
        # The content of the commit before head is not head's: a "revert" to another ref.
        revert_git("add", "-A")
        revert_git("commit", "-q", "-m", "third")
        ok(
            "a Write of an older commit's content is not a revert to HEAD",
            revert_write(revert_head) is None,
        )
        revert_git("reset", "-q", "--hard", "HEAD~1")
        revert_source.write_text(revert_current, "utf-8")
        untracked = revert_repo / "crates/rev/src/new.rs"
        ok("a file HEAD lacks is never a revert", revert_write("", untracked) is None)
        ok(
            "a Bash call gets no write-tool revert verdict",
            revert_to_head_verdict({"tool_name": "Bash", "tool_input": {"command": "git checkout -- x.rs"}})
            is None,
        )

        def git_revert(command: str) -> str | None:
            return bash_revert_to_head_verdict(
                {"tool_name": "Bash", "tool_input": {"command": command}, "cwd": str(revert_repo)}
            )

        def git_admitted(command: str) -> bool:
            return git_revert(command) == f"REVERT-TO-HEAD bash command={command}"

        rel_revert = "crates/rev/src/lib.rs"
        for command in (
            f"git checkout -- {rel_revert}",
            f"git checkout HEAD -- {rel_revert}",
            f"git restore {rel_revert}",
            f"git restore --worktree -- {rel_revert}",
            f"git restore --staged --worktree {rel_revert}",
            f"git restore -SW {rel_revert}",
            f"git restore --source=HEAD {rel_revert}",
            f"git restore -s HEAD -- {rel_revert}",
            f"git -C crates/rev checkout -- src/lib.rs",
        ):
            ok(f"`{command}` is a revert to HEAD", git_admitted(command))
        for command in (
            f"git checkout main -- {rel_revert}",
            f"git checkout HEAD~1 -- {rel_revert}",
            f"git checkout {rel_revert}",
            f"git restore --source=HEAD~1 {rel_revert}",
            f"git restore -s main {rel_revert}",
            f"git restore --ours {rel_revert}",
            f"git restore --pathspec-from-file=list {rel_revert}",
            f"git -c core.hooksPath=x checkout -- {rel_revert}",
            f"git checkout -- {rel_revert} && true",
            f"git checkout -- $(cat list)",
            f"git checkout -- crates/rev/src/*.rs",
            "git checkout --",
        ):
            ok(f"`{command}` is not admitted", git_revert(command) is None)
        ok(
            "a git revert outside any checkout is not admitted",
            bash_revert_to_head_verdict(
                {"tool_name": "Bash", "tool_input": {"command": "git checkout -- a.rs"}, "cwd": tmp}
            )
            is None,
        )
        # Staged changes make the index differ from HEAD: a restore from the index is not head's.
        revert_git("add", rel_revert)
        ok(
            "`git checkout -- <path>` with staged changes is not a revert to HEAD",
            git_revert(f"git checkout -- {rel_revert}") is None,
        )
        ok(
            "`git restore <path>` with staged changes is not a revert to HEAD",
            git_revert(f"git restore {rel_revert}") is None,
        )
        ok(
            "`git checkout HEAD -- <path>` with staged changes is still a revert to HEAD",
            git_admitted(f"git checkout HEAD -- {rel_revert}"),
        )
        ok("the revert fixture is untouched", revert_source.read_text("utf-8") == revert_current)

        ok("the log lives outside the repo by default", REPO_ROOT not in state_dir().parents)
        os.environ.pop("ER_FRIDA_EVIDENCE_LOG", None)

    print("selftest: PASS" if not failures else f"selftest: {failures} check(s) failed")
    return 0 if not failures else 1


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record", action="store_true", help="append a record and exit")
    parser.add_argument(
        "--record-telemetry",
        action="store_true",
        help="append an in-process-telemetry record, licensing one crate",
    )
    parser.add_argument(
        "--waive",
        action="store_true",
        help="the user's waiver for one crate (with --crate and --reason); refused from the agent",
    )
    parser.add_argument("--reason", default="", help="with --waive: what the waiver is for")
    parser.add_argument(
        "--record-static",
        action="store_true",
        help="match a function across two builds' images and record it, licensing one crate",
    )
    parser.add_argument(
        "--rva",
        default="",
        help=f"with --record-static: the function's rva in the installed build ({INSTALLED_IMAGE_NAME})",
    )
    parser.add_argument(
        "--reference-image",
        default="",
        help="with --record-static: the other build's flat image, e.g. eldenring-deobf.bin",
    )
    parser.add_argument(
        "--reference-va", default="", help="with --record-static: the function's va in that image"
    )
    parser.add_argument(
        "--pattern",
        default="",
        help="with --record-static: the function's opening bytes, hex with ?? wildcards",
    )
    parser.add_argument(
        "--crate",
        action="append",
        default=[],
        help="the crate a record licenses: one for --record-telemetry, --waive and "
        "--record-static, any number for --record",
    )
    parser.add_argument("--log", default="", help="the live run's log file")
    parser.add_argument("--line", default="", help="a line that must be in that log verbatim")
    parser.add_argument("--agent", default="", help="the agent file that ran")
    parser.add_argument("--pid", type=int, default=0)
    parser.add_argument("--messages", type=int, default=0)
    parser.add_argument("--seconds", type=float, default=0.0)
    parser.add_argument("--check", action="store_true", help="print PROVEN or UNPROVEN")
    parser.add_argument(
        "--event",
        default="",
        help="with --check: the pending hook event (`-` for stdin), whose targets scope the check",
    )
    parser.add_argument(
        "--target",
        action="append",
        default=[],
        help="with --check: a file the edit touches (repeatable)",
    )
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args(argv)

    if args.selftest:
        return selftest()
    if args.record:
        error = crates_error(args.crate)
        if error is not None:
            print(f"refused: {error}")
            return 2
        return record(args.agent, args.pid, args.messages, args.seconds, args.crate)
    if args.record_telemetry or args.waive or args.record_static:
        if len(args.crate) != 1:
            print(f"refused: name exactly one --crate, not {len(args.crate)}")
            return 2
        crate = args.crate[0]
    if args.record_telemetry:
        return record_telemetry(REPO_ROOT, crate, args.log, args.line)
    if args.waive:
        return record_waiver(REPO_ROOT, crate, args.reason)
    if args.record_static:
        try:
            rva = int(args.rva, 0)
            reference_va = int(args.reference_va, 0)
        except ValueError:
            print("refused: --rva and --reference-va must be numbers, e.g. 0x4bca30")
            return 2
        if rva >= IMAGE_BASE:
            rva -= IMAGE_BASE
        return record_static(
            REPO_ROOT, crate, rva, args.reference_image, reference_va, args.pattern
        )
    if args.check:
        targets = list(args.target) + crate_targets(args.crate)
        if args.event:
            event = read_event(args.event)
            conflict = conflict_resolution_verdict(event)
            if conflict is not None:
                print(conflict)
                return 0
            comment_only = comment_only_verdict(event)
            if comment_only is not None:
                print(comment_only)
                return 0
            bash_comment_only = bash_comment_only_verdict(event)
            if bash_comment_only is not None:
                print(bash_comment_only)
                return 0
            revert = revert_to_head_verdict(event) or bash_revert_to_head_verdict(event)
            if revert is not None:
                print(revert)
                return 0
            dead_code, dead_code_refusal = dead_code_deletion_verdict(event)
            if dead_code is not None:
                print(dead_code)
                return 0
            targets += targets_from_event(event)
            if dead_code_refusal is not None:
                return check_with_note(
                    REPO_ROOT, targets, f"dead-code deletion not admitted: {dead_code_refusal}"
                )
        return check(REPO_ROOT, targets)
    parser.print_help()
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
