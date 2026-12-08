"""Read and rewrite one Elden Ring character slot (`USER_DATA00N`) of an `ER0000.sl2/.co2/.den`.

The grammar is the one ER-Save-Editor uses (`src/save/common/save_slot/mod.rs` in
`~/projects/Er-Save-Editor-My-Branch`), walked sequentially, because the slot has no fixed
offsets: the GaItem table at its head is 0x1400 records of three different widths, so every
section after it moves when an item is added. The container is the BND4 described in
`docs/bnd4-save-format.md`: each slot entry is a 0x10-byte MD5 of its body followed by the
0x280000-byte body.
"""

from __future__ import annotations

import hashlib
import struct

SLOT_COUNT = 10
SLOT_BODY_SIZE = 0x280000
SLOT_MD5_SIZE = 0x10
GAITEM_COUNT = 0x1400
GAITEM2_COUNT = 0x1B58
INV_COMMON = 0xA80
INV_KEY = 0x180
STORAGE_COMMON = 0x780
STORAGE_KEY = 0x80
PGD_SIZE = 0x1B0
FACE_SIZE = 0x133
EVENT_FLAGS_SIZE = 0x1BF99F
NET_CHUNK_SIZE = 0x20000
USER_DATA_10 = "USER_DATA010"

# Category tags in the high nibble of an item id, and the matching GaItem handle prefixes.
TAG_WEAPON = 0x0000_0000
TAG_PROTECTOR = 0x1000_0000
TAG_ACCESSORY = 0x2000_0000
TAG_GOODS = 0x4000_0000
TAG_GEM = 0x8000_0000
HANDLE_PREFIX = {
    TAG_WEAPON: 0x8000_0000,
    TAG_PROTECTOR: 0x9000_0000,
    TAG_ACCESSORY: 0xA000_0000,
    TAG_GOODS: 0xB000_0000,
    TAG_GEM: 0xC000_0000,
}


# BND4 header fields, mirroring crates/er-save-loader/src/bnd4.rs: file count at 0x0C, the
# offset of the entry table at 0x10, and the size of one entry header at 0x20. An entry header
# carries the body size at +0x08, the body offset at +0x10 and the name offset at +0x14.
BND4_MAGIC = b"BND4"
BND4_FILE_COUNT_OFF = 0x0C
BND4_HEADER_SIZE_OFF = 0x10
BND4_ENTRY_HEADER_SIZE_OFF = 0x20
BND4_ENTRY_SIZE_OFF = 0x08
BND4_ENTRY_DATA_OFFSET_OFF = 0x10
BND4_ENTRY_NAME_OFFSET_OFF = 0x14
# The table offset and entry stride every save measured carries, and what a zero field means.
BND4_TABLE_OFF = 0x40
BND4_ENTRY_STRIDE = 0x20
# The two flag words at the head of each entry header in a game-written save.
BND4_ENTRY_FLAGS = (0x50, -1)


def bnd4_table(data: bytes) -> list[dict]:
    """Every BND4 entry as `{index, name, offset, size, header, name_offset}`, or [] for non-BND4.

    The one save-container walk for this directory: `bnd4_entries` and `entry` here, and through
    them `er-save-active-slots.py`, `er-save-talismans.py`, `save-slot-oracle.py`,
    `save-write-witness.py` and `er-build-to-save.py`, read through it. It reads the table
    offset and entry stride from the header (0x40 and 0x20 in every save measured) rather than
    assuming them, stops at an entry header that runs past the end, and reads a name to its
    UTF-16 NUL or the end of the file, so a truncated or foreign file yields fewer entries
    instead of an exception or an endless scan.
    """
    if data[:4] != BND4_MAGIC or len(data) < 0x28:
        return []
    count = struct.unpack_from("<I", data, BND4_FILE_COUNT_OFF)[0]
    # A zero field (a hand-built test container that sets only the count) means the layout
    # every real save has, which is what the readers this replaced assumed outright.
    table = struct.unpack_from("<q", data, BND4_HEADER_SIZE_OFF)[0] or BND4_TABLE_OFF
    stride = struct.unpack_from("<q", data, BND4_ENTRY_HEADER_SIZE_OFF)[0] or BND4_ENTRY_STRIDE
    out = []
    for index in range(count):
        header = table + index * stride
        if header < 0 or header + 0x18 > len(data):
            break
        size = struct.unpack_from("<Q", data, header + BND4_ENTRY_SIZE_OFF)[0]
        offset = struct.unpack_from("<I", data, header + BND4_ENTRY_DATA_OFFSET_OFF)[0]
        name_offset = struct.unpack_from("<I", data, header + BND4_ENTRY_NAME_OFFSET_OFF)[0]
        end = name_offset
        while end + 1 < len(data) and not (data[end] == 0 and data[end + 1] == 0):
            end += 2
        name = data[name_offset:end].decode("utf-16le", errors="replace") if name_offset < len(data) else ""
        out.append({"index": index, "name": name, "offset": offset, "size": size,
                    "header": header, "name_offset": name_offset})
    return out


