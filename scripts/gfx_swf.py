"""Shared reading of an uncompressed GFX (Elden Ring Scaleform) or SWF movie's tag stream.

The scripts/gfx_* tools import this instead of each carrying its own bit reader and tag walker:
`gfx_display_list.py` (the inspector, with its --edittext and --counts modes), `gfx_tag_diff.py`
and `gfx_text_width.py`. Bit order and RECT layout mirror crates/er-gfx/src/codec (SWF, MSB-first,
twips).

A tag header is a little-endian u16 whose top 10 bits are the tag code and low 6 the body length;
a length of 0x3f means a u32 length follows. A DefineSprite (39) body is u16 sprite id, u16 frame
count, then a nested tag stream ending in its own End (0).

    python3 scripts/gfx_swf.py --selftest
"""
from __future__ import annotations

import struct
import sys

TAG_NAMES = {
    0: "End", 1: "ShowFrame", 2: "DefineShape", 9: "SetBackgroundColor", 22: "DefineShape2",
    26: "PlaceObject2", 28: "RemoveObject2", 32: "DefineShape3", 37: "DefineEditText", 39: "DefineSprite",
    43: "FrameLabel", 56: "ExportAssets", 69: "FileAttributes", 70: "PlaceObject3", 71: "ImportAssets2",
    74: "CSMTextSettings", 75: "DefineFont3", 76: "SymbolClass", 77: "Metadata", 78: "DefineScalingGrid",
    82: "DoABC", 83: "DefineShape4", 86: "DefineSceneAndFrameLabelData",
    1000: "GFX_ExporterInfo", 1001: "GFX_DefineExternalImage", 1009: "GFX_DefineExternalImage2",
}
DEFINE_SPRITE = 39


class Bits:
    """An MSB-first bit reader over `d` from byte `p`; the byte readers align first."""

    def __init__(self, d: bytes, p: int = 0):
        self.d = d
        self.p = p
        self.bit = 0

    def ub(self, n: int) -> int:
        v = 0
        for _ in range(n):
            v = (v << 1) | ((self.d[self.p] >> (7 - self.bit)) & 1)
            self.bit += 1
            if self.bit == 8:
                self.bit = 0
                self.p += 1
        return v

    def sb(self, n: int) -> int:
        v = self.ub(n)
        if n and v & (1 << (n - 1)):
            v -= 1 << n
        return v

    def align(self) -> None:
        if self.bit:
            self.bit = 0
            self.p += 1

    def rect(self) -> tuple[int, int, int, int, int]:
        """A RECT as (xmin, xmax, ymin, ymax, nbits), in twips; aligned before and after."""
        self.align()
        nb = self.ub(5)
        r = (self.sb(nb), self.sb(nb), self.sb(nb), self.sb(nb), nb)
        self.align()
        return r

    def u8(self) -> int:
        self.align()
        v = self.d[self.p]
        self.p += 1
        return v

    def u16(self) -> int:
        self.align()
        v = struct.unpack_from("<H", self.d, self.p)[0]
        self.p += 2
        return v

    def s16(self) -> int:
        self.align()
        v = struct.unpack_from("<h", self.d, self.p)[0]
        self.p += 2
        return v

    def u32(self) -> int:
        self.align()
        v = struct.unpack_from("<I", self.d, self.p)[0]
        self.p += 4
        return v

    def cstr(self) -> str:
        self.align()
        e = self.d.index(b"\0", self.p)
        s = self.d[self.p:e]
        self.p = e + 1
        return s.decode("utf-8", "replace")


def tags_start(data: bytes) -> int:
    """Where the root tag stream starts: after the 8-byte prefix, the RECT, frame rate and count."""
    b = Bits(data, 8)
    b.rect()
    return b.p + 4


def tag_header(data: bytes, pos: int) -> tuple[int, int, int, bool]:
    """(code, body length, body offset, long form) of the tag header at `pos`."""
    word = struct.unpack_from("<H", data, pos)[0]
    code, length = word >> 6, word & 0x3F
    if length == 0x3F:
        return code, struct.unpack_from("<I", data, pos + 2)[0], pos + 6, True
    return code, length, pos + 2, False


def iter_tags(data: bytes, start: int, end: int):
    """Yield (code, body offset, body length, header offset) for one stream, End included.

    Stops after End, and after a tag whose body runs past `end` (a malformed stream).
    """
    pos = start
    while pos + 2 <= end:
        code, length, body, _ = tag_header(data, pos)
        yield code, body, length, pos
        if code == 0 or body + length > end:
            return
        pos = body + length


def walk(data: bytes, start: int, end: int, sprite: int | None = None, level: int = 0):
    """Yield (code, body offset, body length, header offset, level, sprite) depth-first.

    `sprite` is the id of the DefineSprite whose stream holds the tag (None for the root stream);
    each DefineSprite is yielded before the tags of its own stream.
    """
    for code, body, length, header in iter_tags(data, start, end):
        yield code, body, length, header, level, sprite
        if code == DEFINE_SPRITE:
            sid = struct.unpack_from("<H", data, body)[0]
            yield from walk(data, body + 4, body + length, sid, level + 1)


def selftest() -> int:
    """A two-level movie built by hand: header, a sprite with a nested End, a long-form tag."""
    failures = []

    def tag(code: int, body: bytes, long_form: bool = False) -> bytes:
        if long_form or len(body) >= 0x3F:
            return struct.pack("<HI", (code << 6) | 0x3F, len(body)) + body
        return struct.pack("<H", (code << 6) | len(body)) + body

    # RECT with nbits 15: 5 + 60 bits = 65 bits -> 9 bytes; values 0, 11000, 0, 8000 twips.
    bits = "01111" + "".join(format(v & 0x7FFF, "015b") for v in (0, 11000, 0, 8000))
    bits += "0" * (-len(bits) % 8)
    rect = int(bits, 2).to_bytes(len(bits) // 8, "big")
    nested = tag(1, b"") + tag(0, b"")
    stream = tag(9, b"\x01\x02\x03") + tag(39, struct.pack("<HH", 7, 1) + nested) + tag(37, b"x" * 70) + tag(0, b"")
    movie = b"GFX\x0b" + struct.pack("<I", 0) + rect + struct.pack("<HH", 0x1E00, 1) + stream

    b = Bits(movie, 8)
    if b.rect() != (0, 11000, 0, 8000, 15):
        failures.append("rect")
    start = tags_start(movie)
    if start != 8 + len(rect) + 4:
        failures.append(f"tags_start {start}")
    flat = [(c, ln) for c, _, ln, _ in iter_tags(movie, start, len(movie))]
    if flat != [(9, 3), (39, 4 + len(nested)), (37, 70), (0, 0)]:
        failures.append(f"iter_tags {flat}")
    deep = [(c, lvl, s) for c, _, _, _, lvl, s in walk(movie, start, len(movie))]
    if deep != [(9, 0, None), (39, 0, None), (1, 1, 7), (0, 1, 7), (37, 0, None), (0, 0, None)]:
        failures.append(f"walk {deep}")
    code, length, body, long_form = tag_header(tag(37, b"y", long_form=True), 0)
    if (code, length, body, long_form) != (37, 1, 6, True):
        failures.append("long-form header")
    if Bits(b"\xff\x80").sb(9) != -1 or Bits(b"ab\0c").cstr() != "ab":
        failures.append("sb/cstr")
    for f in failures:
        print(f"FAIL {f}")
    print("selftest: " + ("FAILED" if failures else "ok"))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(selftest() if sys.argv[1:] == ["--selftest"] else (print(__doc__) or 2))
