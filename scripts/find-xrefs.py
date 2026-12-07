#!/usr/bin/env python3
"""Find references to target VAs in a flat de-Arxan'd ELDEN RING image, by byte scan.

The image is flat (file offset == RVA, VA = 0x140000000 + offset), so every scan below is a byte
search with no instruction map. Each hit is a candidate a disassembly confirms; a `0xE8` byte in
an immediate decodes as a call here too, which over-counts uniformly across targets.

Default: `E8`/`E9` rel32 call/jmp sites and absolute 8-byte little-endian pointer occurrences
(vtable slots, function-pointer tables) for every target.

    python3 scripts/find-xrefs.py 0x1426551f0 0x142a96528
    python3 scripts/find-xrefs.py --calls-only 0x1426551f0     # direct `e8` callers only
    python3 scripts/find-xrefs.py --riprel 0x143d709a8          # lea/mov/cmp r,[rip+disp32]
    python3 scripts/find-xrefs.py --stores-only 0x143d709a8     # REX mov [rip+disp32], r/imm
    python3 scripts/find-xrefs.py --image eldenring-deobf.bin 0x140d10370   # another build
    python3 scripts/find-xrefs.py --selftest

`--riprel` brute-forces every ModRM byte with mod=00 rm=101 and accepts a disp32 whose target is
the VA when the instruction ends 0, 1, 2 or 4 bytes after it (no immediate, imm8, imm16, imm32).
`--stores-only` matches `REX 89 /r`, `REX 88 /r` (7-byte forms) and `REX C7 /0 imm32` (11 bytes).

The image is `scripts/er_game_image.py`'s 2.7.2.0 image (`$ER_DEOBF_BIN_1172`, else
`eldenring-deobf-1.17.2.bin` beside this checkout or above it) unless `--image` names another; a
relative `--image` name is looked up the same way. The image read is printed with the results.
"""
import argparse
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_game_image  # noqa: E402 - repo-local, and the sys.path line above is what makes it work

BASE = er_game_image.BASE
MASK64 = 0xFFFFFFFFFFFFFFFF
#: ModRM bytes with mod=00 rm=101 (RIP-relative), for every reg field.
RIPREL = frozenset({0x05, 0x0D, 0x15, 0x1D, 0x25, 0x2D, 0x35, 0x3D})
#: The store scan's set, which leaves out reg=4.
STORE_RIPREL = frozenset({0x05, 0x0D, 0x15, 0x1D, 0x2D, 0x35, 0x3D})
STORE_REX = frozenset({0x48, 0x49, 0x4C, 0x4D, 0x40, 0x41, 0x44, 0x45})


def resolve(image):
    """The image to read: `--image` (as given, else by name beside the checkout), or 2.7.2.0's."""
    if image is None:
        found = er_game_image.image_path()
        if found is None:
            raise SystemExit(er_game_image.missing_reason())
        return found
    path = Path(image)
    if path.is_file():
        return path
    for directory in (er_game_image.REPO, *er_game_image.REPO.parents):
        if (directory / path.name).is_file():
            return directory / path.name
    raise SystemExit(f"no image {image}")


def rel32_sites(data, targets, opcodes=(0xE8, 0xE9)):
    """`{target: [(site_va, 'call'|'jmp')]}` for every rel32 branch byte landing on a target."""
    wanted = set(targets)
    hits = {t: [] for t in targets}
    n = len(data)
    for op in opcodes:
        kind = "call" if op == 0xE8 else "jmp"
        pos = data.find(op)
        while 0 <= pos and pos + 5 <= n:
            disp = int.from_bytes(data[pos + 1 : pos + 5], "little", signed=True)
            tgt = (BASE + pos + 5 + disp) & MASK64
            if tgt in wanted:
                hits[tgt].append((BASE + pos, kind))
            pos = data.find(op, pos + 1)
    for t in hits:
        hits[t].sort()
    return hits


def pointer_sites(data, target):
    """Every offset (as a VA) holding `target` as a little-endian qword."""
    needle, out = target.to_bytes(8, "little"), []
    j = data.find(needle)
    while j >= 0:
        out.append(BASE + j)
        j = data.find(needle, j + 1)
    return out


def riprel_sites(data, target):
    """`(modrm_offset, trailing_bytes)` for every RIP-relative disp32 that lands on `target`."""
    hits = []
    for modrm_pos in range(len(data) - 6):
        if data[modrm_pos] not in RIPREL:
            continue
        disp = struct.unpack_from("<i", data, modrm_pos + 1)[0]
        for trail in (0, 1, 2, 4):
            if (BASE + modrm_pos + 5 + trail + disp) & MASK64 == target:
                hits.append((modrm_pos, trail))
                break
    return hits


def store_sites(data, target):
    """`(store_va, kind)` for every REX-prefixed RIP-relative `mov` store to `target`."""
    hits = []
    for i in range(1, len(data) - 7):
        if data[i - 1] not in STORE_REX:
            continue
        op = data[i]
        if op not in (0x89, 0x88, 0xC7) or data[i + 1] not in STORE_RIPREL:
            continue
        # REX + opcode + ModRM + disp32 is 7 bytes; `C7 /0` adds an imm32, so 11. (The deleted
        # store-scan-deobf.py used 10, which aimed every `mov_imm` one byte low.)
        length, kind = {0x89: (7, "mov_r64"), 0x88: (7, "mov_r8"), 0xC7: (11, "mov_imm")}[op]
        disp = struct.unpack_from("<i", data, i + 2)[0]
        if (BASE + (i - 1) + length + disp) & MASK64 == target:
            hits.append((BASE + (i - 1), kind))
    return hits


