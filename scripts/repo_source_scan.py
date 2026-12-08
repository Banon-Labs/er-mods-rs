#!/usr/bin/env python3
"""One definition of "which `.rs` files under this root are this repository's Rust source".

Six gates used to carry six hand-maintained copies of this directory list and six copies of the
walk that consumes it. They had already drifted: on 2026-08-31 `check-no-lossy-utf8.py` was the
only one whose list omitted `.claude`, so it read 14,284 `.rs` copies out of other agents'
worktrees -- 96.2% of the 14,855 files it looked at -- and a stray `String::from_utf8_lossy` in
any sibling agent's sandbox failed this repo's gate. Nobody noticed, because the only symptoms
were a slow gate and an occasional red from a directory nobody thinks of as part of the repo.
One shared definition is the fix for the drift; the per-gate `also_ignore` argument is how a
gate says "and this one too, for THIS reason" without forking the whole list again.

The walk PRUNES, it does not post-filter. `dirs[:] = ...` during `os.walk` yields exactly the
paths a post-filtered `root.rglob("*.rs")` kept -- a path under an ignored directory carries
that directory in its relative `.parts`, so the post-filter had already dropped it -- while
never reading the ignored subtree. Measured 2026-08-31: `rglob` traversed all 1,118,634 entries
under this repo root (`.worktrees` 564,630 + `.claude` 387,965 + `target` 159,386 = 99.4% of
them) to arrive at 571 real source files, and under load that walk took 28-69s.

Not `git ls-files`. Measured and rejected for this family: the tracked set adds 20 tracked
`third_party/hudhook/*.rs` these gates deliberately exclude (they would go red on vendored
upstream code) and drops the untracked `crates/**/*.rs` that sibling agents have in flight (the
gates would stop seeing uncommitted work). The filesystem walk is the correct input here.

The module also holds the readers that turn a Rust file into "code only" for a text gate:
`rust_code_only` (a lexer: nested block comments, raw strings, char literals) and
`rust_code_by_line` (regex passes and a per-line `//` cut). They are two algorithms, not one with a
flag, because the gates that use each were measured against that algorithm's output and the two
disagree on nested comments and on a `//` inside a string. Until 2026-12-05 five gates carried
private copies of these: `rva_symbols.code_only`, the `strip_comments` of check-hook-log-sink and
check-stale-rva-calls, and the `code_only` of check-fnv1a-owner and check-prologue-bytes. A sixth,
check-hook-batch-abort's `mask_comments_and_strings`, is now `rust_code_only` with
`char_literal="single", blank_char_literals=True`.
"""

from __future__ import annotations

import os
import re
from pathlib import Path
from typing import Iterable, Iterator

REPO_ROOT = Path(__file__).resolve().parents[1]

# Directories under this repo root that are not this repository's Rust source. Every entry here
# is load-bearing: each one actually holds `.rs` files a gate would otherwise read. Counts are
# `.rs` files measured under this root on 2026-08-31.
NOT_REPO_SOURCE: frozenset[str] = frozenset(
    {
        # VCS internals.
        ".git",
        # Gitignored local worktrees/sandboxes (AGENTS.md "Local Hidden Worktrees") -- deliberate
        # local work, explicitly not repo dirt, and not the committed tree a gate speaks for.
        ".worktrees",
        # Other agents' worktree copies of this same tree, each a full checkout: 14,284 `.rs`.
        # Scanning them double-counts every real file and lets a sibling's sandbox fail this
        # repo's gate. The bare segment also covers `.claude/skills` etc., none of which is
        # product source.
        ".claude",
        # Build output, including crate sources cargo unpacks under it: 159,386 entries.
        "target",
        # Vendored upstream (hudhook): 256 `.rs` this repo neither authors nor lints.
        "third_party",
    }
)


def iter_rust_sources(
    root: Path = REPO_ROOT, also_ignore: Iterable[str] = (), keep: Iterable[str] = ()
) -> Iterator[Path]:
    """Yield every `.rs` under `root`, pruning `NOT_REPO_SOURCE | also_ignore` during the descent.

    `keep` takes names back out of `NOT_REPO_SOURCE`, for a gate whose input has always included
    one of them: the counter census reads `third_party/` because a vendored crate's statics are
    still declarations, and its verdict must not change because the walk moved here."""
    ignored = (NOT_REPO_SOURCE - frozenset(keep)) | frozenset(also_ignore)
    for directory, subdirectories, filenames in os.walk(root):
        subdirectories[:] = [name for name in subdirectories if name not in ignored]
        base = Path(directory)
        for name in filenames:
            if name.endswith(".rs"):
                yield base / name