def bnd4_entries(data: bytes) -> list[tuple[str, int, int, int]]:
    """`(name, data_offset, size, header_offset)` for every BND4 entry."""
    if data[:4] != BND4_MAGIC:
        raise ValueError("not a BND4 container")
    return [(e["name"], e["offset"], e["size"], e["header"]) for e in bnd4_table(data)]


def entry(data: bytes, name: str) -> tuple[int, int]:
    for found, offset, size, _ in bnd4_entries(data):
        if found == name:
            return offset, size
    raise KeyError(name)


def slot_entry_name(slot: int) -> str:
    return f"USER_DATA{slot:03d}"


def slot_body(data: bytes, slot: int) -> bytes:
    offset, size = entry(data, slot_entry_name(slot))
    return data[offset + SLOT_MD5_SIZE: offset + size]


def checksum_ok(data: bytes, name: str) -> bool:
    offset, size = entry(data, name)
    return hashlib.md5(data[offset + SLOT_MD5_SIZE: offset + size]).digest() == data[offset:offset + SLOT_MD5_SIZE]


def put_entry_body(data: bytearray, name: str, body: bytes) -> None:
    """Replace an entry's body and rewrite its MD5 prefix."""
    offset, size = entry(data, name)
    if len(body) != size - SLOT_MD5_SIZE:
        raise ValueError(f"{name}: body is {len(body):#x} bytes, entry holds {size - SLOT_MD5_SIZE:#x}")
    data[offset + SLOT_MD5_SIZE: offset + size] = body
    data[offset:offset + SLOT_MD5_SIZE] = hashlib.md5(body).digest()


def synthetic_bnd4(entries, *, explicit_layout: bool = False, data_offset: int | None = None,
                   fix_md5: bool = False) -> bytearray:
    """A hand-built BND4 for selftests, since a game-written container stays out of the repo.

    `entries` holds `(name, size)` for a zero-filled entry or `(name, content)` for one holding
    exactly those bytes, its leading 0x10-byte MD5 included. Entry headers start at 0x40, 0x20
    apart, the names follow them, and the entry data starts at `data_offset` (by default the
    first 0x10 boundary after the names).

    Two header forms, because `bnd4_table` has a branch for each:
    * default: only the file count is set, so the table offset and stride fields read zero and
      `bnd4_table` takes its 0x40/0x20 fallback;
    * `explicit_layout`: both fields are written, as in every game-written save.

    `fix_md5` writes each entry's MD5 over its body through `put_entry_body`.
    """
    count = len(entries)
    names_at = BND4_TABLE_OFF + count * BND4_ENTRY_STRIDE
    encoded_names = [name.encode("utf-16le") + b"\0\0" for name, _ in entries]
    names_end = names_at + sum(len(name) for name in encoded_names)
    if data_offset is None:
        data_offset = (names_end + 0xF) & ~0xF
    elif data_offset < names_end:
        raise ValueError(f"data_offset {data_offset:#x} overlaps the names, which end at {names_end:#x}")
    contents = [bytes(content) if isinstance(content, (bytes, bytearray)) else bytes(int(content))
                for _, content in entries]
    out = bytearray(data_offset + sum(len(content) for content in contents))
    out[:4] = BND4_MAGIC
    struct.pack_into("<I", out, BND4_FILE_COUNT_OFF, count)
    if explicit_layout:
        struct.pack_into("<q", out, BND4_HEADER_SIZE_OFF, BND4_TABLE_OFF)
        struct.pack_into("<q", out, BND4_ENTRY_HEADER_SIZE_OFF, BND4_ENTRY_STRIDE)
    name_at = names_at
    at = data_offset
    for index, (name, content) in enumerate(zip(encoded_names, contents)):
        header = BND4_TABLE_OFF + index * BND4_ENTRY_STRIDE
        struct.pack_into("<ii", out, header, *BND4_ENTRY_FLAGS)
        struct.pack_into("<Q", out, header + BND4_ENTRY_SIZE_OFF, len(content))
        struct.pack_into("<I", out, header + BND4_ENTRY_DATA_OFFSET_OFF, at)
        struct.pack_into("<I", out, header + BND4_ENTRY_NAME_OFFSET_OFF, name_at)
        out[name_at:name_at + len(name)] = name
        out[at:at + len(content)] = content
        name_at += len(name)
        at += len(content)
    if fix_md5:
        for (name, _), content in zip(entries, contents):
            put_entry_body(out, name, content[SLOT_MD5_SIZE:])
    return out


