#!/usr/bin/env python3
"""Offline census of every regulation.bin row the game considers auto-replenishable.

`GetEquipParamReplenishType` (1.16.2 @0x14023de20) is the only eligibility gate the storage-box
refill path uses. It reads exactly two bytes:

    item id high nibble 0x0  -> EquipParamWeapon.autoReplenishType  @ +0x197
    item id high nibble 0x4  -> EquipParamGoods.autoReplenishType   @ +0x6e

anything else -> None(0). This script decrypts regulation.bin with nothing but python3 + a vendored
AES key and reports how many rows return non-zero, because the durable state tracker those rows feed
(`CS::EquipGameData::ItemReplenishStateTracker`) is a DLFixedVector capped at 2048 entries that
DLPanics -- crashes the game -- on overflow.

Env overrides: ER_REGULATION_BIN or ER_REGULATION (full path), ER_GAME_DIR (directory holding
regulation.bin), ME3_STEAM_DIR (Steam root); see regulation-params `find_regulation`.
"""

import sys
from pathlib import Path

# The four stages (AES-256-CBC -> DCX/zstd -> BND4 -> PARAM) and the regulation lookup live in
# regulation-params.py; the hyphen in its name is why it goes through er_sibling.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import er_sibling  # noqa: E402

RP = er_sibling.load("regulation-params.py")

# GetEquipParamReplenishType, 1.16.2. Byte offset of autoReplenishType within each row.
WEAPON_AUTOREPLENISH_OFFSET = 0x197
GOODS_AUTOREPLENISH_OFFSET = 0x6E

# CS::ItemReplenishStateTracker.entries is ItemReplenishStateEntry[2048]; both InsertSorted
# (0x14023df20) and the append path (0x14023e270) DLPanic when count+1 exceeds this.
TRACKER_CAPACITY = 0x800


def census(name: str, param: bytes, offset: int) -> dict[int, int]:
    """Count rows by autoReplenishType value."""
    by_type: dict[int, int] = {}
    for _row_id, row, _size in RP.param_row_slices(param):
        if len(row) <= offset:
            continue
        by_type[row[offset]] = by_type.get(row[offset], 0) + 1
    return by_type


def main() -> int:
    path = RP.locate_regulation()
    print(f"regulation: {path} ({path.stat().st_size} bytes)")
    files = RP.load_files(path)

    targets = [
        ("EquipParamWeapon", WEAPON_AUTOREPLENISH_OFFSET),
        ("EquipParamGoods", GOODS_AUTOREPLENISH_OFFSET),
    ]
    eligible_total = 0
    for stem, offset in targets:
        # BND4 names are Windows paths ("N:\\GR\\...\\EquipParamGoods.param"); Path().name does not
        # split on backslash under Linux, so take the basename by hand.
        wanted = f"{stem.lower()}.param"
        match = next(
            (n for n in files if n.replace("\\", "/").rsplit("/", 1)[-1].lower() == wanted),
            None,
        )
        if match is None:
            print(f"{stem}: NOT FOUND in regulation BND4")
            continue
        by_type = census(stem, files[match], offset)
        total = sum(by_type.values())
        eligible = sum(v for k, v in by_type.items() if k != 0)
        eligible_total += eligible
        breakdown = ", ".join(
            f"type {k}={v}" for k, v in sorted(by_type.items()) if k != 0
        )
        print(
            f"{stem}: {total} rows, +0x{offset:x} eligible={eligible}"
            + (f" ({breakdown})" if breakdown else "")
        )

    print(f"\nELIGIBLE ROWS TOTAL: {eligible_total}")
    print(f"TRACKER CAPACITY:    {TRACKER_CAPACITY}")
    if eligible_total > TRACKER_CAPACITY:
        over = eligible_total - TRACKER_CAPACITY
        print(
            f"VERDICT: OVERFLOW by {over}. Marking every eligible row DLPanics the game.\n"
            "         A 'mark everything' hotkey MUST be scoped to a bounded set."
        )
    else:
        print("VERDICT: fits, with %d entries of headroom." % (TRACKER_CAPACITY - eligible_total))
    return 0


if __name__ == "__main__":
    sys.exit(main())
