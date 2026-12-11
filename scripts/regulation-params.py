#!/usr/bin/env python3
"""Read PARAM row ids straight out of the installed `regulation.bin`, offline.

No Smithbox, no dotnet, no WitchyBND, no pip: `python3` (3.14+, for the stdlib
`compression.zstd`) plus `openssl` are the whole toolchain. The four stages --
AES-256-CBC, DCX/zstd, BND4, PARAM -- are the ones validated against the 1.16.2
install; every one of them self-checks against a magic or a length, so a wrong
key or a format change fails loudly rather than producing plausible garbage.

    python3 scripts/regulation-params.py EquipParamWeapon
    python3 scripts/regulation-params.py --contains 16110217 EquipParamWeapon
    python3 scripts/regulation-params.py --selftest

Other scripts import it for the stages (`decrypt`, `dcx_unpack`, `bnd4_entries`, `load_files`,
`load_param`, `param_key`) and the row readers (`param_row_ids`, `param_row_index`,
`param_row_slices`); check-starting-classes.py, a check.sh gate, is one of them, so those
names are an interface. So are the regulation finder (`find_regulation`, `locate_regulation`,
`DEFAULT_REGULATION`) and the gates' report of a regulation they could not read
(`missing_regulation`, `could_not_look`).

Field names need a paramdef this does not have. Row IDS do not, which is what
makes this enough to answer "is this id a row at all" -- the question that
decides whether an id the game handed us can be looked up by name.
"""

import argparse
import os
import struct
import sys
import tempfile
from pathlib import Path

# Consumers load this file by path (`er_sibling.load`, or a bare `spec_from_file_location` in
# test-regulation-params-zstd-skip.py), so its own directory may not be on sys.path yet.
_SCRIPTS_DIR = os.path.dirname(os.path.abspath(__file__))
if _SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, _SCRIPTS_DIR)
import er_run_lib  # noqa: E402 - repo-local, found through the sys.path line above
import starved_or_hung  # noqa: E402 - repo-local, found through the sys.path line above

# `compression.zstd` is Python 3.14 and newer only (PEP 784), and this import used to be bare.
#
# The dev box runs 3.14, so it resolved here and every local run was green. GitHub's
# ubuntu-latest ships an older 3.x, where the same line raises
# `ModuleNotFoundError: No module named 'compression'` -- at import time, before any argument
# parsing, so it took down every consumer that merely imports this module for its PARAM
# readers and never decompresses anything. Measured in CI run 33793058851: it reached
# check.sh through check-moveset-table.py -> er-moveset-table-gen.py -> er-param-read.py:16
# -> here, and both the gate and its own `--selftest` died with a raw traceback that reads
# like a real failure rather than a missing interpreter feature.
#
# The worst part was the selftest: a gate whose self-test depends on an interpreter the
# runner does not have cannot detect its own unavailability, so it reads as proof when it is
# silence. Deferring the failure to the one function that actually needs zstd lets an absent
# decompressor be reported the way this file already reports an absent regulation -- see
# `could_not_look` below: a printed skip, never a silent exit 0.
try:
    from compression import zstd
except ModuleNotFoundError as _zstd_import_error:  # pragma: no cover - interpreter-dependent
    zstd = None
    ZSTD_UNAVAILABLE = (
        f"this interpreter has no `compression.zstd` ({_zstd_import_error}); it is stdlib "
        f"in Python 3.14+ (PEP 784) and this is "
        f"{sys.version_info.major}.{sys.version_info.minor}"
    )
else:
    ZSTD_UNAVAILABLE = None


class ZstdUnavailable(RuntimeError):
    """Raised instead of decompressing when the interpreter has no zstd.

    A distinct type so a caller can tell "I could not look" apart from "I looked and the
    answer is no" -- the same distinction ER_ALLOW_MISSING_REGULATION draws for the game
    file. Catch this to skip; do not catch it to pass.
    """


def require_zstd():
    """Fail loudly, and only at the point of use, when zstd is missing."""
    if zstd is None:
        raise ZstdUnavailable(ZSTD_UNAVAILABLE)

# SoulsFormats `RegulationKey.EldenRing`.
REGULATION_KEY = "99BFFC366A6BC8C6F5827D093602D676C42892A01C207FB024D3AF4E493FEF99"

#: Variables naming the regulation file itself. When both are set, ER_REGULATION_BIN wins;
#: ER_REGULATION is the name check-starting-classes and diff-regulation-params read before they
#: shared this finder, so both keep working.
REGULATION_FILE_ENV = ("ER_REGULATION_BIN", "ER_REGULATION")