def rust_source_files(
    root: Path = REPO_ROOT, also_ignore: Iterable[str] = (), keep: Iterable[str] = ()
) -> list[Path]:
    """Sorted `iter_rust_sources`. The stable order gates report and compare against."""
    return sorted(iter_rust_sources(root, also_ignore, keep))


# A char literal as check-hook-log-sink and check-stale-rva-calls recognised one: one character or
# one escape between quotes. A lifetime (`'a`) does not match.
_SINGLE_CHAR_LITERAL = re.compile(r"'(?:\\.|[^\\'])'")


def rust_code_only(
    text: str,
    keep_strings: bool = False,
    *,
    char_literal: str = "lifetime",
    raw_string_after_identifier: bool = True,
    blank_char_literals: bool = False,
) -> str:
    """`text` with every Rust comment blanked to spaces, offsets and newlines preserved.

    `keep_strings=False` also blanks every string body (the quotes stay): prose and quoted examples
    that mention an address are not claims on it. `keep_strings=True` keeps them, for a gate whose
    findings can live in a string -- a ledger path handed to `include_str!`, a hub export looked up
    with `GetProcAddress(.., b"name\\0")`, a hook call nobody may hide in one.

    Comments and strings are lexed together, because each can quote the other: a `//` inside a
    string does not open a comment, and a `"` inside a comment does not open a string. Block
    comments nest, as they do in Rust, and raw strings honour their hash count.

    Two recognition rules differ between the gates that share this lexer, and each is kept as the
    gate had it:
      * `char_literal="lifetime"` (rva_symbols): `'\\` runs to the next `'`, `'x'` is a char, and any
        other `'` is a lifetime and is stepped over. `char_literal="single"` (check-hook-log-sink,
        check-stale-rva-calls): only `'(?:\\.|[^\\'])'` is a char; `'\\u{..}'` is not.
      * `raw_string_after_identifier=True`: `r"` / `r#"` opens a raw string wherever it appears,
        `br"..."` included. `False` (check-stale-rva-calls): only where the `r` does not follow an
        identifier character.

    Char literals are kept unless `blank_char_literals=True`, which blanks each literal the
    `char_literal` rule recognises, quotes included (check-hook-batch-abort). That gate matches
    braces in the result to find function bodies, so a `'{'` left in place would close the wrong
    one. String quotes and raw-string delimiters stay in every mode.
    """
    if char_literal not in ("lifetime", "single"):
        raise ValueError(f"char_literal must be 'lifetime' or 'single', not {char_literal!r}")
    out = list(text)
    i, n = 0, len(text)

    def blank(start: int, stop: int) -> None:
        for k in range(start, stop):
            if text[k] != "\n":
                out[k] = " "

    while i < n:
        c = text[i]
        if c == "/" and i + 1 < n and text[i + 1] == "/":
            end = text.find("\n", i)
            end = n if end < 0 else end
            blank(i, end)
            i = end
            continue
        if c == "/" and i + 1 < n and text[i + 1] == "*":
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            blank(i, j)
            i = j
            continue
        if (
            c == "r"
            and i + 1 < n
            and text[i + 1] in '#"'
            and (
                raw_string_after_identifier
                or i == 0
                or not (text[i - 1].isalnum() or text[i - 1] == "_")
            )
        ):
            j = i + 1
            hashes = 0
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j < n and text[j] == '"':
                close = '"' + "#" * hashes
                end = text.find(close, j + 1)
                if not keep_strings:
                    blank(j + 1, n if end < 0 else end)
                i = n if end < 0 else end + len(close)
                continue
        if c == '"':
            i += 1
            while i < n:
                if text[i] == "\\":
                    if not keep_strings:
                        out[i] = " "
                        if i + 1 < n and text[i + 1] != "\n":
                            out[i + 1] = " "
                    i += 2
                    continue
                if text[i] == '"':
                    i += 1
                    break
                if not keep_strings and text[i] != "\n":
                    out[i] = " "
                i += 1
            continue
        if c == "'":
            if char_literal == "single":
                match = _SINGLE_CHAR_LITERAL.match(text, i)
                end = match.end() if match else None
            elif i + 2 < n and text[i + 1] == "\\":
                close = text.find("'", i + 2)
                end = n if close < 0 else close + 1
            elif i + 2 < n and text[i + 2] == "'":
                end = i + 3
            else:
                end = None  # a lifetime, not a literal
            if end is None:
                i += 1
                continue
            if blank_char_literals:
                blank(i, end)
            i = end
            continue
        i += 1
    return "".join(out)


