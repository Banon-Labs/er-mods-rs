#!/usr/bin/env python3
"""Live memory inspection of a running (Wine/Proton) game process, from outside it.

Why this exists (user directive 2026-08-12). Answering a read-only question about game memory --
"which field is the caret", "does this offset track the scroll", "what is this pointer now" -- used
to mean editing the DLL to add a telemetry dump, rebuilding, tearing the game down and relaunching
it. That throws away a live session and the user's place in the menus to learn something a read
could have taken straight out of the running process.

How it reads, and why not FRIDA (learned the hard way 2026-08-12). This opens `/proc/<pid>/mem` and
seeks. Nothing is injected into the target, no thread is suspended, and no code runs inside the
game -- it is the same mechanism a debugger uses to peek memory, minus the debugger. The reads are
`er_run_lib`'s.

Do not reach for frida here. `frida.attach()` on the Wine/Proton `eldenring.exe` injects a
bootstrapper that segfaults **inside the target**: it printed "bootstrapper crashed with signal 11"
and killed a live session mid-session, destroying the very thing the read was meant to preserve.
A read must never be able to do that, so the injection path is gone rather than merely discouraged.
Frida's later failures were never a permissions problem either -- measured on the live game
2026-09-05 (pid 2266653, ER 1.17 under Proton): `/proc/<pid>/mem` opens O_RDONLY and O_RDWR, and
PTRACE_ATTACH returns 0, so this process can already read and write the address space directly.

If you need to know which code writes a field (not just its value), that genuinely needs in-process
instrumentation, and the sanctioned path for a Wine target is the `linux-x86-debug` sibling toolkit's
`tracebreakpoint` (winedbg --gdb attach), not frida. See AGENTS.md.

Commands (the target is --pid N or --process <name>):
    (none)             --addr A [--bytes N] [--expect-max M] [--raw]: the fields at one address
    read ADDR [<count>] dump <count> qwords (default 8)
    scan <value>       every 8-aligned heap address (>= 0x10000000, images included) holding <value>
    refs --value V     every 8-aligned address in the anonymous heaps still holding pointer V, to
                       find who keeps a destructed object alive; --include-images widens it to the
                       file-backed images when a static/global holder is suspected; --limit N
    grid               every CS::GridControl instance and its selected cell
    poke ADDR <value>  write one qword -- the only write, and only when asked by name

What `poke` is not for: driving game input. The input path is the DirectInput keyboard buffer,
which the game refills every frame, so an outside write races it and loses. Input belongs in the
in-process stamp; reading state -- which grid is the cursor, did that press land -- is what this owns.

Examples:
    scripts/er-live-fields.py --selftest
    scripts/er-live-fields.py --process eldenring.exe --addr 0x2d7aaa40 --bytes 384
    scripts/er-live-fields.py --process eldenring.exe --addr 0x2d7aaa40 --expect-max 56
    scripts/er-live-fields.py --process eldenring.exe --addr 0x2d7aaa40 --raw
    scripts/er-live-fields.py --pid N read 0x89f78ab8 32
    scripts/er-live-fields.py --pid N scan 0x142a94438
    scripts/er-live-fields.py --process eldenring.exe refs --value 0x1b3354a08 --include-images
    scripts/er-live-fields.py --pid N grid
    scripts/er-live-fields.py --pid N poke 0xADDR 0xVALUE
"""

from __future__ import annotations

import argparse
import os
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_run_lib  # noqa: E402 -- sibling module, found through the line above

PROC = "/proc"

# CS::GridControl's vftable on 2.7.2.0 (RTTI in eldenring-deobf-1.17.2.bin, scripts/er-rtti-map.py).
GRID_CONTROL_VTABLE = 0x142A96528
# Selected cell, off the pager's comparisons against the extents at +0xd0/+0xd8/+0xdc.
GRID_SELECTED_OFFSET = 0xD4
# Skip the game's own PE image and anything below the heap: a vtable value appears inside .rdata as
# the vtable itself, which is not an instance and would be reported as one.
HEAP_LO = 0x10000000


def find_pid(name: str) -> int | None:
    """Resolve a process name by scanning /proc (`er_run_lib.find_pid_by_name`).

    Deliberately not pgrep: the repo's cupcake guard blocks it outright (it false-negatives on this
    box and self-matches its own command line). `comm` is truncated to 15 characters by the kernel,
    so it matches on a prefix rather than equality -- "eldenring.exe" fits, but a longer name would not.
    """
    return er_run_lib.find_pid_by_name(name)


def read_window(pid: int, addr: int, size: int) -> bytes | None:
    """Read `size` bytes at `addr`. Returns None if the address is not mapped."""
    return er_run_lib.read_bytes(pid, addr, size)


