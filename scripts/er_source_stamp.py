"""The hash a cache is keyed on when what it depends on is a Python source file.

    python3 scripts/er_source_stamp.py --selftest

`source_sha256(path)` is the sha256 of a Python file's token stream with its `COMMENT` and `NL`
tokens dropped: a comment, a blank line or a comment-only line leaves it as it was, and every
token that reaches the compiler is kept, so an edit to a name, a constant, a string or a
docstring changes it. Whitespace between tokens is not a token, so `a=1` and `a = 1` hash alike;
indentation is (`INDENT` carries it). A file that does not tokenize, and any file whose name does
not end in `.py`, hashes as its raw bytes.

The model caches under `~/.cache` (`er-mechanics-exchange` `POOL_SOURCES`, the interrupt
sequence cache, weapon-embed's reach file and code stamp, attack similarity's `code_stamp`, and
the rest) used to key on the raw bytes, so a comment-only edit threw away an exchange pool
(1613 s to rebuild) or an attack-similarity run (about 12 h). `er-mechanics-ash-interrupt.stamp`
is finer than this (per function, docstrings dropped too) and stays its own.

`stamp_selftest_check(check, stamp_of, names, here)` is the check each caching script's
`--selftest` runs on its own stamp: on a copy of `names`, an added comment leaves `stamp_of(root)`
unchanged and an added constant changes it.
"""
from __future__ import annotations

import hashlib
import io
import shutil
import sys
import tempfile
import tokenize
from pathlib import Path

#: Token types left out of the hash: they do not reach the compiler.
DROPPED = frozenset((tokenize.COMMENT, tokenize.NL))
#: {(path, sha1 of the raw bytes): hex digest}, so a process that stamps a file many times
#: tokenizes it once per content.
_MEMO: dict = {}


def code_digest(data: bytes) -> str:
    """Hex sha256 of Python source `data`'s tokens without `DROPPED`, or of b'raw\\0' + `data`
    when it does not tokenize."""
    h = hashlib.sha256(b"tokens\0")
    try:
        for tok in tokenize.tokenize(io.BytesIO(data).readline):
            if tok.type in DROPPED:
                continue
            s = tok.string.encode("utf-8", "surrogatepass")
            h.update(f"{tok.type}:{len(s)}:".encode())
            h.update(s)
    except (tokenize.TokenError, SyntaxError, UnicodeDecodeError):
        return hashlib.sha256(b"raw\0" + data).hexdigest()
    return h.hexdigest()


def source_sha256(path) -> str:
    """Hex sha256 a cache keys `path` on: `code_digest` of a `.py` file, the raw bytes of any
    other file."""
    p = Path(path)
    data = p.read_bytes()
    if p.suffix != ".py":
        return hashlib.sha256(data).hexdigest()
    key = (str(p), hashlib.sha1(data).digest())
    if key not in _MEMO:
        _MEMO[key] = code_digest(data)
    return _MEMO[key]


def sources_sha256(paths, seed: bytes = b"") -> str:
    """Hex sha256 over `seed` and `source_sha256` of each of `paths` in order: the stamp of a
    list of sources."""
    h = hashlib.sha256(seed)
    for p in paths:
        h.update(bytes.fromhex(source_sha256(p)))
    return h.hexdigest()


#: What `stamp_selftest_check` appends: a comment and a blank line, then a module constant.
COMMENT_EDIT = "\n# a comment the stamp selftest adds\n\n"
CODE_EDIT = "\n_STAMP_SELFTEST = 1\n"


def stamp_selftest_check(check, stamp_of, names, here, label="stamp") -> None:
    """Copy `names` from `here` to a temporary directory and call `check(ok, message)` twice: an
    added comment and blank line at the end of the first name leaves `stamp_of(root)` unchanged,
    and an added module constant there changes it. `stamp_of(root)` is the script's own stamp
    function read under `root`."""
    names = list(names)
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        for n in names:
            shutil.copyfile(Path(here) / n, root / n)
        base = stamp_of(root)
        same_dir = stamp_of(Path(here)) == base
        first = root / names[0]
        text = first.read_text()
        first.write_text(text + COMMENT_EDIT)
        commented = stamp_of(root)
        first.write_text(text + CODE_EDIT)
        coded = stamp_of(root)
        first.write_text(text)
    check(same_dir and commented == base,
          f"{label}: a comment and a blank line added to {names[0]} leave it unchanged")
    check(coded != base, f"{label}: a constant added to {names[0]} changes it")


def selftest() -> int:
    fails = []

    def check(ok, msg):
        print(f"{'ok  ' if ok else 'FAIL'} {msg}")
        if not ok:
            fails.append(msg)

    base = (b'"""Module docstring."""\nimport os\n\nLIMIT = 12\n\n\ndef f(x):\n    """Doc."""\n'
            b'    y = x + LIMIT\n    return "s" + str(y)\n')
    d0 = code_digest(base)
    same = {
        "a comment line in a function": base.replace(b"    y = x", b"    # why\n    y = x"),
        "a trailing comment": base.replace(b"LIMIT = 12\n", b"LIMIT = 12  # the cap\n"),
        "a comment at a different indent": base.replace(b"    return", b"# out\n        # in\n    return"),
        "blank lines": base.replace(b"import os\n", b"import os\n\n\n\n"),
        "a shebang and an encoding comment": b"#!/usr/bin/env python3\n# -*- coding: utf-8 -*-\n" + base,
        "a comment at the end of the file": base + b"# done\n",
    }
    for label, data in same.items():
        check(code_digest(data) == d0, f"unchanged by {label}")
    moved = {
        "a constant": base.replace(b"LIMIT = 12", b"LIMIT = 13"),
        "a function's docstring": base.replace(b'"""Doc."""', b'"""Doc, reworded."""'),
        "the module docstring": base.replace(b"Module docstring.", b"Module docstring, reworded."),
        "a string": base.replace(b'"s"', b'"t"'),
        "a name": base.replace(b"y = x", b"z = x").replace(b"str(y)", b"str(z)"),
        "an indent": base.replace(b"\n    ", b"\n  "),
        "a '#' inside a string": base.replace(b'"s"', b'"s # not a comment"'),
    }
    for label, data in moved.items():
        check(code_digest(data) != d0, f"changed by {label}")
    check(code_digest(b"def f(:\n  '''") == hashlib.sha256(b"raw\0def f(:\n  '''").hexdigest(),
          "a file that does not tokenize hashes as its raw bytes")
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        (root / "a.py").write_bytes(base)
        (root / "b.toml").write_bytes(b"x = 1\n")
        check(source_sha256(root / "a.py") == d0, "a .py file stamps as its tokens")
        check(source_sha256(root / "b.toml") == hashlib.sha256(b"x = 1\n").hexdigest(),
              "a file that is not .py stamps as its raw bytes")
        (root / "b.toml").write_bytes(b"x = 1\n# a comment\n")
        check(source_sha256(root / "b.toml") != hashlib.sha256(b"x = 1\n").hexdigest(),
              "a comment in a file that is not .py changes its stamp")
        (root / "a.py").write_bytes(base + b"# later\n")
        check(source_sha256(root / "a.py") == d0, "a .py file rewritten with a comment stamps the same")
    stamp_selftest_check(check, lambda r: sources_sha256([r / Path(__file__).name], b"v1"),
                         [Path(__file__).name], Path(__file__).resolve().parent, "sources_sha256")
    print(f"{'FAIL' if fails else 'ok'}: {len(fails)} failed")
    return 1 if fails else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    for a in sys.argv[1:]:
        print(source_sha256(a), a)