class Reader:
    def __init__(self, buf: bytes, pos: int = 0):
        self.buf = buf
        self.pos = pos

    def u32(self) -> int:
        value = struct.unpack_from("<I", self.buf, self.pos)[0]
        self.pos += 4
        return value

    def i32(self) -> int:
        value = struct.unpack_from("<i", self.buf, self.pos)[0]
        self.pos += 4
        return value

    def u8(self) -> int:
        value = self.buf[self.pos]
        self.pos += 1
        return value

    def raw(self, count: int) -> bytes:
        value = bytes(self.buf[self.pos:self.pos + count])
        self.pos += count
        return value


def gaitem_extra_kind(item_id: int) -> str:
    """Which record width a GaItem with this id has: weapon (+0xD), protector (+8) or bare."""
    if item_id == 0:
        return "bare"
    tag = item_id & 0xF000_0000
    if tag == TAG_WEAPON:
        return "weapon"
    if tag == TAG_PROTECTOR:
        return "protector"
    return "bare"


class GaItem:
    __slots__ = ("handle", "item_id", "unk2", "unk3", "gem_handle", "unk5")

    def __init__(self, handle=0, item_id=0, unk2=-1, unk3=-1, gem_handle=0xFFFFFFFF, unk5=0):
        self.handle = handle
        self.item_id = item_id
        self.unk2 = unk2
        self.unk3 = unk3
        self.gem_handle = gem_handle
        self.unk5 = unk5

    @classmethod
    def read(cls, reader: Reader) -> "GaItem":
        item = cls(reader.u32(), reader.u32())
        kind = gaitem_extra_kind(item.item_id)
        if kind == "weapon":
            item.unk2, item.unk3, item.gem_handle, item.unk5 = reader.i32(), reader.i32(), reader.u32(), reader.u8()
        elif kind == "protector":
            item.unk2, item.unk3 = reader.i32(), reader.i32()
        return item

    def write(self) -> bytes:
        out = struct.pack("<II", self.handle, self.item_id)
        kind = gaitem_extra_kind(self.item_id)
        if kind == "weapon":
            out += struct.pack("<iiIB", self.unk2, self.unk3, self.gem_handle, self.unk5)
        elif kind == "protector":
            out += struct.pack("<ii", self.unk2, self.unk3)
        return out

    def key(self):
        return (self.handle, self.item_id, self.unk2, self.unk3, self.gem_handle, self.unk5)

    def __repr__(self):
        return (f"GaItem({self.handle:#010x}, {self.item_id:#010x}, {self.unk2}, {self.unk3}, "
                f"{self.gem_handle:#010x}, {self.unk5})")


def read_inventory(reader: Reader, common: int, key: int) -> dict:
    out = {"common_count": reader.u32()}
    out["common"] = [[reader.u32(), reader.u32(), reader.u32()] for _ in range(common)]
    out["key_count"] = reader.u32()
    out["key"] = [[reader.u32(), reader.u32(), reader.u32()] for _ in range(key)]
    out["next_equip_index"] = reader.u32()
    out["next_acquisition_sort_id"] = reader.u32()
    return out


