#!/usr/bin/env python3
"""Read planner build documents the way a presence diff cannot: by item, by slot, by order.

Usage:

    scripts/compare-build-docs.py item "Bone Bow" <doc.json> [<doc.json> ...]
    scripts/compare-build-docs.py slots <target.json> <after.json>
    scripts/compare-build-docs.py slots --fetch 98f687a96d43b1 0f15f3fc264f31
    scripts/compare-build-docs.py order <target.json> <after.json> [--section inventory] [--focus <name>]
    scripts/compare-build-docs.py --selftest

``item`` says everything the documents record about one item, by name: is it equipped, and where.
A build document tells carried from worn only by ``equipSet``/``equipIndex`` being present at all,
so "the importer moved my bow" and "the build never asked for the bow to be held" look identical
until somebody prints both fields.

``slots`` lays two documents' armament slots side by side, by planner position. A round trip
through this repo's importer and exporter shares one planner-index-to-``ChrAsmSlot`` table
(``ARMAMENT_CHR_ASM_SLOTS`` in ``er-build-import-core::equip``). The importer reads it forwards and
the exporter backwards, so a *wrong* table cancels itself out and an import/export comparison
cannot see it. Only a comparison keyed on the planner position -- what the author saw on the page
-- can. The planner blocks its six armament indices three per hand; ``ChrAsmSlot`` interleaves
them. The mapping below is the one the importer uses, restated so this script agrees with the code
it checks rather than with an assumption about it.

``order`` compares the order two documents list one category's items in. The reorder pass
(``er-build-import-runtime::reorder``) re-acquires the build's items so the character's inventory
sorts the way the build's page reads. Whether it worked is a question about order, so a pass that
reports ``160/160 re-acquired`` can sit above an inventory in a completely different order and no
presence diff says so. This prints the first place the two orders diverge, plus an item's index in
both with ``--focus``.
"""

from __future__ import annotations

import argparse
import json
import sys
import urllib.request
from pathlib import Path

#: Every list in a build document that can hold a named item: the ``order --section`` key, the
#: label ``item`` prints, and where it lives.
SECTIONS = {
    "inventory": ("inventory.slots", lambda doc: doc.get("inventory", {}).get("slots", [])),
    "talismans": ("talismans.slots", lambda doc: doc.get("talismans", {}).get("slots", [])),
    "spells": ("spells.slots", lambda doc: doc.get("spells", {}).get("slots", [])),
    "tools": ("items.tools.slots", lambda doc: doc.get("items", {}).get("tools", {}).get("slots", [])),
}

#: ``ChrAsmSlot`` of each planner armament index, in planner order. Mirrors
#: ``ARMAMENT_CHR_ASM_SLOTS`` in ``crates/er-build-import-core/src/equip.rs``.
PLANNER_TO_CHR_ASM = [1, 3, 5, 0, 2, 4]

#: What the game calls each ``ChrAsmSlot`` in the weapon range.
CHR_ASM_NAMES = {
    0: "left hand 1",
    1: "right hand 1",
    2: "left hand 2",
    3: "right hand 2",
    4: "left hand 3",
    5: "right hand 3",
}

#: The planner's own label for each of its six armament indices, which is what the author sees.
PLANNER_NAMES = {
    0: "right 1",
    1: "right 2",
    2: "right 3",
    3: "left 1",
    4: "left 2",
    5: "left 3",
}

API = "https://er-inventory-api.nyasu.business/inventories/{}"


def fetch(share_id: str) -> dict:
    """Pull one stored build by its ``?b=`` id."""
    with urllib.request.urlopen(API.format(share_id), timeout=25) as response:
        return json.loads(response.read().decode("utf-8"))


def load(path: str) -> dict:
    return json.loads(Path(path).read_text(encoding="utf-8"))


def active_weapon_set(doc: dict) -> int:
    """Index of the loadout set the author has selected."""
    sets = doc.get("sets", {}).get("weapons") or [{}]
    for index, entry in enumerate(sets):
        if entry.get("active"):
            return index
    return 0


