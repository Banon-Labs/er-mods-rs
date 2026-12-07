#!/usr/bin/env python3
"""Recover MSVC RTTI class names -> vtable addresses from a flat ELDEN RING image.

Why this exists. The installed build is eldenring.exe 2.7.2.0, whose flat image is
`eldenring-deobf-1.17.2.bin`, the default here. No Ghidra dump of that build has class names: the
dump on :8767 is 1.17.0 and has none (`searchFunctionsByName` answers 0 for GridControl, MenuWindow
and CSMenuMan alike), and the named dump on :8765 is 1.16.2. The RTTI is in the image itself
(`.?AVGridControl@CS@@` sits at 0x143c96738 on 2.7.2.0), so parsing it answers name -> vtable for
the running build without going through an older one.

Parsing it here rather than re-running Ghidra's analyzer is a minutes-vs-hours choice on a 94 MB
image, and it produces exactly the artifact the lookups need: a name -> vtable table for the build
that is actually running, with no cross-version translation in the path.

    python3 scripts/er-rtti-map.py --filter GridControl          # name, a tab, vtable VAs
    python3 scripts/er-rtti-map.py --out classmap.tsv            # every vtable, VA-sorted TSV
    python3 scripts/er-rtti-map.py --slot 0x142a96538            # which vtable holds this slot
    python3 scripts/er-rtti-map.py --image eldenring-deobf.bin --out 1162.tsv
    python3 scripts/er-rtti-map.py --selftest

Layout (x64 MSVC), which is why the walk is two passes over the image:
  TypeDescriptor      { void* pVFTable; void* spare; char name[]; }   name at +0x10
  CompleteObjectLocator { u32 signature; u32 offset; u32 cdOffset;
                          u32 pTypeDescriptor_rva; u32 pClassDescriptor_rva; u32 pSelf_rva; }
  vtable              [ COL* ][ vfunc0 ][ vfunc1 ] ...   -- the COL pointer sits at vtable-8

`pSelf_rva` is what makes this reliable: a genuine COL stores its own RVA, so a candidate that
points at itself is a COL and a coincidence is not. Signature 1 (x64) is checked too. Every
decorated name is kept whole, up to its NUL: `.?AV` classes, `.?AU` structs and templates alike.

`--out` writes `# deobf-rtti-classmap: N vtables, M COLs` and then `0x<vtable_va>\\t<name>` per
line, the format of `docs/recon/deobf-rtti-classmap.tsv` (made by the deleted rtti-scan-all.py).
`--slot VA` walks back from a vtable slot, up to 0x4000 bytes, to the nearest base whose `[base-8]`
is a COL, and prints the class and the slot's index; it reads only the bytes it walks.

The image is `scripts/er_game_image.py`'s (`$ER_DEOBF_BIN_1172`, else `eldenring-deobf-1.17.2.bin`
beside this checkout or above it) unless `--image` names another; a relative name is looked up
the same way.
"""

import argparse
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_game_image  # noqa: E402 - repo-local, and the sys.path line above is what makes it work

IMAGE_BASE = er_game_image.BASE
COL_SIGNATURE_X64 = 1
TYPE_DESCRIPTOR_NAME_OFFSET = 0x10
#: How far `--slot` walks back from a slot looking for its vtable's base: 2048 slots.
MAX_SLOT_BACK = 0x4000


def resolve(image):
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
    raise SystemExit(f"cannot read image: {image}")


def c_string(data, off):
    end = data.find(b"\x00", off)
    return data[off:end].decode("latin1", "replace")


def col_name(data, off):
    """The decorated class name of the COL at file offset `off`, or None when it is not one."""
    if off < 0 or off + 0x18 > len(data):
        return None
    sig, _offset, _cd, td_rva, _cd_rva, self_rva = struct.unpack_from("<6I", data, off)
    if sig != COL_SIGNATURE_X64 or self_rva != off or not 0 < td_rva < len(data):
        return None
    name = c_string(data, td_rva + TYPE_DESCRIPTOR_NAME_OFFSET)
    return name if name.startswith(".?A") else None


def find_cols(data):
    """`{col_offset: name}` for every self-identifying x64 COL, found on 4-byte alignment."""
    cols = {}
    view = memoryview(data)
    for off in range(0, len(data) - 0x18 + 1, 4):
        # Cheap reject first: pSelf must equal the offset.
        if int.from_bytes(view[off + 0x14 : off + 0x18], "little") != off:
            continue
        name = col_name(data, off)
        if name is not None:
            cols[off] = name
    return cols


def find_vtables(data, cols, base=IMAGE_BASE):
    """`{vtable_va: name}`: every 8-aligned qword pointing at a COL, plus 8."""
    vtables = {}
    for off in range(0, len(data) - 8 + 1, 8):
        q = int.from_bytes(data[off : off + 8], "little")
        if q < base:
            continue
        name = cols.get(q - base)
        if name is not None:
            vtables[base + off + 8] = name
    return vtables