#: The Steam library roots, under the user's home, that the default search tries in order.
STEAM_ROOTS = (".local/share/Steam", ".steam/steam")


def _regulation_from_env():
    """The regulation.bin an environment variable names, or None when none is set.

    The file variables (`REGULATION_FILE_ENV`) first, then the game directory:
    `er_run_lib.installed_game_dir`, which reads ER_GAME_DIR, then ME3_STEAM_DIR. An empty value
    counts as unset.
    """
    for name in REGULATION_FILE_ENV:
        explicit = os.environ.get(name)
        if explicit:
            return Path(explicit)
    if os.environ.get("ER_GAME_DIR") or os.environ.get("ME3_STEAM_DIR"):
        return er_run_lib.installed_game_dir() / "regulation.bin"
    return None


def _steam_candidates():
    home = Path.home()
    return [home / root / "steamapps/common/ELDEN RING/Game/regulation.bin" for root in STEAM_ROOTS]


def find_regulation():
    """The installed regulation.bin as a Path, which may not exist. Never raises.

    The path an environment variable names (`_regulation_from_env`), else the first Steam root
    that holds the file, else the first root. A gate that must report a missing file under
    ER_ALLOW_MISSING_REGULATION takes this path and calls `missing_regulation` itself.
    """
    named = _regulation_from_env()
    if named is not None:
        return named
    candidates = _steam_candidates()
    return next((c for c in candidates if c.is_file()), candidates[0])


def locate_regulation():
    """`find_regulation`, but exits naming every place it looked when no root holds the file.

    A path an environment variable names is returned as it is, whether or not it exists.
    """
    named = _regulation_from_env()
    if named is not None:
        return named
    candidates = _steam_candidates()
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    raise SystemExit(
        "regulation.bin not found; set ER_REGULATION_BIN, ER_REGULATION or ER_GAME_DIR. "
        "Looked in:\n  " + "\n  ".join(str(c) for c in candidates)
    )


#: Read at import by dump-param-rows, er-param-read, er-mechanics-attack-similarity,
#: map-region-place-names and elden_ring_invasion_range, so it stays a str.
DEFAULT_REGULATION = str(find_regulation())

#: Explicit opt-out for an environment that genuinely cannot have the game installed (CI).
#: Set to 1 to downgrade a missing regulation from a failure to a printed skip. Absent this,
#: a missing regulation is exit 2 -- "could not look" must never read as "agreed".
ALLOW_MISSING_REGULATION_ENV = "ER_ALLOW_MISSING_REGULATION"


def could_not_look(why, what):
    """Report a regulation a gate could not read. Returns the exit code to use.

    `why` says what went wrong (an absent file, an interpreter without zstd); `what` names what
    the gate checks. Exit 2, or 0 with a printed `SKIPPED` line when ER_ALLOW_MISSING_REGULATION=1.
    """
    if os.environ.get(ALLOW_MISSING_REGULATION_ENV) == "1":
        print(
            f"SKIPPED: {why}, and {ALLOW_MISSING_REGULATION_ENV}=1. {what} was NOT checked.",
            file=sys.stderr,
        )
        return 0
    print(f"FAIL: {why}", file=sys.stderr)
    print(
        f"      set ER_REGULATION_BIN, ER_REGULATION or ER_GAME_DIR, or pass the path, or set\n"
        f"      {ALLOW_MISSING_REGULATION_ENV}=1 on a machine that cannot have the game. This\n"
        f"      exits 2 rather than passing, because {what} drifts SILENTLY and 'could not\n"
        f"      look' is not evidence of agreement.",
        file=sys.stderr,
    )
    return 2


def missing_regulation(path, what):
    """Report an absent regulation at `path` (`could_not_look`). Returns the exit code to use."""
    return could_not_look(f"no regulation.bin at {path}", what)


