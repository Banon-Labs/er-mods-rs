#!/usr/bin/env python3
"""Generic offline PARAM dumper: decrypt `regulation.bin`, lay rows out with the
ER paramdef, print the field table and/or decoded row values.

Stages 1-4 (AES-256-CBC -> DCX/zstd -> BND4 -> PARAM) are imported from
`scripts/regulation-params.py`, which is validated against this install. This
generalises them to any param + any paramdef so a schema/value question can be
answered without Smithbox or dotnet.

    python3 scripts/dump-param-rows.py LockCamParam --fields --ids
    python3 scripts/dump-param-rows.py NpcParam --only hit --row 45000000
    python3 scripts/dump-param-rows.py --list-params
    python3 scripts/dump-param-rows.py EquipParamGoods --row 102 --row 111 --hex 0x60

`--hex [N]` prints each `--row` as raw bytes (N bytes, default the measured row stride) and needs
no paramdef. It is for "did something rewrite this row in memory": pair it with a live dump
(`scripts/frida/goods-row-live.js`), and the offset that differs names the field without anyone
guessing which field first.

Paramdefs come from the local Smithbox asset tree (override with --paramdef or
$ER_PARAMDEF_DIR). Decoded PARAM blobs are cached under $TMPDIR to keep repeat
queries under the 30s shell cap; artifacts never land in the repo.
"""
import argparse
import os
import re
import struct
import sys
import tempfile
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import er_sibling  # noqa: E402

RP = er_sibling.load("regulation-params.py")

DEFAULT_REGULATION = RP.DEFAULT_REGULATION

DEFAULT_PARAMDEF_DIR = os.environ.get(
    "ER_PARAMDEF_DIR",
    os.path.expanduser("~/.local/share/smithbox/app/Assets/PARAM/ER/Defs"),
)

CACHE_DIR = os.path.join(tempfile.gettempdir(), "er-param-cache")

TYPES = {
    "s8": (1, "<b"), "u8": (1, "<B"), "dummy8": (1, "<B"),
    "s16": (2, "<h"), "u16": (2, "<H"),
    "s32": (4, "<i"), "u32": (4, "<I"),
    "f32": (4, "<f"), "angle32": (4, "<f"), "f64": (8, "<d"),
}


DEF_RE = re.compile(
    r"^\s*(?P<type>\w+)\s+(?P<name>\w+)\s*"
    r"(?:\[\s*(?P<count>\d+)\s*\])?\s*"
    r"(?::\s*(?P<bits>\d+))?\s*"
    r"(?:=\s*(?P<default>.*))?$"
)


def parse_paramdef(path):
    """ER paramdef -> (fields{name:(offset,type)}, row_size, ordered field tuples).

    Bitfield packing follows SoulsFormats: consecutive `type name:bits` share one
    storage unit while the normalised type matches and the bits still fit.
    """
    root = ET.parse(path).getroot()
    fields, order = {}, []
    offset, bit_offset, bit_type = 0, -1, None
    for field in root.find("Fields"):
        raw = field.get("Def")
        match = DEF_RE.match(raw)
        if not match:
            raise SystemExit(f"unparsed paramdef field: {raw!r}")
        ftype, name = match.group("type"), match.group("name")
        count = int(match.group("count") or 1)
        bits = match.group("bits")
        default = (match.group("default") or "").strip() or None
        display = field.findtext("DisplayName") or ""
        description = field.findtext("Description") or ""
        if ftype in ("fixstr", "fixstrW"):
            width = count * (2 if ftype == "fixstrW" else 1)
            bit_offset = -1
            fields.setdefault(name, (offset, ftype))
            order.append((offset, ftype, name, count, None, 1, display, description, default))
            offset += width
            continue
        if ftype not in TYPES:
            raise SystemExit(f"unknown paramdef type {ftype!r} in {raw!r}")
        width, _fmt = TYPES[ftype]
        if bits is None:
            bit_offset = -1
            fields.setdefault(name, (offset, ftype))
            order.append((offset, ftype, name, count, None, width, display, description, default))
            offset += width * count
        else:
            bits = int(bits)
            normalised = "u8" if ftype == "dummy8" else ftype
            if bit_offset == -1 or bit_type != normalised or bit_offset + bits > width * 8:
                bit_offset, bit_type, unit = 0, normalised, offset
                offset += width
            else:
                unit = offset - width
            fields.setdefault(name, (unit, f"{ftype}:{bits}@{bit_offset}"))
            order.append((unit, ftype, name, count, (bits, bit_offset), width, display, description, default))
            bit_offset += bits
    return fields, offset, order


