#!/usr/bin/env python3
"""Does a forced `git worktree remove` delete files git does not hold?

Read by `.cupcake/signals/worktree_remove_dirty.sh` for the PreToolUse guard
`.cupcake/policies/claude/no_force_remove_dirty_worktree.rego`
(`ER-EFFECTS-NO-FORCE-REMOVE-DIRTY-WORKTREE`).

Measured event, 2026-12-03: the main session ran `git worktree remove --force
.worktrees/roar-build` after checking only tracked changes (`git status --short | grep -v
'^??'`). `--force` makes git delete a worktree that holds untracked or modified files, so
whatever untracked outputs that worktree held were deleted with no record of what they were.

For a Bash event, this finds every `git ... worktree remove` with `-f`/`--force` in a command
position (chained, after `cd`, under `git -C <dir>`, inside `bash -c '...'`), resolves the
worktree it names, and runs `git status --porcelain --ignored=no` there. It also lists the
ignored files under the worktree's `target/` that are neither cargo's build tree nor a check
suite's scratch directory, because run outputs live there and `worktree remove` deletes ignored
files even without `--force`. Prints, per worktree that holds any:

    WTDIRTY<tab><worktree path><tab><count>
      <status line or target/ path>        (the first 20)
      ... and <n> more

`WTUNCHECKED<TAB><path><TAB><reason>` when the check could not run (the policy allows), and
nothing when the path does not exist, the tree is clean, or the command removes no worktree by
force.

    --signal     read the hook event on stdin
    --selftest   build throwaway repositories and check the parser and the verdicts
"""
from __future__ import annotations

import json
import os
import shlex
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# The whole reader stays under this; the signal script kills it at 15 s and the rulebook entry
# drops it at 17 s, and a dropped signal is an allow.
BUDGET_SECONDS = 14.0
# `git status` on one worktree (the caller asked for at most 15 s).
STATUS_TIMEOUT_SECONDS = 12.0
# `git worktree list` and `git rev-parse`, which read no files of the tree.
GIT_QUICK_TIMEOUT_SECONDS = 2.0
# How many entries the deny message names.
SHOWN = 20
# Past this many files under target/ the walk stops counting and says "at least".
TARGET_COUNT_CAP = 20000

# Top-level entries of a worktree's target/ that cargo writes and rebuilds.
CARGO_TARGET_NAMES = {
    "CACHEDIR.TAG", ".rustc_info.json", ".rustdoc_fingerprint.json",
    "debug", "release", "doc", "tmp", "package",
}
# Scratch the check suite writes under target/ and rewrites on every run: each name is the
# FIXTURE_ROOT or output directory of the script named beside it.
CHECK_SCRATCH_NAMES = {
    "committed-compiles",             # scripts/check-committed-compiles.sh
    "check-user-release-package",     # scripts/check-user-release-package.py
    "runtime-probe-contract-fixtures",  # scripts/test-runtime-probe-contract.py
    "no-timeouts-fixtures",           # scripts/test-no-timeouts.py
    "marker-file-gate-fixtures",      # scripts/test-marker-file-gates.py
    "env-gate-comment-fixtures",      # scripts/test-env-gate-comments.py
}
CHECK_SCRATCH_PREFIXES = (
    "committed-compiles-env-selftest-",  # scripts/check-committed-compiles.sh
    "cupcake-policy-regression-",        # scripts/test-cupcake-policies.py
)

SHELLS = {"bash", "sh", "zsh", "fish", "dash", "ksh"}
# Words that may stand before the program of a command.
PLAIN_WRAPPERS = {"command", "exec", "nohup", "setsid", "time", "builtin", "!", "{", "if", "then",
                  "else", "elif", "do", "while", "until", "sudo", "doas"}
_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)
# git's global options before the subcommand, and the one porcelain parser.
from cupcake_git_globals import walk as walk_git_globals  # noqa: E402
from cupcake_worktree_branches import worktree_entries  # noqa: E402


