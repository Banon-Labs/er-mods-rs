#!/usr/bin/env python3
"""Chase an Arxan-hoisted code fragment back to a function `.pdata` declares.

An Arxan-rewritten ELDEN RING image parks stolen/hoisted instructions in the dead bytes of
other functions' `.pdata` extents.  So "which function contains this address" is answered by
physical placement and is wrong.  The only sound answer is "who branches here", walked until
the walk lands inside a real `.pdata` extent.

Usage (addresses are VAs of the image read, here the installed 2.7.2.0 build):

    python3 scripts/arxan-chase-fragment.py 1172 0x1404478f0 [more...]
    python3 scripts/arxan-chase-fragment.py 1172 --window 1404478f0 140447ef0

`1172` is the only build key: the image is the one `scripts/er_game_image.py` locates
(`$ER_DEOBF_BIN_1172`, else `eldenring-deobf-1.17.2.bin` beside this checkout or above it, since
the images are gitignored and a linked worktree reads the main checkout's), and the `.pdata`
records come from `scripts/function_extent.py`. numpy is needed: `uv run --with numpy`.
"""
import bisect, struct, sys
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_game_image  # noqa: E402 - repo-local, and the sys.path line above is what makes it work
import function_extent  # noqa: E402 - same

BASE = er_game_image.BASE
IMAGES = {"1172": er_game_image.image_path}
_C = {}


def img(build):
    if build not in _C:
        path = IMAGES[build]()
        if path is None:
            raise SystemExit(er_game_image.missing_reason())
        data = path.read_bytes()
        recs = sorted(function_extent.runtime_functions(data))
        _C[build] = (data, recs, [r[0] for r in recs], np.frombuffer(data, dtype=np.uint8))
    return _C[build]


def enclosing(build, va):
    data, recs, starts, _ = img(build)
    rva = va - BASE
    i = bisect.bisect_right(starts, rva) - 1
    if i < 0:
        return None
    b, e, _ = recs[i]
    return (BASE + b, BASE + e) if b <= rva < e else None


def refs(build, target):
    data, recs, starts, a = img(build)
    n = len(data)
    t = target - BASE
    out = []
    i32 = np.lib.stride_tricks.as_strided(a, shape=(n - 3, 4), strides=(1, 1))

    def rel_at(idx):
        return i32[idx].copy().view("<i4").reshape(-1)

    for opc in (0xE8, 0xE9):
        idx = np.nonzero(a[: n - 5] == opc)[0]
        tg = idx + 5 + rel_at(idx + 1).astype(np.int64)
        for j in np.nonzero(tg == t)[0]:
            out.append((BASE + int(idx[j]), "call" if opc == 0xE8 else "jmp"))
    idx = np.nonzero((a[: n - 6] == 0x0F) & (a[1 : n - 5] >= 0x80) & (a[1 : n - 5] <= 0x8F))[0]
    tg = idx + 6 + rel_at(idx + 2).astype(np.int64)
    for j in np.nonzero(tg == t)[0]:
        out.append((BASE + int(idx[j]), "jcc"))
    idx = np.nonzero(
        ((a[: n - 8] == 0x48) | (a[: n - 8] == 0x4C))
        & (a[1 : n - 7] == 0x8D)
        & ((a[2 : n - 6] & 0xC7) == 0x05)
    )[0]
    tg = idx + 7 + rel_at(idx + 3).astype(np.int64)
    for j in np.nonzero(tg == t)[0]:
        out.append((BASE + int(idx[j]), "lea-rip"))
    b8 = struct.pack("<Q", target)
    i = data.find(b8)
    while i != -1:
        out.append((BASE + i, "qword"))
        i = data.find(b8, i + 1)
    b4 = struct.pack("<I", target - BASE)
    i = data.find(b4)
    while i != -1:
        out.append((BASE + i, "rva-dword"))
        i = data.find(b4, i + 1)
    return out


def chase(build, target, depth=0, seen=None, maxdepth=8):
    seen = seen if seen is not None else set()
    if target in seen or depth > maxdepth:
        return
    seen.add(target)
    pad = "  " * depth
    for va, kind in refs(build, target):
        enc = enclosing(build, va)
        if kind in ("qword", "rva-dword"):
            print(f"{pad}{va:#x}  {kind} -> {target:#x}   [{'in ' + hex(enc[0]) if enc else 'no .pdata'}]")
            continue
        where = f"INSIDE {enc[0]:#x}..{enc[1]:#x} (+{va - enc[0]:#x})" if enc else "GAP (arxan)"
        print(f"{pad}{va:#x}  {kind} -> {target:#x}   {where}")
        if enc is None:
            chase(build, va, depth + 1, seen, maxdepth)


