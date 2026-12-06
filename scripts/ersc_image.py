#!/usr/bin/env python3
"""The Seamless Co-op `ersc.dll` as this repo reads it: one image class and one build resolver.

`ersc.dll` is a normal file-layout PE, not a flat de-Arxan'd dump, so file offset does not equal
rva and every lookup goes through the section table (`pe_image.PeImage.rva_to_offset`). Most of
the module is an Oreans WinLicense VM section (`ERSC`, `.themida` in older builds): 11 MB of
ciphertext marked executable and writable. Real compiler-emitted code is the executable,
non-writable sections, selected by characteristics rather than by name because the name changed
once already.

Which file is which Seamless build is decided by the version banner inside it, never by the
directory it sits in: the launcher shuffles `SeamlessCoop/` and `_SeamlessCoop/`, and the user may
downgrade. Same rule, and the same reason, as `Image::locate` in `build-support/prologue_build.rs`.

This module used to be four copies: `locate-ersc-entry-points.py`'s `Pe` and build resolution,
`ersc-disas.py`'s build markers, and the `Image` classes of `disas-ersc.py` and `ersc-unwind.py`
(which also hard-coded one user's home directory). Those scripts now import it.

Reads the DLLs in place: AGENTS.md forbids copying or staging `ersc.dll`.

    python3 scripts/ersc_image.py              # every ersc.dll build found, by banner
    python3 scripts/ersc_image.py --selftest
"""

from __future__ import annotations

import bisect
import os
import re
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pe_image import (  # noqa: E402
    DIR_EXCEPTION,
    IMAGE_SCN_MEM_EXECUTE,
    IMAGE_SCN_MEM_WRITE,
    PeError,
    PeImage,
)

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ERSC_BASE = 0x180000000
RELATIVE_INSTALL = "steamapps/common/ELDEN RING/Game/SeamlessCoop/ersc.dll"
# Same cap, and the same reason, as MAX_CONTENT_MATCHES in build-support/prologue_build.rs.
MAX_MATCHES = 8

# `--build` names a Seamless version; a file is that build when it carries this banner.
BUILD_MARKERS = {
    "v199": "Seamless Co-op v1.9.9 by Yui",
    "v200": "Seamless Co-op v2.0.0 by Yui",
    "v201": "Seamless Co-op v2.0.1 by Yui",
    "v202": "Seamless Co-op v2.0.2 by Yui",
    "v203": "Seamless Co-op v2.0.3 by Yui",
}