def position_in_active(slot: dict, active: int):
    """A row's planner position in the active set, or None when the row is carried, not worn.

    ``equipIndex`` is a cache of ``equipSet[active]``; the array is the authority, for the reason
    the importer reads it that way. A row with no ``equipSet`` predates loadout sets, and the
    planner's own migration reads its ``equipIndex`` as set 0.
    """
    equip_set = slot.get("equipSet")
    if isinstance(equip_set, list) and active < len(equip_set):
        return equip_set[active]
    if equip_set is None:
        return slot.get("equipIndex")
    return None


# --- item -----------------------------------------------------------------------------------


def report(doc: dict, label: str, needle: str) -> int:
    active = active_weapon_set(doc)
    found = 0
    print(f"--- {label} (id {doc.get('id')!r}, active weapon set {active})")
    for section, pick in SECTIONS.values():
        for position, slot in enumerate(pick(doc)):
            name = slot.get("name") or ""
            if needle.lower() not in name.lower():
                continue
            found += 1
            in_active = position_in_active(slot, active)
            worn = "WORN" if in_active is not None else "carried only"
            print(
                f"    {section}[{position}] {name!r} infusion={slot.get('infusion')} "
                f"upgrade={slot.get('upgrade')} weaponArt={slot.get('weaponArt')!r}"
            )
            print(
                f"        equipIndex={slot.get('equipIndex')} equipSet={slot.get('equipSet')} "
                f"-> position in active set: {in_active} ({worn})"
            )
    # Ammunition is not a slot list; it is four named keys.
    ammo = doc.get("items", {}).get("ammo") or {}
    for key, value in ammo.items():
        if value and needle.lower() in str(value).lower():
            found += 1
            print(f"    items.ammo.{key} = {value!r}")
    if not found:
        print(f"    {needle!r} does not appear in this document at all")
    return found


# --- slots ----------------------------------------------------------------------------------


def armaments_by_position(doc: dict) -> dict[int, dict]:
    """Every armament the active set equips, keyed by planner position.

    Contested positions fold last-wins, the way the planner's own equip-slot component does.
    """
    active = active_weapon_set(doc)
    out: dict[int, dict] = {}
    for slot in SECTIONS["inventory"][1](doc):
        position = position_in_active(slot, active)
        if position is None:
            continue
        out[position] = {
            "name": slot.get("name"),
            "infusion": slot.get("infusion"),
            "upgrade": slot.get("upgrade"),
            "weapon_art": slot.get("weaponArt"),
        }
    return out


def describe(entry: dict | None) -> str:
    if entry is None:
        return "(empty)"
    bits = [str(entry.get("name"))]
    if entry.get("infusion"):
        bits.append(str(entry["infusion"]))
    if entry.get("upgrade") is not None:
        bits.append(f"+{entry['upgrade']}")
    if entry.get("weapon_art"):
        bits.append(f"[{entry['weapon_art']}]")
    return " ".join(bits)


def compare_slots(target: dict, after: dict) -> int:
    left = armaments_by_position(target)
    right = armaments_by_position(after)
    print(
        f"target {target.get('id')!r} active weapon set {active_weapon_set(target)}; "
        f"after {after.get('id')!r} active weapon set {active_weapon_set(after)}"
    )
    print()
    header = f"{'planner':<9} {'ChrAsm':<16} {'target':<42} after"
    print(header)
    print("-" * len(header))
    moved = 0
    for position in range(6):
        chr_slot = PLANNER_TO_CHR_ASM[position]
        want = left.get(position)
        got = right.get(position)
        flag = ""
        if describe(want) != describe(got):
            flag = "   <-- DIFFERS"
            moved += 1
        print(
            f"{PLANNER_NAMES[position]:<9} "
            f"{chr_slot} ({CHR_ASM_NAMES[chr_slot]}){'':<{max(0, 16 - len(str(chr_slot)) - len(CHR_ASM_NAMES[chr_slot]) - 3)}} "
            f"{describe(want):<42} {describe(got)}{flag}"
        )
    print()

    # The same six rows keyed by item instead of by position. A presence diff answers this
    # question and not the one above, and the two disagreeing is exactly what a hand swap is.
    by_name_target = {describe(v): k for k, v in left.items()}
    by_name_after = {describe(v): k for k, v in right.items()}
    swaps = 0
    for name, position in sorted(by_name_target.items()):
        elsewhere = by_name_after.get(name)
        if elsewhere is not None and elsewhere != position:
            swaps += 1
            print(
                f"MOVED: {name} is at planner {position} ({PLANNER_NAMES[position]}, ChrAsm "
                f"{PLANNER_TO_CHR_ASM[position]}) in the target and at planner {elsewhere} "
                f"({PLANNER_NAMES[elsewhere]}, ChrAsm {PLANNER_TO_CHR_ASM[elsewhere]}) after"
            )
    if not swaps:
        print("No armament changed planner position between the two documents.")
    missing = sorted(set(by_name_target) - set(by_name_after))
    extra = sorted(set(by_name_after) - set(by_name_target))
    if missing:
        print(f"In the target and not equipped after: {missing}")
    if extra:
        print(f"Equipped after and not in the target: {extra}")
    return moved