def dump(pid: int, addr: int, size: int, expect_max: int, raw: bool) -> int:
    data = read_window(pid, addr, size)
    if data is None:
        print(f"FAIL: 0x{addr:x} is not readable in pid {pid}", file=sys.stderr)
        return 2

    print(f"snapshot pid={pid} 0x{addr:x} bytes={len(data)}")
    if raw:
        for off in range(0, len(data), 16):
            chunk = data[off : off + 16]
            text = "".join(chr(b) if 32 <= b < 127 else "." for b in chunk)
            print(f"  +0x{off:<4x} {chunk.hex(' '):<47}  {text}")
        return 0

    words = struct.unpack_from(f"<{len(data) // 8}Q", data, 0)
    for slot, qword in enumerate(words):
        off = slot * 8
        lo = qword & 0xFFFFFFFF
        hi = qword >> 32
        if qword == 0:
            continue
        notes = []
        # A pointer-shaped value in the game's heap/module range, so object graphs are walkable
        # without hand-decoding every qword.
        if 0x10000 < qword < 0x7FFFFFFFFFFF:
            notes.append(f"ptr=0x{qword:x}")
        # An index-shaped value inside 0..expect_max separates a candidate caret/cursor/length from
        # pointer halves and timers, without hiding anything else.
        if expect_max:
            for half, value in (("lo", lo), ("hi", hi)):
                if 0 <= value <= expect_max:
                    notes.append(f"{half}={value}*")
        print(f"  +0x{off:<4x} {lo:>10} {hi:>10}  {' '.join(notes)}")
    return 0


