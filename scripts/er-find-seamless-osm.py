#!/usr/bin/env python3
"""Find Seamless's option-menu object, and through it the session, by a content signature.

Every numeric attempt to recognise the session has lost. The last one latched an axis-aligned
bounding box whose `CRITICAL_SECTION` read `OwningThread=0xff7fffeeff7fffee`, because a float
buffer can hold any number a shape test asks for. A string cannot: `er-invasion-warp` records
`OSM_TAG = b"seamless"` at `OSM_TAG_OFFSET = 0x68` of the option-menu object, so the eight bytes
themselves are the evidence.

From a tag hit at `H` the chain is fixed by `crates/er-invasion-warp/src/local_invasion_filter`:

    osm      = H - 0x68
    session  = *(osm + 0x58)            NEXT_OBJECT_OFFSET
    state    = *(session + 0x150)       V202_SESSION_STATE_OFFSET, 0x01 idle / 0x0e searching
    mutex    =   session + 0x100        the `_Mtx_internal_imp_t` `ersc+0x25870` locks (v2.0.1 0x25850)

The session is then put to the same `CRITICAL_SECTION` test that `lock_report.rs` uses, because
that is the test the bounding box failed: `_Mtx_internal_imp_t` carries `int _Type` at +0, the
`CRITICAL_SECTION` at +8, `long _Thread_id` at +0x48 and `int _Count` at +0x4c.

Read-only, through `/proc/<pid>/mem`. Nothing is attached, injected or written, so this cannot
disturb a live session the way a Frida reload can.

Two more views of the same signature, which used to be a separate tag scanner:

* `--mtx-verdict [--json]` judges each tag hit's session by the `std::mutex` shape instead of the
  `CRITICAL_SECTION` test: a state code this build writes, `_Type` carrying `_Mtx_try`, and `_Count`
  at most 1 on a non-recursive mutex. That is what separated a real session from the stride-0x50
  table of ones on 2026-09-08. It reads the readable+writable regions up to 512 MB each.
* `--pointers-to HEX` reports every 8-aligned qword holding an address, with the OSM it would be
  if it sat at `+0x58`: the inverse search, which does not depend on the tag at all.

    python3 scripts/er-find-seamless-osm.py [--pid N] [--verbose]
    python3 scripts/er-find-seamless-osm.py --mtx-verdict [--json]
    python3 scripts/er-find-seamless-osm.py --pointers-to 0x7f0012345678
    python3 scripts/er-find-seamless-osm.py --selftest
"""

from __future__ import annotations

import argparse
import json
import re
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_run_lib  # noqa: E402 -- sibling module, found through the line above

TAG = b"seamless"
OSM_TAG_OFFSET = 0x68
NEXT_OBJECT_OFFSET = 0x58
SESSION_STATE_OFFSET = 0x150
SESSION_MUTEX_OFFSET = 0x100
STATE_NAMES = {0x01: "idle", 0x0E: "searching"}

# `_Mtx_internal_imp_t`, then `RTL_CRITICAL_SECTION` inside it.
MTX_CRITICAL_SECTION_OFFSET = 0x08
CS_LOCK_COUNT_OFFSET = MTX_CRITICAL_SECTION_OFFSET + 0x08
CS_RECURSION_COUNT_OFFSET = MTX_CRITICAL_SECTION_OFFSET + 0x0C
CS_OWNING_THREAD_OFFSET = MTX_CRITICAL_SECTION_OFFSET + 0x10
CS_OWNING_THREAD_MAX = 0x10_0000

# --mtx-verdict. Measured against Seamless v2.0.1 (the session offsets +0x58/+0x100/+0x150 are
# unchanged in v2.0.2; the `seamless` tag at +0x68 is not re-measured) and recorded in
# `crates/er-invasion-warp/src/local_invasion_filter/ersc.rs`, which is the authority; they are
# repeated here rather than parsed out of the Rust because this tool has to run against a game the
# repo may not currently build for.
MTX_COUNT_OFFSET = 0x4C
# `_Mtx_try`, the bit MSVC's `std::mutex` constructor adds. Requiring it is what separates a real
# session from a table of ones: `_Mtx_plain` is `1`, and an object whose stride happens to be 0x50
# reads `1` at both `+0x100` and `+0x150` and satisfies a weaker check twice over.
MTX_TRY = 0x02
MTX_RECURSIVE = 0x100
# The four state codes this build's actions actually write.
SESSION_STATES = (0x01, 0x0E, 0x23, 0x13)
# A region larger than this is a reservation, not a heap the OSM lives in; skipping them keeps one
# pass to a few seconds rather than minutes.
MAX_REGION_BYTES = 512 << 20


