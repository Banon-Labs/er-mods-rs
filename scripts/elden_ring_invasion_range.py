#!/usr/bin/env python3
import argparse
import collections
import dataclasses
import os
import pathlib
import struct
import subprocess
import sys
import tempfile

try:
    from compression import zstd as _stdlib_zstd
except ImportError:
    _stdlib_zstd = None

try:
    import zstandard as _zstandard
except ImportError:
    _zstandard = None

REGULATION_KEY = "99BFFC366A6BC8C6F5827D093602D676C42892A01C207FB024D3AF4E493FEF99"
DEFAULT_GAME_DIR = pathlib.Path(
    os.environ.get("ER_GAME_DIR", pathlib.Path.home() / ".local/share/Steam/steamapps/common/ELDEN RING/Game")
)
DEFAULT_REGULATION = DEFAULT_GAME_DIR / "regulation.bin"
HOSTILE_WEAPON_UPPER_OFFSETS = (*range(0x167, 0x172), *range(0x28B, 0x29A))
REINFORCE_MAX_LEVEL_OFFSET = 0x57
PLAYER_GAME_DATA_LEVEL_OFFSET = 0x68
PLAYER_GAME_DATA_MATCHING_WEAPON_LEVEL_OFFSET = 0xE2
PROC = pathlib.Path("/proc")


@dataclasses.dataclass(frozen=True)
class Signature:
    pattern: bytes
    mask: bytes


@dataclasses.dataclass(frozen=True)
class SignatureMatch:
    raw_offset: int
    virtual_address: int


@dataclasses.dataclass(frozen=True)
class Section:
    virtual_address: int
    virtual_size: int
    raw_offset: int
    raw_size: int


@dataclasses.dataclass(frozen=True)
class PeLayout:
    image_base: int
    sections: list[Section]


@dataclasses.dataclass(frozen=True)
class MatchmakingTables:
    hostile_weapon_upper: list[int]
    somber_to_matching: list[int]


@dataclasses.dataclass(frozen=True)
class InvasionRange:
    min_host_rune_level: int | None
    max_host_rune_level: int | None
    matchmaking_weapon_level: int
    min_host_regular_weapon_level: int
    max_host_regular_weapon_level: int
    min_host_somber_weapon_level: int
    max_host_somber_weapon_level: int


def pattern(spec: str) -> Signature:
    bytes_out = bytearray()
    mask_out = bytearray()
    for token in spec.split():
        if token == "??":
            bytes_out.append(0)
            mask_out.append(0)
        else:
            bytes_out.append(int(token, 16))
            mask_out.append(1)
    return Signature(bytes(bytes_out), bytes(mask_out))


SIGNATURES = {
    "build_matching_parameters_buffer": pattern(
        "41 8b 47 68 89 43 14 48 8b 45 97 48 8b 40 18 8b 48 10 89 4b 18"
    ),
    "write_matching_parameters_buffer": pattern(
        "48 8d 53 44 48 8b cf e8 ?? ?? ?? ?? 48 8d 53 46 48 8b cf"
    ),
    "break_in_packet_builder": pattern(
        "c7 84 24 10 04 00 00 1d 00 00 00 4c 8d 44 24 40 48 8b d7 48 8b cb"
    ),
}


def require_range(label: str, value: int, low: int, high: int) -> None:
    if not low <= value <= high:
        raise ValueError(f"{label} must be {low}..{high}")


def first_matching_level_at_or_above(upper_table: list[int], matching_level: int) -> int:
    for host_level, upper in enumerate(upper_table):
        if upper >= matching_level:
            return host_level
    raise ValueError(f"no host weapon level can match matchmaking level {matching_level}")


def somber_display_range(min_matching: int, max_matching: int, somber_to_matching: list[int]) -> tuple[int, int]:
    matches = [level for level, matching in enumerate(somber_to_matching) if min_matching <= matching <= max_matching]
    if not matches:
        raise ValueError("no somber display level maps into the derived matching range")
    return min(matches), max(matches)


def calculate_from_matching_level(rune_level: int, matching_weapon_level: int, tables: MatchmakingTables) -> InvasionRange:
    require_range("rune level", rune_level, 1, 713)
    require_range("matching weapon level", matching_weapon_level, 0, len(tables.hostile_weapon_upper) - 1)
    min_regular = first_matching_level_at_or_above(tables.hostile_weapon_upper, matching_weapon_level)
    max_regular = tables.hostile_weapon_upper[matching_weapon_level]
    min_somber, max_somber = somber_display_range(min_regular, max_regular, tables.somber_to_matching)
    return InvasionRange(
        min_host_rune_level=None,
        max_host_rune_level=None,
        matchmaking_weapon_level=matching_weapon_level,
        min_host_regular_weapon_level=min_regular,
        max_host_regular_weapon_level=max_regular,
        min_host_somber_weapon_level=min_somber,
        max_host_somber_weapon_level=max_somber,
    )


