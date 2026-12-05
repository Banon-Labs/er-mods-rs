#!/usr/bin/env python3
"""Print the UTF-16 literal each RIP-relative `lea` inside a function points at.

Why this is evidence
--------------------
A masked whole-body signature has to wildcard RIP-relative displacements, because the data those
`lea`s point at moved when the image was relaid out. That is exactly the wrong thing to throw away
when the data is a STRING: `L"?WeaponName?"` occurs once in each image and is a property of the C++
source, not of the layout. Reading the displacement back and dereferencing it turns a wildcard into
the single strongest fact available about a non-virtual function -- the same class of evidence as
RTTI, for the same reason.

So: after a masked match pairs two addresses, run this on both and check the strings agree. If the
candidate's `lea` lands on a different literal, the match is an impostor no matter how many
instructions verified.

Usage
    python3 scripts/riprel-string-targets.py 0x140d11470                  # 2.7.2.0
    python3 scripts/riprel-string-targets.py 1162:0x140d0fda0 1170:0x140d11470
    python3 scripts/riprel-string-targets.py --selftest

A bare VA, or `1172:VA`, reads the 2.7.2.0 image `scripts/er_game_image.py` locates. `1162:` reads
`eldenring-deobf.bin` and `1170:` reads `eldenring-deobf-1.17.bin` (`$ER_DEOBF_1162` /
`$ER_DEOBF_1170`, else that name beside this checkout or above it). The body decoded is the
function's extent from `scripts/function_extent.py` (`.pdata` with chained chunks merged, else
the enclosing declared function, else a decoded leaf end); an address with no extent is refused
rather than read over a guessed window. capstone provisions itself through `uv run --with capstone`.
"""

import os
import struct
import sys
from pathlib import Path

try:
    from capstone import CS_ARCH_X86, CS_MODE_64, CS_OP_MEM, Cs, x86_const
except ImportError:  # provision capstone ephemerally, as the repo's other tools do
    if os.environ.get("_RST_BOOT") == "1":
        raise SystemExit("capstone unavailable even under `uv run --with capstone`")
    os.environ["_RST_BOOT"] = "1"
    os.execvp("uv", ["uv", "run", "--with", "capstone", "python3", *sys.argv])

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_game_image  # noqa: E402 - repo-local, and the sys.path line above is what makes it work
import function_extent  # noqa: E402 - same

BASE = er_game_image.BASE
OLDER = {"1162": ("ER_DEOBF_1162", "eldenring-deobf.bin"), "1170": ("ER_DEOBF_1170", "eldenring-deobf-1.17.bin")}


def image_for(build):
    if build == "1172":
        path = er_game_image.image_path()
        if path is None:
            raise SystemExit(er_game_image.missing_reason())
        return path
    if build not in OLDER:
        raise SystemExit(f"unknown build {build!r}: 1172, 1162 or 1170")
    env, name = OLDER[build]
    if os.environ.get(env):
        return Path(os.environ[env])
    for directory in (er_game_image.REPO, *er_game_image.REPO.parents):
        if (directory / name).is_file():
            return directory / name
    raise SystemExit(f"{name} is absent from {er_game_image.REPO} and every directory above it (set ${env})")


def read_utf16(data, rva, limit=120):
    out = []
    for step in range(limit):
        offset = rva + step * 2
        if offset + 2 > len(data):
            break
        unit = struct.unpack_from("<H", data, offset)[0]
        if unit == 0:
            break
        out.append(chr(unit))
    return "".join(out)


def read_ascii(data, rva, limit=120):
    out = []
    for step in range(limit):
        if rva + step >= len(data):
            break
        byte = data[rva + step]
        if byte == 0:
            break
        if byte < 0x20 or byte > 0x7E:
            return None
        out.append(chr(byte))
    return "".join(out)


def string_targets(machine, data, va):
    """`(end_rva, [(offset_in_fn, insn text, target, rendered)])`, or `(None, [])` with no extent."""
    rva = va - BASE
    end = function_extent.body_end(data, va)
    if end is None:
        return None, []
    rows = []
    for insn in machine.disasm(data[rva:end], va):
        riprel = any(
            operand.type == CS_OP_MEM and operand.mem.base == x86_const.X86_REG_RIP
            for operand in insn.operands
        )
        if not riprel:
            continue
        target = insn.address + insn.size + insn.disp
        trva = target - BASE
        wide = read_utf16(data, trva)
        narrow = read_ascii(data, trva)
        rendered = f'L"{wide}"' if wide else (f'"{narrow}"' if narrow else "<not a string>")
        rows.append((insn.address - va, f"{insn.mnemonic} {insn.op_str}", target, rendered))
    return end, rows


def selftest(machine):
    """A synthetic flat image: one `.pdata` function whose `lea`s point at a UTF-16 string and at zeros."""
    image = bytearray(0x3000)
    pe = 0x80
    struct.pack_into("<I", image, 0x3C, pe)
    image[pe:pe + 4] = b"PE\0\0"
    struct.pack_into("<H", image, pe + 6, 1)          # one section
    struct.pack_into("<H", image, pe + 20, 0xF0)      # optional header size
    struct.pack_into("<H", image, pe + 24, 0x20B)     # PE32+
    struct.pack_into("<II", image, pe + 24 + 112 + 3 * 8, 0x2000, 12)   # exception directory
    section = pe + 24 + 0xF0
    image[section:section + 8] = b".text\0\0\0"
    struct.pack_into("<IIII", image, section + 8, 0x2000, 0x1000, 0x2000, 0x1000)
    struct.pack_into("<I", image, section + 36, 0x60000020)       # code, executable
    # 0x1000: lea rcx,[rip+d] -> 0x1800 ; lea rdx,[rip+d] -> 0x1900 ; ret   (.pdata 0x1000..0x100f)
    image[0x1000:0x1003] = b"\x48\x8d\x0d"
    struct.pack_into("<i", image, 0x1003, 0x1800 - 0x1007)
    image[0x1007:0x100a] = b"\x48\x8d\x15"
    struct.pack_into("<i", image, 0x100A, 0x1900 - 0x100E)
    image[0x100E] = 0xC3
    struct.pack_into("<III", image, 0x2000, 0x1000, 0x100F, 0)
    image[0x1800:0x1808] = "Hi!".encode("utf-16-le") + b"\0\0"
    # 0x1900 stays zero: a target that is not a string.
    end, rows = string_targets(machine, bytes(image), BASE + 0x1000)
    failures = []
    if end != 0x100F:
        failures.append(f"extent end {end!r}")
    if [r[3] for r in rows] != ['L"Hi!"', "<not a string>"]:
        failures.append(f"strings {[r[3] for r in rows]!r}")
    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def main(argv):
    machine = Cs(CS_ARCH_X86, CS_MODE_64)
    machine.detail = True
    if argv == ["--selftest"]:
        return selftest(machine)
    if not argv:
        sys.exit(__doc__)
    for spec in argv:
        build, _, text = spec.rpartition(":")
        build = build or "1172"
        va = int(text, 0)
        data = image_for(build).read_bytes()
        end, rows = string_targets(machine, data, va)
        if end is None:
            print(f"{build} {va:#x}: no function extent (not code, or no .pdata and no decodable leaf end)")
            continue
        print(f"{build} {va:#x} .. {BASE + end:#x}")
        for offset_in_fn, text_insn, target, rendered in rows:
            print(f"    +{offset_in_fn:#06x}  {text_insn}   -> {target:#x}  {rendered}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