def find_game_pid() -> int | None:
    """The Windows-side `eldenring.exe`, identified by name and checked by its own mapped image.

    Matching on the command line picks the me3 launcher, whose argv names `eldenring.exe` too --
    measured 2026-09-16, when this returned pid 2193146 and the scan read 30 MB of Linux-side heap
    and reported the tag missing. A detector that reads the wrong process cannot be told apart
    from one that reads the right process and finds nothing. `er_run_lib.game_pid` matches `comm`
    exactly, which only the game itself carries, and the PE image base at 0x140000000
    (`er_run_lib.game_image_base`) is then required as well before anything is read.
    """
    pid = er_run_lib.game_pid()
    if pid is None or er_run_lib.game_image_base(pid) is None:
        return None
    try:
        mapped = sum(high - low for low, high, _perms, _path in er_run_lib.memory_regions(pid))
    except OSError:
        return None
    print(f"game pid {pid} ({mapped / 1e9:.2f} GB mapped)")
    return pid


def writable_ranges(pid: int) -> list[tuple[int, int]]:
    """Writable mappings up to 4 GB each, as `(low, high)`."""
    return [
        (low, high)
        for low, high, perms, _path in er_run_lib.memory_regions(pid)
        if "w" in perms and high - low <= (1 << 32)
    ]


def readwrite_regions(pid: int) -> list[tuple[int, int, str]]:
    """--mtx-verdict and --pointers-to: readable and writable mappings up to MAX_REGION_BYTES each,
    as `(low, high, path)`."""
    return [
        (low, high, path or "[anon]")
        for low, high, perms, path in er_run_lib.memory_regions(pid)
        if "r" in perms and "w" in perms and (high - low) <= MAX_REGION_BYTES
    ]


def session_verdict(blob: bytes, base: int, session: int) -> str:
    """What `session` looks like, judged the way the DLL's own scan judges it.

    Returns a short phrase rather than a bool so a near-miss is readable: knowing that a candidate
    failed on `_Count` and not on `_Type` is the difference between a wrong offset and a wrong
    object.
    """
    def dword(addr: int) -> int | None:
        offset = addr - base
        if offset < 0 or offset + 4 > len(blob):
            return None
        return int.from_bytes(blob[offset : offset + 4], "little")

    state = dword(session + SESSION_STATE_OFFSET)
    kind = dword(session + SESSION_MUTEX_OFFSET)
    count = dword(session + SESSION_MUTEX_OFFSET + MTX_COUNT_OFFSET)
    if state is None or kind is None or count is None:
        return "unreadable in this region"
    parts = [f"state={state:#x}", f"_Type={kind:#x}", f"_Count={count:#x}"]
    if state not in SESSION_STATES:
        parts.append("REJECT: state is not one this build writes")
    elif not (kind & MTX_TRY):
        parts.append("REJECT: _Type lacks _Mtx_try, so it is not a std::mutex")
    elif not (kind & MTX_RECURSIVE) and count > 1:
        parts.append("REJECT: _Count above 1 on a non-recursive mutex")
    else:
        parts.append("SESSION-SHAPED")
    return " ".join(parts)


