#!/usr/bin/env python3
"""List where a PE reads keys, and which virtual key each read names.

Static answer to "who reads this key", for a DLL with no source here (ersc.dll, a third party's
mod). Finds the user32 key-state imports, every rip-relative use of their IAT slots, and any
`mov ecx, imm32` in the 24 bytes before such a call, which is the virtual key on win64.

    python3 scripts/pe-key-reads.py <dll> [--vk 0x24]

Standard library only. A site whose key is computed shows `vk=?`; those need a decompile.
"""

import argparse
import re
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import pe_image  # noqa: E402 - repo-local, found through the sys.path line above

KEY_IMPORTS = {"GetAsyncKeyState", "GetKeyState", "GetKeyboardState", "RegisterHotKey"}
MEMORY_LOADS = rb"\xff\x15|\xff\x25|\x48\x8b[\x05\x0d\x15\x1d\x2d\x35\x3d]|\x4c\x8b[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]"


def c_string(image, at):
    return image[at : at + 128].split(b"\0")[0].decode("latin1")


def key_import_slots(image, pe):
    """`{IAT slot rva: import name}` for the key-state imports, from the import directory."""
    table_rva, _size = pe.directory(pe_image.DIR_IMPORT)
    at = pe.rva_to_offset(table_rva)
    slots = {}
    while at is not None:
        names, _, _, dll_name, thunks = struct.unpack_from("<IIIII", image, at)
        if not dll_name:
            break
        walk = pe.rva_to_offset(names or thunks)
        index = 0
        while True:
            value = struct.unpack_from("<Q", image, walk + index * 8)[0]
            if not value:
                break
            if not value >> 63:
                name = c_string(image, pe.rva_to_offset(value & 0x7FFFFFFF) + 2)
                if name in KEY_IMPORTS:
                    slots[thunks + index * 8] = name
            index += 1
        at += 20
    return slots


def key_before(code, at):
    window = code[max(at - 24, 0) : at]
    found = None
    for match in re.finditer(rb"\xb9(....)", window, re.DOTALL):
        found = struct.unpack("<I", match.group(1))[0]
    return found


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("dll", type=Path)
    parser.add_argument("--vk", type=lambda text: int(text, 0), help="only sites naming this key")
    args = parser.parse_args()

    image = args.dll.read_bytes()
    pe = pe_image.PeImage(image, args.dll)
    slots = key_import_slots(image, pe)
    print(f"key imports: { {hex(slot): name for slot, name in slots.items()} }")

    for section in pe.sections:
        if not section.executable:
            continue
        start = section.rva
        code = image[section.raw_off : section.raw_off + section.raw_size]
        for match in re.finditer(MEMORY_LOADS, code):
            operand = match.end()
            if operand + 4 > len(code):
                continue
            target = start + operand + 4 + struct.unpack_from("<i", code, operand)[0]
            if target not in slots:
                continue
            vk = key_before(code, match.start())
            if args.vk is None or vk == args.vk:
                named = "?" if vk is None else hex(vk)
                print(f"rva=0x{start + match.start():x} {slots[target]} vk={named} op={match.group(0).hex()}")


if __name__ == "__main__":
    main()
