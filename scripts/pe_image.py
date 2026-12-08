#!/usr/bin/env python3
"""PE32/PE32+ header and section-table parsing, in one place.

Thirty-odd scripts in this directory used to read `e_lfanew`, the COFF header and the section
table themselves, each with its own tuple order and its own idea of a section's size. This module
is that read, once, with a plain importable name and no import side effects, for
`function_extent.py`, `er_game_image.py`, `ersc_image.py` and the rest to build on.

Two layouts, and the caller says which:

  * A file-layout image (a `.dll`/`.exe` on disk, `ersc.dll`): sections sit at their raw file
    offsets, so an rva goes through `rva_to_offset`.
  * A flat (mapped) image (the de-Arxan'd `eldenring-deobf-*.bin` dumps): file offset == rva for
    every section, so an rva indexes `data` directly and `rva_to_offset` is not needed.

A section's extent is `max(virtual size, raw size)`: a `.data` whose virtual size exceeds its raw
size has a zero-filled tail still inside it, and a packed section can be the other way round.

    python3 scripts/pe_image.py <image>          # headers and section table
    python3 scripts/pe_image.py --selftest
"""

from __future__ import annotations

import struct
import sys

IMAGE_SCN_MEM_EXECUTE = 0x2000_0000
IMAGE_SCN_MEM_READ = 0x4000_0000
IMAGE_SCN_MEM_WRITE = 0x8000_0000

# Data directory indices.
DIR_EXPORT = 0
DIR_IMPORT = 1
DIR_RESOURCE = 2
DIR_EXCEPTION = 3
DIR_BASERELOC = 5
DIR_DEBUG = 6
DIR_TLS = 9
DIR_IAT = 12

MAGIC_PE32 = 0x10B
MAGIC_PE32_PLUS = 0x20B


class PeError(ValueError):
    """The bytes are not a PE image this module can read."""


class Section:
    """One section-table entry. `raw_off`/`raw_size` are the file layout; `rva`/`vsize` the mapped one."""

    __slots__ = ("name", "rva", "vsize", "raw_off", "raw_size", "chars")

    def __init__(self, name, rva, vsize, raw_off, raw_size, chars):
        self.name = name
        self.rva = rva
        self.vsize = vsize
        self.raw_off = raw_off
        self.raw_size = raw_size
        self.chars = chars

    def __repr__(self):
        return (f"Section({self.name!r}, rva=0x{self.rva:x}, vsize=0x{self.vsize:x}, "
                f"raw_off=0x{self.raw_off:x}, raw_size=0x{self.raw_size:x}, chars=0x{self.chars:x})")

    @property
    def size(self) -> int:
        """The section's extent: `max(virtual size, raw size)`."""
        return max(self.vsize, self.raw_size)

    @property
    def executable(self) -> bool:
        return bool(self.chars & IMAGE_SCN_MEM_EXECUTE)

    @property
    def writable(self) -> bool:
        return bool(self.chars & IMAGE_SCN_MEM_WRITE)

    def contains_rva(self, rva: int) -> bool:
        return self.rva <= rva < self.rva + self.size

    def contains_offset(self, offset: int) -> bool:
        return self.raw_off <= offset < self.raw_off + self.raw_size