def git_env() -> dict[str, str]:
    """The environment without GIT_* variables, so a hook's GIT_DIR cannot redirect the check."""
    return {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}


# --- command parsing ------------------------------------------------------------------------

SEPARATOR_CHARS = set(";&|()\n")


def tokens(command: str) -> list[str] | None:
    """Shell words, with every separator run (`;`, `&&`, `|`, `(`, newline) a token of its own.

    None when the text does not parse (an unclosed quote)."""
    lex = shlex.shlex(command, posix=True, punctuation_chars=";&|()<>\n")
    lex.whitespace = " \t\r"
    lex.whitespace_split = True
    lex.commenters = "#"
    try:
        return list(lex)
    except ValueError:
        return None


def is_separator(token: str) -> bool:
    return token != "" and set(token) <= set(";&|()<>\n") and bool(set(token) & SEPARATOR_CHARS)


def is_redirect(token: str) -> bool:
    return token != "" and set(token) <= set("<>&") and bool(set(token) & set("<>"))


def simple_commands(command: str) -> list[list[str]]:
    """The simple commands of `command`, in order, redirections dropped."""
    words = tokens(command)
    if words is None:
        return []
    out: list[list[str]] = []
    current: list[str] = []
    skip_next = False
    for word in words:
        if skip_next:
            skip_next = False
            continue
        if is_separator(word):
            if current:
                out.append(current)
            current = []
            continue
        if is_redirect(word):
            skip_next = True
            continue
        # `2>&1` splits as `2`, `>&`, `1`: the fd number before a redirect is not a word.
        current.append(word)
    if current:
        out.append(current)
    return [[w for w in c if w] for c in out if any(w for w in c)]


def is_assignment(word: str) -> bool:
    name, eq, _ = word.partition("=")
    return bool(eq) and name.replace("_", "a").isalnum() and not name[0].isdigit()


def program_index(words: list[str]) -> int | None:
    """Where the program stands once wrappers (`env X=1`, `timeout 30`, `nice -n 5`) are passed."""
    i = 0
    while i < len(words):
        word = words[i]
        base = os.path.basename(word)
        if is_assignment(word) or word in PLAIN_WRAPPERS:
            i += 1
        elif base == "env":
            i += 1
            while i < len(words) and (words[i].startswith("-") or is_assignment(words[i])):
                i += 1
        elif base in {"timeout", "nice", "stdbuf", "ionice", "chrt", "taskset"}:
            i += 1
            while i < len(words) and (words[i].startswith("-") or words[i].replace(".", "").isdigit()
                                      or words[i][:-1].replace(".", "").isdigit()):
                i += 1
        else:
            return i
    return None


def shell_payload(words: list[str], at: int) -> str | None:
    """The `-c` payload of a shell run at `at`: `bash -c '...'`, `bash -lc '...'`."""
    for k in range(at + 1, len(words)):
        word = words[k]
        if word.startswith("-") and not word.startswith("--") and "c" in word[1:]:
            return words[k + 1] if k + 1 < len(words) else None
        if not word.startswith("-"):
            return None
    return None


def force_word(word: str) -> bool:
    """`-f`, `-ff`, `--force`, or an abbreviation of it git's option parser accepts (`--for`)."""
    if word.startswith("--"):
        return len(word) >= 3 and "--force".startswith(word)
    return len(word) >= 2 and word.startswith("-") and set(word[1:]) == {"f"}