def by_name(vtables):
    found = {}
    for va in sorted(vtables):
        found.setdefault(vtables[va], []).append(va)
    return found


def slot_owner(data, slot, base=IMAGE_BASE):
    """`(vtable_va, name, index)` for the vtable holding `slot`, or None within MAX_SLOT_BACK."""
    va = slot
    while va >= slot - MAX_SLOT_BACK:
        off = va - base - 8
        if 0 <= off and off + 8 <= len(data):
            col = int.from_bytes(data[off : off + 8], "little") - base
            name = col_name(data, col)
            if name is not None:
                return va, name, (slot - va) // 8
        va -= 8
    return None


def write_tsv(path, vtables, cols):
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(f"# deobf-rtti-classmap: {len(vtables)} vtables, {len(cols)} COLs\n")
        for va in sorted(vtables):
            handle.write(f"0x{va:x}\t{vtables[va]}\n")


def selftest(image):
    """Synthetic image first (runs anywhere), then the GridControl precedent on the real one."""
    failures = []

    def check(name, got, want):
        if got != want:
            failures.append(f"{name}: got {got!r}, want {want!r}")

    data = bytearray(0x400)
    # TypeDescriptor at 0x100 (name at 0x110); COL at 0x200; vtable at 0x308 (COL qword at 0x300).
    data[0x110:0x110 + 22] = b".?AV?$Box@H@std@@Q@@\x00"
    struct.pack_into("<6I", data, 0x200, 1, 0, 0, 0x100, 0, 0x200)
    struct.pack_into("<Q", data, 0x300, IMAGE_BASE + 0x200)
    # A decoy COL whose pSelf is wrong.
    struct.pack_into("<6I", data, 0x240, 1, 0, 0, 0x100, 0, 0x244)
    struct.pack_into("<Q", data, 0x320, IMAGE_BASE + 0x240)
    data = bytes(data)
    cols = find_cols(data)
    check("only the self-identifying COL", cols, {0x200: ".?AV?$Box@H@std@@Q@@"})
    vt = find_vtables(data, cols)
    check("template name kept whole, vtable at COL qword + 8", vt,
          {IMAGE_BASE + 0x308: ".?AV?$Box@H@std@@Q@@"})
    check("slot 2 of that vtable", slot_owner(data, IMAGE_BASE + 0x318),
          (IMAGE_BASE + 0x308, ".?AV?$Box@H@std@@Q@@", 2))

    if image is None:
        print(f"selftest: image half SKIPPED ({er_game_image.missing_reason()})")
    else:
        real = image.read_bytes()
        probe = ".?AVGridControl@CS@@"
        vtables = by_name(find_vtables(real, find_cols(real))).get(probe)
        if not vtables:
            failures.append(f"{probe} has no vtable in {image}")
        else:
            print(f"SELFTEST OK: {probe} -> {' '.join(hex(v) for v in vtables)}")
            check("--slot finds GridControl from its slot 2",
                  slot_owner(real, vtables[0] + 0x10), (vtables[0], probe, 2))
    for line in failures:
        print(f"SELFTEST FAILED: {line}", file=sys.stderr)
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--image", default=None, help="flat de-Arxan'd image (default: the 2.7.2.0 one)")
    ap.add_argument("--base", type=lambda v: int(v, 0), default=IMAGE_BASE)
    ap.add_argument("--filter", default="", help="only report classes whose name contains this substring")
    ap.add_argument("--out", metavar="FILE", help="write every vtable as a VA-sorted TSV instead")
    ap.add_argument("--slot", metavar="VA", action="append", default=[],
                    help="report the vtable and index holding this slot; repeatable")
    ap.add_argument("--selftest", action="store_true", help="prove the walk, then a known class")
    args = ap.parse_args()

    if args.selftest:
        return selftest(er_game_image.image_path() if args.image is None else resolve(args.image))
    image = resolve(args.image)
    data = image.read_bytes()

    if args.slot:
        for text in args.slot:
            slot = int(text, 16)
            owner = slot_owner(data, slot, args.base)
            if owner:
                va, name, index = owner
                print(f"slot 0x{slot:x}: vtable base 0x{va:x} slot[+0x{index * 8:x}] class {name}")
            else:
                print(f"slot 0x{slot:x}: no vtable base found within 0x{MAX_SLOT_BACK:x}")
        return 0

    cols = find_cols(data)
    vtables = find_vtables(data, cols, args.base)
    if args.out:
        write_tsv(args.out, vtables, cols)
        print(f"wrote {len(vtables)} vtables ({len(cols)} COLs) -> {args.out}")
        return 0

    found = by_name(vtables)
    printed = 0
    for name in sorted(found):
        if args.filter and args.filter not in name:
            continue
        print(f"{name}\t{' '.join(hex(v) for v in found[name])}")
        printed += 1
    print(f"# {printed} classes ({len(found)} total) from {image}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