class PeImage:
    """The headers of one PE image: COFF fields, optional-header fields, data directories, sections."""

    def __init__(self, data: bytes, path=None):
        self.path = path
        self.data = data
        # The wording is function_extent.Refuse's, which passes these messages through unchanged.
        where = f"{path}: " if path else ""
        if len(data) < 0x40:
            raise PeError(f"{where}image is too short to carry a PE header")
        e_lfanew = struct.unpack_from("<I", data, 0x3C)[0]
        if e_lfanew + 24 > len(data) or data[e_lfanew : e_lfanew + 4] != b"PE\0\0":
            raise PeError(f"{where}image does not start with a PE signature at e_lfanew")
        self.e_lfanew = e_lfanew
        (self.machine, count, self.timestamp, _symtab, _nsyms, opt_size,
         self.characteristics) = struct.unpack_from("<HHIIIHH", data, e_lfanew + 4)
        opt = e_lfanew + 24
        self.optional_offset = opt
        self.optional_size = opt_size
        self.magic = struct.unpack_from("<H", data, opt)[0] if opt_size >= 2 else 0
        plus = self.magic == MAGIC_PE32_PLUS
        if opt_size >= 0x14:
            self.entry_rva = struct.unpack_from("<I", data, opt + 16)[0]
        else:
            self.entry_rva = 0
        if plus and opt_size >= 0x20:
            self.image_base = struct.unpack_from("<Q", data, opt + 24)[0]
        elif opt_size >= 0x20:
            self.image_base = struct.unpack_from("<I", data, opt + 28)[0]
        else:
            self.image_base = 0
        self.size_of_image = struct.unpack_from("<I", data, opt + 56)[0] if opt_size >= 60 else 0
        # PE32+ has 112 bytes before the data directories, PE32 96; NumberOfRvaAndSizes precedes them.
        dirs = opt + (112 if plus else 96)
        self.directories = []
        if opt_size >= (112 if plus else 96):
            ndirs = struct.unpack_from("<I", data, dirs - 4)[0]
            for index in range(min(ndirs, 16)):
                if dirs + index * 8 + 8 > opt + opt_size:
                    break
                self.directories.append(struct.unpack_from("<II", data, dirs + index * 8))
        table = opt + opt_size
        self.section_table_offset = table
        self.sections: list[Section] = []
        for index in range(count):
            off = table + index * 40
            if off + 40 > len(data):
                raise PeError(f"{where}section header {index} runs past the end of the image")
            name = data[off : off + 8].rstrip(b"\0").decode("latin1")
            vsize, rva, raw_size, raw_off = struct.unpack_from("<IIII", data, off + 8)
            chars = struct.unpack_from("<I", data, off + 36)[0]
            self.sections.append(Section(name, rva, vsize, raw_off, raw_size, chars))

    @classmethod
    def load(cls, path) -> "PeImage":
        with open(path, "rb") as handle:
            return cls(handle.read(), path)

    @property
    def is_pe32_plus(self) -> bool:
        return self.magic == MAGIC_PE32_PLUS

    def directory(self, index: int) -> tuple[int, int]:
        """`(rva, size)` of data directory `index`, or `(0, 0)` when the image has none."""
        return self.directories[index] if index < len(self.directories) else (0, 0)

    def section(self, name: str) -> Section | None:
        """The first section called `name`."""
        return next((s for s in self.sections if s.name == name), None)

    def section_at(self, rva: int) -> Section | None:
        """The section whose extent holds `rva`."""
        return next((s for s in self.sections if s.contains_rva(rva)), None)

    def section_at_offset(self, offset: int) -> Section | None:
        """The section whose raw bytes hold file offset `offset` (file layout)."""
        return next((s for s in self.sections if s.contains_offset(offset)), None)

    def rva_to_offset(self, rva: int) -> int | None:
        """File offset of `rva` in a file-layout image, or None outside every section."""
        sec = self.section_at(rva)
        return None if sec is None else sec.raw_off + (rva - sec.rva)

    def offset_to_rva(self, offset: int) -> int | None:
        """The rva a file offset maps to in a file-layout image, or None outside every section."""
        sec = self.section_at_offset(offset)
        return None if sec is None else sec.rva + (offset - sec.raw_off)

    def runtime_functions(self, flat: bool = False, stop_at_zero: bool = False):
        """`[(begin, end, unwind)]` rvas from the exception directory, in table order.

        `flat` says the image is mapped (offset == rva). `stop_at_zero` ends the walk at the first
        all-zero begin, the way a padded `.pdata` is read; otherwise zero entries are skipped.
        """
        rva, size = self.directory(DIR_EXCEPTION)
        if not size:
            return []
        start = rva if flat else self.rva_to_offset(rva)
        if start is None:
            return []
        out = []
        for offset in range(start, min(start + size, len(self.data)) - 11, 12):
            begin, end, unwind = struct.unpack_from("<III", self.data, offset)
            if begin == 0 and stop_at_zero:
                break
            if begin or end:
                out.append((begin, end, unwind))
        return out


def data_directory(data: bytes, index: int) -> tuple[int, int]:
    """`(rva, size)` of data directory `index`, read with no signature or section-table check.

    For callers that only need one directory and are handed minimal images (function_extent's
    `runtime_functions`, whose selftests build a header with nothing but e_lfanew, the magic and
    directory 3). PE32+ has 112 bytes of optional header before the directories, PE32 96.
    """
    e_lfanew = struct.unpack_from("<I", data, 0x3C)[0]
    magic = struct.unpack_from("<H", data, e_lfanew + 24)[0]
    directories = e_lfanew + 24 + (112 if magic == MAGIC_PE32_PLUS else 96)
    return struct.unpack_from("<II", data, directories + index * 8)


