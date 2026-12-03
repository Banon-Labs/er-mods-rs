#!/usr/bin/env python3
"""`cupcake_turn_scan.last_text_turn_from_end` finds the turn the whole-file read finds.

Four UserPromptSubmit signals judge only the last turn that said something, and each used to parse
the whole transcript for it (0.45 s for session 9853a628's 74.8 MB, measured 2026-12-02). They now
read backwards from the end and stop at that turn's opening prompt. A reader that picks a different
turn changes a guard's verdict, so this compares the two on every case where they could part:

  * synthetic files: CRLF and lone CR line endings, invalid UTF-8 at a line end, no trailing
    newline, blank and unparseable lines, a JSON line that is not an object, request copies
    (`api-request-blob`), tool-result carriers that must not split a turn, trailing empty turns,
    a file with no prompt, an empty file and a missing one; each read with chunk sizes from 1 byte
    up, so every line straddles a chunk boundary somewhere;
  * real transcripts: the newest N under ~/.claude/projects (default 40, `--all` for every one),
    main sessions and subagents alike, at the default chunk and at 4 KiB.

`turn_events_from_end` is also checked to yield exactly `split_turns`'s buckets, last first, on the
synthetic files. `--selftest` runs only the synthetic cases.
"""
from __future__ import annotations

import argparse
import glob
import json
import os
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import cupcake_turn_scan as scan  # noqa: E402

FAILURES: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    if not ok:
        print("FAIL " + name + ("  -- " + detail[:400] if detail else ""))
        FAILURES.append(name)


def whole(path: str):
    turn = scan.last_text_turn(scan.split_turns(scan.load_events(path)))
    return None if turn is None else turn.blocks


def from_end(path: str, chunk: int):
    """`last_text_turn_from_end`'s answer with a chosen chunk size."""
    for events in _turns(path, chunk):
        t = scan.Turn()
        for ev in events:
            scan._add_to_turn(t, ev)
        if t.texts:
            return t.blocks
    return None


def _turns(path: str, chunk: int):
    """turn_events_from_end with a chosen chunk size."""
    original = scan.reverse_lines
    scan.reverse_lines = lambda p, chunk=chunk: original(p, chunk)
    try:
        yield from scan.turn_events_from_end(path)
    finally:
        scan.reverse_lines = original


def user(text) -> dict:
    return {"type": "user", "message": {"content": text}}


def said(text: str) -> dict:
    return {"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}}


def tool(name: str, i: str) -> dict:
    return {"type": "assistant", "message": {"content": [{"type": "tool_use", "id": i, "name": name, "input": {"command": "x"}}]}}


def result(i: str) -> dict:
    return {"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": i, "content": "ok"}]}}


def line(ev) -> bytes:
    return json.dumps(ev).encode()