# --- order ----------------------------------------------------------------------------------


def names(doc: dict, section: str) -> list[str]:
    return [slot.get("name") or "(unnamed)" for slot in SECTIONS[section][1](doc)]


def compare_order(target: dict, after: dict, section: str, focus: str | None) -> None:
    left = names(target, section)
    right = names(after, section)
    print(
        f"{section}: target {target.get('id')!r} lists {len(left)}, "
        f"after {after.get('id')!r} lists {len(right)}"
    )

    shared = [name for name in left if name in right]
    after_shared = [name for name in right if name in left]
    if shared == after_shared:
        print("The items both documents carry are in the SAME relative order.")
    else:
        print("The items both documents carry are in a DIFFERENT relative order.")
        for position, (a, b) in enumerate(zip(shared, after_shared)):
            if a != b:
                print(
                    f"    first divergence at shared position {position}: "
                    f"target has {a!r}, after has {b!r}"
                )
                break

    if focus:
        for label, listing in (("target", left), ("after", right)):
            where = [i for i, name in enumerate(listing) if focus.lower() in name.lower()]
            print(f"    {focus!r} in {label}: index(es) {where}")
        for label, listing in (("target", shared), ("after", after_shared)):
            where = [i for i, name in enumerate(listing) if focus.lower() in name.lower()]
            print(f"    {focus!r} among the items BOTH carry, in {label}: index(es) {where}")

    only_target = [name for name in left if name not in right]
    only_after = [name for name in right if name not in left]
    if only_target:
        print(f"    in the target only ({len(only_target)}): {only_target[:12]}")
    if only_after:
        print(f"    in the after document only ({len(only_after)}): {only_after[:12]}")


# --- selftest -------------------------------------------------------------------------------


def selftest_item() -> None:
    doc = {
        "id": "x",
        "sets": {"weapons": [{"active": True}]},
        "inventory": {
            "slots": [
                {"name": "Bone Bow", "equipSet": [None]},
                {"name": "Nagakiba", "equipSet": [0]},
            ]
        },
        "items": {"ammo": {"arrow1": "Bone Arrow"}, "tools": {"slots": []}},
    }
    # A row whose active-set entry is null is carried, not worn. That distinction is the whole
    # point of `item`, so it is the thing this pins.
    assert report(doc, "selftest", "Bone Bow") == 1
    assert report(doc, "selftest", "Bone Arrow") == 1
    assert report(doc, "selftest", "Rivers of Blood") == 0
    assert position_in_active(doc["inventory"]["slots"][0], 0) is None
    assert position_in_active(doc["inventory"]["slots"][1], 0) == 0