def read_qwords(pid: int, address: int, count: int):
    """Up to `count` qwords at `address`, as many as the read returned, or (None, error)."""
    with open(f"{PROC}/{pid}/mem", "rb", 0) as mem:
        try:
            mem.seek(address)
            buf = mem.read(count * 8)
        except OSError as exc:
            return None, str(exc)
    return [struct.unpack_from("<Q", buf, i * 8)[0] for i in range(len(buf) // 8)], None


def heap_scan(pid: int, needle: int, max_hits: int):
    """`scan`/`grid`: readable regions above HEAP_LO, file-backed ones included. `(hits, capped)`."""
    regions = [(s, e, path) for s, e, perms, path in er_run_lib.memory_regions(pid) if "r" in perms]
    hits, capped = er_run_lib.scan_qword(pid, needle, regions, max_hits, low=HEAP_LO)
    return [address for address, _label in hits], capped


def refs_regions(pid: int, include_images: bool) -> list[tuple[int, int, str]]:
    """`refs`: readable regions worth scanning, as (start, end, label).

    File-backed mappings are module images; they are skipped unless asked for. A heap-only scan is
    what finds an owner that is itself a heap object.
    """
    return [
        (s, e, path or "[anon]")
        for s, e, perms, path in er_run_lib.memory_regions(pid)
        if "r" in perms and (include_images or not path)
    ]


def refs_scan(pid: int, value: int, include_images: bool, limit: int) -> list[tuple[int, str]]:
    hits, _capped = er_run_lib.scan_qword(pid, value, refs_regions(pid, include_images), limit)
    return hits


def selftest() -> int:
    """Prove the read, scan and refs paths end to end without touching the game.

    A child process is the target for the field read rather than this one, so the test exercises the
    real cross-process read rather than a same-process shortcut that would pass for the wrong reason.
    """
    import ctypes
    import subprocess

    child_source = (
        "import ctypes, struct, sys\n"
        "buf = ctypes.create_string_buffer(4096)\n"
        "struct.pack_into('<Q', buf, 8, 0xfeedface)\n"
        "print(ctypes.addressof(buf), flush=True)\n"
        "sys.stdin.readline()\n"
    )
    child = subprocess.Popen(
        [sys.executable, "-c", child_source],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )
    try:
        line = child.stdout.readline().strip() if child.stdout else ""
        if not line.isdigit():
            print(f"SELFTEST FAIL: child did not report an address ({line!r})", file=sys.stderr)
            return 1
        data = read_window(child.pid, int(line), 64)
        qwords, err = read_qwords(child.pid, int(line), 2)
    finally:
        child.kill()
        child.wait(timeout=5)

    if data is None:
        print("SELFTEST FAIL: could not read the child's memory", file=sys.stderr)
        return 1
    value = struct.unpack_from("<Q", data, 8)[0]
    if value != 0xFEEDFACE:
        print(f"SELFTEST FAIL: read 0x{value:x}, expected 0xfeedface", file=sys.stderr)
        return 1
    if err is not None or qwords != [0, 0xFEEDFACE]:
        print(f"SELFTEST FAIL: read printed {qwords!r} ({err})", file=sys.stderr)
        return 1
    print("SELFTEST OK: cross-process read works (slot +0x8 == 0xfeedface)")

    # refs: a pointer this process really holds is found, in this process.
    payload = ctypes.create_string_buffer(64)
    target = ctypes.addressof(payload)
    holder = ctypes.c_uint64(target)
    holder_addr = ctypes.addressof(holder)
    hits = refs_scan(os.getpid(), target, include_images=True, limit=4096)
    if not any(a == holder_addr for a, _ in hits):
        print("SELFTEST FAIL: refs did not report the known holder slot", file=sys.stderr)
        return 1
    print(f"SELFTEST OK: refs found the holder 0x{holder_addr:x} of 0x{target:x}")

    # scan: the same holder, through the heap scan the `scan` and `grid` commands use.
    found, _capped = heap_scan(os.getpid(), target, 4096)
    if holder_addr >= HEAP_LO and holder_addr not in found:
        print("SELFTEST FAIL: scan did not report the known holder slot", file=sys.stderr)
        return 1
    print("SELFTEST OK: scan agrees")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", nargs="?", choices=("read", "scan", "refs", "grid", "poke"),
                        help="what to do; without one, dump the fields at --addr")
    parser.add_argument("args", nargs="*", help="the command's arguments")
    parser.add_argument("--pid", type=int, help="target pid")
    parser.add_argument("--process", help="target process name, e.g. eldenring.exe")
    parser.add_argument("--addr", help="address to inspect, hex or decimal")
    parser.add_argument("--bytes", type=int, default=512, help="window size (default 512)")
    parser.add_argument("--raw", action="store_true", help="hex+ascii dump instead of qwords")
    parser.add_argument(
        "--expect-max",
        type=int,
        default=0,
        help="mark 32-bit halves whose value is within 0..N (e.g. a text length)",
    )
    parser.add_argument("--max-hits", type=int, default=64, help="scan/grid: stop after N hits")
    parser.add_argument("--value", help="refs: pointer value to hunt for, hex or decimal")
    parser.add_argument("--include-images", action="store_true", help="refs: also scan file-backed module images")
    parser.add_argument("--limit", type=int, default=256, help="refs: stop after N hits")
    parser.add_argument("--selftest", action="store_true", help="verify the read paths on a child and on itself")
    args = parser.parse_args()

    if args.selftest:
        return selftest()
    if args.command is None and args.addr is None:
        parser.error("--addr is required (or use --selftest)")
    if args.command == "refs" and not args.value:
        parser.error("refs needs --value")
    if args.command in ("read", "scan") and not args.args:
        parser.error(f"{args.command} needs an address or value")
    if args.command == "poke" and len(args.args) < 2:
        parser.error("poke needs ADDR VALUE")

    pid = args.pid
    if pid is None:
        if not args.process:
            parser.error("one of --pid or --process is required")
        pid = find_pid(args.process)
        if pid is None:
            print(f"FAIL: no process matching {args.process!r} is running", file=sys.stderr)
            return 3

    if args.command is None:
        return dump(pid, int(args.addr, 0), args.bytes, args.expect_max, args.raw)
    if args.command == "grid":
        hits, capped = heap_scan(pid, GRID_CONTROL_VTABLE, args.max_hits)
        print(f"GridControl vtable 0x{GRID_CONTROL_VTABLE:x}: {len(hits)} instance(s)"
              f"{' (CAPPED)' if capped else ''}")
        for hit in hits:
            cells, _ = read_qwords(pid, hit + GRID_SELECTED_OFFSET, 1)
            cell = (cells[0] & 0xFFFFFFFF) if cells else -1
            if cell >= 0x80000000:
                cell -= 1 << 32
            print(f"  0x{hit:x}  selected_cell={cell}")
    elif args.command == "scan":
        needle = int(args.args[0], 0)
        hits, capped = heap_scan(pid, needle, args.max_hits)
        print(f"0x{needle:x}: {len(hits)} hit(s){' (CAPPED)' if capped else ''}")
        for hit in hits:
            print(f"  0x{hit:x}")
    elif args.command == "read":
        address = int(args.args[0], 0)
        count = int(args.args[1], 0) if len(args.args) > 1 else 8
        vals, err = read_qwords(pid, address, count)
        if err:
            print(f"unreadable: {err}", file=sys.stderr)
            return 1
        for i, v in enumerate(vals):
            print(f"  [0x{address + i * 8:x}] +0x{i * 8:<4x} = 0x{v:x}")
    elif args.command == "refs":
        value = int(args.value, 0)
        hits = refs_scan(pid, value, args.include_images, args.limit)
        print(f"pid={pid} holders of 0x{value:x}: {len(hits)}"
              f"{' (limit reached)' if len(hits) >= args.limit else ''}")
        for addr, label in hits:
            print(f"  0x{addr:x}  {label}")
    elif args.command == "poke":
        address, value = int(args.args[0], 0), int(args.args[1], 0)
        with open(f"{PROC}/{pid}/mem", "r+b", 0) as mem:
            mem.seek(address)
            mem.write(struct.pack("<Q", value))
        print(f"wrote 0x{value:x} to 0x{address:x}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
