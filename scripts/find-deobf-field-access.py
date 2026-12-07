#!/usr/bin/env python3
"""Enumerate every instruction in the deobf image that touches one struct displacement.

The question this answers is the one every entry in a `layout.rs` rests on: *who writes this
field?* A named constant is only as good as the claim that nothing else moves the value, and that
claim is a whole-image enumeration -- not a sample.

Why not `find-deobf-bytes.py`: that tool takes a fixed byte pattern, so it can only ask about one
instruction encoding at a time. A single `mov` to `[rax+0x1a0]` and the same store to
`[r11+0x1a0]` differ in the REX prefix, and an SIB-form base differs again -- so a pattern scan
either misses forms or drowns in them. This decodes the ModRM/SIB itself, so one run covers every
base register, every prefix and every operand size. It also does not silently truncate: it prints
what it found, all of it.

    python3 scripts/find-deobf-field-access.py 0x1a0
    python3 scripts/find-deobf-field-access.py 0x340 --range 0x1403f0000-0x140480000
    python3 scripts/find-deobf-field-access.py 0x468 --stores-only
    python3 scripts/find-deobf-field-access.py 0x258,0x2d4 --range 0x1403b0000-0x1403c0000

Two more engines, both capstone (provisioned through `uv run --with capstone` when it is not
importable), for questions the byte scan cannot ask:

    python3 scripts/find-deobf-field-access.py 0x15f --covering          # wider loads reaching it
    python3 scripts/find-deobf-field-access.py 0x1c8 --imm 0x40,0xbf --range 0x1403f0000-0x140480000
    python3 scripts/find-deobf-field-access.py 0x538 --size 1 --range 0x1403f0000-0x140480000
    python3 scripts/find-deobf-field-access.py 0x258,0x2d4 --base-reg rbx --skip-frame --range 0x1403f0000-0x140480000
    python3 scripts/find-deobf-field-access.py 0x258 --sweep --range 0x1403f0000-0x140480000     # every instruction
    python3 scripts/find-deobf-field-access.py --selftest

* `--covering` (was find-deobf-covering-loads.py): every instruction whose memory operand starts
  at a displacement in [N-15, N] and whose width reaches byte N -- `mov eax, [rcx+0x15c]` reads
  byte 0x15f too, and never shows up as an exact-displacement hit. Plain stores are skipped, and
  each hit is printed with the next `--follow` instructions so the consumer of the loaded bits is
  visible. Each decode stops at the function's end (`function_extent.body_end`); an address with
  no known extent is skipped, not guessed.
* The sweep (`--sweep`, implied by `--imm`, `--size`, `--base-reg` and `--skip-frame`; was
  scan-field-access.py and scan-struct-field-access.py) linearly decodes `--range` (default: the
  whole image past the headers) with capstone's skipdata, so an undecodable byte costs one byte
  rather than the rest of the window, and keeps every instruction with a register-based memory
  operand at one of the displacements, whatever its opcode. `--imm` requires the instruction's
  immediate (low byte) to be one of the list, `--size` the memory operand's width in bytes,
  `--base-reg` its base register, and `--skip-frame` drops `rbp`/`rsp` bases (stack frames, never a
  heap struct). A whole-image sweep in Python takes minutes; give it a `--range`. A linear sweep
  can fall out of step on data or leftover bytes inside `.text` and step over real instructions:
  measured 2026-12-05, `0x1a0 --sweep --range 0x1403f0000-0x140480000` lists 53 instructions while
  the byte scan finds 63 there (`mov [rbp+0x1a0], eax` at 0x140409379 is one it misses).
* `--anchored` (was find-struct-field-refs.py) cannot fall out of step: for every occurrence of
  the displacement as four bytes it decodes one instruction at each of the 12 starts before it and
  keeps those whose memory operand carries it, any opcode, rip-relative and frame bases included.
  It keeps every start that decodes, so a real instruction and a shorter decode of its own tail
  (`44 0f 11 83 ...` and `0f 11 83 ...`) both appear; read the bytes it prints. disp32 only.

The image is flat (file offset == RVA, base 0x140000000): `scripts/er_game_image.py`'s 2.7.2.0
image (`$ER_DEOBF_BIN_1172`, else `eldenring-deobf-1.17.2.bin` beside this checkout or above it)
unless `--image` names another (`eldenring-deobf.bin` is 1.16.2, the named dump's build). A
relative `--image` name that does not exist from the current directory is looked up beside the
checkout and each directory above it, since a linked worktree has no copy of the gitignored images.

**A displacement is not a struct.** Every hit is "some instruction uses displacement N off some
register", and most large structs have something at any given offset -- a 0x1a0 scan finds
`ChrCtrl.lockOnTagOffset` and several dozen unrelated fields in the same breath. Narrow with
`--range` to the code that owns the struct, then confirm each survivor by name in Ghidra. This
tool bounds the search; it does not conclude it.
"""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_game_image  # noqa: E402 - repo-local, and the sys.path line above is what makes it work

