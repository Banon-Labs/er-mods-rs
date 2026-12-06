#!/usr/bin/env python3
"""Decompile functions through the Ghidra MCP daemon and grep the decompiled text.

Answers "which function in this module touches field X" when the field has no data xrefs
(struct members never do). Over a range it walks function entries with `getFunctionByAddress`,
so it only visits functions Ghidra already knows, and prints each matching line under its
function. `--at ADDR` decompiles one function and prints the matching lines with `--context N`
lines around each, numbered, under the function's signature.

    python3 scripts/ghidra/mcp-grep-decompile.py 140407000 140408700 'releasedActions'
    python3 scripts/ghidra/mcp-grep-decompile.py --port 8767 14074a000 14074b000 'FUN_'
    python3 scripts/ghidra/mcp-grep-decompile.py --at 1406793d0 'GameMan|CanShow' --context 2
    python3 scripts/ghidra/mcp-grep-decompile.py --selftest

The pattern is a regex (`a|b` matches either). The daemon on :8765 serves the 1.16.2 named dump,
so addresses are 1.16.2 VAs there.
"""
import argparse
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from mcp_query import query  # noqa: E402

#: Function starts are 16-byte aligned in this image; a step this size never skips one.
ALIGN = 0x10
DEFAULT_CONTEXT = 4


def signature(lines):
    """The first non-indented line with a `(` among the first 12: the function's prototype."""
    for line in lines[:12]:
        if "(" in line and not line.startswith(" "):
            return line
    return None


def context_lines(lines, pat, context):
    """Numbered `(index, line)` rows around every match, with `None` closing each match's block."""
    shown, out = set(), []
    for i, line in enumerate(lines):
        if pat.search(line):
            for j in range(max(0, i - context), min(len(lines), i + context + 1)):
                if j not in shown:
                    out.append((j, lines[j]))
                    shown.add(j)
            out.append(None)
    return out


def grep_one(address, pat, context, port):
    code = query("getDecompiledCode", {"address": address}, port=port).get("result", "")
    lines = code.splitlines() if isinstance(code, str) else []
    sig = signature(lines)
    if sig:
        print(sig)
    for row in context_lines(lines, pat, context):
        print("--" if row is None else f"{row[0]} {row[1]}")
    return 0


def grep_range(lo, hi, pat, port):
    seen, addr = set(), lo
    while addr < hi:
        r = query("getFunctionByAddress", {"address": "%x" % addr}, port=port, timeout=20).get("result")
        if not isinstance(r, dict) or "entry" not in r:
            addr += ALIGN
            continue
        entry, end = int(r["entry"], 16), int(r["bodyEnd"], 16)
        if entry not in seen:
            seen.add(entry)
            code = query("getDecompiledCode", {"address": "%x" % entry}, port=port,
                         timeout=25).get("result")
            lines = [ln.strip() for ln in (code or "").splitlines() if pat.search(ln)] \
                if isinstance(code, str) else []
            if lines:
                print("==", r["name"], hex(entry))
                for ln in lines:
                    print("   ", ln)
        addr = (max(end + 1, addr + 1) + ALIGN - 1) & ~(ALIGN - 1)
    return 0


def selftest():
    """Pure: the signature pick and the context blocks on a canned decompile."""
    text = "\n/* comment */\n\nbool ShouldSave(void)\n\n{\n  a = 1;\n  b = GameMan;\n  c = 3;\n  d = 4;\n  e = GameMan;\n}\n"
    lines = text.splitlines()
    failures = []
    if signature(lines) != "bool ShouldSave(void)":
        failures.append(f"signature: {signature(lines)!r}")
    got = context_lines(lines, re.compile("GameMan"), 1)
    want = [(6, "  a = 1;"), (7, "  b = GameMan;"), (8, "  c = 3;"), None,
            (9, "  d = 4;"), (10, "  e = GameMan;"), (11, "}"), None]
    if got != want:
        failures.append(f"context blocks: {got!r}")
    if context_lines(lines, re.compile("nothing"), 3):
        failures.append("a pattern that matches nothing printed rows")
    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("args", nargs="*", help="LO HI PATTERN, or PATTERN with --at")
    ap.add_argument("--at", help="decompile only the function at this address (hex)")
    ap.add_argument("--context", type=int, default=DEFAULT_CONTEXT,
                    help="lines shown around each match with --at")
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if a.at:
        if len(a.args) != 1:
            ap.error("--at takes one PATTERN")
        return grep_one(a.at.removeprefix("0x"), re.compile(a.args[0]), a.context, a.port)
    if len(a.args) != 3:
        ap.error("give LO HI PATTERN, or --at ADDR PATTERN")
    lo, hi, pat = int(a.args[0], 16), int(a.args[1], 16), re.compile(a.args[2])
    return grep_range(lo, hi, pat, a.port)


if __name__ == "__main__":
    sys.exit(main())