def write_inventory(inv: dict) -> bytes:
    out = struct.pack("<I", inv["common_count"])
    out += b"".join(struct.pack("<III", *row) for row in inv["common"])
    out += struct.pack("<I", inv["key_count"])
    out += b"".join(struct.pack("<III", *row) for row in inv["key"])
    out += struct.pack("<II", inv["next_equip_index"], inv["next_acquisition_sort_id"])
    return out


# PlayerGameData field offsets, from ER-Save-Editor `player_game_data.rs` (the same block SL2.bt
# calls PlayerGameData and `scripts/save-slot-oracle.py` reads at the same relative offsets).
PGD = {
    "health": 0x08, "max_health": 0x0C, "base_max_health": 0x10,
    "fp": 0x14, "max_fp": 0x18, "base_max_fp": 0x1C,
    "sp": 0x24, "max_sp": 0x28, "base_max_sp": 0x2C,
    "vigor": 0x34, "mind": 0x38, "endurance": 0x3C, "strength": 0x40,
    "dexterity": 0x44, "intelligence": 0x48, "faith": 0x4C, "arcane": 0x50,
    "level": 0x60, "runes": 0x64, "rune_memory": 0x68,
}
PGD_NAME = 0x94
PGD_NAME_UNITS = 0x10
PGD_GENDER = 0xB6
PGD_ARCHETYPE = 0xB7
STAT_KEYS = ("vigor", "mind", "endurance", "strength", "dexterity", "intelligence", "faith", "arcane")

# EquipData / ChrAsm2 / EquippedItems share this 22-word prefix order.
EQUIP_ORDER = (
    "left0", "right0", "left1", "right1", "left2", "right2",
    "arrow0", "bolt0", "arrow1", "bolt1", "unk_a", "unk_b",
    "head", "chest", "arms", "legs", "unk_c",
    "talisman0", "talisman1", "talisman2", "talisman3", "unk_d",
)
CHR_ASM_HEAD = ("arm_style", "left_active", "right_active", "left_arrow_active",
                "right_arrow_active", "left_bolt_active", "right_bolt_active")


