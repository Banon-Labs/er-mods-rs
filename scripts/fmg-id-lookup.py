#!/usr/bin/env python3
"""Look up Elden Ring FMG text by message ID across an extracted WitchyBND XML tree.

The extracted tree (one `*.fmg.xml` per FMG, `<text id="N">string</text>` entries)
is the offline, decompressed mirror of `msg/<lang>/menu.msgbnd.dcx` etc. This avoids
the Oodle/BHD unpack path entirely.

Usage:
  fmg-id-lookup.py --root <dir> id [id ...]          # find these ids, print fmg+text
  fmg-id-lookup.py --root <dir> --max-ids            # print per-file max id (range probe)
  fmg-id-lookup.py --root <dir> --near <id> [--win N] # ids within +/- N of <id>, per file
  fmg-id-lookup.py --root <old> --diff <new> [--only SUBSTR] [--ids-only] [--quiet-text]

Ids may be decimal or 0x-hex. Default root is the menu tree.

`--diff` answers the version-drift question: which text ids were added, removed, or re-worded
between two extractions (e.g. 1.16.2 vs 1.17 msg/engus), id by id, with `--root` as the old tree.
Both trees come from WitchyBND (`--passive --recursive --unpack --location <dir>`). `--only`
keeps files whose relative path holds the substring, `--ids-only` ignores re-wordings, and
`--quiet-text` prints per-file counts without per-id lines. Extracted game assets live outside
this repo; pass their paths in.
"""
from __future__ import annotations

import argparse
import glob
import os
import re
import sys
import xml.etree.ElementTree as ET

DEFAULT_ROOT = "/home/banon/projects/er-msg/engus"


def parse_id(tok: str) -> int:
    tok = tok.strip()
    return int(tok, 16) if tok.lower().startswith("0x") else int(tok)


def iter_fmg_xml(root: str):
    yield from sorted(glob.glob(os.path.join(root, "**", "*.fmg.xml"), recursive=True))


def load_entries(path: str) -> dict[int, str]:
    out: dict[int, str] = {}
    try:
        tree = ET.parse(path)
    except ET.ParseError as exc:
        print(f"  (parse error {path}: {exc})", file=sys.stderr)
        return out
    for el in tree.iter("text"):
        raw = el.get("id")
        if raw is None:
            continue
        try:
            out[int(raw)] = (el.text or "")
        except ValueError:
            continue
    return out


def index_tree(root: str) -> dict[str, str]:
    """Every `*.fmg.xml` under root, keyed by its path relative to root."""
    return {os.path.relpath(path, root): path for path in iter_fmg_xml(root)}


def flat(text: str, limit: int = 110) -> str:
    return " ".join((text or "").split())[:limit]


def diff_trees(old_root: str, new_root: str, only: str | None, ids_only: bool, quiet_text: bool) -> int:
    """Print the FMG files and ids added, removed and re-worded from old_root to new_root."""
    old, new = index_tree(old_root), index_tree(new_root)
    if not old:
        print(f"no *.fmg.xml under {old_root}", file=sys.stderr)
        return 2
    if not new:
        print(f"no *.fmg.xml under {new_root}", file=sys.stderr)
        return 2

    t_add = t_rm = t_chg = 0
    for key in sorted(set(old) | set(new)):
        if only and only not in key:
            continue
        if key not in old:
            print(f"### FILE-ADDED   {key}")
            continue
        if key not in new:
            print(f"### FILE-REMOVED {key}")
            continue
        a, b = load_entries(old[key]), load_entries(new[key])
        added = sorted(set(b) - set(a))
        removed = sorted(set(a) - set(b))
        changed = [] if ids_only else sorted(i for i in set(a) & set(b) if a[i] != b[i])
        if not (added or removed or changed):
            continue
        t_add += len(added)
        t_rm += len(removed)
        t_chg += len(changed)
        print(f"== {key}  n_old={len(a)} n_new={len(b)}  +{len(added)} -{len(removed)} ~{len(changed)}")
        if quiet_text:
            continue
        for i in added:
            print(f"   + {i}: {flat(b[i])}")
        for i in removed:
            print(f"   - {i}: {flat(a[i])}")
        for i in changed:
            print(f"   ~ {i}:")
            print(f"       old: {flat(a[i])}")
            print(f"       new: {flat(b[i])}")

    print(f"\nTOTALS added={t_add} removed={t_rm} changed={t_chg}")
    return 0