def decrypt(path):
    """Stage 1: AES-256-CBC, IV = the file's first 16 bytes."""
    raw = open(path, "rb").read()
    iv, ciphertext = raw[:16], raw[16:]
    ciphertext = ciphertext[: len(ciphertext) // 16 * 16]
    with tempfile.TemporaryDirectory() as work:
        enc = os.path.join(work, "ct")
        dec = os.path.join(work, "pt")
        open(enc, "wb").write(ciphertext)
        starved_or_hung.run(
            ["openssl", "enc", "-d", "-aes-256-cbc", "-nopad",
             "-K", REGULATION_KEY, "-iv", iv.hex(), "-in", enc, "-out", dec],
            check=True,
            capture_output=False,
            # Two megabytes of AES is instant; 30 s of it means openssl is stuck on something
            # that is not this file -- unless the check suite's SCHED_IDLE starves it, which the
            # windows of scripts/starved_or_hung.py tell apart from a hang.
            window=30,
        )
        plain = open(dec, "rb").read()
    if plain[:4] != b"DCX\0":
        raise SystemExit(f"decrypt produced {plain[:8]!r}, not a DCX -- wrong key or file")
    return plain


def dcx_unpack(dcx):
    """Stage 2: DCX header (big-endian) wrapping a zstd payload.

    The payload is sliced to its declared compressed size rather than "to the end of the
    file": the stdlib decompressor rejects trailing bytes after the frame, and the DCX
    carries a DCA footer after it.
    """
    uncompressed = struct.unpack_from(">I", dcx, 0x1C)[0]
    compressed = struct.unpack_from(">I", dcx, 0x20)[0]
    data_offset = struct.unpack_from(">I", dcx, 0x14)[0]
    if dcx[0x24:0x28] != b"DCP\0" or dcx[0x28:0x2C] != b"ZSTD":
        raise SystemExit(f"unexpected DCX compression {dcx[0x24:0x2C]!r}")
    require_zstd()
    out = zstd.decompress(dcx[data_offset : data_offset + compressed])
    if len(out) != uncompressed or out[:4] != b"BND4":
        raise SystemExit(f"DCX payload is {len(out)} bytes of {out[:4]!r}, wanted {uncompressed} of BND4")
    return out


def bnd4_entries(bnd):
    """Stage 3: BND4 directory -> {name: bytes}. Every regulation entry is stored uncompressed."""
    count = struct.unpack_from("<i", bnd, 0x0C)[0]
    files = {}
    for index in range(count):
        header = 0x40 + index * 0x24
        size = struct.unpack_from("<q", bnd, header + 0x10)[0]
        data_offset = struct.unpack_from("<I", bnd, header + 0x18)[0]
        name_offset = struct.unpack_from("<I", bnd, header + 0x20)[0]
        end = name_offset
        while bnd[end : end + 2] != b"\x00\x00":
            end += 2
        files[bnd[name_offset:end].decode("utf-16-le")] = bnd[data_offset : data_offset + size]
    return files


def param_row_ids(param):
    """Stage 4: PARAM row index -> ids, in file order."""
    row_count = struct.unpack_from("<H", param, 0x0A)[0]
    return [struct.unpack_from("<i", param, 0x40 + index * 24)[0] for index in range(row_count)]


def param_row_index(param):
    """Stage 4: PARAM row index -> ([(id, data_offset)], ParamdefDataVersion), in file order."""
    row_count = struct.unpack_from("<H", param, 0x0A)[0]
    data_version = struct.unpack_from("<H", param, 0x08)[0]
    rows = []
    for index in range(row_count):
        base = 0x40 + index * 24
        rows.append((
            struct.unpack_from("<i", param, base)[0],
            struct.unpack_from("<q", param, base + 8)[0],
        ))
    return rows, data_version


def param_row_slices(param):
    """Stage 4: PARAM rows as [(id, row_bytes, row_size)], in file order.

    The row size is not stored in the PARAM; it is the smallest gap between consecutive row
    data offsets. A PARAM with fewer than two rows has no gap and yields an empty list.
    """
    row_count = struct.unpack_from("<H", param, 0x0A)[0]
    # Row index entry, 24 bytes: id<i, pad<i, dataOffset<q, nameOffset<q.
    index = [struct.unpack_from("<iiqq", param, 0x40 + i * 24) for i in range(row_count)]
    offsets = sorted(offset for _, _, offset, _ in index)
    if len(offsets) < 2:
        return []
    row_size = min(b - a for a, b in zip(offsets, offsets[1:]))
    return [(row_id, param[off : off + row_size], row_size) for row_id, _, off, _ in index]


def load_files(regulation=None):
    """Stages 1-3 in one call: {BND4 entry name: PARAM bytes}."""
    return bnd4_entries(dcx_unpack(decrypt(str(regulation or DEFAULT_REGULATION))))


def param_key(files, stem, ignore_case=False):
    """The BND4 entry name whose basename is `<stem>.param`, or None.

    Entry names are Windows paths (`N:\\GR\\data\\Param\\param\\GameParam\\NpcParam.param`), so
    the basename is taken by hand: `os.path.basename` does not split on a backslash here.
    """
    stem = stem.removesuffix(".param")
    if ignore_case:
        stem = stem.lower()
    for name in files:
        base = name.replace("\\", "/").rsplit("/", 1)[-1].removesuffix(".param")
        if (base.lower() if ignore_case else base) == stem:
            return name
    return None


def load_param(param_name, regulation=None, cache_dir=None):
    """One PARAM's bytes. With `cache_dir`, the blob is kept there as `<name>.param` and reused.

    The cache is keyed by the param name alone, so a cache_dir must not outlive a regulation
    update; callers put it under $TMPDIR.
    """
    cache = None
    if cache_dir:
        os.makedirs(cache_dir, exist_ok=True)
        cache = os.path.join(cache_dir, param_name + ".param")
        if os.path.exists(cache):
            return open(cache, "rb").read()
    files = load_files(regulation)
    key = param_key(files, param_name)
    if key is None:
        raise SystemExit(f"{param_name} not in regulation ({len(files)} params)")
    if cache:
        open(cache, "wb").write(files[key])
    return files[key]


def selftest():
    """Exercise the row readers and the entry lookup on synthetic bytes; no regulation needed."""
    rows = [(10, bytes(range(8))), (20, bytes(range(8, 16))), (7, bytes(range(16, 24)))]
    data_start = 0x40 + len(rows) * 24
    param = bytearray(data_start + 8 * len(rows))
    struct.pack_into("<H", param, 0x08, 9)
    struct.pack_into("<H", param, 0x0A, len(rows))
    for i, (row_id, body) in enumerate(rows):
        off = data_start + 8 * i
        struct.pack_into("<iiqq", param, 0x40 + i * 24, row_id, 0, off, 0)
        param[off : off + 8] = body
    param = bytes(param)
    failures = []

    def check(label, got, want):
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    check("param_row_ids", param_row_ids(param), [10, 20, 7])
    index, version = param_row_index(param)
    check("param_row_index ids", [r for r, _ in index], [10, 20, 7])
    check("param_row_index offsets", [o for _, o in index], [data_start, data_start + 8, data_start + 16])
    check("param_row_index version", version, 9)
    check("param_row_slices", param_row_slices(param), [(r, b, 8) for r, b in rows])
    one = bytearray(param)
    struct.pack_into("<H", one, 0x0A, 1)
    check("param_row_slices one row", param_row_slices(bytes(one)), [])
    files = {"N:\\GR\\data\\Param\\param\\GameParam\\NpcParam.param": b"n",
             "N:\\GR\\data\\Param\\param\\GameParam\\EquipParamGoods.param": b"g"}
    check("param_key exact", param_key(files, "NpcParam"), next(iter(files)))
    check("param_key suffix", param_key(files, "NpcParam.param"), next(iter(files)))
    check("param_key case", param_key(files, "npcparam"), None)
    check("param_key ignore_case", param_key(files, "equipparamgoods", ignore_case=True),
          list(files)[1])
    check("param_key absent", param_key(files, "Magic"), None)
    for line in failures:
        print("FAIL", line)
    print(f"regulation-params selftest: {'FAILED' if failures else 'ok'} ({11 - len(failures)}/11)")
    return 1 if failures else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("params", nargs="*", default=["EquipParamWeapon"],
                        help="param names, with or without the .param suffix")
    parser.add_argument("--regulation", default=DEFAULT_REGULATION)
    parser.add_argument("--contains", type=int, action="append", default=[],
                        help="report whether this row id exists (repeatable)")
    parser.add_argument("--write-ids", metavar="DIR",
                        help="write <param>.ids, one row id per line, into DIR")
    parser.add_argument("--list", action="store_true", help="list every param in the regulation and exit")
    parser.add_argument("--selftest", action="store_true",
                        help="check the row readers on synthetic bytes (no regulation needed)")
    args = parser.parse_args()
    if args.selftest:
        return selftest()

    files = bnd4_entries(dcx_unpack(decrypt(args.regulation)))
    if args.list:
        for name in sorted(files):
            print(name)
        return 0

    status = 0
    for wanted in args.params:
        stem = wanted.removesuffix(".param")
        key = next((name for name in files if name.rsplit("\\", 1)[-1].removesuffix(".param") == stem), None)
        if key is None:
            print(f"{stem}: NOT FOUND among {len(files)} params")
            status = 1
            continue
        ids = param_row_ids(files[key])
        print(f"{stem}: {len(ids)} rows, {min(ids)}..{max(ids)}")
        present = set(ids)
        for row in args.contains:
            print(f"  {row}: {'present' if row in present else 'ABSENT'}")
        if args.write_ids:
            os.makedirs(args.write_ids, exist_ok=True)
            out = os.path.join(args.write_ids, f"{stem}.ids")
            open(out, "w").write("\n".join(str(row) for row in ids) + "\n")
            print(f"  ids -> {out}")
    return status


if __name__ == "__main__":
    sys.exit(main())
