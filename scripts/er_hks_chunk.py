#!/usr/bin/env python3
"""The Havok Script 5.1 chunk pieces both HKS tools read: the big-endian reader, a function's
head and instruction words, its constant table, and the instruction fields.

`er-hks-disasm.py` walks a whole chunk (header, type table, every prototype with its debug info);
`er-hks-weapon-category-table.py` reads only the main function of `common_define.hks`. They read
the same function layout, which follows DSLuaDecompiler (`LuaDecompilerCore/LuaFile.cs` and
`HksDecompiler.cs`, katalash) and is checked against the files by each tool's `--selftest`:

  function upvals u32, params u32, vararg u8, framesize u32, unk u32, ninstr u32, pad to 4,
           ninstr * u32 instructions,
           nconst u32, {tag u8, value}: 0 nil, 1 bool u8, 3 number (f32 when the header's number
           size is 4, f64 when 8), 4 string (u64 length counting the NUL, then the bytes),
           2 and 11 a u64 (`wide`)

Instruction fields: op = i >> 25, A = i & 0xff, C = (i >> 8) & 0x1ff, B = (i >> 17) & 0xff,
Bx = (i >> 8) & 0x1ffff, sBx = Bx - 0xffff. A B or C with bit 8 set names constant
`value & 0xff` rather than a register.

What each tool keeps for itself: its header check (the table jumps to the main function at a
fixed offset; the disassembler parses the type table to find it), whether a number may be 8
bytes, and whether tags 2 and 11 are read (`wide`) or refused.

    python3 scripts/er_hks_chunk.py --selftest
"""

from __future__ import annotations

import struct
import sys
from dataclasses import dataclass

#: The longest string constant `Reader.string` accepts; a longer length is a misread.
MAX_STRING = 1 << 20
#: The most instructions `read_function_head` accepts in one function.
MAX_INSTRUCTIONS = 1 << 20


class HksError(ValueError):
    """A chunk that does not read as the layout above."""


class Reader:
    """Big-endian reads from `data`, starting at `pos`."""

    def __init__(self, data: bytes, pos: int = 0) -> None:
        self.data = data
        self.pos = pos

    def take(self, n: int) -> bytes:
        if self.pos + n > len(self.data):
            raise HksError(f"read past end at 0x{self.pos:x} (+{n})")
        out = self.data[self.pos:self.pos + n]
        self.pos += n
        return out

    def u8(self) -> int:
        return self.take(1)[0]

    def u32(self) -> int:
        return struct.unpack(">I", self.take(4))[0]

    def i32(self) -> int:
        return struct.unpack(">i", self.take(4))[0]

    def u64(self) -> int:
        return struct.unpack(">Q", self.take(8))[0]

    def f32(self) -> float:
        return struct.unpack(">f", self.take(4))[0]

    def string(self) -> str | None:
        """A u64-length string counting its NUL; None for length 0."""
        n = self.u64()
        if n == 0:
            return None
        if n > MAX_STRING:
            raise HksError(f"implausible string length {n} at 0x{self.pos - 8:x}")
        raw = self.take(n)
        if raw[-1] != 0:
            raise HksError(f"string at 0x{self.pos - n:x} is not NUL-terminated")
        return raw[:-1].decode("utf-8", errors="strict")


def read_function_head(r: Reader) -> tuple[int, int, int, int, list[int]]:
    """(upvals, params, vararg, framesize, instruction words) of the function at `r.pos`, which
    is left on its constant count."""
    off = r.pos
    upvals = r.u32()
    params = r.u32()
    vararg = r.u8()
    framesize = r.u32()
    r.u32()  # unknown, zero in every function seen
    count = r.u32()
    if count > MAX_INSTRUCTIONS:
        raise HksError(f"implausible instruction count {count} at 0x{off:x}")
    r.pos = (r.pos + 3) & ~3
    words = list(struct.unpack(f">{count}I", r.take(4 * count)))
    return upvals, params, vararg, framesize, words


def read_constants(r: Reader, number_size: int = 4, wide: bool = True, string=str) -> list:
    """The constant table at `r.pos`. A string constant is `string(text)` (length 0 reads as "").
    `wide` reads tags 2 and 11 as `("ui64", value)`; without it they raise."""
    out: list = []
    for _ in range(r.u32()):
        tag = r.u8()
        if tag == 0:
            out.append(None)
        elif tag == 1:
            out.append(bool(r.u8()))
        elif tag == 3:
            out.append(struct.unpack(">f" if number_size == 4 else ">d", r.take(number_size))[0])
        elif tag == 4:
            s = r.string()
            out.append(string("" if s is None else s))
        elif wide and tag in (2, 11):
            out.append(("ui64", r.u64()))
        else:
            raise HksError(f"unknown constant tag {tag} at 0x{r.pos - 1:x}")
    return out


