#!/usr/bin/env python3
"""Fingerprint the code of a built PE, ignoring build-identity noise.

Answers one question mechanically: **did this change alter the shipped DLL, or not?**

That question decides how work is delivered. A pure rename or a constant re-derivation cannot
change codegen -- names are compile-time -- so the DLL is bit-identical and the change can ship
without a runtime proof run. Anything that moves a byte of `.text` is a different kind of
change and needs one. Guessing which side a commit falls on is exactly the mistake this repo's
rules exist to prevent, so measure it.

Whole-file `sha256` does not work: two builds of *identical, untouched* source differ, because
the PE carries build identity. Measured on this repo's release DLL -- of 679,936 bytes of
`.rdata`, exactly 10 differ across a no-op rebuild, all inside a 36-byte span holding the
`RSDS` CodeView PDB signature (a fresh GUID per link) and a build timestamp. Every other
section, `.text` included, is byte-identical.

So the fingerprint masks:
  * the COFF header `TimeDateStamp`,
  * the optional header `CheckSum`,
  * every IMAGE_DEBUG_DIRECTORY entry and the CodeView blob each points at.

and hashes the remaining bytes of every section. `.text` is reported separately because it is
the one that answers "did the machine code change".

Usage:
    python3 scripts/dll-code-fingerprint.py <dll>                # print fingerprint
    python3 scripts/dll-code-fingerprint.py <dll_a> <dll_b>      # compare; exit 1 if code differs
    python3 scripts/dll-code-fingerprint.py --selftest
"""

from __future__ import annotations

import hashlib
import struct
import sys
from pathlib import Path

# er-dll-provenance loads this file by path (importlib), so the scripts/ directory is put on the
# path here rather than relied on from the caller.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import pe_image  # noqa: E402 - repo-local, found through the sys.path line above

DEBUG_DIR_INDEX = pe_image.DIR_DEBUG
DEBUG_ENTRY_SIZE = 28


def _image(blob: bytes) -> pe_image.PeImage:
    """The headers; `pe_image.PeError` is a `ValueError`, which is what this raised before."""
    return pe_image.PeImage(blob)


def _mask_ranges(blob: bytes) -> list[tuple[int, int]]:
    """Byte ranges that carry build identity rather than program content."""
    image = _image(blob)
    pe, opt = image.e_lfanew, image.optional_offset
    ranges = [
        (pe + 8, pe + 12),      # COFF TimeDateStamp
        (opt + 64, opt + 68),   # optional header CheckSum
    ]
    dbg_rva, dbg_size = image.directory(DEBUG_DIR_INDEX)
    if not dbg_rva or not dbg_size:
        return ranges

    sections = _sections(blob)
    dbg_off = _rva_to_off(sections, dbg_rva)
    if dbg_off is None:
        return ranges
    for i in range(dbg_size // DEBUG_ENTRY_SIZE):
        entry = dbg_off + i * DEBUG_ENTRY_SIZE
        if entry + DEBUG_ENTRY_SIZE > len(blob):
            break
        raw_size, _addr, ptr = struct.unpack_from("<III", blob, entry + 16)
        ranges.append((entry, entry + DEBUG_ENTRY_SIZE))
        if ptr and raw_size:
            ranges.append((ptr, min(ptr + raw_size, len(blob))))
    return ranges


def _sections(blob: bytes):
    """`(name, rva, raw offset, raw size)` per section, in table order."""
    return [(s.name, s.rva, s.raw_off, s.raw_size) for s in _image(blob).sections]


def _rva_to_off(sections, rva: int):
    # Bounded by the raw size alone, not pe_image's max(virtual, raw) extent: the debug directory
    # and its CodeView blob are file bytes, and an rva past them has nothing to mask.
    for _name, vaddr, rptr, rsize in sections:
        if vaddr <= rva < vaddr + rsize:
            return rptr + (rva - vaddr)
    return None


def fingerprint(path: Path) -> dict[str, str]:
    blob = bytearray(Path(path).read_bytes())
    for start, end in _mask_ranges(bytes(blob)):
        blob[start:end] = b"\0" * (end - start)
    frozen = bytes(blob)
    out: dict[str, str] = {}
    everything = hashlib.sha256()
    for name, _vaddr, rptr, rsize in _sections(frozen):
        chunk = frozen[rptr:rptr + rsize]
        out[name] = hashlib.sha256(chunk).hexdigest()[:16]
        everything.update(chunk)
    out["ALL"] = everything.hexdigest()[:16]
    return out


def selftest() -> int:
    """The masking must neutralise build identity and nothing else."""
    failures = []
    sample = Path("target/x86_64-pc-windows-msvc/release/er_quickload.dll")
    if not sample.exists():
        print("[dll-code-fingerprint] selftest SKIPPED (no built DLL to sample)")
        return 0
    blob = bytearray(sample.read_bytes())
    base = fingerprint(sample)

    # Flipping a masked byte (the COFF timestamp) must not move the fingerprint.
    pe = _image(bytes(blob)).e_lfanew
    poked = bytearray(blob)
    poked[pe + 8] ^= 0xFF
    tmp = sample.with_suffix(".selftest.tmp")
    tmp.write_bytes(bytes(poked))
    try:
        if fingerprint(tmp)["ALL"] != base["ALL"]:
            failures.append("masked timestamp byte changed the fingerprint")
        # Flipping a .text byte must move it.
        poked2 = bytearray(blob)
        text = next(s for s in _sections(bytes(blob)) if s[0] == ".text")
        poked2[text[2]] ^= 0xFF
        tmp.write_bytes(bytes(poked2))
        if fingerprint(tmp)["ALL"] == base["ALL"]:
            failures.append(".text byte flip did NOT change the fingerprint")
        if fingerprint(tmp)[".text"] == base[".text"]:
            failures.append(".text byte flip did NOT change the .text hash")
    finally:
        tmp.unlink(missing_ok=True)

    for failure in failures:
        print(f"selftest FAILED: {failure}", file=sys.stderr)
    if failures:
        return 1
    print("[dll-code-fingerprint] selftest ok (3 cases)")
    return 0


def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if "--selftest" in sys.argv:
        return selftest()
    if not args:
        print(__doc__)
        return 2
    if len(args) == 1:
        for key, value in fingerprint(Path(args[0])).items():
            print(f"  {key:10s} {value}")
        return 0

    a, b = fingerprint(Path(args[0])), fingerprint(Path(args[1]))
    material = False
    for key in sorted(set(a) | set(b)):
        same = a.get(key) == b.get(key)
        if not same and key != "ALL":
            material = True
        print(f"  {key:10s} {'SAME' if same else 'DIFF'}  {a.get(key, '-')}  {b.get(key, '-')}")
    print()
    if material:
        print("MATERIAL: the built code differs. This needs a runtime proof run.")
        return 1
    print("NOT MATERIAL: the built code is byte-identical once build identity is masked.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
