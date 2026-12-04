#!/usr/bin/env python3
"""Unpack a .NET single-file app bundle, and the manifest resources of one assembly inside it.

Mod launchers for this game are often .NET single-file executables that carry their payload (map
files, params, me3 profile templates) as embedded resources and extract it at run time. This reads
that payload without running the launcher, which under Proton usually refuses to start anyway
because it looks for a Windows Steam process.

    python3 scripts/dotnet-bundle-extract.py <bundle.exe> --list
    python3 scripts/dotnet-bundle-extract.py <bundle.exe> --out <dir> [--entry <name>]
    python3 scripts/dotnet-bundle-extract.py <bundle.exe> --out <dir> --resources <assembly.dll>
    python3 scripts/dotnet-bundle-extract.py --selftest

`--resources` needs `dnfile`: run under `uv run --with dnfile`.
"""
import argparse
import os
import struct
import sys
import zlib

# The marker the .NET host bundler writes right after the 8-byte header offset.
BUNDLE_SIGNATURE = bytes.fromhex(
    "8b1202b96a612038727b930214d7a03213f5b9e6efae3318ee3b2dce24b36aae"
)


def read_string(data, pos):
    length = shift = 0
    while True:
        byte = data[pos]
        pos += 1
        length |= (byte & 0x7F) << shift
        shift += 7
        if byte < 0x80:
            break
    return data[pos:pos + length].decode("utf-8"), pos + length


def bundle_entries(data):
    marker = data.find(BUNDLE_SIGNATURE)
    if marker < 8:
        sys.exit("not a .NET single-file bundle: signature not found")
    pos = struct.unpack_from("<q", data, marker - 8)[0]
    major, _minor, count = struct.unpack_from("<IIi", data, pos)
    pos += 12
    _bundle_id, pos = read_string(data, pos)
    if major >= 2:
        pos += 16 + 16 + 8  # deps.json and runtimeconfig.json locations, flags
    entries = []
    for _ in range(count):
        offset, size = struct.unpack_from("<qq", data, pos)
        pos += 16
        compressed = 0
        if major >= 6:
            compressed = struct.unpack_from("<q", data, pos)[0]
            pos += 8
        kind = data[pos]
        pos += 1
        name, pos = read_string(data, pos)
        entries.append((name, offset, size, compressed, kind))
    return entries


def entry_bytes(data, entry):
    _name, offset, size, compressed, _kind = entry
    raw = data[offset:offset + (compressed or size)]
    return zlib.decompress(raw) if compressed else raw


def safe_join(root, name):
    path = os.path.normpath(os.path.join(root, name.replace("\\", "/")))
    if not path.startswith(os.path.normpath(root) + os.sep):
        sys.exit(f"refusing entry outside the output directory: {name}")
    return path


def write_file(path, payload):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as handle:
        handle.write(payload)
    print(f"{len(payload):>12} {path}")


def _string(text):
    """The host bundler's length-prefixed string: a 7-bit varint length, then UTF-8."""
    raw = text.encode("utf-8")
    prefix = bytearray()
    length = len(raw)
    while True:
        byte = length & 0x7F
        length >>= 7
        prefix.append(byte | (0x80 if length else 0))
        if not length:
            return bytes(prefix) + raw


def _synthetic_bundle(major, files):
    """A bundle laid out as the .NET host writes one: payloads, the manifest header, then the
    8-byte header offset followed by the signature. `files` maps name -> (payload, compress)."""
    data = bytearray(b"MZ" + b"\0" * 62)
    placed = []
    for name, (payload, compress) in files.items():
        stored = zlib.compress(payload) if compress else payload
        placed.append((name, len(data), len(payload), len(stored) if compress else 0))
        data += stored
    header_at = len(data)
    data += struct.pack("<IIi", major, 0, len(placed)) + _string("bundle-id")
    if major >= 2:
        data += b"\0" * (16 + 16 + 8)
    for name, offset, size, compressed in placed:
        data += struct.pack("<qq", offset, size)
        if major >= 6:
            data += struct.pack("<q", compressed)
        data += bytes([1]) + _string(name)
    data += struct.pack("<q", header_at) + BUNDLE_SIGNATURE
    return bytes(data)


def selftest():
    bad = 0

    def check(condition, label):
        nonlocal bad
        bad += not condition
        print(("  ok   " if condition else "  FAIL ") + label)

    long_name = "payload/" + "x" * 150 + ".bin"
    files = {
        "Launcher.dll": (b"assembly bytes" * 20, True),
        "map.txt": (b"plain", False),
        long_name: (b"\x00\x01\x02", False),
    }
    for major in (1, 2, 6):
        bundle = _synthetic_bundle(major, {k: (v, c and major >= 6) for k, (v, c) in files.items()})
        entries = bundle_entries(bundle)
        names = [entry[0] for entry in entries]
        check(names == list(files), f"v{major}: every entry is listed, in order")
        check(
            all(entry_bytes(bundle, entry) == files[entry[0]][0] for entry in entries),
            f"v{major}: every entry's bytes come back as written"
            + (" (compressed ones inflated)" if major >= 6 else ""),
        )
    check(long_name in names, "a name longer than 127 bytes decodes through its two-byte length")

    root = os.path.join(os.sep, "out")
    check(safe_join(root, "a\\b.txt") == os.path.join(root, "a", "b.txt"),
          "a Windows separator in an entry name lands under the output directory")
    try:
        safe_join(root, "../escape.txt")
        check(False, "an entry that climbs out of the output directory is refused")
    except SystemExit:
        check(True, "an entry that climbs out of the output directory is refused")
    try:
        bundle_entries(b"MZ" + b"\0" * 200)
        check(False, "a file with no bundle signature is refused")
    except SystemExit:
        check(True, "a file with no bundle signature is refused")

    print("selftest: PASS" if not bad else "selftest: FAIL")
    return 1 if bad else 0


def main():
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("bundle")
    parser.add_argument("--list", action="store_true", help="list bundle entries")
    parser.add_argument("--out", help="directory to write into")
    parser.add_argument("--entry", help="extract only this bundle entry")
    parser.add_argument("--resources", metavar="ASSEMBLY",
                        help="extract the manifest resources of this bundled assembly")
    args = parser.parse_args()

    with open(args.bundle, "rb") as handle:
        data = handle.read()
    entries = bundle_entries(data)

    if args.list or not args.out:
        for name, _offset, size, compressed, kind in entries:
            print(f"{kind} {size:>12} {compressed:>12} {name}")
        return

    if args.resources:
        import dnfile

        match = [e for e in entries if e[0] == args.resources]
        if not match:
            sys.exit(f"no bundle entry named {args.resources}")
        assembly = dnfile.dnPE(data=entry_bytes(data, match[0]))
        for resource in assembly.net.resources:
            name = str(resource.name)
            if isinstance(resource.data, (bytes, bytearray)):
                write_file(safe_join(args.out, name), bytes(resource.data))
                continue
            # A `.resources` blob parses into a ResourceSet; its byte[] entries are the files.
            for item in getattr(resource.data, "entries", None) or []:
                if isinstance(item.data, (bytes, bytearray)):
                    write_file(safe_join(args.out, f"{name}/{item.name}"), bytes(item.data))
                else:
                    print(f"{'-':>12} {name}/{item.name} ({type(item.data).__name__}, skipped)")
        return

    for entry in entries:
        if args.entry and entry[0] != args.entry:
            continue
        write_file(safe_join(args.out, entry[0]), entry_bytes(data, entry))


if __name__ == "__main__":
    main()