def decode(raw: int) -> tuple[int, int, int, int, int]:
    """(op, A, B, C, Bx) of an instruction word: the fields `Instr` names."""
    return raw >> 25, raw & 0xFF, (raw >> 17) & 0xFF, (raw >> 8) & 0x1FF, (raw >> 8) & 0x1FFFF


@dataclass
class Instr:
    """One instruction word, its fields read as `decode` reads them."""
    raw: int

    @property
    def op(self) -> int:
        return self.raw >> 25

    @property
    def a(self) -> int:
        return self.raw & 0xFF

    @property
    def b(self) -> int:
        return (self.raw >> 17) & 0xFF

    @property
    def c(self) -> int:
        return (self.raw >> 8) & 0x1FF

    @property
    def bx(self) -> int:
        return (self.raw >> 8) & 0x1FFFF

    @property
    def sbx(self) -> int:
        return self.bx - 0xFFFF


def selftest() -> int:
    """Hand-assembled chunks: the field layout, a function head and constant table, the `wide`
    and number-size switches, and the refusals."""
    fails = []

    def check(cond: bool, what: str) -> None:
        print(("PASS " if cond else "FAIL ") + what)
        if not cond:
            fails.append(what)

    # LOADK A=3 Bx=0x1234 (B and C overlap Bx: B = Bx >> 9, C = Bx & 0x1ff), and words with
    # every field set apart.
    word = (25 << 25) | (0x1234 << 8) | 3
    check(decode(word) == (25, 3, 9, 0x34, 0x1234), f"decode of LOADK A=3 Bx=0x1234: {decode(word)}")
    for raw in (word, 0xFFFFFFFF, 0x12345678, (7 << 25) | (0xAB << 17) | (0x1CD << 8) | 0xEF):
        i = Instr(raw)
        check((i.op, i.a, i.b, i.c, i.bx) == decode(raw), f"Instr fields equal decode on {raw:#010x}")
    check(Instr(0xFFFF << 8).sbx == 0 and Instr(0).sbx == -0xFFFF, "sBx = Bx - 0xffff")

    def function(consts: bytes, ninstr: int = 2) -> bytes:
        head = struct.pack(">IIBIII", 1, 2, 0, 5, 0, ninstr)
        pad = b"\0" * ((-len(head)) % 4)
        return head + pad + b"".join(struct.pack(">I", 0x1000 + k) for k in range(ninstr)) + consts

    s = b"abc\0"
    consts = (struct.pack(">I", 5) + b"\0" + b"\x01\x01" + b"\x03" + struct.pack(">f", 1.5)
              + b"\x04" + struct.pack(">Q", len(s)) + s + b"\x04" + struct.pack(">Q", 0))
    r = Reader(function(consts))
    head = read_function_head(r)
    check(head == (1, 2, 0, 5, [0x1000, 0x1001]), f"function head and words: {head}")
    got = read_constants(r)
    check(got == [None, True, 1.5, "abc", ""] and r.pos == len(r.data), f"constants: {got}")
    r2 = Reader(function(consts))
    read_function_head(r2)
    check(read_constants(r2, string=lambda t: ("S", t))[3] == ("S", "abc"), "string wraps string constants")
    wide = struct.pack(">I", 2) + b"\x02" + struct.pack(">Q", 7) + b"\x0b" + struct.pack(">Q", 9)
    r3 = Reader(wide)
    check(read_constants(r3) == [("ui64", 7), ("ui64", 9)], "wide reads tags 2 and 11 as u64")
    try:
        read_constants(Reader(wide), wide=False)
        check(False, "tag 2 without wide raises")
    except HksError:
        check(True, "tag 2 without wide raises")
    num8 = struct.pack(">I", 1) + b"\x03" + struct.pack(">d", 2.25)
    check(read_constants(Reader(num8), number_size=8) == [2.25], "number size 8 reads an f64")
    one = struct.pack(">I", 1)
    for bad, what in ((b"\0\0", "a read past the end"),
                      (one + b"\x04" + struct.pack(">Q", 2) + b"ab", "a string without its NUL"),
                      (one + b"\x04" + struct.pack(">Q", MAX_STRING + 1), "an implausible length"),
                      (one + b"\x07", "an unknown tag")):
        try:
            read_constants(Reader(bad))
            check(False, f"{what} raises HksError")
        except HksError:
            check(True, f"{what} raises HksError")
    check(issubclass(HksError, ValueError), "HksError is a ValueError")
    print("selftest:", "OK" if not fails else f"{len(fails)} FAILED")
    return 1 if fails else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    print(__doc__)
    sys.exit(2)