def git_worktree_remove(words: list[str], at: int, cwd: str) -> list[tuple[str, str]]:
    """(base directory, worktree argument) for a forced `git ... worktree remove` at `at`."""
    base = cwd
    found = walk_git_globals(words, at + 1)
    for option in found.options:
        # Only `-C <dir>` moves the base; a joined `-C<dir>`, which git refuses, is passed over.
        if option.word == "-C" and option.value is not None:
            base = os.path.normpath(os.path.join(base, os.path.expanduser(option.value)))
    k = found.sub if found.sub is not None else len(words)
    if k + 1 >= len(words) or words[k] != "worktree" or words[k + 1] != "remove":
        return []
    rest = words[k + 2:]
    forced = False
    positional: list[str] = []
    after_dashes = False
    for word in rest:
        if after_dashes:
            positional.append(word)
        elif word == "--":
            after_dashes = True
        elif word.startswith("-") and len(word) > 1:
            forced = forced or force_word(word)
        else:
            positional.append(word)
    if not forced or not positional:
        return []
    return [(base, positional[0])]


def forced_removals(command: str, cwd: str, depth: int = 0) -> list[tuple[str, str]]:
    """Every forced `git worktree remove` in `command`, as (base directory, worktree argument)."""
    found: list[tuple[str, str]] = []
    for words in simple_commands(command):
        at = program_index(words)
        if at is None:
            continue
        program = os.path.basename(words[at])
        if program in {"cd", "pushd"} and at + 1 < len(words) and not words[at + 1].startswith("-"):
            cwd = os.path.normpath(os.path.join(cwd, os.path.expanduser(words[at + 1])))
        elif program == "git":
            found.extend(git_worktree_remove(words, at, cwd))
        elif program in SHELLS and depth < 3:
            payload = shell_payload(words, at)
            if payload:
                found.extend(forced_removals(payload, cwd, depth + 1))
        elif program == "eval" and depth < 3:
            found.extend(forced_removals(" ".join(words[at + 1:]), cwd, depth + 1))
    return found


# --- the check ------------------------------------------------------------------------------

class Unchecked(Exception):
    pass


def run_git(args: list[str], deadline: float, slow: bool = False) -> str:
    """Run git under `STATUS_TIMEOUT_SECONDS` when `slow`, else `GIT_QUICK_TIMEOUT_SECONDS`, and
    refuse to start one whose cap would run past `deadline`."""
    cap = STATUS_TIMEOUT_SECONDS if slow else GIT_QUICK_TIMEOUT_SECONDS
    command = ["git", "--no-optional-locks", *args]
    if deadline - time.monotonic() < cap:
        raise Unchecked(f"under {cap:.0f} s of the budget left for git {args[2] if len(args) > 2 else ''}")
    try:
        if slow:
            done = subprocess.run(command, env=git_env(), capture_output=True, text=True,
                                  timeout=STATUS_TIMEOUT_SECONDS, check=False)
        else:
            done = subprocess.run(command, env=git_env(), capture_output=True, text=True,
                                  timeout=GIT_QUICK_TIMEOUT_SECONDS, check=False)
    except subprocess.TimeoutExpired as exc:
        raise Unchecked(f"git {args[2] if len(args) > 2 else ''} timed out after {cap:.1f} s") from exc
    except OSError as exc:
        raise Unchecked(f"git did not start: {exc}") from exc
    if done.returncode != 0:
        raise Unchecked(f"git exited {done.returncode}: {done.stderr.strip()[:200]}")
    return done.stdout


def resolve(base: str, argument: str, deadline: float) -> str | None:
    """The worktree directory `git worktree remove` would act on, or None when none exists.

    git takes a path, or the last components of a worktree's path when they are unique among
    the repository's worktrees (`git help worktree`, "worktree can be identified by path ...")."""
    expanded = os.path.expandvars(os.path.expanduser(argument))
    if "$" in expanded:
        raise Unchecked(f"the path {argument!r} names a shell variable this check cannot read")
    path = os.path.normpath(os.path.join(base, expanded))
    if os.path.isdir(path):
        return path
    if not os.path.isdir(base):
        return None
    try:
        listing = run_git(["-C", base, "worktree", "list", "--porcelain"], deadline)
    except Unchecked:
        return None
    suffix = "/" + expanded.strip("/")
    matches = [p for p, _ref in worktree_entries(listing) if p.endswith(suffix)]
    if len(matches) == 1 and os.path.isdir(matches[0]):
        return matches[0]
    return None