def mtx_scan(pid: int) -> list[dict[str, object]]:
    """--mtx-verdict: every 8-aligned tag hit, its session pointer and that session's verdict."""
    hits: list[dict[str, object]] = []
    with open(f"/proc/{pid}/mem", "rb", buffering=0) as mem:
        for low, high, path in readwrite_regions(pid):
            try:
                mem.seek(low)
                blob = mem.read(high - low)
            except (OSError, ValueError, OverflowError):
                continue
            start = 0
            while True:
                found = blob.find(TAG, start)
                if found < 0:
                    break
                start = found + 1
                osm = low + found - OSM_TAG_OFFSET
                # The tag occurs inside longer strings too (`seamless buddy system`, source
                # paths), so alignment is the first cheap filter on a text match.
                if osm % 8:
                    continue
                next_offset = found - OSM_TAG_OFFSET + NEXT_OBJECT_OFFSET
                if next_offset < 0 or next_offset + 8 > len(blob):
                    continue
                session = int.from_bytes(blob[next_offset : next_offset + 8], "little")
                hits.append(
                    {
                        "osm": osm,
                        "session": session,
                        "region": path,
                        "verdict": session_verdict(blob, low, session) if session else "null",
                    }
                )
    return hits


def find_pointers_to(pid: int, target: int) -> list[dict[str, object]]:
    """Every 8-aligned qword in the process equal to `target`, with the offset it would sit at.

    The inverse of the tag search, and the one that does not depend on a tag. `ersc_owner_or_refuse`
    needs the OSM -- an object whose `+0x58` is the session -- and a full sweep of `ersc.dll`'s
    writable data finds none, so the question is whether such an object exists anywhere. If a hit
    lands at `NEXT_OBJECT_OFFSET` from a plausible allocation, that is the owner and the DLL's
    search is simply looking in the wrong place. If every hit is at some other offset, the OSM does
    not hold the session at `+0x58` in this build and the offset itself is wrong.
    """
    needle = target.to_bytes(8, "little")
    out: list[dict[str, object]] = []
    with open(f"/proc/{pid}/mem", "rb", buffering=0) as mem:
        for low, high, path in readwrite_regions(pid):
            try:
                mem.seek(low)
                blob = mem.read(high - low)
            except (OSError, ValueError, OverflowError):
                continue
            start = 0
            while True:
                found = blob.find(needle, start)
                if found < 0:
                    break
                start = found + 1
                if (low + found) % 8:
                    continue
                out.append({"at": low + found, "as_osm": low + found - NEXT_OBJECT_OFFSET, "region": path})
    return out


def critical_section_refusal(mem, mutex: int) -> str | None:
    """The same verdict `lock_report.rs` reaches, so both sides agree on what a real lock is."""
    try:
        lock_count = struct.unpack("<i", read_at(mem, mutex + CS_LOCK_COUNT_OFFSET, 4))[0]
        recursion = struct.unpack("<i", read_at(mem, mutex + CS_RECURSION_COUNT_OFFSET, 4))[0]
        owner = struct.unpack("<Q", read_at(mem, mutex + CS_OWNING_THREAD_OFFSET, 8))[0]
    except OSError as exc:
        return f"unreadable ({exc})"
    if lock_count < -1:
        return f"LockCount {lock_count} is below -1"
    if recursion < 0:
        return f"RecursionCount {recursion} is negative"
    if owner > CS_OWNING_THREAD_MAX:
        return f"OwningThread 0x{owner:x} is far too large"
    if (recursion == 0) != (owner == 0):
        return f"RecursionCount {recursion} and OwningThread 0x{owner:x} disagree"
    return None


# User-space on x86-64 stops at the 47-bit boundary, so anything above it is not a pointer and
# seeking to it raises OverflowError rather than returning nothing.
MAX_USER_ADDRESS = 0x7FFF_FFFF_FFFF


def read_at(mem, address: int, size: int) -> bytes:
    if not 0x1_0000 <= address <= MAX_USER_ADDRESS:
        raise OSError(f"0x{address:x} is not a user-space address")
    mem.seek(address)
    data = mem.read(size)
    if data is None or len(data) != size:
        raise OSError(f"short read at 0x{address:x}")
    return data