def selftest() -> int:
    """Two tiny trees: one file re-worded, one id added and one removed, one file only in each."""
    import contextlib
    import io
    import tempfile

    def fmg(path: str, entries: dict[int, str]) -> None:
        os.makedirs(os.path.dirname(path), exist_ok=True)
        body = "".join(f'<text id="{i}">{t}</text>' for i, t in entries.items())
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(f"<fmg><entries>{body}<text>no id</text><text id=\"x\">bad</text></entries></fmg>")

    with tempfile.TemporaryDirectory() as tmp:
        old, new = os.path.join(tmp, "old"), os.path.join(tmp, "new")
        fmg(os.path.join(old, "a", "Name.fmg.xml"), {1: "Sword", 2: "Shield", 3: "Bow"})
        fmg(os.path.join(new, "a", "Name.fmg.xml"), {1: "Sword", 2: "Shield  of  Ash", 4: "Axe"})
        fmg(os.path.join(old, "Gone.fmg.xml"), {9: "x"})
        fmg(os.path.join(new, "New.fmg.xml"), {9: "x"})

        assert load_entries(os.path.join(old, "a", "Name.fmg.xml")) == {1: "Sword", 2: "Shield", 3: "Bow"}
        assert parse_id("0x10") == 16 and parse_id(" 17 ") == 17

        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            assert diff_trees(old, new, None, False, False) == 0
        text = out.getvalue()
        for line in ("### FILE-REMOVED Gone.fmg.xml", "### FILE-ADDED   New.fmg.xml",
                     "== a/Name.fmg.xml  n_old=3 n_new=3  +1 -1 ~1", "   + 4: Axe", "   - 3: Bow",
                     "       new: Shield of Ash", "TOTALS added=1 removed=1 changed=1"):
            assert line in text, (line, text)

        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            assert diff_trees(old, new, "Name", True, True) == 0
        text = out.getvalue()
        assert "~0" in text and "+ 4" not in text and "FILE-" not in text, text
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            assert diff_trees(old, os.path.join(tmp, "missing"), None, False, False) == 2
    print("selftest ok")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", default=DEFAULT_ROOT)
    ap.add_argument("--max-ids", action="store_true")
    ap.add_argument("--near", default=None)
    ap.add_argument("--win", type=int, default=300)
    ap.add_argument("--diff", metavar="NEW_ROOT", default=None,
                    help="diff --root (the old tree) against this tree, id by id")
    ap.add_argument("--only", default=None, help="--diff: only files whose relpath contains this substring")
    ap.add_argument("--ids-only", action="store_true", help="--diff: report id set changes, ignore re-wordings")
    ap.add_argument("--quiet-text", action="store_true", help="--diff: counts per file, no per-id lines")
    ap.add_argument("--selftest", action="store_true", help="check the loader and --diff on two tiny trees")
    ap.add_argument("ids", nargs="*")
    args = ap.parse_args()

    if args.selftest:
        return selftest()
    if args.diff is not None:
        return diff_trees(args.root, args.diff, args.only, args.ids_only, args.quiet_text)

    files = list(iter_fmg_xml(args.root))
    if not files:
        print(f"no *.fmg.xml under {args.root}", file=sys.stderr)
        return 2

    if args.max_ids:
        for path in files:
            entries = load_entries(path)
            if not entries:
                continue
            rel = os.path.relpath(path, args.root)
            print(f"{rel}\tmin={min(entries)}\tmax={max(entries)}\tn={len(entries)}")
        return 0

    if args.near is not None:
        target = parse_id(args.near)
        lo, hi = target - args.win, target + args.win
        for path in files:
            entries = load_entries(path)
            hits = {i: t for i, t in entries.items() if lo <= i <= hi}
            if not hits:
                continue
            rel = os.path.relpath(path, args.root)
            print(f"== {rel} ==")
            for i in sorted(hits):
                preview = " ".join(hits[i].split())[:160]
                print(f"  {i} (0x{i:x}): {preview}")
        return 0

    wanted = [parse_id(t) for t in args.ids]
    if not wanted:
        print("no ids given", file=sys.stderr)
        return 2
    remaining = set(wanted)
    for path in files:
        entries = load_entries(path)
        rel = os.path.relpath(path, args.root)
        for i in list(remaining):
            if i in entries:
                text = entries[i]
                print(f"FOUND {i} (0x{i:x}) in {rel}:")
                print("  " + text.replace("\n", "\n  "))
                print()
                remaining.discard(i)
    for i in sorted(remaining):
        print(f"NOT-FOUND {i} (0x{i:x}) in any FMG under {args.root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