def cargo_tree(path: Path) -> bool:
    """A profile directory (holds `.fingerprint`) or a target-triple directory over one."""
    if (path / ".fingerprint").is_dir():
        return True
    try:
        return any((child / ".fingerprint").is_dir() for child in path.iterdir() if child.is_dir())
    except OSError:
        return False


def regenerated(entry: Path) -> bool:
    name = entry.name
    if name in CARGO_TARGET_NAMES or name in CHECK_SCRATCH_NAMES or name.startswith(CHECK_SCRATCH_PREFIXES):
        return True
    return entry.is_dir() and not entry.is_symlink() and cargo_tree(entry)


def target_outputs(root: str, deadline: float) -> tuple[list[str], int, bool]:
    """Files under `<root>/target` that a removal would delete and nothing rebuilds.

    (the first `SHOWN`, how many were counted, whether the count stopped early)."""
    target = Path(root) / "target"
    if not target.is_dir() or target.is_symlink():
        return [], 0, False
    shown: list[str] = []
    counted = 0
    try:
        entries = sorted(target.iterdir())
    except OSError:
        return [], 0, False
    for entry in entries:
        if regenerated(entry):
            continue
        if entry.is_dir() and not entry.is_symlink():
            walker = os.walk(entry)
        else:
            walker = iter([(str(target), [], [entry.name])])
        for dirpath, dirnames, filenames in walker:
            dirnames.sort()
            for name in sorted(filenames):
                counted += 1
                if len(shown) < SHOWN:
                    shown.append(os.path.relpath(os.path.join(dirpath, name), root) + " (ignored)")
                if counted >= TARGET_COUNT_CAP or time.monotonic() > deadline:
                    return shown, counted, True
    return shown, counted, False


def judge_path(path: str, deadline: float) -> str:
    """The signal's lines for one worktree: WTDIRTY, WTUNCHECKED, or empty when clean."""
    try:
        status = run_git(["-C", path, "status", "--porcelain", "--ignored=no", "--untracked-files=normal"],
                         deadline, slow=True)
        root = run_git(["-C", path, "rev-parse", "--show-toplevel"], deadline).strip() or path
    except Unchecked as exc:
        return f"WTUNCHECKED\t{path}\t{exc}\n"
    lines = [line for line in status.splitlines() if line.strip()]
    outputs, outputs_counted, stopped = target_outputs(root, min(deadline, time.monotonic() + 2.0))
    total = len(lines) + outputs_counted
    if total == 0:
        return ""
    shown = (lines + outputs)[:SHOWN]
    body = "".join(f"  {line}\n" for line in shown)
    more = total - len(shown)
    if more > 0:
        body += f"  ... and {'at least ' if stopped else ''}{more} more\n"
    return f"WTDIRTY\t{root}\t{'at least ' if stopped else ''}{total}\n{body}"


def judge(event: dict) -> str:
    if str(event.get("tool_name", "")).lower() != "bash":
        return ""
    tool_input = event.get("tool_input")
    command = tool_input.get("command") if isinstance(tool_input, dict) else None
    if not isinstance(command, str) or "worktree" not in command:
        return ""
    cwd = event.get("cwd") if isinstance(event.get("cwd"), str) else os.getcwd()
    deadline = time.monotonic() + BUDGET_SECONDS
    out = []
    seen: set[str] = set()
    for base, argument in forced_removals(command, cwd):
        try:
            path = resolve(base, argument, deadline)
        except Unchecked as exc:
            out.append(f"WTUNCHECKED\t{argument}\t{exc}\n")
            continue
        if path is None or path in seen:
            continue
        seen.add(path)
        out.append(judge_path(path, deadline))
    return "".join(out)