def pe_timestamp(path) -> int | None:
    """The `COFF TimeDateStamp` of the PE file at `path`, or None when it is unreadable or not a PE.

    This is the link identity a loaded shell prints on its `build` line (`pe=0x...`), so comparing
    the two ties the binary on disk to the binary that ran. `er-dll-provenance.py` records it and
    `er-runtime-evidence.py` compares against it, so both read it here and agree byte for byte.

    Unlike `PeImage`, which raises `PeError`, this returns None on a missing file, a non-MZ file or
    a missing `PE\\0\\0` signature: both callers treat "no stamp" as an answer, not an error. Only
    the first 0x400 bytes are read, which holds the DOS header and the COFF header of every DLL
    this workspace links.
    """
    try:
        with open(path, "rb") as handle:
            head = handle.read(0x400)
    except OSError:
        return None
    if len(head) < 0x40 or head[:2] != b"MZ":
        return None
    offset = struct.unpack_from("<I", head, 0x3C)[0]
    if offset + 12 > len(head) or head[offset : offset + 4] != b"PE\0\0":
        return None
    return struct.unpack_from("<I", head, offset + 8)[0]


def _synthetic(sections, plus=True, image_base=0x180000000, pdata=None):
    """A minimal PE with the given `(name, rva, vsize, raw_off, raw_size, chars)` sections."""
    e_lfanew = 0x80
    opt_size = 0xF0 if plus else 0xE0
    table = e_lfanew + 24 + opt_size
    end = max([table + 40 * len(sections)] + [s[3] + s[4] for s in sections])
    data = bytearray(end)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, e_lfanew)
    data[e_lfanew : e_lfanew + 4] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", data, e_lfanew + 4, 0x8664, len(sections), 0x1234, 0, 0, opt_size, 0x22)
    opt = e_lfanew + 24
    struct.pack_into("<H", data, opt, MAGIC_PE32_PLUS if plus else MAGIC_PE32)
    struct.pack_into("<I", data, opt + 16, 0x1010)
    if plus:
        struct.pack_into("<Q", data, opt + 24, image_base)
    else:
        struct.pack_into("<I", data, opt + 28, image_base & 0xFFFFFFFF)
    struct.pack_into("<I", data, opt + 56, 0x9000)
    dirs = opt + (112 if plus else 96)
    struct.pack_into("<I", data, dirs - 4, 16)
    if pdata:
        struct.pack_into("<II", data, dirs + DIR_EXCEPTION * 8, *pdata)
    for index, (name, rva, vsize, raw_off, raw_size, chars) in enumerate(sections):
        off = table + index * 40
        data[off : off + 8] = name.encode().ljust(8, b"\0")
        struct.pack_into("<IIII", data, off + 8, vsize, rva, raw_size, raw_off)
        struct.pack_into("<I", data, off + 36, chars)
    return data