def scan(pid: int, verbose: bool) -> int:
    hits = []
    scanned = 0
    unreadable = 0
    with open(f"/proc/{pid}/mem", "rb", 0) as mem:
        for lo, hi in writable_ranges(pid):
            try:
                mem.seek(lo)
                blob = mem.read(hi - lo)
            except (OSError, ValueError, OverflowError):
                unreadable += 1
                continue
            if not blob:
                unreadable += 1
                continue
            scanned += len(blob)
            for match in re.finditer(re.escape(TAG), blob):
                hits.append(lo + match.start())

        print(
            f"scanned {scanned / 1e6:.1f} MB of writable memory "
            f"({unreadable} range(s) unreadable); tag {TAG!r} found at {len(hits)} address(es)"
        )
        accepted = []
        for hit in hits:
            osm = hit - OSM_TAG_OFFSET
            try:
                session = struct.unpack("<Q", read_at(mem, osm + NEXT_OBJECT_OFFSET, 8))[0]
            except OSError:
                if verbose:
                    print(f"  osm 0x{osm:x}: +0x58 unreadable")
                continue
            if not 0x1_0000 <= session <= MAX_USER_ADDRESS:
                if verbose:
                    print(f"  osm 0x{osm:x}: +0x58 = 0x{session:x}, not a pointer")
                continue
            try:
                state = struct.unpack("<I", read_at(mem, session + SESSION_STATE_OFFSET, 4))[0]
            except OSError:
                if verbose:
                    print(f"  osm 0x{osm:x} -> session 0x{session:x}: state unreadable")
                continue
            refusal = critical_section_refusal(mem, session + SESSION_MUTEX_OFFSET)
            verdict = "REFUSED: " + refusal if refusal else "lock is real"
            label = STATE_NAMES.get(state, f"0x{state:x}")
            print(f"  osm 0x{osm:x} -> session 0x{session:x}  state {label}  {verdict}")
            if refusal is None:
                accepted.append((osm, session, state))

    if not accepted:
        print("no option-menu object with a real lock -- Seamless has not built its menu yet")
        return 1
    print()
    for osm, session, state in accepted:
        print(f"ACCEPTED  osm=0x{osm:x}  session=0x{session:x}  state=0x{state:x}")
    return 0


def selftest() -> int:
    """The verdict logic, against the two records that actually mattered."""

    class FakeMem:
        def __init__(self, values):
            self.values = values

        def seek(self, address):
            self.address = address

        def read(self, size):
            return self.values.get((self.address, size))

    # The uninitialised bounding box that parked the game: both halves out of range.
    box = FakeMem(
        {
            (0x20_0000 + CS_LOCK_COUNT_OFFSET, 4): struct.pack("<i", -1),
            (0x20_0000 + CS_RECURSION_COUNT_OFFSET, 4): struct.pack("<i", -1),
            (0x20_0000 + CS_OWNING_THREAD_OFFSET, 8): struct.pack("<Q", 0xFF7FFFEEFF7FFFEE),
        }
    )
    assert critical_section_refusal(box, 0x20_0000) is not None, "the bounding box must be refused"

    # A free lock as `InitializeCriticalSection` leaves it.
    free = FakeMem(
        {
            (0x20_0000 + CS_LOCK_COUNT_OFFSET, 4): struct.pack("<i", -1),
            (0x20_0000 + CS_RECURSION_COUNT_OFFSET, 4): struct.pack("<i", 0),
            (0x20_0000 + CS_OWNING_THREAD_OFFSET, 8): struct.pack("<Q", 0),
        }
    )
    assert critical_section_refusal(free, 0x20_0000) is None, "a free lock must be accepted"

    # A held lock: a real thread id and a matching recursion count.
    held = FakeMem(
        {
            (0x20_0000 + CS_LOCK_COUNT_OFFSET, 4): struct.pack("<i", 0),
            (0x20_0000 + CS_RECURSION_COUNT_OFFSET, 4): struct.pack("<i", 1),
            (0x20_0000 + CS_OWNING_THREAD_OFFSET, 8): struct.pack("<Q", 0x1F40),
        }
    )
    assert critical_section_refusal(held, 0x20_0000) is None, "a held lock must be accepted"

    print("selftest ok -- the bounding box is refused, free and held locks are accepted")
    return mtx_selftest()