_BLOCK_COMMENT = re.compile(r"/\*.*?\*/", re.DOTALL)
_RAW_STRING = re.compile(r'(?s)(?:br|r)(?P<hashes>#{0,16})".*?"(?P=hashes)')
_STRING = re.compile(r'(?s)(?:b)?"(?:\\.|[^"\\])*"')


def _blank_match(match: re.Match[str]) -> str:
    return "".join("\n" if char == "\n" else " " for char in match.group(0))


def rust_code_by_line(text: str) -> str:
    """Comments and string literals removed by three regex passes, then a `//` cut on each line.

    Block comments (first `*/` closes, no nesting), raw and byte-raw strings, then plain and byte
    strings are blanked with their newlines kept; each line is then cut at its first `//`. Lines
    are rejoined with `\\n`, so a final newline is dropped (`str.splitlines`). The reader of
    check-fnv1a-owner and check-prologue-bytes, whose findings are numbers on a line.
    """
    text = _BLOCK_COMMENT.sub(_blank_match, text)
    text = _RAW_STRING.sub(_blank_match, text)
    text = _STRING.sub(_blank_match, text)
    return "\n".join(line.split("//", 1)[0] for line in text.splitlines())


# Each expected string below is the output of the private copy the reader replaced, taken from
# `origin/main` on 2026-12-05 (the copies agreed with these readers on all 1,057 `.rs` files in the
# tree that day): "scan" is rva_symbols.code_only, "sink" check-hook-log-sink's strip_comments,
# "stale" check-stale-rva-calls', and "lines" the code_only of check-fnv1a-owner and
# check-prologue-bytes. Case 4 is the one input where `char_literal` changes the answer, and case 5
# the one where `raw_string_after_identifier` does; a reader that lost either parameter fails here.
# "batch" is the output of check-hook-batch-abort's private mask_comments_and_strings, except that
# the private copy also blanked string quotes and raw-string delimiters (`r#"`, `"#`); none of that
# gate's patterns can match one, and its verdicts on the tree were the same either way. Cases 6 and
# 8 are where `blank_char_literals` changes the answer; case 8's `'{'` would close a function body
# early in that gate's brace matcher if it were kept.
_CODE_READER_CASES = (
    (
        'let s = "a // b"; // c',
        {
            "scan": 'let s = "      ";     ',
            "sink": 'let s = "a // b";     ',
            "stale": 'let s = "a // b";     ',
            "lines": "let s =         ; ",
            "batch": 'let s = "      ";     ',
        },
    ),
    (
        "a /* b /* c */ d */ e",
        {
            "scan": "a                   e",
            "sink": "a                   e",
            "stale": "a                   e",
            "lines": "a              d */ e",
            "batch": "a                   e",
        },
    ),
    (
        'x = r#"q // "# + 1; // t',
        {
            "scan": 'x = r#"     "# + 1;     ',
            "sink": 'x = r#"q // "# + 1;     ',
            "stale": 'x = r#"q // "# + 1;     ',
            "lines": "x =            + 1; ",
            "batch": 'x = r#"     "# + 1;     ',
        },
    ),
    (
        "'\\u{\"}' // c",
        {
            "scan": "'\\u{\"}'     ",
            "sink": "'\\u{\"}' // c",
            "stale": "'\\u{\"}' // c",
            "lines": "'\\u{\"}' ",
            "batch": "'\\u{\"       ",
        },
    ),
    (
        'br#"x " // y"# z // w',
        {
            "scan": 'br#"        "# z     ',
            "sink": 'br#"x " // y"# z     ',
            "stale": 'br#"x "              ',
            "lines": "               z ",
            "batch": 'br#"        "# z     ',
        },
    ),
    (
        "f::<'a>(&'a x); '\\n' // c",
        {
            "scan": "f::<'a>(&'a x); '\\n'     ",
            "sink": "f::<'a>(&'a x); '\\n'     ",
            "stale": "f::<'a>(&'a x); '\\n'     ",
            "lines": "f::<'a>(&'a x); '\\n' ",
            "batch": "f::<'a>(&'a x);          ",
        },
    ),
    (
        'p = "a\\"b"; /* c\n d */ q',
        {
            "scan": 'p = "    ";     \n      q',
            "sink": 'p = "a\\"b";     \n      q',
            "stale": 'p = "a\\"b";     \n      q',
            "lines": "p =       ;     \n      q",
            "batch": 'p = "    ";     \n      q',
        },
    ),
    (
        "let c = '{'; f(\"}\") // '}'",
        {
            "scan": "let c = '{'; f(\" \")       ",
            "sink": "let c = '{'; f(\"}\")       ",
            "stale": "let c = '{'; f(\"}\")       ",
            "lines": "let c = '{'; f(   ) ",
            "batch": "let c =    ; f(\" \")       ",
        },
    ),
)


