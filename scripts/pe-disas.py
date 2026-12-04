#!/usr/bin/env python3
"""Disassemble a VA window of any PE file, annotating RIP-relative operands.

Each RIP-relative operand is resolved to its target VA and labelled with the import it names
(`kernel32!CreateFileW`) or the ASCII / UTF-16 string it points at. `disas-ersc.py` reads any PE
too (`--dll`), but it prints no import names, and a third-party launcher's control flow is mostly
"which Win32 call is this".

    uv run --with capstone --with pefile python3 scripts/pe-disas.py <pe> <start_va> <end_va>
    uv run --with capstone --with pefile python3 scripts/pe-disas.py --xref <pe> <va> [<va>...]
    python3 scripts/pe-disas.py --selftest

`--xref` lists every instruction in executable sections whose RIP-relative operand or rel32
call/jmp target is one of the given VAs.

`capstone` and `pefile` are imported only when a PE is read, so `--help` and `--selftest` run
under a bare `python3`.
"""

from __future__ import annotations

import re
import struct
import sys
from types import SimpleNamespace


def load(path: str):
    import pefile

    pe = pefile.PE(path)
    base = pe.OPTIONAL_HEADER.ImageBase
    imports = {}
    for entry in getattr(pe, "DIRECTORY_ENTRY_IMPORT", []):
        dll = entry.dll.decode(errors="replace").lower().removesuffix(".dll")
        for imp in entry.imports:
            name = imp.name.decode() if imp.name else f"#{imp.ordinal}"
            imports[imp.address] = f"{dll}!{name}"
    return pe, base, pe.get_memory_mapped_image(), imports


def describe(target: int, base: int, image: bytes, imports: dict[int, str]) -> str:
    if target in imports:
        return imports[target]
    off = target - base
    if not 0 <= off < len(image):
        return ""
    raw = image[off : off + 80]
    ascii_run = raw.split(b"\0")[0]
    if len(ascii_run) >= 4 and all(32 <= c < 127 for c in ascii_run[:4]):
        return repr(ascii_run[:70].decode("latin-1"))
    if len(raw) >= 8 and all(32 <= raw[i] < 127 and raw[i + 1] == 0 for i in range(0, 8, 2)):
        text = raw.decode("utf-16-le", errors="replace").split("\0")[0]
        return "u" + repr(text[:70])
    return ""


RIP = re.compile(r"rip ([+-]) (0x[0-9a-f]+)\]")


def target_of(ins) -> int | None:
    m = RIP.search(ins.op_str)
    if m:
        disp = int(m.group(2), 16)
        return ins.address + ins.size + (disp if m.group(1) == "+" else -disp)
    if ins.mnemonic in ("call", "jmp") or ins.mnemonic.startswith("j"):
        try:
            return int(ins.op_str, 16)
        except ValueError:
            return None
    return None


def disas(path: str, start: int, end: int) -> None:
    import capstone

    _, base, image, imports = load(path)
    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    for ins in md.disasm(image[start - base : end - base], start):
        t = target_of(ins)
        note = ""
        if t is not None and RIP.search(ins.op_str):
            note = f"  ; {t:#x} {describe(t, base, image, imports)}"
        elif t is not None and t in imports:
            note = f"  ; {imports[t]}"
        print(f"{ins.address:#x}  {ins.mnemonic:8} {ins.op_str}{note}")


def xref(path: str, targets: set[int]) -> None:
    import capstone

    pe, base, image, _ = load(path)
    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    for sec in pe.sections:
        if not sec.Characteristics & 0x20000000:
            continue
        lo = sec.VirtualAddress
        code = image[lo : lo + sec.Misc_VirtualSize]
        for i in range(len(code) - 4):
            disp = struct.unpack_from("<i", code, i)[0]
            for tail in (0, 1, 2, 4):
                t = base + lo + i + 4 + tail + disp
                if t not in targets:
                    continue
                for back in range(1, 8):
                    st = i - back
                    if st < 0:
                        continue
                    ins = next(md.disasm(code[st : st + 16], base + lo + st), None)
                    if ins is not None and ins.size == back + 4 + tail:
                        print(f"{t:#x} <- {ins.address:#x}  {ins.mnemonic} {ins.op_str}")


def selftest() -> int:
    """Checks the operand resolution and labelling, which need neither capstone nor a PE."""
    bad = 0

    def check(condition: bool, label: str) -> None:
        nonlocal bad
        bad += not condition
        print(("  ok   " if condition else "  FAIL ") + label)

    def ins(address: int, size: int, mnemonic: str, op_str: str):
        return SimpleNamespace(address=address, size=size, mnemonic=mnemonic, op_str=op_str)

    check(
        target_of(ins(0x1000, 7, "lea", "rcx, [rip + 0x20]")) == 0x1027,
        "a positive RIP displacement resolves past the end of the instruction",
    )
    check(
        target_of(ins(0x1000, 6, "call", "qword ptr [rip - 0x10]")) == 0xFF6,
        "a negative RIP displacement resolves backwards",
    )
    check(target_of(ins(0x1000, 5, "call", "0x2000")) == 0x2000, "a rel32 call yields its target")
    check(target_of(ins(0x1000, 2, "jne", "0x1010")) == 0x1010, "a conditional jump yields its target")
    check(target_of(ins(0x1000, 2, "call", "rax")) is None, "a register call has no static target")
    check(target_of(ins(0x1000, 3, "mov", "rax, rbx")) is None, "a plain move has no target")

    base = 0x140000000
    image = bytearray(0x100)
    image[0x10:0x16] = b"hello\0"
    image[0x40:0x4C] = "wide\0".encode("utf-16-le") + b"\0\0"
    imports = {base + 0x80: "kernel32!CreateFileW"}
    check(describe(base + 0x80, base, bytes(image), imports) == "kernel32!CreateFileW",
          "an import slot is labelled with its dll and name")
    check(describe(base + 0x10, base, bytes(image), imports) == "'hello'",
          "an ASCII string is labelled with its text")
    check(describe(base + 0x40, base, bytes(image), imports) == "u'wide'",
          "a UTF-16 string is labelled with its text")
    check(describe(base + 0x1000, base, bytes(image), imports) == "",
          "a target outside the image is left unlabelled")
    check(describe(base + 0xF0, base, bytes(image), imports) == "",
          "zeroed bytes are left unlabelled")

    print("selftest: PASS" if not bad else "selftest: FAIL")
    return 1 if bad else 0


def main() -> int:
    args = sys.argv[1:]
    if args[:1] in (["-h"], ["--help"]):
        print(__doc__)
        return 0
    if args[:1] == ["--selftest"]:
        return selftest()
    if args[:1] == ["--xref"] and len(args) >= 3:
        xref(args[1], {int(a, 16) for a in args[2:]})
        return 0
    if len(args) == 3:
        disas(args[0], int(args[1], 16), int(args[2], 16))
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