class Slot:
    """A parsed slot body. Sections that are not edited are kept as raw bytes."""

    def __init__(self, body: bytes, strict_tail: bool = True):
        if len(body) != SLOT_BODY_SIZE:
            raise ValueError(f"slot body is {len(body):#x} bytes, expected {SLOT_BODY_SIZE:#x}")
        r = Reader(body)
        self.head = r.raw(0x20)  # ver, map id, 0x18 unknown
        self.gaitems = [GaItem.read(r) for _ in range(GAITEM_COUNT)]
        self.pgd = bytearray(r.raw(PGD_SIZE))
        self.after_pgd = r.raw(0xD0)
        self.equip_data = [r.u32() for _ in range(22)]
        self.chr_asm = [r.u32() for _ in range(29)]
        self.chr_asm2 = [r.u32() for _ in range(22)]
        self.inventory = read_inventory(r, INV_COMMON, INV_KEY)
        self.magic = [[r.i32(), r.i32()] for _ in range(0xC)]
        self.magic_tail = r.raw(0x10)
        self.magic_active = r.i32()
        self.quick = [[r.u32(), r.u32()] for _ in range(0xA)]
        self.quick_active = r.i32()
        self.pouch = [[r.u32(), r.u32()] for _ in range(6)]
        self.great_rune = bytearray(r.raw(8))
        self.gestures = r.raw(6 * 4)
        count = r.i32()
        self.projectiles = [[r.u32(), r.i32()] for _ in range(count)]
        self.equipped_items = [r.u32() for _ in range(22 + 10 + 6 + 1)]
        self.physics = [r.u32(), r.u32()]
        self.face = bytearray(r.raw(FACE_SIZE))
        self.storage = read_inventory(r, STORAGE_COMMON, STORAGE_KEY)
        middle_start = r.pos
        r.raw(0x40 * 4)
        count = r.u32()
        r.raw(4 * count)
        r.raw(0x28 + 1 + 0x40 + 12 + 0x1008 + 0x34)
        self.middle = bytes(body[middle_start:r.pos])  # gestures, regions, horse, menu profile, trophy
        self.ga2_count = r.i32()
        self.ga2_unk = r.i32()
        self.ga2 = [list(struct.unpack_from("<IIII", body, r.pos + 16 * i)) for i in range(GAITEM2_COUNT)]
        r.pos += 16 * GAITEM2_COUNT
        rest_start = r.pos
        r.raw(0x408 + 0x1D + EVENT_FLAGS_SIZE + 1)
        for _ in range(5):
            r.raw(r.i32())
        r.raw(12 + 4 + 0x11 + 12 + 0x10 + 0xF)
        marker = r.u32()
        if marker not in (0, 2):
            raise ValueError(f"slot grammar desynchronised: marker {marker:#x} where 0 or 2 belongs")
        r.raw(NET_CHUNK_SIZE + 12 + 12 + 0x10)
        self.steam_id = struct.unpack_from("<Q", body, r.pos)[0]
        r.raw(8 + 0x20 + 0x32 + 0x80)
        self.rest = bytes(body[rest_start:r.pos])
        self.end = r.pos
        self.tail = bytes(body[r.pos:])
        if strict_tail and any(self.tail):
            raise ValueError("slot tail after the last known section is not zero padding")

    # --- serialisation --------------------------------------------------------------------
    def write(self) -> bytes:
        parts = [self.head]
        parts += [item.write() for item in self.gaitems]
        parts.append(bytes(self.pgd))
        parts.append(self.after_pgd)
        parts.append(struct.pack("<22I", *self.equip_data))
        parts.append(struct.pack("<29I", *self.chr_asm))
        parts.append(struct.pack("<22I", *self.chr_asm2))
        parts.append(write_inventory(self.inventory))
        parts += [struct.pack("<ii", *row) for row in self.magic]
        parts.append(self.magic_tail)
        parts.append(struct.pack("<i", self.magic_active))
        parts += [struct.pack("<II", *row) for row in self.quick]
        parts.append(struct.pack("<i", self.quick_active))
        parts += [struct.pack("<II", *row) for row in self.pouch]
        parts.append(bytes(self.great_rune))
        parts.append(self.gestures)
        parts.append(struct.pack("<i", len(self.projectiles)))
        parts += [struct.pack("<Ii", *row) for row in self.projectiles]
        parts.append(struct.pack("<39I", *self.equipped_items))
        parts.append(struct.pack("<II", *self.physics))
        parts.append(bytes(self.face))
        parts.append(write_inventory(self.storage))
        parts.append(self.middle)
        parts.append(struct.pack("<ii", self.ga2_count, self.ga2_unk))
        parts += [struct.pack("<IIII", *row) for row in self.ga2]
        parts.append(self.rest)
        out = b"".join(parts)
        if len(out) > SLOT_BODY_SIZE:
            raise ValueError(f"slot grew past its entry: {len(out):#x} > {SLOT_BODY_SIZE:#x}")
        return out + bytes(SLOT_BODY_SIZE - len(out))

    # --- PlayerGameData accessors ---------------------------------------------------------
    def get(self, field: str) -> int:
        return struct.unpack_from("<I", self.pgd, PGD[field])[0]

    def set(self, field: str, value: int) -> None:
        struct.pack_into("<I", self.pgd, PGD[field], value)

    @property
    def name(self) -> str:
        raw = bytes(self.pgd[PGD_NAME:PGD_NAME + 2 * PGD_NAME_UNITS]).decode("utf-16le")
        return raw.split("\0", 1)[0]

    @name.setter
    def name(self, value: str) -> None:
        # 16 units of text and a terminator: the field is `wchar_t[17]`, 0x94..0xB6.
        units = value.encode("utf-16le")[: 2 * PGD_NAME_UNITS]
        self.pgd[PGD_NAME:PGD_NAME + 2 * PGD_NAME_UNITS + 2] = units + bytes(2 * PGD_NAME_UNITS + 2 - len(units))

    @property
    def archetype(self) -> int:
        return self.pgd[PGD_ARCHETYPE]

    @archetype.setter
    def archetype(self, value: int) -> None:
        self.pgd[PGD_ARCHETYPE] = value

    def stats(self) -> dict:
        return {key: self.get(key) for key in STAT_KEYS}

    # --- handle helpers -------------------------------------------------------------------
    def gaitem_by_handle(self) -> dict:
        return {item.handle: item for item in self.gaitems if item.handle not in (0, 0xFFFFFFFF)}