def read_field(blob, base, offset, ftype, count, bitinfo):
    if ftype in ("fixstr", "fixstrW"):
        return "<str>"
    width, fmt = TYPES[ftype]
    if bitinfo:
        bits, bit_offset = bitinfo
        value = struct.unpack_from(fmt, blob, base + offset)[0]
        return (value >> bit_offset) & ((1 << bits) - 1)
    if count > 1:
        return [struct.unpack_from(fmt, blob, base + offset + i * width)[0] for i in range(count)]
    value = struct.unpack_from(fmt, blob, base + offset)[0]
    return round(value, 4) if ftype in ("f32", "angle32", "f64") else value


def hexdump_rows(param_name, param, row_index, wanted_rows, length):
    """Raw bytes of each wanted row, 16 to a line; 1 if any row is absent."""
    print(f"{param_name}: {len(row_index)} rows, {length} (0x{length:x}) bytes per row")
    status = 0
    for wanted in wanted_rows:
        base = row_index.get(wanted)
        if base is None:
            print(f"row {wanted} ABSENT")
            status = 1
            continue
        print(f"row {wanted} @ +0x{base:x}")
        for offset in range(0, length, 16):
            chunk = param[base + offset: base + min(offset + 16, length)]
            if not chunk:
                break
            print(f"    +0x{offset:02x}  " + " ".join(f"{byte:02x}" for byte in chunk))
    return status


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("param", nargs="?")
    parser.add_argument("--regulation", default=DEFAULT_REGULATION)
    parser.add_argument("--paramdef")
    parser.add_argument("--fields", action="store_true", help="print the field table")
    parser.add_argument("--ids", action="store_true", help="print every row id")
    parser.add_argument("--row", type=int, action="append", default=[])
    parser.add_argument("--only", action="append", default=[],
                        help="regex filter on field name (repeatable)")
    parser.add_argument("--list-params", action="store_true")
    parser.add_argument("--hex", nargs="?", const="stride", default=None, metavar="N",
                        help="hexdump each --row (N bytes, accepts 0x; default the row stride); "
                             "needs no paramdef")
    args = parser.parse_args()

    if args.list_params:
        for name in sorted(RP.load_files(args.regulation)):
            print(name)
        return 0
    if not args.param:
        parser.error("param name required")

    param = RP.load_param(args.param, args.regulation, cache_dir=CACHE_DIR)
    rows, data_version = RP.param_row_index(param)

    offsets = sorted(offset for _, offset in rows)
    deltas = {}
    for a, b in zip(offsets, offsets[1:]):
        deltas[b - a] = deltas.get(b - a, 0) + 1
    stride = max(deltas, key=deltas.get) if deltas else 0

    if args.hex is not None:
        return hexdump_rows(args.param, param, dict(rows), args.row,
                            stride if args.hex == "stride" else int(args.hex, 0))

    paramdef = args.paramdef or os.path.join(DEFAULT_PARAMDEF_DIR, args.param + ".xml")
    _fields, computed, order = parse_paramdef(paramdef)

    print(f"PARAM {args.param}: {len(rows)} rows, ids "
          f"{min(r for r, _ in rows)}..{max(r for r, _ in rows)}, "
          f"ParamdefDataVersion={data_version}")
    print(f"row stride measured={stride}(0x{stride:x}) paramdef={computed}(0x{computed:x}) "
          f"{'AGREE' if stride == computed else 'DISAGREE'}")

    drift = None
    for offset, ftype, name, _c, _bi, width, *_ in order:
        if width == 1 or ftype in ("dummy8", "u8", "s8"):
            continue
        if offset % width:
            drift = (offset, name)
            break
    print("paramdef drift point: " + (f"0x{drift[0]:x} ({drift[1]})" if drift else "none"))

    patterns = [re.compile(p, re.I) for p in args.only]
    selected = [f for f in order if not patterns or any(p.search(f[2]) for p in patterns)]

    if args.fields:
        for offset, ftype, name, count, bitinfo, _w, display, description, default in selected:
            spelled = ftype + (f"[{count}]" if count > 1 else "") + (f":{bitinfo[0]}" if bitinfo else "")
            print(f"  0x{offset:04x} {spelled:<10} {name:<40} def={str(default):<8} "
                  f"{display} | {description}")

    if args.ids:
        print("ROW IDS: " + " ".join(str(r) for r, _ in rows))

    row_index = dict(rows)
    for wanted in args.row:
        base = row_index.get(wanted)
        if base is None:
            print(f"row {wanted} ABSENT")
            continue
        parts = []
        for offset, ftype, name, count, bitinfo, width, *_ in selected:
            if ftype == "dummy8" or offset + width * count > stride:
                continue
            parts.append(f"{name}={read_field(param, base, offset, ftype, count, bitinfo)}")
        print(f"ROW {wanted}: " + "  ".join(parts))
    return 0


if __name__ == "__main__":
    sys.exit(main())