def refs_into(build, lo, hi):
    """Every branch/pointer landing anywhere in [lo, hi)."""
    data, recs, starts, a = img(build)
    n = len(data)
    out = []
    i32 = np.lib.stride_tricks.as_strided(a, shape=(n - 3, 4), strides=(1, 1))

    def rel_at(idx):
        return i32[idx].copy().view("<i4").reshape(-1)

    def add(idx, tg, kind):
        m = np.nonzero((tg >= lo - BASE) & (tg < hi - BASE))[0]
        for j in m:
            out.append((BASE + int(idx[j]), BASE + int(tg[j]), kind))

    for opc, kind in ((0xE8, "call"), (0xE9, "jmp")):
        idx = np.nonzero(a[: n - 5] == opc)[0]
        add(idx, idx + 5 + rel_at(idx + 1).astype(np.int64), kind)
    idx = np.nonzero((a[: n - 6] == 0x0F) & (a[1 : n - 5] >= 0x80) & (a[1 : n - 5] <= 0x8F))[0]
    add(idx, idx + 6 + rel_at(idx + 2).astype(np.int64), "jcc")
    idx = np.nonzero(
        ((a[: n - 8] == 0x48) | (a[: n - 8] == 0x4C))
        & (a[1 : n - 7] == 0x8D)
        & ((a[2 : n - 6] & 0xC7) == 0x05)
    )[0]
    add(idx, idx + 7 + rel_at(idx + 3).astype(np.int64), "lea-rip")
    idx = np.nonzero(a[: n - 2] == 0xEB)[0]
    add(idx, idx + 2 + a[idx + 1].astype(np.int8).astype(np.int64), "jmp8")
    q = np.frombuffer(data[: (n // 8) * 8], dtype="<u8")
    m = np.nonzero((q >= lo) & (q < hi))[0]
    for j in m:
        out.append((BASE + int(j) * 8, int(q[j]), "qword"))
    return sorted(out)


def selftest():
    """A synthetic flat image: a `.pdata` function at 0x1000 calls a fragment at 0x1800 in a gap."""
    data = bytearray(0x3000)
    pe = 0x80
    struct.pack_into("<I", data, 0x3C, pe)
    struct.pack_into("<H", data, pe + 24, 0x20B)
    struct.pack_into("<II", data, pe + 24 + 112 + 3 * 8, 0x2000, 12)
    struct.pack_into("<III", data, 0x2000, 0x1000, 0x1100, 0)
    data[0x1010] = 0xE8                                     # call 0x1800 from inside 0x1000..0x1100
    struct.pack_into("<i", data, 0x1011, 0x1800 - 0x1015)
    struct.pack_into("<Q", data, 0x2800, BASE + 0x1800)     # and a qword pointing at it
    data = bytes(data)
    recs = sorted(function_extent.runtime_functions(data))
    _C["selftest"] = (data, recs, [r[0] for r in recs], np.frombuffer(data, dtype=np.uint8))
    failures = []
    got = sorted(refs("selftest", BASE + 0x1800))
    if got != [(BASE + 0x1010, "call"), (BASE + 0x2800, "qword")]:
        failures.append(f"refs {got!r}")
    if enclosing("selftest", BASE + 0x1010) != (BASE + 0x1000, BASE + 0x1100):
        failures.append(f"enclosing {enclosing('selftest', BASE + 0x1010)!r}")
    if enclosing("selftest", BASE + 0x1800) is not None:
        failures.append("the fragment is in a gap, not inside a function")
    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        raise SystemExit(selftest())
    build = sys.argv[1]
    if build not in IMAGES:
        raise SystemExit(f"unknown build {build!r}: the only one is 1172 (set ER_DEOBF_BIN_1172 for another image)")
    if sys.argv[2] == "--window":
        lo, hi = int(sys.argv[3], 16), int(sys.argv[4], 16)
        for va, tg, kind in refs_into(build, lo, hi):
            enc = enclosing(build, va)
            where = f"INSIDE {enc[0]:#x}..{enc[1]:#x}" if enc else "GAP (arxan)"
            print(f"  {va:#x} {kind:8s} -> {tg:#x}   {where}")
        raise SystemExit
    for t in sys.argv[2:]:
        tv = int(t, 16)
        print(f"=== [{build}] chasing {tv:#x}")
        chase(build, tv)
