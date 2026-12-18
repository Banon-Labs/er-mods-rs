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
import hashlib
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
            targets += targets_from_event(event)
        return check(REPO_ROOT, targets)
    parser.print_help()
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