def mtx_selftest() -> int:
    """--mtx-verdict's signature logic on synthetic bytes, so a live run of zero hits means zero hits.

    The three cases are the three it exists to tell apart: a real session, the stride-0x50 table of
    ones that defeated the DLL's previous check on 2026-09-08, and a plausible object whose state
    field holds a value no action writes.
    """
    base = 0x10000
    blob = bytearray(0x400)

    def put(offset: int, value: int) -> None:
        blob[offset : offset + 4] = value.to_bytes(4, "little")

    put(SESSION_MUTEX_OFFSET, 0x03)  # _Mtx_plain | _Mtx_try, what std::mutex writes
    put(SESSION_MUTEX_OFFSET + MTX_COUNT_OFFSET, 0)
    put(SESSION_STATE_OFFSET, 0x0E)
    good = session_verdict(bytes(blob), base, base)
    assert "SESSION-SHAPED" in good, good

    # The measured layout of `0x451200` in run br-20260908-200726-15d4: ones every 0x50 bytes,
    # the run starting at +0x60, so they land on +0x100 and +0x150 -- the mutex `_Type` and the
    # state field, one stride apart. Two checks reading one repeating field is one check.
    ones = bytearray(0x400)
    for offset in range(0x60, 0x400, 0x50):
        ones[offset : offset + 4] = (1).to_bytes(4, "little")
    ones[SESSION_MUTEX_OFFSET + MTX_COUNT_OFFSET : SESSION_MUTEX_OFFSET + MTX_COUNT_OFFSET + 4] = (
        0x6FFF
    ).to_bytes(4, "little")
    table = session_verdict(bytes(ones), base, base)
    assert "_Mtx_try" in table, table

    put(SESSION_STATE_OFFSET, 0x77)
    stranger = session_verdict(bytes(blob), base, base)
    assert "state is not one this build writes" in stranger, stranger

    print("mtx-verdict selftest ok:")
    print(f"  real session      -> {good}")
    print(f"  stride-0x50 ones  -> {table}")
    print(f"  unknown state     -> {stranger}")
    return 0


def mtx_report(pid: int, as_json: bool) -> int:
    regions = readwrite_regions(pid)
    total = sum(high - low for low, high, _ in regions)
    hits = mtx_scan(pid)
    if as_json:
        print(json.dumps({"pid": pid, "regions": len(regions), "hits": hits}, indent=2))
        return 0
    print(f"pid {pid}: {len(regions)} writable regions, {total / 1048576:.0f} MB")
    print(f"{len(hits)} object(s) carrying {TAG!r} at +{OSM_TAG_OFFSET:#x}, 8-aligned")
    for hit in hits:
        print(f"  osm={hit['osm']:#x} session={hit['session']:#x}  {hit['verdict']}")
        print(f"      region {hit['region']}")
    if not hits:
        print("  -- none. The OSM either does not exist yet this run (the menu has never been")
        print("     opened) or does not carry the tag where this expects it.")
    return 0


def pointers_report(pid: int, target: int) -> int:
    found = find_pointers_to(pid, target)
    print(f"pid {pid}: {len(found)} pointer(s) to {target:#x}")
    for hit in found:
        print(
            f"  at {hit['at']:#x}  (would be OSM {hit['as_osm']:#x} "
            f"if this is +{NEXT_OBJECT_OFFSET:#x})  {hit['region']}"
        )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--pid", type=int, default=None)
    parser.add_argument("--verbose", action="store_true", help="say why each tag hit was rejected")
    parser.add_argument("--mtx-verdict", action="store_true",
                        help="judge each tag hit's session by its std::mutex shape instead")
    parser.add_argument("--json", action="store_true", help="--mtx-verdict as JSON")
    parser.add_argument("--pointers-to", help="hex address; report every 8-aligned qword in the process holding it")
    parser.add_argument("--process", default="eldenring.exe",
                        help="--mtx-verdict/--pointers-to: the process, by exact comm, when --pid is not given")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()

    if args.selftest:
        return selftest()

    if args.mtx_verdict or args.pointers_to:
        pid = args.pid or (er_run_lib.pids_by_comm(args.process) or [None])[0]
        if pid is None:
            print(f"no {args.process} running", file=sys.stderr)
            return 1
        if args.pointers_to:
            return pointers_report(pid, int(args.pointers_to, 16))
        return mtx_report(pid, args.json)

    pid = args.pid or find_game_pid()
    if pid is None:
        print("no eldenring.exe found", file=sys.stderr)
        return 2
    print(f"scanning eldenring.exe pid {pid}")
    return scan(pid, args.verbose)


if __name__ == "__main__":
    raise SystemExit(main())