def calculate_range(rune_level: int, weapon_level: int, weapon_type: str, tables: MatchmakingTables) -> InvasionRange:
    normalized_type = weapon_type.lower()
    if normalized_type == "regular":
        require_range("regular weapon level", weapon_level, 0, len(tables.hostile_weapon_upper) - 1)
        matching_weapon_level = weapon_level
    elif normalized_type == "somber":
        require_range("somber weapon level", weapon_level, 0, len(tables.somber_to_matching) - 1)
        matching_weapon_level = tables.somber_to_matching[weapon_level]
    else:
        raise ValueError("weapon type must be regular or somber")
    return calculate_from_matching_level(rune_level, matching_weapon_level, tables)


def param_rows(param: bytes) -> list[tuple[int, int]]:
    if len(param) < 0x40:
        raise ValueError("PARAM data is too short")
    row_count = struct.unpack_from("<H", param, 0x0A)[0]
    rows = []
    for index in range(row_count):
        offset = 0x40 + index * 24
        if offset + 16 > len(param):
            raise ValueError("PARAM row table is truncated")
        row_id = struct.unpack_from("<i", param, offset)[0]
        data_offset = struct.unpack_from("<q", param, offset + 8)[0]
        if data_offset < 0 or data_offset >= len(param):
            raise ValueError(f"PARAM row {row_id} points outside the file")
        rows.append((row_id, data_offset))
    return rows


def validate_upper_table(table: list[int]) -> None:
    if len(table) != 26:
        raise ValueError("hostile weapon upper table must have 26 entries")
    if any(value < 0 or value > 25 for value in table):
        raise ValueError("hostile weapon upper table contains a value outside 0..25")
    if any(a > b for a, b in zip(table, table[1:])):
        raise ValueError("hostile weapon upper table is not monotonic")


def read_hostile_weapon_upper_table(game_system_common_param: bytes) -> list[int]:
    rows = param_rows(game_system_common_param)
    if not rows:
        raise ValueError("GameSystemCommonParam has no rows")
    _row_id, row_offset = rows[0]
    table = []
    for field_offset in HOSTILE_WEAPON_UPPER_OFFSETS:
        offset = row_offset + field_offset
        if offset >= len(game_system_common_param):
            raise ValueError("GameSystemCommonParam row is truncated before the weapon table")
        table.append(game_system_common_param[offset])
    validate_upper_table(table)
    return table