def capped(items, limit):
    return items if limit <= 0 else items[:limit]


def report(data, targets, mode, limit, out=sys.stdout):
    """Print the scan for `mode`; returns how many hits were found across all targets."""
    total = 0
    if mode in ("default", "calls"):
        rel = rel32_sites(data, targets, (0xE8,) if mode == "calls" else (0xE8, 0xE9))
    for t in targets:
        if mode == "calls":
            sites = rel[t]
            total += len(sites)
            print(f"target 0x{t:x}: {len(sites)} direct `e8` caller(s)", file=out)
            for va, _kind in capped(sites, limit):
                print(f"  call at 0x{va:x}", file=out)
        elif mode == "riprel":
            sites = riprel_sites(data, t)
            total += len(sites)
            print(f"# RIP-relative refs -> 0x{t:x}: {len(sites)}", file=out)
            for modrm_pos, trail in capped(sites, limit):
                ctx = data[max(0, modrm_pos - 4) : modrm_pos]
                print(f"  modrm@0x{BASE + modrm_pos:x} trail={trail} prefix_bytes={ctx.hex()}", file=out)
        elif mode == "stores":
            sites = store_sites(data, t)
            total += len(sites)
            print(f"# RIP-relative stores -> 0x{t:x}: {len(sites)}", file=out)
            for va, kind in capped(sites, limit):
                print(f"  0x{va:x}  {kind}", file=out)
        else:
            ptrs = pointer_sites(data, t)
            total += len(rel[t]) + len(ptrs)
            print(f"target 0x{t:x}: {len(rel[t])} rel32 xref(s)", file=out)
            for va, kind in capped(rel[t], limit):
                print(f"  {kind} from 0x{va:x}", file=out)
            print(f"target 0x{t:x}: {len(ptrs)} absolute-pointer ref(s)", file=out)
            for va in capped(ptrs, limit):
                print(f"  ptr @ 0x{va:x}", file=out)
    return total


def selftest():
    """Synthetic image: one of each reference shape, and a decoy for each, at known offsets."""
    import io

    data = bytearray(0x200)
    target = BASE + 0x100
    # call rel32 at 0x10 -> 0x100; jmp rel32 at 0x20 -> 0x100; decoy call at 0x30 -> 0x104.
    data[0x10] = 0xE8
    struct.pack_into("<i", data, 0x11, 0x100 - 0x15)
    data[0x20] = 0xE9
    struct.pack_into("<i", data, 0x21, 0x100 - 0x25)
    data[0x30] = 0xE8
    struct.pack_into("<i", data, 0x31, 0x104 - 0x35)
    # qword pointer at 0x40.
    struct.pack_into("<Q", data, 0x40, target)
    # mov rax, [rip+d] at 0x50 (48 8b 05 d32): modrm at 0x52, insn ends 0x57.
    data[0x50:0x53] = b"\x48\x8b\x05"
    struct.pack_into("<i", data, 0x53, 0x100 - 0x57)
    # mov [rip+d], rcx at 0x60 (48 89 0d d32): a store, and a RIP-relative ref.
    data[0x60:0x63] = b"\x48\x89\x0d"
    struct.pack_into("<i", data, 0x63, 0x100 - 0x67)
    # mov qword [rip+d], imm32 at 0x70 (48 c7 05 d32 imm32): 11 bytes, RIP = 0x7b.
    data[0x70:0x73] = b"\x48\xc7\x05"
    struct.pack_into("<i", data, 0x73, 0x100 - 0x7B)
    data = bytes(data)
    failures = []

    def check(name, got, want):
        if got != want:
            failures.append(f"{name}: got {got!r}, want {want!r}")

    rel = rel32_sites(data, [target])
    check("rel32 finds the call and the jmp, not the decoy", rel[target],
          [(BASE + 0x10, "call"), (BASE + 0x20, "jmp")])
    check("--calls-only drops the jmp", rel32_sites(data, [target], (0xE8,))[target],
          [(BASE + 0x10, "call")])
    check("qword pointer", pointer_sites(data, target), [BASE + 0x40])
    rip = riprel_sites(data, target)
    check("riprel load, store and imm store", [(m, t) for m, t in rip],
          [(0x52, 0), (0x62, 0), (0x72, 4)])
    check("stores", store_sites(data, target),
          [(BASE + 0x60, "mov_r64"), (BASE + 0x70, "mov_imm")])
    sink = io.StringIO()
    check("--calls-only counts", report(data, [target], "calls", 0, sink), 1)
    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("targets", nargs="*", help="target VAs (hex)")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--calls-only", action="store_true", help="only direct `e8` call sites")
    mode.add_argument("--riprel", action="store_true", help="RIP-relative disp32 references")
    mode.add_argument("--stores-only", action="store_true", help="RIP-relative mov stores")
    ap.add_argument("--image", "--img", dest="image", help="flat image (default: the 2.7.2.0 one)")
    ap.add_argument("--max", type=int, default=0, help="cap sites printed per category (0 = all)")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args()
    if args.selftest:
        return selftest()
    if not args.targets:
        ap.error("give at least one target VA")
    targets = [int(a, 16) for a in args.targets]
    image = resolve(args.image)
    data = image.read_bytes()
    print(f"# img: {image}")
    mode_name = ("calls" if args.calls_only else "riprel" if args.riprel
                 else "stores" if args.stores_only else "default")
    found = report(data, targets, mode_name, args.max)
    # A caller scan that finds nothing is the answer "reached only indirectly", and says so.
    if args.calls_only and not found:
        print("no direct `e8` callers: the target may be reached only through a vtable or `ff15`, "
              "or be a jump thunk")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