def _selftest_code_readers(failures: list[str]) -> None:
    readers = {
        "scan": rust_code_only,
        "sink": lambda t: rust_code_only(t, keep_strings=True, char_literal="single"),
        "stale": lambda t: rust_code_only(
            t, keep_strings=True, char_literal="single", raw_string_after_identifier=False
        ),
        "lines": rust_code_by_line,
        "batch": lambda t: rust_code_only(t, char_literal="single", blank_char_literals=True),
    }
    for number, (text, expected) in enumerate(_CODE_READER_CASES, 1):
        for name, want in expected.items():
            got = readers[name](text)
            if got != want:
                failures.append(f"code reader case {number} ({name}): got {got!r}, want {want!r}")
        if len(rust_code_only(text)) != len(text):
            failures.append(f"code reader case {number}: rust_code_only changed the length")
    try:
        rust_code_only("x", char_literal="other")
    except ValueError:
        pass
    else:
        failures.append("rust_code_only accepted an unknown char_literal")


def _selftest() -> int:
    """Prove the pruning walk equals the post-filtered enumeration it replaced, and pin the readers.

    Run from `check.sh` beside `rva_symbols.py --selftest`.
    """
    import tempfile

    failures: list[str] = []

    with tempfile.TemporaryDirectory() as raw:
        tree = Path(raw)
        planted = {
            "crates/a/src/lib.rs",
            "tools/b/src/main.rs",
            "keep.rs",
            "docs/note.rs",
        }
        hidden = {
            ".claude/worktrees/copy/crates/a/src/lib.rs",
            ".worktrees/sandbox/crates/a/src/lib.rs",
            "target/debug/build/x/out/generated.rs",
            "third_party/hudhook/src/lib.rs",
            "crates/a/target/debug/nested.rs",
        }
        for relative in planted | hidden:
            path = tree / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("// planted\n", encoding="utf-8")
        (tree / "crates/a/src/not_rust.txt").write_text("x", encoding="utf-8")

        pruned = {p.relative_to(tree).as_posix() for p in rust_source_files(tree)}
        post_filtered = {
            p.relative_to(tree).as_posix()
            for p in tree.rglob("*.rs")
            if not any(part in NOT_REPO_SOURCE for part in p.relative_to(tree).parts)
        }
        if pruned != post_filtered:
            failures.append(
                f"pruning walk != post-filtered rglob: "
                f"only-pruned={sorted(pruned - post_filtered)} "
                f"only-post={sorted(post_filtered - pruned)}"
            )
        if pruned != planted:
            failures.append(f"expected {sorted(planted)}, got {sorted(pruned)}")

        with_docs = {p.relative_to(tree).as_posix() for p in rust_source_files(tree, {"docs"})}
        if with_docs != planted - {"docs/note.rs"}:
            failures.append(f"also_ignore did not drop docs/: {sorted(with_docs)}")

        kept = {
            p.relative_to(tree).as_posix()
            for p in rust_source_files(tree, keep={"third_party"})
        }
        if kept != planted | {"third_party/hudhook/src/lib.rs"}:
            failures.append(f"keep did not restore third_party/ alone: {sorted(kept)}")

    _selftest_code_readers(failures)

    if failures:
        for line in failures:
            print(f"FAIL {line}")
        return 1
    print("repo_source_scan selftest: OK")
    return 0


if __name__ == "__main__":
    import sys

    if "--selftest" in sys.argv:
        raise SystemExit(_selftest())
    for path in rust_source_files():
        print(path.relative_to(REPO_ROOT))