def selftest() -> int:
    failures = []

    def check(label, got, want):
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    rx = IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ
    rw = IMAGE_SCN_MEM_READ | IMAGE_SCN_MEM_WRITE
    data = _synthetic([(".text", 0x1000, 0x180, 0x400, 0x200, rx),
                       (".data", 0x2000, 0x900, 0x600, 0x200, rw),
                       (".pdata", 0x3000, 0x24, 0x800, 0x200, IMAGE_SCN_MEM_READ)],
                      pdata=(0x3000, 0x24))
    struct.pack_into("<III", data, 0x800, 0x1000, 0x1040, 0x2000)
    struct.pack_into("<III", data, 0x80C, 0x1040, 0x1100, 0x2010)
    img = PeImage(bytes(data))
    check("machine", img.machine, 0x8664)
    check("timestamp", img.timestamp, 0x1234)
    check("pe32+", img.is_pe32_plus, True)
    check("image_base", img.image_base, 0x180000000)
    check("entry_rva", img.entry_rva, 0x1010)
    check("size_of_image", img.size_of_image, 0x9000)
    check("section names", [s.name for s in img.sections], [".text", ".data", ".pdata"])
    check("text size is max(v, raw)", img.section(".text").size, 0x200)
    check("data size is max(v, raw)", img.section(".data").size, 0x900)
    check("data zero tail is inside .data", img.section_at(0x2800).name, ".data")
    check("outside", img.section_at(0x5000), None)
    check("rva_to_offset", img.rva_to_offset(0x1010), 0x410)
    check("offset_to_rva", img.offset_to_rva(0x610), 0x2010)
    check("offset outside raw", img.offset_to_rva(0x100), None)
    check("executable", (img.section(".text").executable, img.section(".data").executable), (True, False))
    check("writable", img.section(".data").writable, True)
    check("exception dir", img.directory(DIR_EXCEPTION), (0x3000, 0x24))
    check("data_directory agrees", data_directory(bytes(data), DIR_EXCEPTION), (0x3000, 0x24))
    bare = bytearray(0x200)
    struct.pack_into("<I", bare, 0x3C, 0x80)
    struct.pack_into("<H", bare, 0x80 + 24, MAGIC_PE32_PLUS)
    struct.pack_into("<II", bare, 0x80 + 24 + 112 + DIR_EXCEPTION * 8, 0x100, 0x18)
    check("data_directory needs no signature", data_directory(bytes(bare), DIR_EXCEPTION), (0x100, 0x18))
    check("runtime_functions", img.runtime_functions(), [(0x1000, 0x1040, 0x2000), (0x1040, 0x1100, 0x2010)])
    check("runtime_functions stop", img.runtime_functions(stop_at_zero=True),
          [(0x1000, 0x1040, 0x2000), (0x1040, 0x1100, 0x2010)])
    pe32 = PeImage(bytes(_synthetic([(".text", 0x1000, 0x10, 0x400, 0x200, rx)], plus=False,
                                    image_base=0x400000)))
    check("pe32 image_base", (pe32.is_pe32_plus, pe32.image_base), (False, 0x400000))
    for bad, label in ((b"MZ" + bytes(10), "short"), (bytes(0x100), "no signature")):
        try:
            PeImage(bad)
        except PeError:
            pass
        else:
            failures.append(f"{label}: no PeError")
    import tempfile
    from pathlib import Path

    with tempfile.TemporaryDirectory() as tmp:
        pe_file = Path(tmp) / "synthetic.dll"
        pe_file.write_bytes(bytes(data))
        check("pe_timestamp synthetic", pe_timestamp(pe_file), 0x1234)
        check("pe_timestamp agrees with PeImage", pe_timestamp(pe_file), PeImage.load(pe_file).timestamp)
        text_file = Path(tmp) / "notes.txt"
        text_file.write_bytes(b"not a portable executable\n" * 4)
        check("pe_timestamp non-MZ", pe_timestamp(text_file), None)
        no_sig = bytearray(0x200)
        no_sig[:2] = b"MZ"
        struct.pack_into("<I", no_sig, 0x3C, 0x80)
        no_sig_file = Path(tmp) / "nosig.dll"
        no_sig_file.write_bytes(bytes(no_sig))
        check("pe_timestamp no PE signature", pe_timestamp(no_sig_file), None)
        far = bytearray(0x200)
        far[:2] = b"MZ"
        struct.pack_into("<I", far, 0x3C, 0x3F8)
        far_file = Path(tmp) / "far.dll"
        far_file.write_bytes(bytes(far))
        check("pe_timestamp e_lfanew past the head", pe_timestamp(far_file), None)
        check("pe_timestamp missing file", pe_timestamp(Path(tmp) / "absent.dll"), None)
        check("pe_timestamp directory", pe_timestamp(Path(tmp)), None)
    for line in failures:
        print("FAIL", line)
    print(f"pe_image selftest: {'FAILED' if failures else 'ok'} ({len(failures)} failure(s))")
    return 1 if failures else 0


def main(argv=None) -> int:
    import argparse

    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("image", nargs="?")
    parser.add_argument("--selftest", action="store_true")
    parser.add_argument("--adjust-vma", metavar="VA",
                        help="print, in decimal, the objdump --adjust-vma that makes file offsets of a "
                             "file-layout image read as VAs within the section holding VA "
                             "(image base + section rva - section raw offset); exit 1 outside "
                             "every section. disas-va.sh and dump-data-va.sh use it")
    args = parser.parse_args(argv)
    if args.selftest:
        return selftest()
    if not args.image:
        parser.error("image is required unless --selftest")
    img = PeImage.load(args.image)
    if args.adjust_vma is not None:
        rva = int(args.adjust_vma, 0) - img.image_base
        sec = img.section_at(rva)
        if sec is None:
            print(f"pe_image: rva {rva:#x} is in no section of {args.image}", file=sys.stderr)
            return 1
        print(img.image_base + sec.rva - sec.raw_off)
        return 0
    print(f"{args.image}: machine 0x{img.machine:x}, {'PE32+' if img.is_pe32_plus else 'PE32'}, "
          f"base 0x{img.image_base:x}, entry rva 0x{img.entry_rva:x}, timestamp {img.timestamp}")
    for s in img.sections:
        flags = ("r" if s.chars & IMAGE_SCN_MEM_READ else "-") + ("w" if s.writable else "-") + \
                ("x" if s.executable else "-")
        print(f"  {s.name:<8} rva 0x{s.rva:08x} vsize 0x{s.vsize:08x} raw 0x{s.raw_off:08x}+0x{s.raw_size:08x} {flags}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