# --- fixtures and selftest ------------------------------------------------------------------

def build_fixture(root: Path) -> dict[str, Path]:
    """A repository with five worktrees: clean, untracked, modified, a target/ run output, and
    target/ holding only a cargo build tree and check-suite scratch. Shared with
    scripts/test-cupcake-policies.py."""
    env = git_env()
    # A fixture, never the hook's path: its git runs under windows of scripts/starved_or_hung.py,
    # so one starved under the check suite's SCHED_IDLE gets more and a hung one still raises.
    import starved_or_hung

    def git(*args: str) -> None:
        starved_or_hung.run(["git", *args], env=env, text=True, check=True, window=10)

    repo = root / "repo"
    git("init", "-q", "-b", "main", str(repo))
    (repo / ".gitignore").write_text("target/\n", encoding="utf-8")
    (repo / "tracked.txt").write_text("one\n", encoding="utf-8")
    git("-C", str(repo), "add", ".gitignore", "tracked.txt")
    git("-C", str(repo), "-c", "user.email=selftest@example.invalid", "-c", "user.name=selftest",
        "-c", "commit.gpgsign=false", "commit", "-q", "--no-verify", "-m", "base")
    paths = {"repo": repo}
    for name in ("clean", "untracked", "modified", "target-output", "cargo-only"):
        wt = root / "wt" / name
        git("-C", str(repo), "worktree", "add", "-q", "-b", f"fixture/{name}", str(wt))
        paths[name] = wt
    (paths["untracked"] / "run-output.json").write_text("{}\n", encoding="utf-8")
    (paths["modified"] / "tracked.txt").write_text("two\n", encoding="utf-8")
    out = paths["target-output"] / "target" / "roar-build"
    out.mkdir(parents=True)
    (out / "ranking.json").write_text("[]\n", encoding="utf-8")
    cargo = paths["cargo-only"] / "target"
    (cargo / "debug" / ".fingerprint").mkdir(parents=True)
    (cargo / "x86_64-pc-windows-msvc" / "release" / ".fingerprint").mkdir(parents=True)
    (cargo / "CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n", encoding="utf-8")
    (cargo / "no-timeouts-fixtures").mkdir()
    (cargo / "no-timeouts-fixtures" / "a.py").write_text("\n", encoding="utf-8")
    (cargo / "committed-compiles-env-selftest-123").mkdir()
    return paths


def bash_event(command: str, cwd: str) -> dict:
    return {"hook_event_name": "PreToolUse", "tool_name": "Bash", "cwd": cwd,
            "tool_input": {"command": command}}