def derive_somber_to_matching_levels(reinforce_param_weapon: bytes) -> list[int]:
    groups: dict[int, list[tuple[int, int]]] = collections.defaultdict(list)
    for row_id, row_offset in param_rows(reinforce_param_weapon):
        value_offset = row_offset + REINFORCE_MAX_LEVEL_OFFSET
        if value_offset >= len(reinforce_param_weapon):
            raise ValueError("ReinforceParamWeapon row is truncated before maxReinforceLevel")
        groups[row_id // 100].append((row_id % 100, reinforce_param_weapon[value_offset]))
    candidates = []
    for group_rows in groups.values():
        ordered = sorted(group_rows)
        levels = [level for level, _value in ordered]
        values = [value for _level, value in ordered]
        if levels == list(range(11)) and values[0] == 0 and values[-1] == 25:
            if all(0 <= value <= 25 for value in values) and all(a <= b for a, b in zip(values, values[1:])):
                candidates.append(tuple(values))
    if not candidates:
        raise ValueError("could not derive somber-to-matching table from ReinforceParamWeapon")
    counts = collections.Counter(candidates)
    return list(counts.most_common(1)[0][0])


def decrypt_regulation(path: pathlib.Path) -> bytes:
    raw = path.read_bytes()
    if len(raw) < 16:
        raise ValueError("regulation.bin is too short")
    iv, ciphertext = raw[:16], raw[16:]
    ciphertext = ciphertext[: len(ciphertext) // 16 * 16]
    with tempfile.TemporaryDirectory() as work:
        work_path = pathlib.Path(work)
        encrypted = work_path / "ciphertext"
        plain = work_path / "plain"
        encrypted.write_bytes(ciphertext)
        try:
            subprocess.run(
                [
                    "openssl",
                    "enc",
                    "-d",
                    "-aes-256-cbc",
                    "-nopad",
                    "-K",
                    REGULATION_KEY,
                    "-iv",
                    iv.hex(),
                    "-in",
                    str(encrypted),
                    "-out",
                    str(plain),
                ],
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                timeout=25,
            )
        except subprocess.SubprocessError as error:
            raise RuntimeError(f"could not decrypt regulation.bin with openssl: {error}") from error
        decoded = plain.read_bytes()
    if decoded[:4] != b"DCX\0":
        raise ValueError("decrypted regulation.bin did not produce a DCX")
    return decoded


def zstd_decompress(payload: bytes, uncompressed_size: int) -> bytes:
    if _stdlib_zstd is not None:
        return _stdlib_zstd.decompress(payload)
    if _zstandard is not None:
        return _zstandard.ZstdDecompressor().decompress(payload, max_output_size=uncompressed_size)
    raise RuntimeError("zstd support is required to unpack regulation.bin")


def dcx_unpack(dcx: bytes) -> bytes:
    if len(dcx) < 0x2C or dcx[:4] != b"DCX\0":
        raise ValueError("not a DCX payload")
    data_offset = struct.unpack_from(">I", dcx, 0x14)[0]
    uncompressed_size = struct.unpack_from(">I", dcx, 0x1C)[0]
    compressed_size = struct.unpack_from(">I", dcx, 0x20)[0]
    if dcx[0x24:0x28] != b"DCP\0" or dcx[0x28:0x2C] != b"ZSTD":
        raise ValueError("regulation.bin uses an unexpected DCX compression format")
    payload = dcx[data_offset:data_offset + compressed_size]
    out = zstd_decompress(payload, uncompressed_size)
    if len(out) != uncompressed_size or out[:4] != b"BND4":
        raise ValueError("DCX payload did not unpack to the expected BND4")
    return out


def bnd4_entries(bnd: bytes) -> dict[str, bytes]:
    if len(bnd) < 0x40 or bnd[:4] != b"BND4":
        raise ValueError("not a BND4 payload")
    count = struct.unpack_from("<i", bnd, 0x0C)[0]
    files = {}
    for index in range(count):
        header = 0x40 + index * 0x24
        if header + 0x24 > len(bnd):
            raise ValueError("BND4 file table is truncated")
        size = struct.unpack_from("<q", bnd, header + 0x10)[0]
        data_offset = struct.unpack_from("<I", bnd, header + 0x18)[0]
        name_offset = struct.unpack_from("<I", bnd, header + 0x20)[0]
        if data_offset + size > len(bnd) or name_offset >= len(bnd):
            raise ValueError("BND4 entry points outside the file")
        end = name_offset
        while end + 2 <= len(bnd) and bnd[end:end + 2] != b"\x00\x00":
            end += 2
        if end + 2 > len(bnd):
            raise ValueError("BND4 entry name is unterminated")
        name = bnd[name_offset:end].decode("utf-16-le")
        files[name] = bnd[data_offset:data_offset + size]
    return files


def load_param_from_regulation(regulation_path: pathlib.Path, param_name: str) -> bytes:
    files = bnd4_entries(dcx_unpack(decrypt_regulation(regulation_path)))
    for name, data in files.items():
        if name.rsplit("\\", 1)[-1].removesuffix(".param") == param_name:
            return data
    raise ValueError(f"{param_name} was not found in {regulation_path}")


def load_matchmaking_tables(
    regulation_path: pathlib.Path,
    game_system_common_param_path: pathlib.Path | None,
    reinforce_param_weapon_path: pathlib.Path | None,
) -> MatchmakingTables:
    if game_system_common_param_path is None:
        game_system_common_param = load_param_from_regulation(regulation_path, "GameSystemCommonParam")
    else:
        game_system_common_param = game_system_common_param_path.read_bytes()
    if reinforce_param_weapon_path is None:
        reinforce_param_weapon = load_param_from_regulation(regulation_path, "ReinforceParamWeapon")
    else:
        reinforce_param_weapon = reinforce_param_weapon_path.read_bytes()
    return MatchmakingTables(
        hostile_weapon_upper=read_hostile_weapon_upper_table(game_system_common_param),
        somber_to_matching=derive_somber_to_matching_levels(reinforce_param_weapon),
    )


def parse_pe_layout(data: bytes) -> PeLayout | None:
    if len(data) < 0x40 or data[:2] != b"MZ":
        return None
    pe_offset = struct.unpack_from("<I", data, 0x3C)[0]
    if pe_offset + 0x18 > len(data) or data[pe_offset:pe_offset + 4] != b"PE\0\0":
        return None
    coff = pe_offset + 4
    number_of_sections = struct.unpack_from("<H", data, coff + 2)[0]
    optional_size = struct.unpack_from("<H", data, coff + 16)[0]
    optional_offset = coff + 20
    if optional_offset + optional_size > len(data):
        return None
    magic = struct.unpack_from("<H", data, optional_offset)[0]
    if magic == 0x20B:
        image_base = struct.unpack_from("<Q", data, optional_offset + 0x18)[0]
    elif magic == 0x10B:
        image_base = struct.unpack_from("<I", data, optional_offset + 0x1C)[0]
    else:
        return None
    section_offset = optional_offset + optional_size
    sections = []
    for index in range(number_of_sections):
        offset = section_offset + index * 40
        if offset + 40 > len(data):
            return None
        virtual_size, virtual_address, raw_size, raw_offset = struct.unpack_from("<IIII", data, offset + 8)
        sections.append(Section(virtual_address, virtual_size, raw_offset, raw_size))
    return PeLayout(image_base=image_base, sections=sections)


def raw_offset_to_virtual_address(layout: PeLayout | None, raw_offset: int) -> int:
    if layout is None:
        return raw_offset
    for section in layout.sections:
        if section.raw_offset <= raw_offset < section.raw_offset + section.raw_size:
            return layout.image_base + section.virtual_address + raw_offset - section.raw_offset
    return layout.image_base + raw_offset


def find_signature(data: bytes, signature: Signature) -> int | None:
    pattern_bytes = signature.pattern
    mask = signature.mask
    if not pattern_bytes:
        return None
    anchors = [index for index, byte in enumerate(mask) if byte]
    if not anchors:
        return 0
    anchor_index = anchors[0]
    anchor_byte = pattern_bytes[anchor_index]
    start = 0
    limit = len(data) - len(pattern_bytes)
    while start <= limit:
        hit = data.find(bytes([anchor_byte]), start + anchor_index)
        if hit < 0:
            return None
        candidate = hit - anchor_index
        if candidate < 0:
            start = hit + 1
            continue
        if candidate > limit:
            return None
        window = data[candidate:candidate + len(pattern_bytes)]
        if all(not mask[index] or window[index] == pattern_bytes[index] for index in range(len(pattern_bytes))):
            return candidate
        start = candidate + 1
    return None


def scan_executable(exe_path: str | pathlib.Path) -> dict[str, SignatureMatch]:
    path = pathlib.Path(exe_path)
    data = path.read_bytes()
    layout = parse_pe_layout(data)
    matches = {}
    for name, signature in SIGNATURES.items():
        raw_offset = find_signature(data, signature)
        if raw_offset is None:
            continue
        matches[name] = SignatureMatch(
            raw_offset=raw_offset,
            virtual_address=raw_offset_to_virtual_address(layout, raw_offset),
        )
    return matches


def find_pid(process_name: str) -> int | None:
    wanted = process_name.lower()
    for entry in PROC.iterdir():
        if not entry.name.isdigit():
            continue
        try:
            comm = (entry / "comm").read_text(errors="replace").strip().lower()
        except OSError:
            continue
        if comm and (comm == wanted or wanted.startswith(comm) or comm.startswith(wanted[:15])):
            return int(entry.name)
    return None


def read_process_memory(pid: int, address: int, size: int) -> bytes:
    try:
        with open(PROC / str(pid) / "mem", "rb", 0) as mem:
            mem.seek(address)
            data = mem.read(size)
    except OSError as error:
        raise RuntimeError(f"could not read pid {pid} memory at 0x{address:x}: {error}") from error
    if len(data) != size:
        raise RuntimeError(f"pid {pid} memory read at 0x{address:x} returned {len(data)} bytes")
    return data


def read_live_player_game_data(pid: int, address: int) -> tuple[int, int]:
    size = PLAYER_GAME_DATA_MATCHING_WEAPON_LEVEL_OFFSET + 1
    data = read_process_memory(pid, address, size)
    rune_level = struct.unpack_from("<I", data, PLAYER_GAME_DATA_LEVEL_OFFSET)[0]
    matching_weapon_level = data[PLAYER_GAME_DATA_MATCHING_WEAPON_LEVEL_OFFSET]
    return rune_level, matching_weapon_level


def prompt_int(label: str) -> int:
    return int(input(label).strip())


def prompt_weapon_type() -> str:
    return input("Weapon type [regular/somber]: ").strip().lower()


def parse_int(value: str) -> int:
    return int(value, 0)


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="Verify the Elden Ring invasion request path and calculate only client-derived ranges."
    )
    parser.add_argument("eldenring_exe", type=pathlib.Path, help="Path to eldenring.exe or a PE image to scan")
    parser.add_argument("--regulation", type=pathlib.Path, default=DEFAULT_REGULATION, help="Path to regulation.bin")
    parser.add_argument("--game-system-common-param", type=pathlib.Path, help="Use an extracted GameSystemCommonParam.param")
    parser.add_argument("--reinforce-param-weapon", type=pathlib.Path, help="Use an extracted ReinforceParamWeapon.param")
    parser.add_argument("--rl", type=int, help="Rune level")
    parser.add_argument("--wl", type=int, help="Weapon level, regular +0..+25 or somber +0..+10")
    parser.add_argument("--matching-wl", type=int, help="Direct matchmaking weapon level, as stored in PlayerGameData")
    parser.add_argument("--weapon-type", choices=["regular", "somber"], help="Weapon upgrade type")
    parser.add_argument("--pid", type=int, help="Running eldenring.exe pid for live PlayerGameData reads")
    parser.add_argument("--process", default="eldenring.exe", help="Process name used with --player-game-data-address")
    parser.add_argument("--player-game-data-address", type=parse_int, help="Live CS::PlayerGameData address")
    return parser.parse_args(argv)


def print_signature_report(matches: dict[str, SignatureMatch]) -> None:
    print("Signature sites in supplied executable:")
    for name in SIGNATURES:
        match = matches.get(name)
        if match is None:
            print(f"  {name}: not found")
        else:
            print(f"  {name}: 0x{match.virtual_address:x} (file offset 0x{match.raw_offset:x})")


def main(argv=None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    if not args.eldenring_exe.is_file():
        print(f"Executable not found: {args.eldenring_exe}", file=sys.stderr)
        return 2
    if not args.regulation.is_file() and (args.game_system_common_param is None or args.reinforce_param_weapon is None):
        print(f"regulation.bin not found: {args.regulation}", file=sys.stderr)
        return 2

    try:
        tables = load_matchmaking_tables(args.regulation, args.game_system_common_param, args.reinforce_param_weapon)
        if args.player_game_data_address is not None:
            pid = args.pid if args.pid is not None else find_pid(args.process)
            if pid is None:
                print(f"No process matching {args.process!r} is running", file=sys.stderr)
                return 2
            rune_level, matching_weapon_level = read_live_player_game_data(pid, args.player_game_data_address)
            result = calculate_from_matching_level(rune_level, matching_weapon_level, tables)
            input_line = f"Input: live PlayerGameData 0x{args.player_game_data_address:x} in pid {pid}"
        else:
            rune_level = args.rl if args.rl is not None else prompt_int("Rune level: ")
            if args.matching_wl is not None:
                result = calculate_from_matching_level(rune_level, args.matching_wl, tables)
                matching_weapon_level = args.matching_wl
                input_line = f"Input: RL {rune_level}, matching WL {matching_weapon_level}"
            else:
                weapon_level = args.wl if args.wl is not None else prompt_int("Weapon level: ")
                weapon_type = args.weapon_type if args.weapon_type is not None else prompt_weapon_type()
                result = calculate_range(rune_level, weapon_level, weapon_type, tables)
                input_line = f"Input: RL {rune_level}, {weapon_type} WL +{weapon_level}"
        matches = scan_executable(args.eldenring_exe)
    except (OSError, RuntimeError, ValueError) as error:
        print(str(error), file=sys.stderr)
        return 2

    print(input_line)
    print("Client-proven fields:")
    print(f"  Rune level sent to server: {rune_level}")
    print(f"  Weapon matchmaking level sent to server: {result.matchmaking_weapon_level}")
    print("Official host rune-level range: unavailable from client memory/code")
    print("Client-derived weapon range from game parameter bytes:")
    print(
        "  Regular host weapon range: "
        f"+{result.min_host_regular_weapon_level} to +{result.max_host_regular_weapon_level}"
    )
    print(
        "  Somber host weapon range: "
        f"+{result.min_host_somber_weapon_level} to +{result.max_host_somber_weapon_level}"
    )
    print(f"Derived hostile weapon upper table: {tables.hostile_weapon_upper}")
    print(f"Derived somber-to-matchmaking table: {tables.somber_to_matching}")
    print_signature_report(matches)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
