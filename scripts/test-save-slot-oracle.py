#!/usr/bin/env python3
"""Regression tests for scripts/save-slot-oracle.py's SL2.bt identity mapping."""
from __future__ import annotations

import importlib.util
import struct
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
ORACLE_PATH = REPO_ROOT / "scripts" / "save-slot-oracle.py"
FIXTURE_PATH = REPO_ROOT / "third_party" / "ER-Save-File-Readers" / "testdata" / "vagabond" / "save_slots" / "0.sl2"
EXPECTED_MAP_ID = 0x0A010000
EXPECTED_HEALTH = 522
EXPECTED_STAMINA = 97
EXPECTED_LEVEL = 9
EXPECTED_STATS = [15, 10, 11, 14, 13, 9, 9, 7]
EXPECTED_NAME = "1"
EXPECTED_GENDER = 1
EXPECTED_MAX_CRIMSON_FLASK_COUNT = 3
EXPECTED_MAX_CERULEAN_FLASK_COUNT = 1
EXPECTED_FACE_DATA_MAGIC = "FACE"
EXPECTED_FACE_DATA_VERSION = 4
EXPECTED_FACE_DATA_BUFFER_SIZE = 288
EXPECTED_FACE_DATA_BUFFER_SHA256 = "376dd4ded50701a4f3cc96fb0f2b05b28dd20a7aa0759fc1350ab21be4b1921d"
EXPECTED_FACE_BODY_FIELDS = {
    "face_model": 0,
    "hair_model": 9,
    "eyebrow_model": 3,
    "beard_model": 1,
    "eye_patch_model": 0,
    "head_size": 128,
    "chest_size": 128,
    "abdomen_size": 128,
    "arms_size": 128,
    "legs_size": 128,
}


def load_oracle():
    spec = importlib.util.spec_from_file_location("save_slot_oracle", ORACLE_PATH)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"failed to load {ORACLE_PATH}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def main() -> int:
    oracle = load_oracle()
    assert oracle.name_empty_like("")
    assert oracle.name_empty_like("   ")
    assert oracle.name_empty_like("_")
    assert not oracle.name_empty_like(EXPECTED_NAME)
    check_last_used_slot(oracle)
    if not FIXTURE_PATH.exists():  # game-derived save binary, not committed (repo policy)
        print(f"SKIP: fixture {FIXTURE_PATH} absent (game-derived, not committed)")
        return 0
    slot_data = FIXTURE_PATH.read_bytes()
    decoded = oracle.decode_sl2_bt_fixture_fields(slot_data)
    fields = decoded["decoded_fields"]

    assert decoded["layout"] == "sl2-bt-er-save-file-readers-fixture"
    assert fields["saved_map_c30"] == EXPECTED_MAP_ID
    assert fields["health"] == EXPECTED_HEALTH
    assert fields["stamina"] == EXPECTED_STAMINA
    assert fields["level"] == EXPECTED_LEVEL
    assert fields["stats"] == EXPECTED_STATS
    assert fields["name"] == EXPECTED_NAME
    assert fields["name_empty_like"] is False
    assert fields["gender"] == EXPECTED_GENDER
    assert fields["max_crimson_flask_count"] == EXPECTED_MAX_CRIMSON_FLASK_COUNT
    assert fields["max_cerulean_flask_count"] == EXPECTED_MAX_CERULEAN_FLASK_COUNT
    assert fields["face_data_magic"] == EXPECTED_FACE_DATA_MAGIC
    assert fields["face_data_version"] == EXPECTED_FACE_DATA_VERSION
    assert fields["face_data_buffer_size"] == EXPECTED_FACE_DATA_BUFFER_SIZE
    assert fields["face_data_buffer_sha256"] == EXPECTED_FACE_DATA_BUFFER_SHA256
    for key, value in EXPECTED_FACE_BODY_FIELDS.items():
        assert fields["face_body_fields"][key] == value
    for key in ["saved_map_c30", "health", "stamina", "stats", "name", "gender", "face_data_buffer_sha256", "face_body_fields"]:
        assert key in decoded["decoded_field_sources"]

    live_face_offset = 0x18AFD
    live_player_offset = live_face_offset - oracle.LIVE_FACE_TO_PLAYER_GAME_DATA_DELTA
    synthetic_live_slot = bytearray(live_face_offset + oracle.FACE_DATA_BUFFER_SIZE)
    synthetic_live_slot[oracle.FIXTURE_SLOT_VERSION_OFFSET:oracle.FIXTURE_SLOT_VERSION_OFFSET + oracle.U32_SIZE] = slot_data[
        oracle.FIXTURE_SLOT_VERSION_OFFSET:oracle.FIXTURE_SLOT_VERSION_OFFSET + oracle.U32_SIZE
    ]
    synthetic_live_slot[oracle.FIXTURE_MAP_ID_OFFSET:oracle.FIXTURE_MAP_ID_OFFSET + oracle.U32_SIZE] = slot_data[
        oracle.FIXTURE_MAP_ID_OFFSET:oracle.FIXTURE_MAP_ID_OFFSET + oracle.U32_SIZE
    ]
    player_copy_size = 0x100
    synthetic_live_slot[live_player_offset:live_player_offset + player_copy_size] = slot_data[
        oracle.FIXTURE_PLAYER_GAME_DATA_OFFSET:oracle.FIXTURE_PLAYER_GAME_DATA_OFFSET + player_copy_size
    ]
    synthetic_live_slot[live_face_offset:live_face_offset + oracle.FACE_DATA_BUFFER_SIZE] = slot_data[
        oracle.FIXTURE_FACE_MAGIC_OFFSET:oracle.FIXTURE_FACE_MAGIC_OFFSET + oracle.FACE_DATA_BUFFER_SIZE
    ]
    live_decoded = oracle.decode_sl2_bt_fixture_fields(bytes(synthetic_live_slot))
    live_fields = live_decoded["decoded_fields"]
    assert live_decoded["layout"] == "sl2-bt-live-user-data"
    assert live_fields["saved_map_c30"] == EXPECTED_MAP_ID
    assert live_fields["health"] == EXPECTED_HEALTH
    assert live_fields["level"] == EXPECTED_LEVEL
    assert live_fields["face_data_buffer_sha256"] == EXPECTED_FACE_DATA_BUFFER_SHA256

    check_banon_save(oracle)

    print("save-slot-oracle regression tests passed")
    return 0