BASE = er_game_image.BASE
#: The sweep's default start: past the PE headers, where `.text` begins.
SWEEP_START = 0x1000
FRAME_BASES = ("rbp", "rsp")


def resolve_image(name: str | None) -> Path:
    """`name` as given if it exists, else by name beside the checkout or above it; the 2.7.2.0
    image when `name` is None."""
    if name is None:
        found = er_game_image.image_path()
        if found is None:
            raise SystemExit(f"missing image: {er_game_image.missing_reason()}")
        return found
    path = Path(name)
    if path.is_file():
        return path
    for directory in (er_game_image.REPO, *er_game_image.REPO.parents):
        if (directory / path.name).is_file():
            return directory / path.name
    raise SystemExit(f"missing image: {name}")


def capstone_or_reexec():
    """capstone, re-running this script under `uv run --with capstone` when it is not importable."""
    try:
        import capstone
    except ImportError:
        if os.environ.get("_FDFA_BOOT") == "1":
            raise SystemExit("capstone unavailable even under `uv run --with capstone`")
        os.environ["_FDFA_BOOT"] = "1"
        os.execvp("uv", ["uv", "run", "--with", "capstone", "python3", os.path.abspath(__file__),
                         *sys.argv[1:]])
    return capstone

# Opcodes that reach memory through a ModRM byte, as (opcode bytes, mnemonic, writes-memory).
# Deliberately not exhaustive over the whole ISA: this is the set that moves a struct field --
# integer and SSE loads and stores, plus the arithmetic forms that read one in place.
OPCODES: list[tuple[bytes, str, bool]] = [
    (b"\x88", "MOV byte store", True),
    (b"\x89", "MOV store", True),
    (b"\x8a", "MOV byte load", False),
    (b"\x8b", "MOV load", False),
    (b"\xc6", "MOV byte imm store", True),
    (b"\xc7", "MOV imm store", True),
    (b"\x0f\x10", "MOVUPS load", False),
    (b"\x0f\x11", "MOVUPS store", True),
    (b"\x0f\x28", "MOVAPS load", False),
    (b"\x0f\x29", "MOVAPS store", True),
    (b"\x0f\x12", "MOVLPS load", False),
    (b"\x0f\x13", "MOVLPS store", True),
    (b"\x0f\x16", "MOVHPS load", False),
    (b"\x0f\x17", "MOVHPS store", True),
    (b"\x0f\x58", "ADDPS", False),
    (b"\x0f\x5c", "SUBPS", False),
    (b"\x0f\x59", "MULPS", False),
    (b"\x0f\x2e", "UCOMISS", False),
    (b"\x0f\x2f", "COMISS", False),
    (b"\x0f\xb6", "MOVZX byte", False),
    (b"\x0f\xb7", "MOVZX word", False),
    (b"\x0f\xbe", "MOVSX byte", False),
    (b"\x0f\xbf", "MOVSX word", False),
    (b"\x84", "TEST byte", False),
    (b"\x85", "TEST", False),
    (b"\x38", "CMP byte", False),
    (b"\x39", "CMP", False),
    (b"\x80", "grp1 byte imm", False),
    (b"\x81", "grp1 imm32", False),
    (b"\x83", "grp1 imm8", False),
    # `test byte [reg+N], imm8` is how MSVC reads a param bitfield; without these two a scan
    # for a bitfield byte misses most of its readers.
    (b"\xf6", "grp3 byte (TEST imm8)", False),
    (b"\xf7", "grp3 (TEST imm32)", False),
    # Register-destination ALU forms that read a field in place: a bitfield mask is often
    # `and al, [reg+N]` rather than a `movzx` first.
    (b"\x02", "ADD byte load", False),
    (b"\x03", "ADD load", False),
    (b"\x0a", "OR byte load", False),
    (b"\x0b", "OR load", False),
    (b"\x22", "AND byte load", False),
    (b"\x23", "AND load", False),
    (b"\x2a", "SUB byte load", False),
    (b"\x2b", "SUB load", False),
    (b"\x32", "XOR byte load", False),
    (b"\x33", "XOR load", False),
    (b"\x3a", "CMP byte load", False),
    (b"\x3b", "CMP load", False),
    (b"\x8d", "LEA", False),
]