def selftest_slots() -> None:
    """The table round-trips, and a hand swap is visible to `slots`."""
    assert sorted(PLANNER_TO_CHR_ASM) == list(range(6)), PLANNER_TO_CHR_ASM
    assert set(CHR_ASM_NAMES) == set(range(6))
    # The first block is the right hand and the second is the left, which is the claim the
    # importer makes and the one `slots` is used to check.
    assert [CHR_ASM_NAMES[s] for s in PLANNER_TO_CHR_ASM[:3]] == [
        "right hand 1",
        "right hand 2",
        "right hand 3",
    ]
    assert [CHR_ASM_NAMES[s] for s in PLANNER_TO_CHR_ASM[3:]] == [
        "left hand 1",
        "left hand 2",
        "left hand 3",
    ]

    doc_a = {
        "id": "a",
        "sets": {"weapons": [{"active": True}]},
        "inventory": {
            "slots": [
                {"name": "Bone Bow", "equipSet": [1]},
                {"name": "Nagakiba", "equipSet": [0]},
            ]
        },
    }
    doc_b = json.loads(json.dumps(doc_a))
    doc_b["id"] = "b"
    # Same two items, different positions: a presence diff sees nothing, `slots` must see it.
    doc_b["inventory"]["slots"][0]["equipSet"] = [4]
    assert armaments_by_position(doc_a) != armaments_by_position(doc_b)
    assert armaments_by_position(doc_a)[1]["name"] == "Bone Bow"
    assert armaments_by_position(doc_b)[4]["name"] == "Bone Bow"
    assert compare_slots(doc_a, doc_b) == 2

    # `equipSet` absent predates loadout sets; the planner's own migration reads it as set 0.
    legacy = {
        "sets": {"weapons": [{"active": True}]},
        "inventory": {"slots": [{"name": "Longbow", "equipIndex": 2}]},
    }
    assert armaments_by_position(legacy)[2]["name"] == "Longbow"


def selftest_order() -> None:
    def doc(ident, names_):
        return {
            "id": ident,
            "inventory": {"slots": [{"name": n} for n in names_]},
        }

    same = doc("a", ["X", "Y", "Bone Bow"])
    # Extra items around it must not count as a reorder: only the shared items' order matters.
    padded = doc("b", ["Q", "X", "R", "Y", "Bone Bow"])
    assert names(same, "inventory") != names(padded, "inventory")
    shared_a = [n for n in names(same, "inventory") if n in names(padded, "inventory")]
    shared_b = [n for n in names(padded, "inventory") if n in names(same, "inventory")]
    assert shared_a == shared_b, (shared_a, shared_b)

    swapped = doc("c", ["Bone Bow", "Y", "X"])
    shared_c = [n for n in names(swapped, "inventory") if n in names(same, "inventory")]
    assert shared_a != shared_c
    assert set(SECTIONS) == {"inventory", "talismans", "spells", "tools"}


def selftest() -> int:
    for case in (selftest_item, selftest_slots, selftest_order):
        case()
        print(f"{case.__name__} ok")
    print("selftest ok")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--selftest", action="store_true", help="run every mode's own checks")
    modes = parser.add_subparsers(dest="mode")

    item = modes.add_parser("item", help="everything the documents record about one item")
    item.add_argument("item", help="item name, matched case-insensitively")
    item.add_argument("documents", nargs="+", help="build JSON files")

    slots = modes.add_parser("slots", help="two documents' armament slots by planner position")
    slots.add_argument("documents", nargs="*", help="two build JSON files, target first")
    slots.add_argument(
        "--fetch",
        nargs=2,
        metavar=("TARGET", "AFTER"),
        help="two stored-build ids to pull from the planner API instead of reading files",
    )

    order = modes.add_parser("order", help="the order two documents list one category in")
    order.add_argument("documents", nargs=2, help="two build JSON files, target first")
    order.add_argument("--section", default="inventory", choices=sorted(SECTIONS))
    order.add_argument("--focus", help="report this item's index in both listings")

    args = parser.parse_args()
    if args.selftest:
        return selftest()
    if args.mode == "item":
        for path in args.documents:
            report(load(path), path, args.item)
    elif args.mode == "slots":
        if args.fetch:
            target, after = (fetch(share_id) for share_id in args.fetch)
        elif len(args.documents) == 2:
            target, after = (load(p) for p in args.documents)
        else:
            slots.error("give two documents, or --fetch with two ids")
        compare_slots(target, after)
    elif args.mode == "order":
        target, after = (load(p) for p in args.documents)
        compare_order(target, after, args.section, args.focus)
    else:
        parser.error("give a mode (item, slots, order), or --selftest")
    return 0


if __name__ == "__main__":
    sys.exit(main())