class Pe(PeImage):
    """An `ersc.dll` image: the PE headers plus the lookups the Seamless tools share."""

    @property
    def image(self) -> bytes:
        """The file's bytes (the name the locator and `ersc-disas.py` have always used)."""
        return self.data

    @property
    def base(self) -> int:
        return self.image_base

    def off(self, rva):
        """File offset of `rva`, or None outside every section."""
        return self.rva_to_offset(rva)

    def section_of(self, rva):
        """Name of the section holding `rva`, or None."""
        sec = self.section_at(rva)
        return None if sec is None else sec.name

    def bytes_at_va(self, va, length):
        offset = self.rva_to_offset(va - ERSC_BASE)
        if offset is None:
            return None
        window = self.data[offset : offset + length]
        return window if len(window) == length else None

    def code_ranges(self):
        """`(file_offset, length, rva_of_that_offset)` per section holding real compiler-emitted code.

        Executable and not writable: scanning the writable VM section manufactures coincidental hits.
        """
        ranges = []
        for sec in self.sections:
            if sec.executable and not sec.writable and sec.raw_off + sec.raw_size <= len(self.data):
                ranges.append((sec.raw_off, sec.raw_size, sec.rva))
        return ranges

    def find(self, pattern, mask=None):
        """Every VA in real code where `pattern` matches under `mask` (`None` = exact)."""
        mask = mask if mask is not None else b"\x01" * len(pattern)
        anchor = pattern[0] if mask[0] else None
        hits = []
        for start, length, rva in self.code_ranges():
            at = start
            end = start + length - len(pattern)
            while at <= end and len(hits) < MAX_MATCHES:
                if anchor is None or self.data[at] == anchor:
                    window = self.data[at : at + len(pattern)]
                    if all(not k or window[i] == pattern[i] for i, k in enumerate(mask)):
                        hits.append(ERSC_BASE + rva + (at - start))
                at += 1
        return hits

    def version(self):
        """The first `Seamless...` UTF-16 banner, or 'unknown'."""
        for match in re.finditer(rb"S\0e\0a\0m\0l\0e\0s\0s\0", self.data):
            text = self.data[match.start() : match.start() + 120].decode("utf-16le", "replace")
            return text.split("\x00")[0]
        return "unknown"

    def describe(self):
        return f"{len(self.data)} bytes, PE timestamp {self.timestamp}, {self.version()!r}"

    def exception_functions(self):
        """Sorted `(begin, end)` from the exception directory the loader reads, to its first zero entry.

        That directory is not the `.pdata` section: the protector repointed it to a table that
        also covers the `ERSC` section (see `ersc-unwind.py`).
        """
        return sorted((b, e) for b, e, _u in self.runtime_functions(stop_at_zero=True))

    def pdata_section_entries(self):
        """`[(begin_rva, end_rva)]` from the `.pdata` section, in link order, to its first zero entry.

        The linker's own table over `.text`: an entry's index is a build-independent fact about
        where a function sits in link order, which is what `ersc-disas.py pdatamatch` leans on.
        """
        sec = self.section(".pdata")
        if sec is None:
            return []
        out = []
        for index in range(sec.vsize // 12):
            begin, end, _unwind = struct.unpack_from("<III", self.data, sec.raw_off + 12 * index)
            if begin == 0:
                break
            out.append((begin, end))
        return out


class FunctionTable:
    """`.pdata`-style function bounds over a Pe: containing-function lookup and overlap detection."""

    def __init__(self, funcs):
        self.funcs = sorted(funcs)
        self.starts = [s for s, _ in self.funcs]
        self._overlapping = None

    def fn_of(self, rva):
        i = bisect.bisect_right(self.starts, rva) - 1
        if i >= 0 and self.funcs[i][0] <= rva < self.funcs[i][1]:
            return self.funcs[i]
        return None

    def entry_is_sound(self, fn) -> bool:
        """Whether this entry is disjoint from every other one (see `disas-ersc.py --whole`)."""
        if self._overlapping is None:
            bad = set()
            reach = 0
            prev = None
            for start, end in self.funcs:
                if start < reach:
                    bad.add((start, end))
                    if prev is not None:
                        bad.add(prev)
                if end > reach:
                    reach, prev = end, (start, end)
            self._overlapping = bad
        return fn not in self._overlapping


# ---------------------------------------------------------------------------------------------
# Where the builds are
# ---------------------------------------------------------------------------------------------


def archive_roots(repo_root=REPO_ROOT):
    """Checkouts whose gitignored `vendor-archive/seamless/` may hold earlier builds.

    This checkout first, then the main checkout when this one is a linked worktree. The archive is
    gitignored, so a worktree under `.worktrees/` starts without one, and a re-pin -- which is
    exactly the job that wants a worktree -- then cannot find the build it is diffing from. A linked
    worktree's `.git` is a file reading `gitdir: <main>/.git/worktrees/<name>`, so the main
    checkout is read off it with no subprocess and no hard-coded path.
    """
    roots = [repo_root]
    marker = os.path.join(repo_root, ".git")
    if os.path.isfile(marker):
        try:
            with open(marker, encoding="utf-8") as handle:
                line = handle.readline().strip()
        except OSError:
            line = ""
        if line.startswith("gitdir:"):
            gitdir = os.path.normpath(os.path.join(repo_root, line.split(":", 1)[1].strip()))
            # <main>/.git/worktrees/<name> -> <main>
            if os.path.basename(os.path.dirname(gitdir)) == "worktrees":
                main = os.path.dirname(os.path.dirname(os.path.dirname(gitdir)))
                if main not in roots:
                    roots.append(main)
    return roots


def steam_roots():
    roots = []
    if os.environ.get("ME3_STEAM_DIR"):
        roots.append(os.environ["ME3_STEAM_DIR"])
    home = os.path.expanduser("~")
    roots.append(os.path.join(home, ".local/share/Steam"))
    roots.append(os.path.join(home, ".steam/steam"))
    return roots


def find_installed(explicit):
    """The same resolution order the build script uses, so both agree on which file is 'the' DLL."""
    if explicit:
        return explicit if os.path.isfile(explicit) else None
    if os.environ.get("ER_ERSC_DLL"):
        path = os.environ["ER_ERSC_DLL"]
        return path if os.path.isfile(path) else None
    for root in steam_roots():
        candidate = os.path.join(root, RELATIVE_INSTALL)
        if os.path.isfile(candidate):
            return candidate
    return None


def default_dll():
    """The path a single-image tool opens by default: `$ER_ERSC_DLL` as given, else the installed DLL.

    Unlike `find_installed` this always answers a path, so the tool's own open() names the file
    it could not read. With nothing installed it is the current user's native Steam location.
    """
    if os.environ.get("ER_ERSC_DLL"):
        return os.environ["ER_ERSC_DLL"]
    return find_installed(None) or os.path.join(os.path.expanduser("~"), ".local/share/Steam",
                                                 RELATIVE_INSTALL)


def ersc_candidates(explicit_installed, explicit_reference):
    """Every file that might be a build of `ersc.dll`, in the order they are tried.

    Both install directories, because the Seamless launcher shuffles them -- `SeamlessCoop/` is the
    live one and `_SeamlessCoop/` is where the previous build is left -- and the user may
    downgrade. The gitignored reference archive is listed last on purpose: the install directories
    still answer first, so nothing about which file is "installed" changes. Sorted so the ordering
    is stable rather than filesystem order.
    """
    candidates = []
    for explicit in (explicit_installed, explicit_reference):
        if explicit:
            candidates.append(explicit)
    for variable in ("ER_ERSC_DLL", "ER_ERSC_DLL_REFERENCE"):
        if os.environ.get(variable):
            candidates.append(os.environ[variable])
    for root in steam_roots():
        game = os.path.join(root, "steamapps/common/ELDEN RING/Game")
        candidates.append(os.path.join(game, "SeamlessCoop", "ersc.dll"))
        candidates.append(os.path.join(game, "_SeamlessCoop", "ersc.dll"))
    for root in archive_roots():
        archive = os.path.join(root, "vendor-archive", "seamless")
        if os.path.isdir(archive):
            for name in sorted(os.listdir(archive)):
                if name.startswith("ersc-") and name.endswith(".dll"):
                    candidates.append(os.path.join(archive, name))
    seen, ordered = set(), []
    for candidate in candidates:
        real = os.path.realpath(candidate)
        if real not in seen and os.path.isfile(candidate):
            seen.add(real)
            ordered.append(candidate)
    return ordered


def load_pe(path):
    try:
        return Pe.load(path)
    except (ValueError, struct.error, OSError):
        return None


def match_marker(pe, marker):
    return marker.encode("utf-16le") in pe.data


def available_builds():
    """`{build_name: path}` for every version marker found among the candidate files."""
    found = {}
    for path in ersc_candidates(None, None):
        pe = load_pe(path)
        if pe is None:
            continue
        for name, marker in BUILD_MARKERS.items():
            if name not in found and match_marker(pe, marker):
                found[name] = path
    return found


def load_build(which):
    """`(Pe, path)` of the file carrying build `which`'s banner; exits naming what is present."""
    marker = BUILD_MARKERS.get(which)
    if marker is None:
        raise SystemExit(f"unknown --build {which!r}; known: {', '.join(sorted(BUILD_MARKERS))}")
    found = available_builds()
    path = found.get(which)
    if not path:
        have = ", ".join(f"{k}={v}" for k, v in sorted(found.items())) or "none"
        raise SystemExit(
            f"no ersc.dll carrying {marker!r} was found.\n"
            f"  builds present: {have}\n"
            "  archive a copy at vendor-archive/seamless/ersc-<version>.dll, or point\n"
            "  ER_ERSC_DLL / ER_ERSC_DLL_REFERENCE at it."
        )
    return Pe.load(path), path


def synth_pe(payload, decoy):
    """A minimal PE32+ with one `.text` (exec, not writable) and one packer-style `VM` section
    (exec and writable). `payload` goes in both, so a locator that does not exclude writable
    executable sections reports two hits where it must report one."""
    text_raw, vm_raw = 0x400, 0x600
    text_rva, vm_rva = 0x1000, 0x2000
    image = bytearray(0x1000)
    struct.pack_into("<I", image, 0x3C, 0x80)
    pe = 0x80
    image[pe : pe + 4] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", image, pe + 4, 0x8664, 2, 0, 0, 0, 0xF0, 0x2022)
    struct.pack_into("<H", image, pe + 24, 0x20B)
    table = pe + 24 + 0xF0
    for index, (name, rva, ptr, chars) in enumerate(
        [
            (b".text", text_rva, text_raw, IMAGE_SCN_MEM_EXECUTE),
            (b"VM", vm_rva, vm_raw, IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_WRITE),
        ]
    ):
        entry = table + 40 * index
        image[entry : entry + 8] = name.ljust(8, b"\0")
        struct.pack_into("<IIII", image, entry + 8, 0x200, rva, 0x200, ptr)
        struct.pack_into("<I", image, entry + 36, chars)
    image[text_raw : text_raw + len(payload)] = payload
    image[vm_raw : vm_raw + len(decoy)] = decoy
    return bytes(image), ERSC_BASE + text_rva


def selftest():
    failures = []
    payload = bytes([0x55, 0x41, 0x57, 0x48, 0x81, 0xEC, 0x88, 0x01, 0x00, 0x00, 0xC3])
    image, payload_va = synth_pe(payload, payload)
    pe = Pe(image)
    if pe.find(payload) != [payload_va]:
        failures.append(f"find returned {[hex(h) for h in pe.find(payload)]}, want only 0x{payload_va:x}")
    if pe.bytes_at_va(payload_va, len(payload)) != payload:
        failures.append("bytes_at_va did not read back the payload")
    if pe.code_ranges() != [(0x400, 0x200, 0x1000)]:
        failures.append(f"code_ranges kept the writable VM section: {pe.code_ranges()}")
    if (pe.off(0x1005), pe.section_of(0x2005), pe.section_of(0x9000)) != (0x405, "VM", None):
        failures.append("off/section_of disagree with the section table")
    table = FunctionTable([(0x10, 0x20), (0x20, 0x30), (0x40, 0x100), (0x50, 0x60)])
    if table.fn_of(0x25) != (0x20, 0x30) or table.fn_of(0x35) is not None:
        failures.append("fn_of")
    if not table.entry_is_sound((0x10, 0x20)) or table.entry_is_sound((0x50, 0x60)) \
            or table.entry_is_sound((0x40, 0x100)):
        failures.append("entry_is_sound did not flag the overlapping pair")
    import tempfile

    with tempfile.TemporaryDirectory() as tmp:
        main = os.path.join(tmp, "main")
        linked = os.path.join(main, ".worktrees", "pin")
        os.makedirs(os.path.join(main, ".git", "worktrees", "pin"))
        os.makedirs(linked)
        with open(os.path.join(linked, ".git"), "w", encoding="utf-8") as handle:
            handle.write(f"gitdir: {os.path.join(main, '.git', 'worktrees', 'pin')}\n")
        if archive_roots(linked) != [linked, main]:
            failures.append(f"archive_roots({linked!r}) gave {archive_roots(linked)}")
        if archive_roots(main) != [main]:
            failures.append(f"archive_roots on a main checkout gave {archive_roots(main)}")
    if len(set(BUILD_MARKERS.values())) != len(BUILD_MARKERS):
        failures.append("two builds share a banner")
    if not isinstance(pe, PeImage) or DIR_EXCEPTION != 3 or not issubclass(PeError, ValueError):
        failures.append("pe_image interface changed")
    for line in failures:
        print("FAIL", line)
    print(f"ersc_image selftest: {'FAILED' if failures else 'ok'} ({len(failures)} failure(s))")
    return 1 if failures else 0


def main(argv=None):
    import argparse

    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args(argv)
    if args.selftest:
        return selftest()
    found = available_builds()
    for name in sorted(BUILD_MARKERS):
        print(f"{name}: {found.get(name, '-')}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