CASES: dict[str, bytes] = {
    "plain": b"\n".join(line(e) for e in [user("a"), said("one"), user("b"), said("two"), tool("Bash", "t1"), result("t1"), said("three")]) + b"\n",
    "trailing empty turns": b"\n".join(line(e) for e in [user("a"), said("one"), user("b"), user("c")]) + b"\n",
    "tool-only last turn": b"\n".join(line(e) for e in [user("a"), said("one"), user("b"), tool("Bash", "t1"), result("t1")]) + b"\n",
    "no trailing newline": b"\n".join(line(e) for e in [user("a"), said("one"), user("b"), said("two")]),
    "crlf": b"\r\n".join(line(e) for e in [user("a"), said("one"), user("b"), said("two")]) + b"\r\n",
    "lone cr splits a line": line(user("a")) + b"\n" + line(said("one")) + b"\r" + line(user("b")) + b"\n" + line(said("two")) + b"\r",
    "cr inside a would-be line": line(user("a")) + b"\n" + line(said("x"))[:-2] + b"\r" + line(said("y")) + b"\n",
    "invalid utf-8 at a line end": line(user("a")) + b"\n" + line(said("café")) + b"\xe2\x82\n" + line(said("next")) + b"\n",
    "invalid utf-8 inside text": line(user("a")) + b"\n" + line(said("A")).replace(b"A", b"A\xff\xfeB") + b"\n",
    "blank and junk lines": b"\n\n" + line(user("a")) + b"\n   \nnot json\n" + line(said("one")) + b"\n[1,2]\n\"s\"\n\n",
    "request copies": b"\n".join(line(e) for e in [user("a"), said("one"), {"type": "api-request-blob", "message": {"content": "zzz"}}, {"type": "api-request-shape"}, user("b")]) + b"\n",
    "no prompt at all": b"\n".join(line(e) for e in [said("one"), said("two")]) + b"\n",
    "only prompts": b"\n".join(line(e) for e in [user("a"), user("b")]) + b"\n",
    "empty file": b"",
    "whitespace prompt is not a prompt": b"\n".join(line(e) for e in [user("a"), said("one"), user("   "), said("two")]) + b"\n",
    "list-content prompt": b"\n".join(line(e) for e in [user("a"), said("one"), user([{"type": "text", "text": "b"}]), said("two")]) + b"\n",
    "unicode separators stay inside a line": line(user("a")) + b"\n"
    + json.dumps(said("x y\u0085z"), ensure_ascii=False).encode() + b"\n",
}


def synthetic(base: str) -> None:
    for name, data in CASES.items():
        path = os.path.join(base, name.replace(" ", "_") + ".jsonl")
        with open(path, "wb") as fh:
            fh.write(data)
        want = whole(path)
        buckets = scan.split_turns(scan.load_events(path))
        for chunk in (1, 2, 3, 5, 7, 16, 64, 1 << 20):
            got = from_end(path, chunk)
            check(f"{name} @ chunk {chunk}", got == want, f"want {want!r} got {got!r}")
            rebuilt = []
            for events in _turns(path, chunk):
                t = scan.Turn()
                for ev in events:
                    scan._add_to_turn(t, ev)
                rebuilt.append(t.blocks)
            check(f"{name} buckets @ chunk {chunk}", rebuilt == [t.blocks for t in reversed(buckets)],
                  f"{rebuilt!r} vs {[t.blocks for t in reversed(buckets)]!r}")
        check(f"{name} via last_text_turn_from_end", (lambda t: None if t is None else t.blocks)(scan.last_text_turn_from_end(path)) == want)
    check("missing file", scan.last_text_turn_from_end(os.path.join(base, "absent.jsonl")) is None and whole(os.path.join(base, "absent.jsonl")) is None)


def real(limit: int | None) -> int:
    paths = sorted(glob.glob(os.path.expanduser("~/.claude/projects/*/*.jsonl"))
                   + glob.glob(os.path.expanduser("~/.claude/projects/*/*/subagents/*.jsonl")), key=os.path.getmtime)
    if limit is not None:
        paths = paths[-limit:]
    for path in paths:
        try:
            want = whole(path)
        except Exception as exc:  # a reader crash is a finding too
            check(f"{path} whole read", False, repr(exc))
            continue
        for chunk in (1 << 20, 4096):
            got = from_end(path, chunk)
            # A live transcript can grow between the two reads; the newest turn then differs. Re-read
            # once before calling it a mismatch.
            if got != want:
                want = whole(path)
                got = from_end(path, chunk)
            check(f"{path} @ chunk {chunk}", got == want, f"blocks differ: {len(want or [])} vs {len(got or [])}")
    return len(paths)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--selftest", action="store_true", help="synthetic cases only")
    ap.add_argument("--limit", type=int, default=40, help="newest real transcripts to compare (default 40)")
    ap.add_argument("--all", action="store_true", help="compare every real transcript")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="turn-scan-from-end-") as base:
        synthetic(base)
    count = 0 if args.selftest else real(None if args.all else args.limit)
    if FAILURES:
        print(f"{len(FAILURES)} failed")
        return 1
    print(f"ok: {len(CASES)} synthetic cases at 8 chunk sizes" + (f", {count} real transcripts at 2" if count else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
