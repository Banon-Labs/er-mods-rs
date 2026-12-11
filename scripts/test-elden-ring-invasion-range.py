import importlib.util
import pathlib
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import starved_or_hung  # noqa: E402  (sits beside this script in scripts/)

ROOT = pathlib.Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "elden_ring_invasion_range.py"
HOSTILE_UPPER = [3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 17, 18, 19, 20, 21, 22, 24, 25, 25, 25, 25, 25, 25, 25]
SOMBER_TO_MATCHING = [0, 2, 5, 7, 10, 12, 15, 17, 20, 22, 25]
CLI_RUN_TIMEOUT_S = 25


def load_module():
    spec = importlib.util.spec_from_file_location("elden_ring_invasion_range", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def build_fake_pe(path, text_rva=0x1000):
    mz = bytearray(0x80)
    mz[:2] = b"MZ"
    struct.pack_into("<I", mz, 0x3C, 0x80)
    pe = bytearray()
    pe += b"PE\0\0"
    pe += struct.pack("<HHIIIHH", 0x8664, 1, 0, 0, 0, 0xF0, 0x22)
    optional = bytearray(0xF0)
    struct.pack_into("<H", optional, 0, 0x20B)
    struct.pack_into("<Q", optional, 0x18, 0x140000000)
    section = bytearray(40)
    section[:8] = b".text\0\0\0"
    text = bytearray(b"\x90" * 0x600)
    module = load_module()
    for offset, signature in [
        (0x120, module.SIGNATURES["build_matching_parameters_buffer"]),
        (0x260, module.SIGNATURES["write_matching_parameters_buffer"]),
        (0x3A0, module.SIGNATURES["break_in_packet_builder"]),
    ]:
        text[offset:offset + len(signature.pattern)] = signature.pattern
    raw_pointer = len(mz) + len(pe) + len(optional) + len(section)
    raw_pointer = (raw_pointer + 0x1FF) & ~0x1FF
    struct.pack_into("<IIIIIIHHI", section, 8, len(text), text_rva, len(text), raw_pointer, 0, 0, 0, 0, 0x60000020)
    blob = mz + pe + optional + section
    blob.extend(b"\0" * (raw_pointer - len(blob)))
    blob.extend(text)
    path.write_bytes(blob)


def build_param(rows):
    row_table_size = 0x40 + len(rows) * 24
    data_offset = (row_table_size + 0xF) & ~0xF
    blob = bytearray(data_offset)
    struct.pack_into("<H", blob, 0x08, 1)
    struct.pack_into("<H", blob, 0x0A, len(rows))
    cursor = data_offset
    for index, (row_id, row_data) in enumerate(rows):
        cursor = (cursor + 0xF) & ~0xF
        row_offset = 0x40 + index * 24
        struct.pack_into("<i", blob, row_offset, row_id)
        struct.pack_into("<q", blob, row_offset + 8, cursor)
        if len(blob) < cursor + len(row_data):
            blob.extend(b"\0" * (cursor + len(row_data) - len(blob)))
        blob[cursor:cursor + len(row_data)] = row_data
        cursor += len(row_data)
    return bytes(blob)


def build_game_system_param():
    row = bytearray(0x2A0)
    for offset, value in zip([*range(0x167, 0x172), *range(0x28B, 0x29A)], HOSTILE_UPPER, strict=True):
        row[offset] = value
    return build_param([(0, bytes(row))])


def build_reinforce_param():
    rows = []
    for level, value in enumerate(SOMBER_TO_MATCHING):
        row = bytearray(0x80)
        row[0x57] = value
        rows.append((2200 + level, bytes(row)))
    return build_param(rows)


class InvasionRangeTests(unittest.TestCase):
    def test_regular_weapon_range_is_derived_from_game_system_param_table(self):
        module = load_module()
        tables = module.MatchmakingTables(HOSTILE_UPPER, SOMBER_TO_MATCHING)

        result = module.calculate_range(rune_level=15, weapon_level=3, weapon_type="regular", tables=tables)

        self.assertIsNone(result.min_host_rune_level)
        self.assertIsNone(result.max_host_rune_level)
        self.assertEqual(result.matchmaking_weapon_level, 3)
        self.assertEqual(result.min_host_regular_weapon_level, 0)
        self.assertEqual(result.max_host_regular_weapon_level, 6)
        self.assertEqual(result.min_host_somber_weapon_level, 0)
        self.assertEqual(result.max_host_somber_weapon_level, 2)

    def test_somber_weapon_input_converts_through_reinforce_param_values(self):
        module = load_module()
        tables = module.MatchmakingTables(HOSTILE_UPPER, SOMBER_TO_MATCHING)

        result = module.calculate_range(rune_level=90, weapon_level=7, weapon_type="somber", tables=tables)

        self.assertEqual(result.matchmaking_weapon_level, 17)
        self.assertEqual(result.min_host_regular_weapon_level, 12)
        self.assertEqual(result.max_host_regular_weapon_level, 22)
        self.assertEqual(result.min_host_somber_weapon_level, 5)
        self.assertEqual(result.max_host_somber_weapon_level, 9)

    def test_extracts_hostile_upper_table_from_game_system_param_bytes(self):
        module = load_module()

        table = module.read_hostile_weapon_upper_table(build_game_system_param())

        self.assertEqual(table, HOSTILE_UPPER)

    def test_derives_somber_mapping_from_reinforce_param_rows(self):
        module = load_module()

        table = module.derive_somber_to_matching_levels(build_reinforce_param())

        self.assertEqual(table, SOMBER_TO_MATCHING)

    def test_scans_fake_pe_and_reports_virtual_addresses(self):
        module = load_module()
        with tempfile.TemporaryDirectory() as temp:
            exe = pathlib.Path(temp) / "eldenring.exe"
            build_fake_pe(exe)

            matches = module.scan_executable(exe)

        self.assertEqual(matches["build_matching_parameters_buffer"].virtual_address, 0x140001120)
        self.assertEqual(matches["write_matching_parameters_buffer"].virtual_address, 0x140001260)
        self.assertEqual(matches["break_in_packet_builder"].virtual_address, 0x1400013A0)

    def test_cli_prints_honest_client_derived_output(self):
        with tempfile.TemporaryDirectory() as temp:
            temp_path = pathlib.Path(temp)
            exe = temp_path / "eldenring.exe"
            game_system = temp_path / "GameSystemCommonParam.param"
            reinforce = temp_path / "ReinforceParamWeapon.param"
            build_fake_pe(exe)
            game_system.write_bytes(build_game_system_param())
            reinforce.write_bytes(build_reinforce_param())

            # One window of scripts/starved_or_hung.py: starved under the suite's SCHED_IDLE the
            # CLI gets more; hung or spinning it raises.
            completed = starved_or_hung.run(
                [
                    sys.executable,
                    str(SCRIPT),
                    str(exe),
                    "--game-system-common-param",
                    str(game_system),
                    "--reinforce-param-weapon",
                    str(reinforce),
                    "--rl",
                    "15",
                    "--wl",
                    "3",
                    "--weapon-type",
                    "regular",
                ],
                text=True,
                check=True,
                window=CLI_RUN_TIMEOUT_S,
            )

        self.assertIn("Rune level sent to server: 15", completed.stdout)
        self.assertIn("Official host rune-level range: unavailable from client memory/code", completed.stdout)
        self.assertIn("Regular host weapon range: +0 to +6", completed.stdout)
        self.assertIn("Somber host weapon range: +0 to +2", completed.stdout)
        self.assertIn("build_matching_parameters_buffer: 0x140001120", completed.stdout)
        self.assertNotIn("13 to 36", completed.stdout)
        self.assertNotIn("public invasion model", completed.stdout.lower())

    def test_rejects_out_of_range_somber_weapon_level(self):
        module = load_module()
        tables = module.MatchmakingTables(HOSTILE_UPPER, SOMBER_TO_MATCHING)

        with self.assertRaises(ValueError):
            module.calculate_range(rune_level=40, weapon_level=11, weapon_type="somber", tables=tables)


if __name__ == "__main__":
    unittest.main()