# Where the synthetic container below puts its one entry name and its one entry body. Anything
# past the 0x40-byte header and the single 0x20-byte entry record will do.
SYNTHETIC_NAME_OFFSET = 0x60
SYNTHETIC_DATA_OFFSET = 0x100
TITLEFLOW_PAYLOAD_SIZE = 0x20
FACE_CHUNK_ID = 0xFACE


def menu_chunk(chunk_id: int, payload: bytes) -> bytes:
    return struct.pack("<II", chunk_id, len(payload)) + payload


def titleflow_chunk(slot: int) -> bytes:
    payload = struct.pack("<i", slot)
    return menu_chunk(1, payload + bytes(TITLEFLOW_PAYLOAD_SIZE - len(payload)))


def synthetic_user_data010(oracle, blob: bytes, bitmap: bytes | None = None) -> bytes:
    """A BND4 holding only `USER_DATA010`, laid out the way `bnd4_entries` reads a real one.

    Synthetic on purpose: a real container is game-derived and stays out of the repo, and the
    framing under test is ours to state -- `[len][chunk stream][ten bitmap bytes]` at body+0x150.
    """
    body = bytearray(oracle.USER_DATA010_MENU_SAVE_LOAD_DATA_AFTER_LEN_OFF)
    struct.pack_into("<I", body, oracle.USER_DATA010_MENU_SAVE_LOAD_LEN_OFF, len(blob))
    body += blob + (bitmap if bitmap is not None else bytes(oracle.SLOT_COUNT))
    entry = bytes(oracle.ENTRY_MD5_LEN) + bytes(body)
    data = bytearray(SYNTHETIC_DATA_OFFSET)
    data[0 : len(oracle.BND4_MAGIC)] = oracle.BND4_MAGIC
    struct.pack_into("<I", data, oracle.BND4_FILE_COUNT_OFFSET, 1)
    record = oracle.BND4_ENTRY_TABLE_OFFSET
    struct.pack_into("<Q", data, record + oracle.BND4_ENTRY_SIZE_OFFSET, len(entry))
    struct.pack_into("<I", data, record + oracle.BND4_ENTRY_DATA_OFFSET, SYNTHETIC_DATA_OFFSET)
    struct.pack_into("<I", data, record + oracle.BND4_ENTRY_NAME_OFFSET, SYNTHETIC_NAME_OFFSET)
    name = oracle.USER_DATA010_NAME.encode("utf-16le") + b"\0\0"
    data[SYNTHETIC_NAME_OFFSET : SYNTHETIC_NAME_OFFSET + len(name)] = name
    return bytes(data) + entry