def selftest() -> int:
    failures: list[str] = []

    def expect(label: str, got: object, want: object) -> None:
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    # The parser, with no filesystem.
    for command, want in (
        ("git worktree remove --force .worktrees/roar-build", [("/r", ".worktrees/roar-build")]),
        ("git worktree remove -f x", [("/r", "x")]),
        ("git worktree remove -ff x", [("/r", "x")]),
        ("git worktree remove --forc x", [("/r", "x")]),
        ("git worktree remove x --force", [("/r", "x")]),
        ("git -C /repo worktree remove -f .worktrees/a", [("/repo", ".worktrees/a")]),
        ("git -C /repo -C sub worktree remove -f a", [("/repo/sub", "a")]),
        # git refuses `-C<dir>`; the removal is still judged, against the caller's directory.
        ("git -C/repo worktree remove -f a", [("/r", "a")]),
        ("git --attr-source HEAD worktree remove -f a", [("/r", "a")]),
        ("git -c core.x=1 --no-pager worktree remove -f a", [("/r", "a")]),
        ("cd /repo && git worktree remove -f a", [("/repo", "a")]),
        ("echo hi; git worktree remove -f a && echo done", [("/r", "a")]),
        ("git status --short\ngit worktree remove --force a", [("/r", "a")]),
        ("bash -c 'git -C /repo worktree remove -f a'", [("/repo", "a")]),
        ("env GIT_TRACE=1 timeout 10 git worktree remove -f a 2>&1 | tail", [("/r", "a")]),
        ("/usr/bin/git worktree remove -f -- -odd", [("/r", "-odd")]),
        # Not forced, or not a removal, or only a mention.
        ("git worktree remove a", []),
        ("git worktree prune -f", []),
        ("git worktree add -f a b", []),
        ("git commit -m 'git worktree remove --force a'", []),
        ("echo git worktree remove -f a", []),
        ("rg 'worktree remove -f' scripts", []),
    ):
        expect(f"parse {command!r}", forced_removals(command, "/r"), want)

    with tempfile.TemporaryDirectory(prefix="cupcake-worktree-remove-dirty-") as tmp:
        paths = build_fixture(Path(tmp))
        repo = str(paths["repo"])

        def verdict(command: str, cwd: str = repo) -> str:
            return judge(bash_event(command, cwd))

        expect("clean worktree", verdict(f"git worktree remove --force {paths['clean']}"), "")
        got = verdict(f"git worktree remove --force {paths['untracked']}")
        expect("untracked header", got.split("\n")[0], f"WTDIRTY\t{paths['untracked']}\t1")
        expect("untracked names the file", "?? run-output.json" in got, True)
        got = verdict(f"git -C {repo} worktree remove -f {paths['modified']}", cwd="/")
        expect("modified named", " M tracked.txt" in got, True)
        got = verdict(f"cd {repo} && git worktree remove -f ../wt/target-output")
        expect("target output header", got.split("\n")[0], f"WTDIRTY\t{paths['target-output']}\t1")
        expect("target output named", "target/roar-build/ranking.json (ignored)" in got, True)
        expect("cargo build tree and check scratch are not outputs",
               verdict(f"git worktree remove -f {paths['cargo-only']}"), "")
        got = verdict("git worktree remove -f untracked")
        expect("worktree named by its last path component", got.startswith("WTDIRTY\t"), True)
        expect("path that does not exist", verdict(f"git worktree remove -f {tmp}/nowhere"), "")
        expect("unforced removal is git's to refuse", verdict(f"git worktree remove {paths['untracked']}"), "")
        expect("not a bash event", judge({"tool_name": "Edit", "tool_input": {"command": "git worktree remove -f x"}}), "")
        plain = Path(tmp) / "plain"
        plain.mkdir()
        got = verdict(f"git worktree remove -f {plain}")
        expect("a directory outside any repository is unchecked", got.startswith("WTUNCHECKED\t"), True)
        got = verdict("git worktree remove -f $NO_SUCH_VARIABLE_FOR_SELFTEST/x")
        expect("an unexpanded variable is unchecked", got.startswith("WTUNCHECKED\t"), True)
        many = paths["clean"]
        for i in range(25):
            (many / f"out-{i:02}.log").write_text("\n", encoding="utf-8")
        got = verdict(f"git worktree remove --force {many}")
        expect("twenty-five files counted", got.split("\n")[0], f"WTDIRTY\t{many}\t25")
        expect("first twenty shown", got.count("\n  ?? "), 20)
        expect("the rest summarised", "  ... and 5 more" in got, True)
        expect("two removals in one command each judged",
               verdict(f"git worktree remove -f {paths['untracked']}; git worktree remove -f {paths['modified']}")
               .count("WTDIRTY\t"), 2)

    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    if failures:
        return 1
    print("cupcake_worktree_remove_dirty selftest passed")
    return 0


def main(argv: list[str]) -> int:
    if argv[1:] == ["--selftest"]:
        return selftest()
    if argv[1:] == ["--signal"]:
        try:
            event = json.loads(sys.stdin.read() or "{}")
        except json.JSONDecodeError:
            return 0
        if isinstance(event, dict):
            sys.stdout.write(judge(event))
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
