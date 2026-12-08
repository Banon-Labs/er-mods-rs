#!/usr/bin/env python3
"""The FLVER2 header and dummy-poly records, for the scripts that read them: the asset catalog
(`er-asset-catalog.py`), the reach model (`er-mechanics-reach.py`), `flver-dummies.py` and
`er-asset-slab-census.py`.

Layout (SoulsFormats FLVER2 / FLVER.Dummy, little-endian `FLVER\\0` + `L\\0`): a 0x80-byte header
with version at 0x08, dummy / material / bone / mesh / vertex-buffer counts (i32) at 0x14..0x24,
bounding box min f32x3 at 0x28 and max at 0x34, TrueFaceCount at 0x40 and the Unicode flag at
0x49. Then 0x40-byte dummies, 0x20-byte materials and 0x80-byte bones. Per dummy: position f32x3
at 0x00, color at 0x0C, forward f32x3 at 0x10, reference id s16 at 0x1C, parent bone s16 at 0x1E,
upward f32x3 at 0x20, attach bone s16 at 0x2C.

Only bytes go in: each caller keeps its own file handling and contract (the catalog reads a
stream and returns None on a non-FLVER; the reach model reads a path and raises), and its own
name-string decode.

    python3 scripts/er_flver.py --selftest
"""

from __future__ import annotations

import struct
import sys

HEADER_SIZE, DUMMY_SIZE, MATERIAL_SIZE, BONE_SIZE = 0x80, 0x40, 0x20, 0x80
#: Header byte 0x49 is the Unicode flag; a bone's name offset is the i32 at +0xc.
UNICODE_OFFSET, BONE_NAME_OFFSET = 0x49, 0xc
#: Dummy fields after the position at +0: forward, ReferenceID (then ParentBoneIndex), upward,
#: AttachBoneIndex.
DUMMY_FORWARD_OFFSET, DUMMY_REF_OFFSET, DUMMY_UPWARD_OFFSET, DUMMY_ATTACH_OFFSET = 0x10, 0x1c, 0x20, 0x2c


def is_le_flver2(b: bytes) -> bool:
    """Whether `b` starts with the little-endian FLVER2 magic. A length check is the caller's."""
    return b[:6] == b"FLVER\0" and b[6:8] == b"L\0"


def counts(b: bytes) -> tuple[int, int, int, int, int]:
    """(dummies, materials, bones, meshes, vertex buffers) from the header."""
    return struct.unpack_from("<5i", b, 0x14)


def bbox(b: bytes) -> tuple[tuple, tuple]:
    """(min, max) of the header's bounding box, as stored (an empty model's box is inverted)."""
    return struct.unpack_from("<3f", b, 0x28), struct.unpack_from("<3f", b, 0x34)


def version(b: bytes) -> int:
    return struct.unpack_from("<I", b, 0x08)[0]


def true_faces(b: bytes) -> int:
    return struct.unpack_from("<i", b, 0x40)[0]


def dummy(b: bytes, i: int) -> dict:
    """Dummy record `i`: {'index', 'ref', 'pos', 'forward', 'up', 'parent_bone', 'attach_bone'}."""
    at = HEADER_SIZE + i * DUMMY_SIZE
    ref, parent = struct.unpack_from("<2h", b, at + DUMMY_REF_OFFSET)
    return {
        "index": i, "ref": ref, "pos": struct.unpack_from("<3f", b, at),
        "forward": struct.unpack_from("<3f", b, at + DUMMY_FORWARD_OFFSET),
        "up": struct.unpack_from("<3f", b, at + DUMMY_UPWARD_OFFSET),
        "parent_bone": parent, "attach_bone": struct.unpack_from("<h", b, at + DUMMY_ATTACH_OFFSET)[0],
    }


def selftest() -> int:
    fails = []

    def check(cond: bool, what: str) -> None:
        print(("PASS " if cond else "FAIL ") + what)
        if not cond:
            fails.append(what)

    head = bytearray(HEADER_SIZE)
    head[:8] = b"FLVER\0L\0"
    struct.pack_into("<I", head, 0x08, 0x2001A)
    struct.pack_into("<5i", head, 0x14, 1, 2, 3, 4, 5)
    struct.pack_into("<3f", head, 0x28, -1.0, 0.0, -0.5)
    struct.pack_into("<3f", head, 0x34, 1.0, 2.0, 0.5)
    struct.pack_into("<i", head, 0x40, 77)
    body = bytearray(DUMMY_SIZE)
    struct.pack_into("<3f", body, 0, 0.0, 1.5, 0.25)
    struct.pack_into("<3f", body, 0x10, 0.0, 0.0, 1.0)
    struct.pack_into("<2h", body, 0x1C, 200, 4)
    struct.pack_into("<3f", body, 0x20, 0.0, 1.0, 0.0)
    struct.pack_into("<h", body, 0x2C, -1)
    b = bytes(head + body)
    check(is_le_flver2(b), "the little-endian magic is recognized")
    check(not is_le_flver2(b"FLVER\0B\0") and not is_le_flver2(b"short"),
          "big-endian and short input refused")
    check(counts(b) == (1, 2, 3, 4, 5) and version(b) == 0x2001A and true_faces(b) == 77, "header fields")
    check(bbox(b) == ((-1.0, 0.0, -0.5), (1.0, 2.0, 0.5)), f"bbox {bbox(b)}")
    check(bbox(bytes(head[:0x40])) == bbox(b), "bbox needs only the first 0x40 bytes")
    d = dummy(b, 0)
    check(d == {"index": 0, "ref": 200, "pos": (0.0, 1.5, 0.25), "forward": (0.0, 0.0, 1.0),
                "up": (0.0, 1.0, 0.0), "parent_bone": 4, "attach_bone": -1}, f"dummy record {d}")
    print("selftest:", "OK" if not fails else f"{len(fails)} FAILED")
    return 1 if fails else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    print(__doc__)
    sys.exit(2)