def check_last_used_slot(oracle) -> None:
    """`last_used_slot` reads chunk 1 of the menu-save stream and refuses everything else."""
    face = menu_chunk(FACE_CHUNK_ID, bytes(0x40))
    end = menu_chunk(0, b"")
    # The stream shape every container read on 2026-10-14 carried: 0xFACE, 1, 3, ..., then (0, 0).
    stream = face + titleflow_chunk(7) + menu_chunk(3, bytes(0x10)) + end
    bitmap = bytes(1 if slot == 7 else 0 for slot in range(oracle.SLOT_COUNT))
    container = synthetic_user_data010(oracle, stream, bitmap)
    assert oracle.last_used_slot(container) == 7, "chunk 1's first dword is the stored slot"
    # The two decoders frame the same blob, so the bitmap after it must still read correctly --
    # a chunk walk that disagreed with the length prefix would show up here.
    assert oracle.active_slot_bitmap(container) == [slot == 7 for slot in range(oracle.SLOT_COUNT)]

    assert oracle.last_used_slot(synthetic_user_data010(oracle, face + end)) is None, (
        "a stream with no chunk 1 has no stored slot, and must not default to one"
    )
    assert oracle.last_used_slot(synthetic_user_data010(oracle, face + titleflow_chunk(12) + end)) is None, (
        "a stored slot outside 0..9 is refused rather than clamped"
    )
    overrun = struct.pack("<II", FACE_CHUNK_ID, 0x1000) + bytes(0x10)
    assert oracle.last_used_slot(synthetic_user_data010(oracle, overrun)) is None, (
        "a chunk whose size runs off the blob means the stream is not what this reader assumes"
    )
    assert oracle.last_used_slot(b"not a container") is None


# Regression for the inverted MaxHealth/BaseMaxHealth constraint and the
# face-coupled PGD scan that mis-read the 150-Banon save (slot 0 reported empty;
# slot 1 "Dark Moon Bean" missed because its FaceData size field is not 288).
# Ground truth is the per-slot CharacterName UTF-16 bytes in each USER_DATA00N,
# cross-checked against the user's Elden Ring Save Manager (slot 0 = Banon L150).
BANON_SAVE_PATH = REPO_ROOT / "save-files" / "150-Banon" / "ER0000.sl2"
BANON_EXPECTED = {
    0: ("Banon", 150),
    1: ("Dark Moon Bean", 90),
    2: ("Vagabond", 9),
    3: ("Vagabond", 9),
    4: ("Hero", 7),
    5: ("Hero", 7),
    6: ("Prisoner", 9),
    7: ("Astrologer", 6),
    8: ("Prophet", 7),
    9: ("Samurai", 9),
}


def check_banon_save(oracle) -> None:
    if not BANON_SAVE_PATH.exists():  # fixture not present in every checkout
        return
    data = BANON_SAVE_PATH.read_bytes()
    for slot, (expected_name, expected_level) in BANON_EXPECTED.items():
        result = oracle.decode_save_slot(data, BANON_SAVE_PATH, slot)
        fields = result.get("decoded_fields") or {}
        assert fields.get("name_empty_like") is False, f"150-Banon slot {slot} decoded EMPTY"
        assert fields.get("name") == expected_name, (
            f"150-Banon slot {slot}: name {fields.get('name')!r} != {expected_name!r}"
        )
        assert fields.get("level") == expected_level, (
            f"150-Banon slot {slot}: level {fields.get('level')} != {expected_level}"
        )
        # Every decoded name must be byte-present in that slot's USER_DATA00N data
        # (no synthesized/misread identity).
        slot_data, _ = oracle.extract_slot(data, slot)
        assert expected_name.encode("utf-16le") in slot_data, (
            f"150-Banon slot {slot}: name {expected_name!r} not found in slot bytes"
        )


if __name__ == "__main__":
    raise SystemExit(main())
