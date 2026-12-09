#!/usr/bin/env python3
"""The global options a `git` command line carries before its subcommand, as the cupcake signals read them.

    python3 scripts/cupcake_git_globals.py --selftest

`walk(words, start)` reads `words[start:]` (the words after `git`) up to the subcommand and reports
what it found: each option with its value, and where the subcommand stands. It expands nothing and
refuses nothing. Each caller keeps its own rules on top of it:

- `cupcake_push_authorization.parse_push` accepts no option, or exactly one `-C <dir>`;
- `cupcake_commit_authorization.parse_commit` accepts `-C <dir>` and `-c <value>` and nothing else,
  each `-C` resolved against the one before it;
- `cupcake_python_script_writes.git_reads_only` accepts `-C <dir>` and its safe flags, and refuses
  `-c`, whose `core.pager=...` runs a program;
- `cupcake_push_target_repo.git_c_directories` lists every `-C` and skips anything else;
- `cupcake_red_stage_watch._push_runs_suite` and `cupcake_pr_ci_watch.push_branches` follow `-C`
  (and the first watches for `-c core.hooksPath=`);
- `cupcake_worktree_remove_dirty.git_worktree_remove` and `cupcake_correction_first` find the
  subcommand past them.

What git does with the shapes the walker reports (measured with git 2.56.1):

- `-C <dir>` and `-c <name>=<value>` take the next word. git refuses the joined spellings `-C<dir>`
  and `-c<name>=<value>` ("unknown option", exit 129) and runs no subcommand; the walker still
  reports them, as `-C`/`-c` with `joined` set, so a caller can tell them apart.
- `--git-dir`, `--work-tree`, `--namespace`, `--config-env` and `--attr-source` take the next word,
  or a value after `=`.
- `GIT_VALUE_OPTIONS` also holds `--exec-path`, `--super-prefix` and `--list-cmds`, which git does
  not give the next word to: a bare `--exec-path` prints the exec path and exits, and the other two
  are refused ("unknown option"). Skipping a word after them therefore cannot hide a subcommand git
  would run, while reading that word as the subcommand would judge one git never runs.

`GIT_VALUE_OPTIONS` is the one table of value-taking global options. The policies cannot import it
and carry a copy, which `--selftest` compares against it:
`.cupcake/policies/claude/no_force_remove_dirty_worktree.rego` (`global_option_value`),
`.cupcake/policies/claude/no_rust_edit_without_frida_proof.rego` (`git_options_with_an_argument`),
and `.cupcake/policies/claude/builtins/git_block_no_verify.rego` (`git_subcommand_index`), which
lowercases the command first and so is compared with the lowercased table.
"""
from __future__ import annotations

import re
import sys
from dataclasses import dataclass
from pathlib import Path

GIT_VALUE_OPTIONS = frozenset({
    "-C", "-c", "--git-dir", "--work-tree", "--namespace", "--config-env", "--attr-source",
    "--exec-path", "--super-prefix", "--list-cmds",
})

# The policies that carry a copy of the table, and the line that holds it.
REGO_COPIES = {
    ".cupcake/policies/claude/no_force_remove_dirty_worktree.rego":
        re.compile(r"unquoted\(args\[k - 1\]\) in \{([^}]*)\}"),
    ".cupcake/policies/claude/no_rust_edit_without_frida_proof.rego":
        re.compile(r"^git_options_with_an_argument := \{([^}]*)\}", re.M),
}

# Policies that lowercase the command before they read it, so `-C` arrives as `-c`: their copy is
# compared with the lowercased table.
REGO_LOWERCASED_COPIES = {
    ".cupcake/policies/claude/builtins/git_block_no_verify.rego":
        re.compile(r"not words\[j - 1\] in \{([^}]*)\}"),
}


@dataclass(frozen=True)
class GlobalOption:
    index: int          # position of the option's word in the word list
    word: str           # that word as written: "-C", "-Cdir", "--git-dir=x", "--no-pager"
    name: str           # "-C" for both "-C" and "-Cdir", "--git-dir" for "--git-dir=x", else the word
    value: str | None   # the operand; None for a flag, or for a value option the words end after
    joined: bool        # the value sits in the option's own word ("-Cdir", "--git-dir=x")


@dataclass(frozen=True)
class GitGlobals:
    options: tuple[GlobalOption, ...]
    sub: int | None     # index of the subcommand word, None when the words end before one