# Same table for the mandatory-prefix SSE forms. The prefix is part of the opcode.
PREFIXED: list[tuple[bytes, str, bool]] = [
    (b"\xf3\x0f\x10", "MOVSS load", False),
    (b"\xf3\x0f\x11", "MOVSS store", True),
    (b"\xf2\x0f\x10", "MOVSD load", False),
    (b"\xf2\x0f\x11", "MOVSD store", True),
    (b"\x66\x0f\x10", "MOVUPD load", False),
    (b"\x66\x0f\x11", "MOVUPD store", True),
    (b"\x66\x0f\x28", "MOVAPD load", False),
    (b"\x66\x0f\x29", "MOVAPD store", True),
    (b"\x66\x0f\x6f", "MOVDQA load", False),
    (b"\x66\x0f\x7f", "MOVDQA store", True),
    (b"\xf3\x0f\x58", "ADDSS", False),
    (b"\xf3\x0f\x5c", "SUBSS", False),
    (b"\xf3\x0f\x59", "MULSS", False),
    (b"\xf3\x0f\x6f", "MOVDQU load", False),
    (b"\xf3\x0f\x7f", "MOVDQU store", True),
]


def displacement_bytes(disp: int) -> tuple[bytes, int]:
    """The encoded displacement and the ModRM `mod` value that carries it.

    `mod=01` is a signed byte, so only -128..127 encode that way; anything else is `mod=10`,
    four bytes little-endian. Getting this wrong is how a scan misses every access to a field
    below 0x80 -- they are encoded in one byte, not four.
    """
    if -0x80 <= disp <= 0x7F:
        return (disp & 0xFF).to_bytes(1, "little"), 0x40
    return (disp & 0xFFFFFFFF).to_bytes(4, "little"), 0x80


def scan(data: bytes, disp: int, stores_only: bool) -> list[tuple[int, str]]:
    """Every `(file offset, mnemonic)` whose memory operand is `[reg + disp]`."""
    encoded, mod = displacement_bytes(disp)
    hits: list[tuple[int, str]] = []
    for table in (PREFIXED, OPCODES):
        for opcode, mnemonic, writes in table:
            if stores_only and not writes:
                continue
            start = 0
            while True:
                at = data.find(opcode, start)
                if at < 0:
                    break
                start = at + 1
                modrm_at = at + len(opcode)
                if modrm_at >= len(data):
                    continue
                modrm = data[modrm_at]
                if modrm & 0xC0 != mod:
                    continue
                # rm == 4 means an SIB byte follows before the displacement; rm == 5 with a
                # non-zero mod is an ordinary [rbp+disp], not rip-relative (that is mod == 0).
                after = modrm_at + 1 + (1 if modrm & 7 == 4 else 0)
                if data[after : after + len(encoded)] != encoded:
                    continue
                hits.append((at, mnemonic))
    hits.sort()
    return hits


def covering(capstone, data: bytes, target: int, follow: int) -> list[tuple[int, str]]:
    """`(file offset, listing)` for every non-store instruction whose memory operand starts in
    [target-15, target] and is wide enough to reach `target`, with `follow` instructions after."""
    import function_extent  # noqa: PLC0415 - needs capstone only once a decode is asked for
    from capstone import x86  # noqa: PLC0415

    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    md.detail = True
    found: dict[int, str] = {}
    for disp in range(max(0, target - 15), target + 1):
        # One-byte displacements encode as mod=01; everything above 0x7f is four bytes.
        enc = disp.to_bytes(1 if disp < 0x80 else 4, "little")
        start = 0
        while True:
            at = data.find(enc, start)
            if at < 0:
                break
            start = at + 1
            for back in range(2, 9):
                s = at - back
                if s < 0 or s in found:
                    continue
                # Stop at the function's last byte; an unknown extent is a refusal, not a guess.
                stop = function_extent.body_end(data, BASE + s)
                if stop is None or stop <= s:
                    continue
                insns = list(md.disasm(data[s:stop], BASE + s, follow + 1))
                if not insns:
                    continue
                first = insns[0]
                # The displacement must sit inside this instruction, after the opcode.
                if not (first.address < BASE + at < first.address + first.size):
                    continue
                hit = any(
                    op.type == x86.X86_OP_MEM
                    and op.mem.base not in (0, x86.X86_REG_RIP)
                    and op.mem.disp == disp
                    and disp + op.size > target
                    for op in first.operands
                )
                if not hit:
                    continue
                if first.mnemonic.startswith("mov") and first.operands[0].type == x86.X86_OP_MEM:
                    continue
                found[s] = " | ".join(f"{i.mnemonic} {i.op_str}" for i in insns)
                break
    return sorted(found.items())


def sweep(capstone, data: bytes, lo: int, hi: int, disps: set[int], imms=None, size=0,
          base_reg=None, skip_frame=False) -> list[tuple[int, str]]:
    """`(va, text)` for every decoded instruction in file offsets [lo, hi) with a register-based
    memory operand at one of `disps` that passes the filters."""
    from capstone.x86 import X86_OP_IMM, X86_OP_MEM  # noqa: PLC0415

    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    md.detail = True
    # A flat image carries no instruction map, and capstone stops at the first undecodable byte
    # rather than resynchronising -- which silently returns "no accesses" for a field that is
    # accessed. `skipdata` emits a one-byte filler for the bad byte and carries on.
    md.skipdata = True
    hits = []
    for insn in md.disasm(data[lo:hi], BASE + lo):
        # A `skipdata` filler carries no operands and raises on access rather than answering.
        if insn.id == 0:
            continue
        matched = False
        imm = None
        for op in insn.operands:
            if op.type == X86_OP_IMM:
                imm = op.imm
            if op.type != X86_OP_MEM or op.mem.base == 0 or op.mem.disp not in disps:
                continue
            base = insn.reg_name(op.mem.base)
            if skip_frame and base in FRAME_BASES:
                continue
            if base_reg and base != base_reg:
                continue
            if size and op.size != size:
                continue
            matched = True
        if not matched:
            continue
        if imms is not None and (imm is None or (imm & 0xFF) not in imms):
            continue
        hits.append((insn.address, f"{insn.mnemonic} {insn.op_str}"))
    return hits


#: `--anchored`: a disp32 starts at most 11 bytes into an instruction (prefixes, REX, opcode, ModRM
#: and SIB still leave it before any immediate), and no instruction is longer than 15 bytes.
MAX_BYTES_BEFORE_DISP = 12
MAX_INSN_LEN = 16