def walk(words: list[str], start: int) -> GitGlobals:
    """The global options in `words[start:]` and the index of the first word that is not one.

    A word in `GIT_VALUE_OPTIONS` takes the next word as its value; any other word that starts
    with `-` is one option of its own. The first word that does not start with `-` (the empty word
    included) is the subcommand."""
    options: list[GlobalOption] = []
    i = start
    while i < len(words):
        word = words[i]
        if word in GIT_VALUE_OPTIONS:
            value = words[i + 1] if i + 1 < len(words) else None
            options.append(GlobalOption(i, word, word, value, False))
            i += 2
            continue
        if not word.startswith("-"):
            return GitGlobals(tuple(options), i)
        if word[:2] in ("-C", "-c") and len(word) > 2:
            options.append(GlobalOption(i, word, word[:2], word[2:], True))
        elif word.startswith("--") and "=" in word:
            name, _, value = word.partition("=")
            options.append(GlobalOption(i, word, name, value, True))
        else:
            options.append(GlobalOption(i, word, word, None, False))
        i += 1
    return GitGlobals(tuple(options), None)


def rego_table(text: str, pattern: re.Pattern[str]) -> set[str] | None:
    match = pattern.search(text)
    if match is None:
        return None
    return set(re.findall(r'"([^"]*)"', match.group(1)))


def selftest() -> int:
    failures: list[str] = []

    def check(label: str, got: object, want: object) -> None:
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    def shape(words: list[str], start: int = 1) -> tuple[list[tuple[str, str | None, bool]], int | None]:
        g = walk(words, start)
        return [(o.name, o.value, o.joined) for o in g.options], g.sub

    check("no option", shape(["git", "push", "origin"]), ([], 1))
    check("one -C", shape(["git", "-C", "/r", "push"]), ([("-C", "/r", False)], 3))
    check("repeated -C, in order", shape(["git", "-C", "/r", "-C", "sub", "commit"]),
          ([("-C", "/r", False), ("-C", "sub", False)], 5))
    check("-C<dir> is joined", shape(["git", "-C/r", "push"]), ([("-C", "/r", True)], 2))
    check("-c<value> is joined", shape(["git", "-cx.y=1", "push"]), ([("-c", "x.y=1", True)], 2))
    check("-c takes the next word", shape(["git", "-c", "core.hooksPath=/x", "push"]),
          ([("-c", "core.hooksPath=/x", False)], 3))
    check("--git-dir=<v>", shape(["git", "--git-dir=/g", "log"]), ([("--git-dir", "/g", True)], 2))
    check("--git-dir <v>", shape(["git", "--git-dir", "/g", "log"]), ([("--git-dir", "/g", False)], 3))
    check("--attr-source <v>", shape(["git", "--attr-source", "HEAD", "push"]),
          ([("--attr-source", "HEAD", False)], 3))
    check("a flag", shape(["git", "--no-pager", "-P", "log"]),
          ([("--no-pager", None, False), ("-P", None, False)], 3))
    check("a value option the words end after", shape(["git", "-C"]), ([("-C", None, False)], None))
    check("the value may itself start with -", shape(["git", "-c", "-C", "x", "commit"]),
          ([("-c", "-C", False)], 3))
    check("no subcommand", shape(["git", "-C", "/r"]), ([("-C", "/r", False)], None))
    check("the empty word is the subcommand", shape(["git", ""]), ([], 1))
    check("start other than 1", shape(["-C", "/r", "push"], 0), ([("-C", "/r", False)], 2))
    g = walk(["git", "-C", "/r", "-Cx", "--no-pager", "push"], 1)
    check("index and word", [(o.index, o.word) for o in g.options],
          [(1, "-C"), (3, "-Cx"), (4, "--no-pager")])

    root = Path(__file__).resolve().parents[1]
    lowered = {o.lower() for o in GIT_VALUE_OPTIONS}
    copies = [(rel, pattern, set(GIT_VALUE_OPTIONS)) for rel, pattern in REGO_COPIES.items()]
    copies += [(rel, pattern, lowered) for rel, pattern in REGO_LOWERCASED_COPIES.items()]
    for rel, pattern, want in copies:
        try:
            table = rego_table((root / rel).read_text(encoding="utf-8"), pattern)
        except OSError as exc:
            failures.append(f"{rel}: {exc}")
            continue
        if table is None:
            failures.append(f"{rel}: the value-option table was not found")
        elif table != want:
            failures.append(f"{rel}: its table differs from GIT_VALUE_OPTIONS: missing "
                            f"{sorted(want - table)}, extra {sorted(table - want)}")

    for failure in failures:
        print(f"FAIL {failure}")
    print("cupcake_git_globals selftest: " + ("ok" if not failures else f"{len(failures)} failure(s)"))
    return 1 if failures else 0


if __name__ == "__main__":
    if "--selftest" in sys.argv[1:]:
        sys.exit(selftest())
    print(__doc__)