def anchored(capstone, data: bytes, disp: int) -> dict[int, tuple[str, str, str]]:
    """`{va: (mnemonic, operands, hex bytes)}` for every single instruction that decodes, starting
    up to 12 bytes before an occurrence of `disp` as 4 little-endian bytes, to cover it and to
    carry it as a memory displacement. Every start that does is kept, so a real instruction and a
    shorter suffix decode of it both appear; the sweep cannot lose sync because nothing is swept."""
    decoder = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    decoder.detail = True
    needle = disp.to_bytes(4, "little")
    hits: dict[int, tuple[str, str, str]] = {}
    pos = 0
    while True:
        found = data.find(needle, pos)
        if found < 0:
            break
        pos = found + 1
        for back in range(1, MAX_BYTES_BEFORE_DISP + 1):
            start = found - back
            if start < 0:
                continue
            for insn in decoder.disasm(data[start : start + MAX_INSN_LEN], BASE + start, count=1):
                if insn.size <= back:
                    continue
                if any(op.type == capstone.x86.X86_OP_MEM and op.mem.disp == disp for op in insn.operands):
                    hits.setdefault(BASE + start, (insn.mnemonic, insn.op_str,
                                                   data[start : start + insn.size].hex()))
    return hits


def selftest() -> int:
    """Synthetic bytes for the byte scan (no capstone), then the three capstone engines."""
    failures = []

    def check(name, got, want):
        if got != want:
            failures.append(f"{name}: got {got!r}, want {want!r}")

    # mov [rax+0x1a0], ecx ; mov eax, [r11+0x1a0] (REX) ; mov eax, [rcx+0x20] (disp8) ;
    # test byte [rcx+0x1a0], 1 ; lea rdx, [rbp+0x1a0]
    code = bytes.fromhex("8988a0010000" "418b83a0010000" "8b4120" "f681a001000001" "488d95a0010000")
    check("byte scan: every form at 0x1a0", [m for _o, m in scan(code, 0x1A0, False)],
          ["MOV store", "MOV load", "grp3 byte (TEST imm8)", "LEA"])
    check("byte scan: stores only", [m for _o, m in scan(code, 0x1A0, True)], ["MOV store"])
    check("byte scan: a disp8 field", [o for o, _m in scan(code, 0x20, False)], [0xD])

    capstone = capstone_or_reexec()
    got = sweep(capstone, code, 0, len(code), {0x1A0})
    check("sweep: every register-based 0x1a0 access", [t for _a, t in got], [
        "mov dword ptr [rax + 0x1a0], ecx", "mov eax, dword ptr [r11 + 0x1a0]",
        "test byte ptr [rcx + 0x1a0], 1", "lea rdx, [rbp + 0x1a0]"])
    check("sweep --skip-frame drops [rbp+N]",
          len(sweep(capstone, code, 0, len(code), {0x1A0}, skip_frame=True)), 3)
    check("sweep --base-reg r11", [a - BASE for a, _t in sweep(capstone, code, 0, len(code), {0x1A0},
                                                               base_reg="r11")], [6])
    check("sweep --imm 1", [a - BASE for a, _t in sweep(capstone, code, 0, len(code), {0x1A0},
                                                        imms={1})], [0x10])
    check("sweep --size 1", [a - BASE for a, _t in sweep(capstone, code, 0, len(code), {0x1A0},
                                                         size=1)], [0x10])
    check("sweep: a comma list", len(sweep(capstone, code, 0, len(code), {0x1A0, 0x20})), 5)
    # An undecodable byte must not end the sweep.
    junk = b"\x06" + code
    check("sweep resynchronises past a bad byte",
          len(sweep(capstone, junk, 0, len(junk), {0x1A0})) >= 4, True)
    got = anchored(capstone, code, 0x1A0)
    check("anchored: every real start, REX form included", {0, 6, 0x10, 0x17} <= set(a - BASE for a in got), True)
    check("anchored: the disp8 field is not a disp32 hit", 0xD in {a - BASE for a in got}, False)

    path = er_game_image.image_path()
    if path is None:
        print(f"selftest: image half SKIPPED ({er_game_image.missing_reason()})")
    else:
        # mov eax, [rcx+0x15c] reads byte 0x15f; the 2026-12-05 run of the deleted
        # find-deobf-covering-loads.py found 36 such readers in 0x1403f0000-0x140480000.
        data = path.read_bytes()
        hits = [s for s, _t in covering(capstone, data, 0x15F, 5) if 0x3F0000 <= s < 0x480000]
        check("covering: wider readers of 0x15f in 0x1403f0000-0x140480000", len(hits), 36)
    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("displacement", nargs="?",
                        help="struct offset, e.g. 0x1a0, or a comma-separated list 0x258,0x2d4")
    parser.add_argument(
        "--range",
        dest="va_range",
        help="restrict to LO-HI virtual addresses, e.g. 0x1403f0000-0x140480000",
    )
    parser.add_argument(
        "--stores-only",
        action="store_true",
        help="only instructions that WRITE the field -- the 'who moves this value' question",
    )
    parser.add_argument("--covering", action="store_true",
                        help="wider non-store reads whose operand reaches the byte (one offset)")
    parser.add_argument("--follow", type=int, default=5, help="--covering: instructions shown after a hit")
    parser.add_argument("--sweep", action="store_true", help="capstone linear sweep of --range")
    parser.add_argument("--anchored", action="store_true",
                        help="capstone decode back from every disp32 occurrence, any opcode")
    parser.add_argument("--imm", help="sweep: comma-separated immediates (low byte) to require")
    parser.add_argument("--size", type=int, default=0, help="sweep: memory operand width in bytes")
    parser.add_argument("--base-reg", help="sweep: only this base register, e.g. rbx")
    parser.add_argument("--skip-frame", action="store_true", help="sweep: drop rbp/rsp bases")
    parser.add_argument("--image", default=None, help="flat image (default: the 2.7.2.0 one)")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()
    if args.selftest:
        return selftest()
    if not args.displacement:
        parser.error("give a displacement")
    image = resolve_image(args.image)

    disps = [int(text, 0) for text in args.displacement.split(",")]
    low, high = BASE, BASE + (1 << 32)
    if args.va_range:
        lo_text, _, hi_text = args.va_range.partition("-")
        if not hi_text:
            parser.error(f"--range wants LO-HI, got {args.va_range!r}")
        low, high = int(lo_text, 0), int(hi_text, 0)
    data = image.read_bytes()

    if args.covering:
        if len(disps) != 1:
            parser.error("--covering takes one byte offset")
        capstone = capstone_or_reexec()
        hits = [(s, t) for s, t in covering(capstone, data, disps[0], args.follow) if low <= s + BASE < high]
        print(f"byte {disps[0]:#x}: {len(hits)} reading instructions in {image}")
        for s, text in hits:
            print(f"  {s + BASE:#x}  {text}")
        return 0

    if args.anchored:
        capstone = capstone_or_reexec()
        for disp in disps:
            hits = {va: h for va, h in anchored(capstone, data, disp).items() if low <= va < high}
            print(f"image={image.name} displacement=0x{disp:x} instructions={len(hits)}")
            for va in sorted(hits):
                mnemonic, operands, raw = hits[va]
                print(f"  0x{va:x}  {mnemonic} {operands}   [{raw}]")
        return 0

    if args.sweep or args.imm or args.size or args.base_reg or args.skip_frame:
        capstone = capstone_or_reexec()
        lo = max(low - BASE, SWEEP_START) if args.va_range else SWEEP_START
        hi = min(high - BASE, len(data)) if args.va_range else len(data)
        imms = {int(x, 0) & 0xFF for x in args.imm.split(",")} if args.imm else None
        hits = sweep(capstone, data, lo, hi, set(disps), imms, args.size, args.base_reg, args.skip_frame)
        listed = ",".join(f"{d:#x}" for d in disps)
        print(f"displacement {listed}: {len(hits)} decoded accesses in {BASE + lo:#x}-{BASE + hi:#x} of {image}")
        for va, text in hits:
            print(f"  {va:#x}  {text}")
        return 0

    kind = "stores" if args.stores_only else "accesses"
    for disp in disps:
        hits = [(off, name) for off, name in scan(data, disp, args.stores_only) if low <= off + BASE < high]
        print(f"displacement {disp:#x}: {len(hits)} {kind} in {low:#x}-{high:#x} of {image}")
        for off, name in hits:
            print(f"  {off + BASE:#x}  {name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
