#!/usr/bin/env python3
"""Apply an er-build-planner build to one character slot of a save file, offline, as a new file.

    python3 scripts/er-build-to-save.py --build-url 'https://er-build-planner.nyasu.business/?b=<id>' \
        --save <base ER0000.sl2> --slot 0 --out-dir /home/banon/.local/share/Steam/steamapps/compatdata/1245620/pfx/drive_c/users/steamuser/AppData/Roaming/EldenRing/76561197986456766
    python3 scripts/er-build-to-save.py --build-json <build.json> --save ... --slot 0 --out-dir <dir>
    python3 scripts/er-build-to-save.py --verify <written ER0000.sl2> --build-json <build.json> --slot 0
    python3 scripts/er-build-to-save.py --compare <file A> <file B> --slot 0
    python3 scripts/er-build-to-save.py --selftest

The input save is only read. For DEN on this machine, its active save is
`/home/banon/.local/share/Steam/steamapps/compatdata/1245620/pfx/drive_c/users/steamuser/AppData/Roaming/EldenRing/76561197986456766/ER0000.den`.
Use that file's parent as `--out-dir`; the generated DEN is then
`<out-dir>/<build-id>/ER0000.den`. After verification, the script installs it to each existing DEN
save in this machine's Better Multiplayer prefixes. It asks before installing in a terminal, and
installs by default when run headless. Pass `--no-install` to leave the active saves untouched.
The output is `<out-dir>/<build-id>/ER0000.{sl2,co2,den}` -- the same
bytes under each name, since vanilla, Seamless Co-op and Better Multiplayer use one container
format -- and `<out-dir>/<build-id>/report.json` says what was applied.

What it does is what the in-game importer (`crates/er-build-import-runtime`, the System>Quit
"Load Build from URL" row) does to a live character, performed on the serialised slot instead:

* the build is fetched with the same unauthenticated `GET` (`er_build_import_core::build_path`);
* the catalog is built the way `er_build_import_runtime::catalog::build_from_game` builds it, from
  the installed game's `regulation.bin` and message files instead of from RAM;
* the plan -- grants, equip positions, spells, the normalised stat block -- comes from
  `er-build-import-core` itself, through `examples/build_plan_json.rs`, so the two cannot plan
  differently;
* grants, storage pulls, the sort-order restamp, the eviction sweep, the equip, the great rune,
  physick, class, name and stats are then written into the slot, and the slot's MD5 and the
  USER_DATA010 profile summary are rewritten.

Slot layout: `scripts/er_save_slot.py`.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE))
import er_save_slot as S  # noqa: E402

API = "https://er-inventory-api.nyasu.business/inventories/{}"
USER_AGENT = "er-mods-rs build-import (+github.com/Banon-Labs)"
PLANNER_BIN = ROOT / "target" / "debug" / "examples" / "build_plan_json"
FETCH_TIMEOUT_S = 20
CARGO_TIMEOUT_S = 25

NO_SKILL = 0xFFFFFFFF
GEM_TAG = 0x8000_0000
UNARMED_ITEM_ID = 0x0001_ADB0
EMPTY_PROTECTOR_ITEM_IDS = (0x1000_2710, 0x1000_2774, 0x1000_27D8, 0x1000_283C)
GREAT_RUNE_ROWS = range(191, 197)
ARROW_CATEGORY, BOLT_CATEGORY = 13, 14
GOODS_TYPE_NORMAL = 0
GOODS_TYPE_REGENERATIVE_MATERIAL = 0x0B
POT_GROUP_COUNT = 16
SOMBER_LEVEL_FOR_REGULAR = (0, 0, 1, 1, 1, 2, 2, 3, 3, 3, 4, 4, 5, 5, 5, 6, 6, 7, 7, 7, 8, 8, 9, 9, 9, 10)
INV_EQUIP_INDEX_BASE = 0x180  # an equip index is the entry's position in the common list + this
EMPTY = 0xFFFFFFFF
DEN_SAVE_DIRS = tuple(
    Path.home() / ".local/share/Steam/steamapps/compatdata" / app_id
    / "pfx/drive_c/users/steamuser/AppData/Roaming/EldenRing/76561197986456766"
    for app_id in ("1245620", "4102643056")
)

# ChrAsm / EquipData / EquippedItems word index for each `ChrAsmSlot` the plan names.
# ChrAsmSlot 0..5 are the interleaved armament slots (L1 R1 L2 R2 L3 R3), 6..9 the ammo positions
# (arrow1 bolt1 arrow2 bolt2), 12..15 head/body/arms/legs, 17..20 the talismans: the same order the
# save's 22-word equip blocks use, so the slot number is the word index.
EQUIP_WORDS = 22
CHR_ASM_HEAD_WORDS = 7
QUICK_BASE_SLOT = 0x16
GREAT_RUNE_SLOT = 0x26


def log(message: str) -> None:
    print(message, file=sys.stderr)


def load_script(name: str, file_name: str):
    spec = importlib.util.spec_from_file_location(name, HERE / file_name)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# ----------------------------------------------------------------------------------- the build
def share_id(url: str) -> str:
    """The `?b=` id, accepting a bare id too. Same acceptance rule as `validate_build_url`."""
    url = url.strip()
    if re.fullmatch(r"[A-Za-z0-9]+", url):
        return url
    match = re.search(r"[?&]b=([A-Za-z0-9]+)", url)
    if not match:
        raise SystemExit(f"{url!r} carries no ?b= build id (a ?i= link is not a shared build)")
    return match.group(1)


def fetch_build(build_id: str) -> dict:
    request = urllib.request.Request(API.format(build_id), headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=FETCH_TIMEOUT_S) as response:
        return json.loads(response.read().decode("utf-8"))


# ---------------------------------------------------------------------------------- the catalog
class GameData:
    """The installed game's tables, read offline: params from regulation.bin, names from the FMGs."""

    def __init__(self):
        self.params = load_script("er_param_read", "er-param-read.py")
        self.names = load_script("er_item_name", "er-item-name.py")
        self.files = self.params.load()
        self._rows = {}

    def rows(self, stem: str, fields: set[str] | None = None) -> list[dict]:
        key = (stem, tuple(sorted(fields)) if fields else None)
        if key not in self._rows:
            data = self.params.param_bytes(self.files, stem)
            self._rows[key] = self.params.rows(data, fields=fields)[0]
        return self._rows[key]

    def fmg(self, stem: str) -> dict[int, str]:
        """{id: name} the way the runtime's getters see it: base, then dlc01, then dlc02, the first
        bundle that names an id winning, and only the `?..?` / `[ERROR]` placeholders dropped."""
        out: dict[int, str] = {}
        corpus = self.names.DEFAULT_CORPUS
        for _, table in self.names.load(corpus, stem):
            for row, text in table.items():
                if row in out or not text:
                    continue
                if text.startswith("?") or text[:7].lower() == "[error]":
                    continue
                out[row] = text
        return out


def build_catalog(game: GameData) -> dict:
    weapons = game.rows("EquipParamWeapon", {"weaponCategory", "wepType", "maxArrowQuantity",
                                              "reinforceTypeId", "swordArtsParamId"})
    goods = game.rows("EquipParamGoods", {"goodsType", "potGroupId", "maxNum"})
    magic = {row["id"] for row in game.rows("Magic")}
    gems = game.rows("EquipParamGem", {"swordArtsParamId", "iconId"})
    protectors = game.rows("EquipParamProtector")
    accessories = game.rows("EquipParamAccessory")
    reinforce = {row["id"] for row in game.rows("ReinforceParamWeapon")}

    quivers = {row["id"]: row["maxArrowQuantity"] for row in weapons
               if row["weaponCategory"] in (ARROW_CATEGORY, BOLT_CATEGORY)}
    max_held = {row["id"]: row["maxNum"] for row in goods if row["maxNum"] > 0}
    pots = {row["id"]: row["potGroupId"] for row in goods
            if row["goodsType"] == GOODS_TYPE_NORMAL and 0 <= row["potGroupId"] < POT_GROUP_COUNT}
    weapon_names = game.fmg("WeaponName")
    goods_names = game.fmg("GoodsName")
    sources = (
        ("Weapon", S.TAG_WEAPON, [r["id"] for r in weapons if r["id"] not in quivers], weapon_names),
        ("Protector", S.TAG_PROTECTOR, [r["id"] for r in protectors], game.fmg("ProtectorName")),
        ("Talisman", S.TAG_ACCESSORY, [r["id"] for r in accessories], game.fmg("AccessoryName")),
        ("Spell", S.TAG_GOODS, [r["id"] for r in goods if r["id"] in magic], goods_names),
        ("Tool", S.TAG_GOODS, [r["id"] for r in goods if r["id"] not in magic], goods_names),
        ("GreatRune", S.TAG_GOODS, list(GREAT_RUNE_ROWS), goods_names),
        ("Ammo", S.TAG_WEAPON, sorted(quivers), weapon_names),
    )
    entries = []
    for kind, tag, ids, names in sources:
        for row in ids:
            name = names.get(row)
            if name is None:
                continue
            if kind == "Ammo":
                maximum = quivers[row] or None
            elif tag == S.TAG_GOODS:
                maximum = max_held.get(row)
            else:
                maximum = None
            entries.append({"kind": kind, "name": name, "id": tag | row, "max": maximum,
                            "pot": pots.get(row) if tag == S.TAG_GOODS else None})

    # Ashes: keyed by the skill's name, valued by the gem row (`insert_ashes_of_war`).
    gem_names = game.fmg("GemName")
    arts_names = game.fmg("ArtsName")
    best: dict[int, tuple] = {}
    for row in gems:
        arts = row["swordArtsParamId"]
        if arts < 0:
            continue
        icon = row["iconId"]
        candidate = (row["id"] == arts * 100, icon not in (0, 0xFFFF), row["id"] in gem_names, -row["id"])
        if arts not in best or candidate > best[arts]:
            best[arts] = candidate
    for arts in sorted(best):
        gem_row = -best[arts][3]
        name = arts_names.get(arts) or ("No Skill" if arts == 0 else None)
        if name is None:
            continue
        entries.append({"kind": "AshOfWar", "name": name, "id": GEM_TAG | gem_row, "max": None, "pot": None})

    return {
        "entries": entries,
        "quivers": sorted(quivers),
        "weapon": {row["id"]: (row["reinforceTypeId"], row["swordArtsParamId"]) for row in weapons},
        "gem_arts": {row["id"]: row["swordArtsParamId"] for row in gems},
        "reinforce_rows": reinforce,
        "goods": {row["id"]: (row["goodsType"], row["potGroupId"], row["maxNum"]) for row in goods},
        "goods_names": goods_names,
    }


def correct_graph(game: GameData, graph_id: int, value: int) -> float:
    """CalcCorrectGraph evaluated the way the game does: piecewise between five stages, a positive
    exponent bending as `ratio ** e`, a negative one as `1 - (1 - ratio) ** -e`."""
    row = next(r for r in game.rows("CalcCorrectGraph") if r["id"] == graph_id)
    xs = [row[f"stageMaxVal{i}"] for i in range(5)]
    ys = [row[f"stageMaxGrowVal{i}"] for i in range(5)]
    es = [row[f"adjPt_maxGrowVal{i}"] for i in range(5)]
    if value <= xs[0]:
        return ys[0]
    for stage in range(4):
        if value <= xs[stage + 1]:
            ratio = (value - xs[stage]) / (xs[stage + 1] - xs[stage])
            e = es[stage]
            bent = ratio ** e if e > 0 else 1 - (1 - ratio) ** -e
            return ys[stage] + (ys[stage + 1] - ys[stage]) * bent
    return ys[4]


HP_GRAPH, FP_GRAPH, SP_GRAPH = 100, 101, 104


# ------------------------------------------------------------------------------------- planning
def ensure_planner() -> Path:
    if not PLANNER_BIN.exists():
        log(f"building {PLANNER_BIN.name} (cargo build -p er-build-import-core --example build_plan_json)")
        subprocess.run(["cargo", "build", "-q", "-p", "er-build-import-core", "--example", "build_plan_json"],
                       cwd=ROOT, check=True, timeout=CARGO_TIMEOUT_S)
    return PLANNER_BIN


def run_planner(*args: str) -> dict:
    result = subprocess.run([str(ensure_planner()), *args], capture_output=True, text=True, timeout=CARGO_TIMEOUT_S)
    if result.returncode != 0:
        raise SystemExit(f"planner failed: {result.stderr.strip()}")
    return json.loads(result.stdout)


def clamp_name(name: str) -> str | None:
    """`er_build_import_core::chr_name::clamp_to_field`: controls dropped, trimmed, cut at 16 UTF-16
    units without splitting a pair, trailing space trimmed again."""
    cleaned = "".join(ch for ch in name if not (ord(ch) < 0x20 or 0x7F <= ord(ch) < 0xA0)).strip()
    out, units = "", 0
    for ch in cleaned:
        width = 2 if ord(ch) > 0xFFFF else 1
        if units + width > 16:
            break
        units += width
        out += ch
    out = out.rstrip()
    return out or None


# -------------------------------------------------------------------------------------- applier
def item_of_handle(handle: int, gaitems: dict) -> int | None:
    prefix = handle & 0xF000_0000
    if prefix == 0xA000_0000:
        return S.TAG_ACCESSORY | (handle & 0x0FFF_FFFF)
    if prefix == 0xB000_0000:
        return S.TAG_GOODS | (handle & 0x0FFF_FFFF)
    item = gaitems.get(handle)
    return item.item_id if item else None


class Applier:
    def __init__(self, slot: S.Slot, catalog: dict, plan: dict):
        self.slot = slot
        self.catalog = catalog
        self.plan = plan
        self.report: dict = {"granted": [], "pulled_from_storage": [], "already_held": [], "adopted": [],
                             "deposited": [], "equipped": [], "not_equipped": [], "notes": []}
        self.gaitems = slot.gaitem_by_handle()
        self.new_gems: list[S.GaItem] = []
        self.new_gear: list[S.GaItem] = []
        low = [item.handle & 0xFFFF for item in slot.gaitems if item.handle and item.handle >> 28 in (8, 9, 0xC)]
        self.next_handle = (max(low) + 1) if low else 1
        part = {(item.handle >> 16) & 0xFF for item in slot.gaitems if item.handle}
        self.part = part.pop() if len(part) == 1 else 0x80
        self.claimed: list[list] = []  # inventory rows this import made, adopted or pulled, in grant order
        self.armaments: list[dict] = []
        # GaItemData's sorted "ever acquired" list, as a set of keys, and the rows whose insert was
        # the first acquisition of their kind: the game stamps those with an odd sort id (low bit
        # set), which is the inventory's "new item" mark. Measured on the in-game import of
        # f1184e5edc41ce: exactly the 18 armaments whose base row entered GaItemData came out odd.
        self.acquired = {record for record in acquired_records(slot)}
        self.first_of_kind: set[int] = set()

    # --- primitives -------------------------------------------------------------------------
    def mint(self, prefix: int, item_id: int, **extra) -> S.GaItem:
        handle = prefix | (self.part << 16) | self.next_handle
        self.next_handle += 1
        item = S.GaItem(handle, item_id, **extra)
        self.gaitems[handle] = item
        (self.new_gems if prefix == 0xC000_0000 else self.new_gear).append(item)
        return item

    def insert(self, inventory: dict, handle: int, quantity: int) -> list:
        """`InsertItem`: the first free row, stamped from the inventory's sort counter."""
        rows = inventory["common"]
        for row in rows:
            if row[0] == 0:
                row[:] = [handle, quantity, 2 * inventory["next_acquisition_sort_id"]]
                inventory["next_acquisition_sort_id"] += 1
                inventory["common_count"] += 1
                return row
        raise SystemExit("the inventory's common list is full")

    def note_acquired(self, row: list, item_id: int) -> None:
        """Record a freshly minted copy's kind in GaItemData, marking the row if it is the first."""
        key = acquired_key(item_id)
        if key is not None and key not in self.acquired:
            self.acquired.add(key)
            self.first_of_kind.add(id(row))

    def remove(self, inventory: dict, row: list) -> None:
        row[:] = [0, 0, 0]
        inventory["common_count"] -= 1

    def rows_holding(self, inventory: dict, item_ids: set[int], include_key: bool = True) -> list[list]:
        lists = [inventory["common"]] + ([inventory["key"]] if include_key else [])
        return [row for rows in lists for row in rows
                if row[0] and item_of_handle(row[0], self.gaitems) in item_ids]

    def arts_of(self, handle: int) -> int | None:
        weapon = self.gaitems.get(handle)
        if not weapon:
            return None
        gem = self.gaitems.get(weapon.gem_handle) if weapon.gem_handle not in (0, EMPTY) else None
        if gem:
            arts = self.catalog["gem_arts"].get(gem.item_id & 0x0FFF_FFFF)
        else:
            arts = self.catalog["weapon"].get(weapon.item_id // 100 * 100, (0, -1))[1]
        return arts if arts is not None and arts >= 0 else None

    def level_for(self, row: int, requested: int, character_default: bool) -> int:
        """`ReinforceLevels::game_level_for`."""
        reinforce_type = self.catalog["weapon"].get(row, (None,))[0]
        rows = self.catalog["reinforce_rows"]

        def clamp(level: int) -> int:
            if reinforce_type is None:
                return 0
            return next((lv for lv in range(level, -1, -1) if reinforce_type + lv in rows), 0)

        if not character_default:
            return clamp(requested)
        wanted = requested
        if clamp(25) == 10:
            wanted = SOMBER_LEVEL_FOR_REGULAR[requested] if requested < len(SOMBER_LEVEL_FOR_REGULAR) else 10
        return clamp(wanted)

    # --- grant ------------------------------------------------------------------------------
    def grant_all(self) -> None:
        inv, box = self.slot.inventory, self.slot.storage
        pool = [{"row": row, "handle": row[0], "item_id": item_of_handle(row[0], self.gaitems),
                 "arts": self.arts_of(row[0]), "claimed": False}
                for row in inv["common"]
                if row[0] >> 28 == 8 and item_of_handle(row[0], self.gaitems) not in (None, UNARMED_ITEM_ID)]
        demanded: dict[int, int] = {}
        for grant in self.plan["grants"]:
            if grant["armament"]:
                self.grant_armament(grant, pool)
                continue
            item_id = grant["item_id"]
            ids = {item_id, *grant["also_known_as"]}
            if item_id >> 28 in (1, 2):  # one entry per copy: the build's repeats add up
                demanded[item_id] = demanded.get(item_id, 0) + grant["quantity"]
                target = demanded[item_id]
            else:
                target = grant["quantity"]
            # The primary id's entries first: the restamp claims the row the build's own id names
            # before a same-named sibling (the in-game import restamped Gourmet Scorpion Stew's
            # 0x401E8931 entry, not the 0x401E8933 one beside it).
            held_rows = self.rows_holding(inv, {item_id}) + self.rows_holding(inv, ids - {item_id})
            held = sum(row[1] for row in held_rows)
            shortfall = max(0, target - held)
            claim = list(held_rows)
            if shortfall == 0:
                self.report["already_held"].append(grant["label"])
                self.claimed.append(self.pick(claim, item_id, target, grant))
                continue
            # From the storage box first: the player's own copy, moved rather than duplicated.
            for candidate in [item_id, *grant["also_known_as"]]:
                for row in self.rows_holding(box, {candidate}, include_key=False):
                    if shortfall == 0:
                        break
                    take = min(shortfall, row[1])
                    handle = row[0]
                    if take == row[1]:
                        self.remove(box, row)
                    else:
                        row[1] -= take
                    existing = [r for r in inv["common"] if r[0] == handle and handle >> 28 == 0xB]
                    if existing:
                        existing[0][1] += take
                        new_row = existing[0]
                    else:
                        new_row = self.insert(inv, handle, take)
                    claim.append(new_row)
                    shortfall -= take
                    self.report["pulled_from_storage"].append(f"{grant['label']} x{take}")
            if shortfall > 0:
                claim += self.add_new(item_id, shortfall, grant)
            self.claimed.append(self.pick(claim, item_id, target, grant))

    def pick(self, rows: list[list], item_id: int, target: int, grant: dict) -> list[list]:
        """The entries one listing claims, for the restamp: this listing's copy for gear, the stack
        for goods."""
        if item_id >> 28 in (1, 2):
            taken = {id(r) for group in self.claimed for r in group}
            free = [r for r in rows if id(r) not in taken]
            return free[:1]
        return rows[:1]

    def add_new(self, item_id: int, quantity: int, grant: dict) -> list[list]:
        rows = self.add_new_rows(item_id, quantity, grant)
        for row in rows:
            self.note_acquired(row, item_id)
        return rows

    def add_new_rows(self, item_id: int, quantity: int, grant: dict) -> list[list]:
        inv = self.slot.inventory
        tag = item_id & 0xF000_0000
        if tag == S.TAG_PROTECTOR:
            rows = []
            for _ in range(quantity):
                item = self.mint(0x9000_0000, item_id, unk2=0, unk3=0)
                rows.append(self.insert(inv, item.handle, 1))
            self.report["granted"].append(f"{grant['label']} x{quantity}")
            return rows
        if tag == S.TAG_ACCESSORY:
            rows = [self.insert(inv, 0xA000_0000 | (item_id & 0x0FFF_FFFF), 1) for _ in range(quantity)]
            self.report["granted"].append(f"{grant['label']} x{quantity}")
            return rows
        if tag == S.TAG_WEAPON:  # ammunition: one stack
            item = self.mint(0x8000_0000, item_id, unk2=0, unk3=0, gem_handle=0, unk5=0)
            self.report["granted"].append(f"{grant['label']} x{quantity}")
            return [self.insert(inv, item.handle, quantity)]
        handle = 0xB000_0000 | (item_id & 0x0FFF_FFFF)
        row_id = item_id & 0x0FFF_FFFF
        quantity = min(quantity, self.pot_headroom(row_id, quantity))
        if quantity <= 0:
            self.report["notes"].append(f"{grant['label']}: its pot group is full, nothing granted")
            return []
        existing = [r for r in inv["common"] if r[0] == handle]
        self.report["granted"].append(f"{grant['label']} x{quantity}")
        if existing:
            existing[0][1] += quantity
            return existing[:1]
        return [self.insert(inv, handle, quantity)]

    def pot_headroom(self, row_id: int, wanted: int) -> int:
        """`GetMaxAmountForItem` for a pot consumable: materials carried minus consumables carried."""
        goods = self.catalog["goods"]
        group = goods.get(row_id, (None, -1, 0))[1]
        if goods.get(row_id, (None,))[0] != GOODS_TYPE_NORMAL or not 0 <= group < POT_GROUP_COUNT:
            return wanted
        capacity = count = 0
        for row in self.slot.inventory["common"]:
            if row[0] >> 28 != 0xB:
                continue
            other = goods.get(row[0] & 0x0FFF_FFFF)
            if not other or other[1] != group:
                continue
            if other[0] == GOODS_TYPE_REGENERATIVE_MATERIAL:
                capacity += row[1]
            elif other[0] == GOODS_TYPE_NORMAL:
                count += row[1]
        return max(0, capacity - count)

    def grant_armament(self, grant: dict, pool: list[dict]) -> None:
        row = grant["item_id"] & 0x0FFF_FFFF
        level = self.level_for(row, grant["reinforce_lv"], grant["upgrade_is_character_default"])
        full_id = grant["item_id"] + level
        gem_row = None if grant["weapon_skill"] == NO_SKILL else grant["weapon_skill"] & 0x0FFF_FFFF
        wanted_arts = self.catalog["gem_arts"].get(gem_row) if gem_row is not None else None
        for entry in pool:
            if not entry["claimed"] and entry["item_id"] == full_id and (
                    wanted_arts is None or entry["arts"] == wanted_arts):
                entry["claimed"] = True
                self.report["adopted"].append(grant["label"])
                self.armaments.append({"grant": grant, "handle": entry["handle"], "item_id": full_id,
                                       "weapon_skill": grant["weapon_skill"]})
                self.claimed.append([entry["row"]])
                return
        # A weapon minted without an ash carries gem handle 0, not -1: every such armament the
        # in-game import minted on f1184e5edc41ce (the somber +10s) was written that way.
        weapon = S.GaItem(0, full_id, 0, level, 0, 0)
        handle = 0x8000_0000 | (self.part << 16) | self.next_handle
        self.next_handle += 1
        weapon.handle = handle
        self.gaitems[handle] = weapon
        self.new_gear.append(weapon)
        if gem_row is not None:
            gem = self.mint(0xC000_0000, GEM_TAG | gem_row)
            weapon.gem_handle = gem.handle
        new_row = self.insert(self.slot.inventory, handle, 1)
        self.note_acquired(new_row, full_id)
        self.claimed.append([new_row])
        self.armaments.append({"grant": grant, "handle": handle, "item_id": full_id,
                               "weapon_skill": grant["weapon_skill"]})
        self.report["granted"].append(f"{grant['label']} +{level}" + (f" [{gem_row}]" if gem_row else ""))

    # --- reorder ----------------------------------------------------------------------------
    def restamp(self) -> None:
        """`reorder::apply_build_order`: every entry the build names, stamped in the build's order."""
        inv = self.slot.inventory
        seen = set()
        for group in self.claimed:
            for row in group:
                if id(row) in seen or not row[0]:
                    continue
                seen.add(id(row))
                row[2] = 2 * inv["next_acquisition_sort_id"] + (1 if id(row) in self.first_of_kind else 0)
                inv["next_acquisition_sort_id"] += 1

    # --- evict ------------------------------------------------------------------------------
    def evict(self, scratch: Path) -> None:
        inv, box = self.slot.inventory, self.slot.storage
        worn = self.worn_rows_after_equip()
        rows = [row for row in inv["common"] if row[0]]
        entries = [{"handle": row[0], "item_id": item_of_handle(row[0], self.gaitems) or 0, "quantity": row[1]}
                   for row in rows]
        sweep_in = scratch / "sweep-input.json"
        sweep_in.write_text(json.dumps({
            "grants": self.plan["grants"],
            "pinned": [arm["handle"] for arm in self.armaments],
            "ammunition": self.catalog["quivers"],
            "entries": entries,
        }))
        verdict = run_planner("sweep", str(sweep_in))["dispositions"]
        for row, disposition in zip(rows, verdict):
            if disposition["kind"] != "surplus" or disposition["shed"] <= 0:
                continue
            if id(row) in worn:
                continue
            handle, quantity = row[0], row[1]
            label = f"{handle:#010x} item {item_of_handle(handle, self.gaitems):#010x}"
            if quantity <= disposition["shed"]:
                self.remove(inv, row)
            else:
                row[1] -= disposition["shed"]
            self.insert(box, handle, disposition["shed"])
            self.report["deposited"].append(label)

    def worn_rows_after_equip(self) -> set[int]:
        """Rows the planned equip will keep: the evict must not deposit what is about to be worn."""
        return {id(row) for row in self.slot.inventory["common"]
                if row[0] in {p.get("handle") for p in self.planned_equips}}

    # --- equip ------------------------------------------------------------------------------
    def resolve_equips(self) -> None:
        """Pick the inventory entry each planned position will wear, before evicting anything."""
        inv = self.slot.inventory
        used: set[int] = set()
        self.planned_equips = []
        wants = {want["slot"]: want["weapon_skill"] for want in self.plan["wants"]}
        free_arms = list(self.armaments)
        for position in self.plan["positions"]:
            item = position["item"]
            kind, slot = position["kind"], position["slot"]
            handle = None
            if kind == "armament":
                skill = wants.get(slot, NO_SKILL)
                for arm in free_arms:
                    if arm["item_id"] // 100 * 100 == item["item_id"] // 100 * 100 and arm["weapon_skill"] == skill:
                        handle = arm["handle"]
                        free_arms.remove(arm)
                        break
                if handle is None:
                    for arm in free_arms:
                        if arm["item_id"] // 100 * 100 == item["item_id"] // 100 * 100:
                            handle = arm["handle"]
                            free_arms.remove(arm)
                            break
            else:
                ids = [item["item_id"], *item["also_known_as"]]
                for wanted in ids:
                    for row in inv["common"] + inv["key"]:
                        if row[0] and id(row) not in used and item_of_handle(row[0], self.gaitems) == wanted:
                            handle = row[0]
                            used.add(id(row))
                            break
                    if handle is not None:
                        break
            self.planned_equips.append({"position": position, "handle": handle})

    def equip(self) -> None:
        slot = self.slot
        inv = slot.inventory
        position_of = {row[0]: index for index, row in enumerate(inv["common"]) if row[0]}

        def equip_index(handle: int) -> int:
            return INV_EQUIP_INDEX_BASE + position_of[handle]

        unarmed = next((row[0] for row in inv["common"]
                        if row[0] >> 28 == 8 and item_of_handle(row[0], self.gaitems) == UNARMED_ITEM_ID), None)
        naked = {}
        for row in inv["common"]:
            item = item_of_handle(row[0], self.gaitems) if row[0] else None
            if item in EMPTY_PROTECTOR_ITEM_IDS and item not in naked:
                naked[item] = row[0]

        def set_word(word: int, handle: int | None, item_id: int | None, empty_handle: int = 0) -> None:
            if handle is None:
                slot.equip_data[word] = EMPTY
                slot.chr_asm[CHR_ASM_HEAD_WORDS + word] = EMPTY
                slot.chr_asm2[word] = empty_handle
                slot.equipped_items[word] = EMPTY
                return
            slot.equip_data[word] = equip_index(handle)
            slot.chr_asm[CHR_ASM_HEAD_WORDS + word] = item_id & 0x0FFF_FFFF
            slot.chr_asm2[word] = handle
            slot.equipped_items[word] = item_id

        for vacancy in self.plan["vacancies"]:
            kind, word = vacancy["kind"], vacancy["slot"]
            if word < EQUIP_WORDS and slot.equipped_items[word] in (UNARMED_ITEM_ID, EMPTY, *EMPTY_PROTECTOR_ITEM_IDS):
                continue  # already empty: which placeholder copy it holds is left as the game had it
            if kind == "armament" and unarmed is not None:
                set_word(word, unarmed, UNARMED_ITEM_ID)
            elif kind == "protector":
                placeholder = EMPTY_PROTECTOR_ITEM_IDS[word - 12]
                if placeholder in naked:
                    set_word(word, naked[placeholder], placeholder)
            elif kind in ("ammo", "talisman"):
                set_word(word, None, None)
            elif kind in ("quickbar", "pouch"):
                index = word - QUICK_BASE_SLOT
                target = slot.quick if index < 10 else slot.pouch
                target[index % 10 if index < 10 else index - 10] = [0, EMPTY]
                slot.equipped_items[EQUIP_WORDS + index] = EMPTY
            # A great rune vacancy is left alone: the runtime does not clear the rune either.

        physick = []
        for planned in self.planned_equips:
            position, handle = planned["position"], planned["handle"]
            kind, word, name = position["kind"], position["slot"], position["item"]["name"]
            if kind == "physick":
                physick.append(position)
                continue
            if handle is None or handle not in position_of:
                self.report["not_equipped"].append(f"{kind} {position['index']} {name!r}: no entry to wear")
                continue
            item_id = item_of_handle(handle, self.gaitems)
            if kind in ("armament", "ammo", "protector", "talisman"):
                set_word(word, handle, item_id)
            elif kind in ("quickbar", "pouch"):
                index = word - QUICK_BASE_SLOT
                if index < 10:
                    slot.quick[index] = [handle, equip_index(handle)]
                else:
                    slot.pouch[index - 10] = [handle, equip_index(handle)]
                slot.equipped_items[EQUIP_WORDS + index] = item_id
            elif kind == "great_rune":
                slot.great_rune[:] = struct.pack("<II", handle, equip_index(handle))
                slot.pgd[0xF7] = 1  # PlayerGameData.great_rune_enabled: the rune arc is lit
            self.report["equipped"].append(f"{kind} {position['index']} {name!r}")

        # ChrAsm stores the active hand positions separately from the six equipment entries.
        # Leaving these header words from the base save can keep an old weapon active even though
        # the build replaced the first right-hand slot. Planner indices 0..2 are right hand and
        # 3..5 are left; ChrAsm's slot ids interleave the hands.
        first_active = {"left": None, "right": None}
        for planned in self.planned_equips:
            position, handle = planned["position"], planned["handle"]
            if position["kind"] != "armament" or handle is None:
                continue
            word = position["slot"]
            if word in (1, 3, 5) and first_active["right"] is None:
                first_active["right"] = (word - 1) // 2
            elif word in (0, 2, 4) and first_active["left"] is None:
                first_active["left"] = word // 2
        if first_active["left"] is not None:
            slot.chr_asm[1] = first_active["left"]
        if first_active["right"] is not None:
            slot.chr_asm[2] = first_active["right"]

        # The quickbar widget draws the selected slot, not just the populated array. Choose the
        # first occupied quickbar entry so a base-save selection of -1/empty does not hide it.
        slot.quick_active = next(
            (index for index, (handle, _equip_index) in enumerate(slot.quick) if handle),
            -1,
        )

        for position in physick:
            item_id = position["item"]["item_id"]
            # The tear's goods id, category-tagged, as `EquipGameData::physicTears` holds it in RAM;
            # base slot 0 of save-files/0 holds 0x40002AFF (Crimson Bubbletear, goods 11007).
            slot.physics[position["index"]] = S.TAG_GOODS | (item_id & 0x0FFF_FFFF)
            self.report["equipped"].append(f"physick {position['index']} {position['item']['name']!r}")

    # --- spells -----------------------------------------------------------------------------
    def memorise(self) -> None:
        spells = self.plan["spells"]
        if not spells:
            self.report["notes"].append("the build names no spells, so the memory slots were left alone")
            return
        stones = sum(row[1] for row in self.slot.inventory["key"] + self.slot.inventory["common"]
                     if row[0] and row[0] >> 28 == 0xB
                     and self.catalog["goods_names"].get(row[0] & 0x0FFF_FFFF) == "Memory Stone")
        capacity = min(len(self.slot.magic), 2 + stones)
        for index in range(len(self.slot.magic)):
            self.slot.magic[index] = [-1, 0]
        for index, spell in enumerate(spells[:capacity]):
            self.slot.magic[index] = [spell["param_id"], -1]
        if len(spells) > capacity:
            self.report["notes"].append(f"{len(spells) - capacity} spell(s) past the {capacity} memory slots")

    # --- identity and stats -----------------------------------------------------------------
    STAT_BUFF_FIELDS = ("addLifeForceStatus", "addWillpowerStatus", "addEndureStatus")
    RATE_FIELDS = ("maxHpRate", "maxMpRate", "maxStaminaRate")

    def stat_buffs(self, game: GameData) -> dict:
        """The resident special effects of the worn talismans and armour, summed (attribute adds)
        and multiplied (max rates). Weapon passives and an active great rune are not modelled."""
        accessory = {r["id"]: r["refId"] for r in game.rows("EquipParamAccessory", {"refId"})}
        protector = {r["id"]: [r["residentSpEffectId"], r["residentSpEffectId2"], r["residentSpEffectId3"]]
                     for r in game.rows("EquipParamProtector",
                                        {"residentSpEffectId", "residentSpEffectId2", "residentSpEffectId3"})}
        effects = {r["id"]: r for r in game.rows("SpEffectParam", set(self.STAT_BUFF_FIELDS + self.RATE_FIELDS))}
        worn = []
        for word in range(12, 16):
            worn += protector.get(self.slot.chr_asm[CHR_ASM_HEAD_WORDS + word], [])
        for word in range(17, 21):
            worn.append(accessory.get(self.slot.chr_asm[CHR_ASM_HEAD_WORDS + word], -1))
        out = {field: 0 for field in self.STAT_BUFF_FIELDS} | {field: 1.0 for field in self.RATE_FIELDS}
        for effect in worn:
            row = effects.get(effect)
            if not row:
                continue
            for field in self.STAT_BUFF_FIELDS:
                out[field] += row[field]
            for field in self.RATE_FIELDS:
                out[field] *= row[field]
        return out

    def apply_character(self, game: GameData) -> None:
        slot, plan = self.slot, self.plan
        if plan["archetype"] is not None:
            slot.archetype = plan["archetype"]
        name = clamp_name(plan["name"])
        if name:
            units = name.encode("utf-16le")
            slot.pgd[S.PGD_NAME:S.PGD_NAME + 0x22] = units + bytes(0x22 - len(units))
        keys = {"vig": "vigor", "mnd": "mind", "vit": "endurance", "str": "strength", "dex": "dexterity",
                "int": "intelligence", "fth": "faith", "arc": "arcane"}
        for short, field in keys.items():
            slot.set(field, plan["attributes"][short])
        slot.set("level", plan["level"])
        # `ApplyMainPlayerStats` (1.16.2 0x140788cf0) writes the attributes, adds the stat buffs of
        # the special effects the player carries (`CollectStatBuffs` -> `ApplyStatBuffs`), and only
        # then derives base HP/FP/stamina through CalcCorrectGraph 100/101/104. So the base is the
        # graph at attribute + buff: on f1184e5edc41ce, Imp Head (Lion)'s SpEffect 6533000 adds 2
        # vigor and the game wrote base HP 1900 (vigor 60), not 1871 (vigor 58).
        buffs = self.stat_buffs(game)
        hp = int(correct_graph(game, HP_GRAPH, plan["attributes"]["vig"] + buffs["addLifeForceStatus"]))
        fp = int(correct_graph(game, FP_GRAPH, plan["attributes"]["mnd"] + buffs["addWillpowerStatus"]))
        sp = int(correct_graph(game, SP_GRAPH, plan["attributes"]["vit"] + buffs["addEndureStatus"]))
        for prefix, value, rate in (("health", hp, buffs["maxHpRate"]), ("fp", fp, buffs["maxMpRate"]),
                                    ("sp", sp, buffs["maxStaminaRate"])):
            slot.set(f"base_max_{prefix}", value)
            slot.set(f"max_{prefix}", int(value * rate))
            slot.set(prefix, int(value * rate))
        self.report["stat_buffs"] = buffs
        # PlayerGameData +0xDA: the highest armament level the character has held, in regular
        # (smithing stone) levels -- the matchmaking range. The in-game import left 25 here.
        highest = 0
        for arm in self.armaments:
            level = arm["item_id"] % 100
            row = arm["item_id"] // 100 * 100
            somber = self.level_for(row, 25, False) == 10
            highest = max(highest, regular_for_somber(level) if somber else level)
        slot.pgd[0xDA] = max(slot.pgd[0xDA], highest)

    # --- gaitem table -----------------------------------------------------------------------
    def rebuild_gaitems(self) -> None:
        """The order the game serialises the table in: every gem first, in handle order, then the
        unused run that followed them, then weapons and armour in handle order, holes included."""
        table = self.slot.gaitems
        nonempty = [i for i, item in enumerate(table) if item.handle]
        gem_end = 0
        while gem_end < len(table) and table[gem_end].handle >> 28 == 0xC:
            gem_end += 1
        rest = [i for i in nonempty if i >= gem_end]
        if any(table[i].handle >> 28 == 0xC for i in rest):
            raise SystemExit("gem GaItems outside the leading gem block: unknown table layout")
        start = rest[0] if rest else gem_end
        end = (rest[-1] + 1) if rest else gem_end
        layout = table[:gem_end] + self.new_gems + table[gem_end:start] + table[start:end] + self.new_gear
        if len(layout) > S.GAITEM_COUNT:
            raise SystemExit(f"GaItem table overflow: {len(layout)} > {S.GAITEM_COUNT}")
        layout += [S.GaItem(0, EMPTY, -1, -1, EMPTY, 0) for _ in range(S.GAITEM_COUNT - len(layout))]
        self.slot.gaitems = layout

    def record_acquired(self) -> None:
        """GaItemData: the sorted `(kind, 1)` list of every item kind ever acquired."""
        records = list(acquired_records(self.slot).items())
        have = {key for key, _ in records}
        records += [(key, 1) for key in sorted(self.acquired - have)]
        records.sort()
        capacity = 2 * len(self.slot.ga2)
        if len(records) > capacity:
            raise SystemExit("GaItemData is full")
        self.slot.ga2_count = len(records)
        flat = records + [(0, 0)] * (capacity - len(records))
        self.slot.ga2 = [[*flat[2 * i], *flat[2 * i + 1]] for i in range(len(self.slot.ga2))]


def acquired_records(slot: S.Slot) -> dict[int, int]:
    """GaItemData as `{kind: flag}`. The table is pairs of u32 `(kind, flag)` sorted by kind, not
    the 16-byte records ER-Save-Editor reads it as: weapons by base row (`id // 10000 * 10000`,
    affinity and level dropped), everything else by its tagged id."""
    records = []
    for row in slot.ga2:
        records += [(row[0], row[1]), (row[2], row[3])]
    return dict(records[:slot.ga2_count])


def acquired_key(item_id: int) -> int | None:
    """The GaItemData kind an item is recorded under, or None for the categories not checked here."""
    tag = item_id & 0xF000_0000
    if tag == S.TAG_WEAPON:
        return item_id // 10000 * 10000
    if tag in (S.TAG_PROTECTOR, S.TAG_ACCESSORY, S.TAG_GOODS):
        return item_id
    return None


def regular_for_somber(somber: int) -> int:
    found = 0
    for regular, mapped in enumerate(SOMBER_LEVEL_FOR_REGULAR):
        if mapped == somber:
            found = regular
    return found


# ------------------------------------------------------------------------------ profile summary
PROFILE_SUMMARY_SIZE = 0x24C
PROFILE_LEVEL = 0x22
PROFILE_EQUIP_HANDLES = 0x15A  # 30 words: 9 header, 6 armaments, 4 ammo, 2, 4 armour, 1, 4 talismans
PROFILE_EQUIP_ITEMS = 0x1D2  # 28 words: 1, 6 armaments, 4 ammo, 2, 4 armour, 1, 4 talismans, ...
PROFILE_ARCHETYPE = 0x243


def profile_summary_base(user_data_10: bytes, identities: list[tuple[str, int] | None],
                         anchor: int) -> int | None:
    """Where slot 0's profile summary starts.

    The summaries are an array of ten 0x24C-byte records behind variable-length sections, so the
    array is found rather than assumed: the offset at which every populated slot's summary carries
    that slot's own name and level. `identities[i]` is slot i's `(name, level)`, or None for an
    empty slot. `anchor` is the slot being rewritten, whose summary must be present and match."""
    if identities[anchor] is None:
        return None
    needle = identities[anchor][0].encode("utf-16le") + b"\0\0"
    at = user_data_10.find(needle)
    while at >= 0:
        base = at - anchor * PROFILE_SUMMARY_SIZE
        def agrees(i: int, ident) -> bool:
            record = base + i * PROFILE_SUMMARY_SIZE
            level = struct.unpack_from("<I", user_data_10, record + PROFILE_LEVEL)[0]
            if level == 0:  # a summary the game never filled (the menu shows "[ new ]" there)
                return i != anchor
            return ident is not None and level == ident[1] and (
                user_data_10[record:record + len(ident[0]) * 2 + 2] == ident[0].encode("utf-16le") + b"\0\0")

        if base >= 0 and all(agrees(i, ident) for i, ident in enumerate(identities)):
            return base
        at = user_data_10.find(needle, at + 1)
    return None


def write_profile_summary(container: bytearray, slot: S.Slot, identities: list, slot_index: int,
                          report: dict) -> None:
    offset, size = S.entry(container, S.USER_DATA_10)
    body = bytearray(container[offset + S.SLOT_MD5_SIZE: offset + size])
    base = profile_summary_base(body, identities, slot_index)
    if base is None:
        report["notes"].append("USER_DATA010: the profile summaries could not be located by the slots' "
                               "names and levels; the title-screen summary was NOT updated")
        return
    at = base + slot_index * PROFILE_SUMMARY_SIZE
    report["profile_summary_offset"] = at
    units = slot.pgd[S.PGD_NAME:S.PGD_NAME + 0x22]
    body[at:at + 0x22] = units
    struct.pack_into("<I", body, at + PROFILE_LEVEL, slot.get("level"))
    chr_asm = slot.chr_asm[CHR_ASM_HEAD_WORDS:]
    handles = list(struct.unpack_from("<30I", body, at + PROFILE_EQUIP_HANDLES))
    items = list(struct.unpack_from("<28I", body, at + PROFILE_EQUIP_ITEMS))
    handles[2:9] = slot.chr_asm[:CHR_ASM_HEAD_WORDS]

    def encoded(prefix: int, item: int) -> int:
        return 0 if item == EMPTY else prefix | (item & 0x007F_FFFF)

    for word in range(10):  # armaments then ammo, in the same order as ChrAsm
        handles[9 + word] = encoded(0x8000_0000, chr_asm[word])
        items[1 + word] = chr_asm[word]
    for part in range(4):
        handles[21 + part] = encoded(0x9000_0000, chr_asm[12 + part])
        items[13 + part] = chr_asm[12 + part]
    for index in range(4):
        handles[26 + index] = encoded(0xA000_0000, chr_asm[17 + index])
        items[18 + index] = chr_asm[17 + index]
    struct.pack_into("<30I", body, at + PROFILE_EQUIP_HANDLES, *handles)
    struct.pack_into("<28I", body, at + PROFILE_EQUIP_ITEMS, *items)
    body[at + PROFILE_ARCHETYPE] = slot.archetype
    S.put_entry_body(container, S.USER_DATA_10, bytes(body))


def slot_identities(container: bytes) -> list[tuple[str, int] | None]:
    """`(name, level)` per slot, None for a slot that does not parse or has no name."""
    out = []
    for index in range(S.SLOT_COUNT):
        try:
            slot = S.Slot(S.slot_body(container, index), strict_tail=False)
        except (ValueError, struct.error):
            out.append(None)
            continue
        out.append((slot.name, slot.get("level")) if slot.name else None)
    return out


# ----------------------------------------------------------------------------------------- main
def apply_build(save_path: Path, slot_index: int, build: dict, out_dir: Path, formats: list[str]) -> Path:
    data = bytearray(save_path.read_bytes())
    original = bytes(data)
    build_id = build.get("id") or "build"
    target_dir = out_dir / build_id
    target_dir.mkdir(parents=True, exist_ok=True)
    build_path = target_dir / "build.json"
    build_path.write_text(json.dumps(build, ensure_ascii=False, indent=1))

    game = GameData()
    catalog = build_catalog(game)
    catalog_path = target_dir / "catalog.json"
    catalog_path.write_text(json.dumps({"entries": catalog["entries"]}, ensure_ascii=False))
    plan = run_planner("plan", str(build_path), str(catalog_path))
    (target_dir / "plan.json").write_text(json.dumps(plan, ensure_ascii=False, indent=1))

    entry_name = S.slot_entry_name(slot_index)
    identities = slot_identities(original)
    slot = S.Slot(S.slot_body(data, slot_index), strict_tail=False)
    applier = Applier(slot, catalog, plan)
    applier.grant_all()
    applier.restamp()
    applier.resolve_equips()
    applier.evict(target_dir)
    applier.equip()
    applier.memorise()
    applier.apply_character(game)
    applier.rebuild_gaitems()
    applier.record_acquired()

    old_end = slot.end
    body = slot.write()
    grown = len(b"".join(item.write() for item in slot.gaitems)) - sum(
        len(item.write()) for item in S.Slot(S.slot_body(original, slot_index), strict_tail=False).gaitems)
    report = applier.report
    report.update({
        "build_id": build_id, "build_name": plan["name"], "character_name": slot.name,
        "level": plan["level"], "attributes": plan["attributes"], "archetype": plan["archetype"],
        "unresolved": plan["unresolved"], "rejected": plan["rejected"], "contested": plan["contested"],
        "gaitem_bytes_grown": grown,
        "source": str(save_path), "slot": slot_index,
    })
    if grown > 0 and any(slot.tail[-grown:] if grown <= len(slot.tail) else slot.tail):
        report["notes"].append(
            f"the slot grew by {grown:#x} bytes; the same number of bytes past the last known section "
            f"(offset {old_end:#x} onward) were dropped from the end. On this base they are not zero: they "
            "are what the game left in its save buffer past the data it wrote, not a section it reads")
    S.put_entry_body(data, entry_name, body)
    write_profile_summary(data, slot, identities, slot_index, report)

    written = []
    for ext in formats:
        path = target_dir / f"ER0000.{ext}"
        path.write_bytes(data)
        written.append(str(path))
    report["written"] = written
    report["sha256"] = hashlib.sha256(data).hexdigest()
    (target_dir / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=1))
    return target_dir


# ------------------------------------------------------------------------------------- verify
def describe(container: bytes, slot_index: int) -> dict:
    """What a slot holds, decoded by this repo's grammar: the read-back half of verification."""
    slot = S.Slot(S.slot_body(container, slot_index), strict_tail=False)
    gaitems = slot.gaitem_by_handle()
    inventory = {}
    for row in slot.inventory["common"] + slot.inventory["key"]:
        if row[0]:
            item = item_of_handle(row[0], gaitems)
            inventory[item] = inventory.get(item, 0) + row[1]
    gems = {}
    for row in slot.inventory["common"]:
        weapon = gaitems.get(row[0]) if row[0] >> 28 == 8 else None
        if weapon:
            gem = gaitems.get(weapon.gem_handle)
            key = (weapon.item_id, gem.item_id if gem else None)
            gems[key] = gems.get(key, 0) + 1
    return {
        "name": slot.name, "level": slot.get("level"), "archetype": slot.archetype,
        "stats": slot.stats(), "chr_asm": slot.chr_asm, "chr_asm2": slot.chr_asm2,
        "equip_data": slot.equip_data, "equipped_items": slot.equipped_items,
        "pouch": slot.pouch, "quick": slot.quick, "great_rune": bytes(slot.great_rune).hex(),
        "physics": slot.physics, "magic": slot.magic, "inventory": inventory, "armaments": gems,
        # Raw structures, for the byte-level half of --compare.
        "pgd_words": list(struct.unpack_from(f"<{S.PGD_SIZE // 4}I", slot.pgd)),
        "inventory_rows": slot.inventory["common"] + slot.inventory["key"],
        "inventory_counters": [slot.inventory[k] for k in ("common_count", "key_count", "next_equip_index",
                                                          "next_acquisition_sort_id")],
        "storage_rows": slot.storage["common"] + slot.storage["key"],
        "storage_counters": [slot.storage[k] for k in ("common_count", "key_count", "next_equip_index",
                                                      "next_acquisition_sort_id")],
        "gaitem_table": [list(item.key()) for item in slot.gaitems],
        "acquired": [slot.ga2_count] + [word for row in slot.ga2 for word in row],
        "checksums": all(S.checksum_ok(container, S.slot_entry_name(i)) for i in range(S.SLOT_COUNT))
        and S.checksum_ok(container, S.USER_DATA_10),
    }


def verify(path: Path, slot_index: int, plan: dict) -> list[str]:
    """Read the written file back and check it against the plan. Returns the failures."""
    data = path.read_bytes()
    got = describe(data, slot_index)
    failures = []
    if not got["checksums"]:
        failures.append("an MD5 does not match its entry")
    if got["level"] != plan["level"]:
        failures.append(f"level {got['level']} != {plan['level']}")
    keys = {"vig": "vigor", "mnd": "mind", "vit": "endurance", "str": "strength", "dex": "dexterity",
            "int": "intelligence", "fth": "faith", "arc": "arcane"}
    for short, field in keys.items():
        if got["stats"][field] != plan["attributes"][short]:
            failures.append(f"{field} {got['stats'][field]} != {plan['attributes'][short]}")
    want_name = clamp_name(plan["name"])
    if want_name and got["name"] != want_name:
        failures.append(f"name {got['name']!r} != {want_name!r}")
    if plan["archetype"] is not None and got["archetype"] != plan["archetype"]:
        failures.append(f"archetype {got['archetype']} != {plan['archetype']}")
    for grant in plan["grants"]:
        if grant["armament"]:
            continue
        ids = {grant["item_id"], *grant["also_known_as"]}
        if not any(got["inventory"].get(i, 0) > 0 for i in ids):
            failures.append(f"{grant['label']!r} not in the inventory")
    wanted_arms: dict = {}
    for grant in plan["grants"]:
        if grant["armament"]:
            key = (grant["item_id"] // 100, None if grant["weapon_skill"] == NO_SKILL else grant["weapon_skill"])
            wanted_arms[key] = wanted_arms.get(key, 0) + 1
    held_arms: dict = {}
    for (item, gem), count in got["armaments"].items():
        key = (item // 100, gem)
        held_arms[key] = held_arms.get(key, 0) + count
    for key, count in wanted_arms.items():
        if held_arms.get(key, 0) < count:
            failures.append(f"armament {key[0] * 100:#x} gem {key[1]}: holds {held_arms.get(key, 0)} of {count}")
    for position in plan["positions"]:
        kind, word, item = position["kind"], position["slot"], position["item"]
        if kind in ("armament", "ammo", "protector", "talisman"):
            worn = got["equipped_items"][word]
            ok = worn // 100 == item["item_id"] // 100 if kind == "armament" else (
                worn in [item["item_id"], *item["also_known_as"]])
            if not ok:
                failures.append(f"{kind} {position['index']} {item['name']!r}: slot {word} wears {worn:#x}")
    return failures


def compare(path_a: Path, path_b: Path, slot_index: int) -> dict:
    """Field-by-field difference between two files' slot, on the fields a build import touches."""
    a, b = describe(path_a.read_bytes(), slot_index), describe(path_b.read_bytes(), slot_index)
    out = {}
    for key in ("name", "level", "archetype", "stats", "chr_asm", "equipped_items", "pouch", "quick",
                "great_rune", "physics", "magic"):
        if a[key] != b[key]:
            out[key] = {"a": a[key], "b": b[key]}
    inv_diff = {}
    for item in set(a["inventory"]) | set(b["inventory"]):
        if a["inventory"].get(item, 0) != b["inventory"].get(item, 0):
            inv_diff[f"{item:#010x}" if item is not None else "None"] = [a["inventory"].get(item, 0),
                                                                         b["inventory"].get(item, 0)]
    if inv_diff:
        out["inventory_quantity"] = inv_diff
    arm_diff = {}
    for key in set(a["armaments"]) | set(b["armaments"]):
        if a["armaments"].get(key, 0) != b["armaments"].get(key, 0):
            arm_diff[f"{key[0]:#010x}/{key[1] if key[1] is None else hex(key[1])}"] = [
                a["armaments"].get(key, 0), b["armaments"].get(key, 0)]
    if arm_diff:
        out["armaments_by_id_and_gem"] = arm_diff
    for key in ("pgd_words", "equip_data", "chr_asm2", "inventory_rows", "inventory_counters",
                "storage_rows", "storage_counters", "gaitem_table", "acquired"):
        differing = [index for index, (x, y) in enumerate(zip(a[key], b[key])) if x != y]
        if differing or len(a[key]) != len(b[key]):
            out[key] = {"differing": len(differing), "of": len(a[key]),
                        "first": [[index, a[key][index], b[key][index]] for index in differing[:8]]}
    return out


def install_den_save(source: Path, build_dir: Path, destinations: tuple[Path, ...]) -> list[Path]:
    """Install a verified DEN container to existing active prefixes, updating stale backups too."""
    existing = [path for path in destinations if (path / "ER0000.den").is_file()]
    if not existing:
        raise FileNotFoundError("no existing active ER0000.den found in the configured DEN prefixes")

    installed = []
    for directory in existing:
        target = directory / "ER0000.den"
        backup = directory / "ER0000.den.bak"
        prefix = directory.parents[7].name  # compatdata app id
        shutil.copy2(target, build_dir / f"ER0000.{prefix}.den.before")
        if backup.is_file():
            shutil.copy2(backup, build_dir / f"ER0000.{prefix}.den.bak.before")

        # Replace atomically so the game never sees a partially copied save container.
        for destination in (target, backup):
            fd, temp_name = tempfile.mkstemp(prefix=".ER0000.den.", dir=directory)
            os.close(fd)
            temp_path = Path(temp_name)
            try:
                shutil.copyfile(source, temp_path)
                os.chmod(temp_path, destination.stat().st_mode if destination.exists() else target.stat().st_mode)
                os.replace(temp_path, destination)
            finally:
                temp_path.unlink(missing_ok=True)
        installed.append(target)
    return installed


# ----------------------------------------------------------------------------------- selftest
def synthetic_container() -> bytearray:
    """A BND4 with ten zeroed slots and a zeroed USER_DATA010/011, laid out like the game's."""
    count = 12
    sizes = [S.SLOT_BODY_SIZE + S.SLOT_MD5_SIZE] * 10 + [0x60010, 0x240020]
    header = bytearray(0x300)
    header[:4] = b"BND4"
    struct.pack_into("<i", header, 0x0C, count)
    names = b""
    name_base = 0x40 + count * 0x20
    offset = 0x300
    for index in range(count):
        name = f"USER_DATA{index:03d}".encode("utf-16le") + b"\0\0"
        e = 0x40 + index * 0x20
        struct.pack_into("<iiqii", header, e, 0x50, -1, sizes[index], offset, name_base + len(names))
        names += name
        offset += sizes[index]
    header[name_base:name_base + len(names)] = names
    data = header + bytearray(sum(sizes))
    for index in range(count):
        name = f"USER_DATA{index:03d}"
        off, size = S.entry(data, name)
        S.put_entry_body(data, name, bytes(size - S.SLOT_MD5_SIZE))
    return data


def selftest() -> int:
    failures = []
    data = synthetic_container()
    body = S.slot_body(data, 0)
    slot = S.Slot(body)
    if slot.write() != body:
        failures.append("a zeroed slot does not round-trip")
    weapon = S.GaItem(0x80800010, 1_000_025, 0, 25, 0xC0800011, 0)
    gem = S.GaItem(0xC0800011, GEM_TAG | 10_000)
    armour = S.GaItem(0x90800012, 0x1000_0000 | 40_000, 0, 0)
    if (len(weapon.write()), len(gem.write()), len(armour.write())) != (21, 8, 16):
        failures.append("GaItem record widths are not 21/8/16")
    slot.gaitems[0] = gem
    slot.gaitems[1] = weapon
    slot.gaitems[2] = armour
    rewritten = slot.write()
    again = S.Slot(rewritten)
    if [g.key() for g in again.gaitems[:3]] != [gem.key(), weapon.key(), armour.key()]:
        failures.append("GaItems do not read back")
    if again.write() != rewritten:
        failures.append("a slot with weapon/armour GaItems does not round-trip")
    S.put_entry_body(data, "USER_DATA000", rewritten)
    if not S.checksum_ok(data, "USER_DATA000"):
        failures.append("the slot MD5 is not rewritten")
    again.name = "Bud"
    again.set("level", 150)
    if (again.name, again.get("level")) != ("Bud", 150):
        failures.append("name/level setters do not read back")
    if clamp_name("Steelovsky Malenia Killer") != "Steelovsky Malen" or clamp_name("  \x01 ") is not None:
        failures.append("clamp_name disagrees with er_build_import_core::chr_name::clamp_to_field")
    if share_id("https://er-build-planner.nyasu.business/?b=f1184e5edc41ce") != "f1184e5edc41ce":
        failures.append("share_id does not read a ?b= link")
    # An inventory insert takes the first free row and stamps the sort counter, as InsertItem does.
    inv = again.inventory
    inv["next_acquisition_sort_id"] = 100
    applier = Applier.__new__(Applier)
    row = Applier.insert(applier, inv, 0x80800010, 1)
    if row != [0x80800010, 1, 200] or inv["next_acquisition_sort_id"] != 101 or inv["common_count"] != 1:
        failures.append(f"insert stamped {row}")
    if regular_for_somber(10) != 25 or regular_for_somber(0) != 1:
        failures.append("regular_for_somber does not invert SOMBER_LEVEL_FOR_REGULAR")
    for failure in failures:
        print("FAIL", failure)
    print("selftest:", "ok" if not failures else f"{len(failures)} failure(s)")
    return 1 if failures else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--build-url", help="planner share link or bare build id")
    parser.add_argument("--build-json", type=Path, help="a build document already fetched")
    parser.add_argument("--save", type=Path, help="base ER0000.sl2/.co2/.den (read only)")
    parser.add_argument("--slot", type=int, default=0)
    parser.add_argument(
        "--out-dir",
        type=Path,
        help=("output root; for this machine's DEN save use "
              "/home/banon/.local/share/Steam/steamapps/compatdata/1245620/pfx/drive_c/users/steamuser/"
              "AppData/Roaming/EldenRing/76561197986456766"),
    )
    parser.add_argument("--formats", default="sl2,co2,den", help="extensions to write (same bytes)")
    parser.add_argument("--no-install", action="store_true", help="create the build but do not install it to active DEN saves")
    parser.add_argument("--verify", type=Path, help="check a written file against --build-json's plan")
    parser.add_argument("--plan-json", type=Path, help="with --verify: the plan.json written beside it")
    parser.add_argument("--compare", nargs=2, type=Path, metavar=("A", "B"))
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()

    if args.selftest:
        return selftest()
    if args.compare:
        print(json.dumps(compare(args.compare[0], args.compare[1], args.slot), indent=1, default=str))
        return 0
    if args.verify:
        plan_path = args.plan_json or args.verify.parent / "plan.json"
        failures = verify(args.verify, args.slot, json.loads(plan_path.read_text()))
        for failure in failures:
            print("FAIL", failure)
        print(f"verify {args.verify}: {'ok' if not failures else f'{len(failures)} failure(s)'}")
        return 1 if failures else 0

    if not (args.save and args.out_dir and (args.build_url or args.build_json)):
        parser.error("--save, --out-dir and one of --build-url/--build-json are required")
    if args.build_json:
        build = json.loads(args.build_json.read_text())
    else:
        build = fetch_build(share_id(args.build_url))
    target = apply_build(args.save, args.slot, build, args.out_dir, args.formats.split(","))
    report = json.loads((target / "report.json").read_text())
    plan = json.loads((target / "plan.json").read_text())
    failures = verify(Path(report["written"][0]), args.slot, plan)
    for failure in failures:
        print("VERIFY FAIL", failure)
    print(json.dumps({key: report[key] for key in ("build_id", "character_name", "level", "written", "sha256")},
                     indent=1))
    print(f"granted {len(report['granted'])}, pulled from storage {len(report['pulled_from_storage'])}, "
          f"already held {len(report['already_held'])}, adopted {len(report['adopted'])}, "
          f"deposited {len(report['deposited'])}, equipped {len(report['equipped'])}, "
          f"not equipped {len(report['not_equipped'])}, unresolved {len(report['unresolved'])}")
    for note in report["notes"]:
        print("note:", note)
    if failures:
        return 1

    if not args.no_install:
        install = True
        if sys.stdin.isatty():
            try:
                answer = input("Install this verified build to active DEN save(s)? [Y/n] ").strip().lower()
            except EOFError:
                answer = "n"
            install = answer not in ("n", "no")
        else:
            print("Headless run: installing the verified build to active DEN save(s) by default.")

        if install:
            source = target / "ER0000.den"
            if not source.is_file():
                parser.error(f"DEN output was not written: {source} (include den in --formats)")
            try:
                installed = install_den_save(source, target, DEN_SAVE_DIRS)
            except OSError as error:
                print(f"DEN install failed: {error}", file=sys.stderr)
                return 1
            print("Installed DEN save:")
            for path in installed:
                print(f"  {path}")
        else:
            print("Skipped DEN install; the active save files were left untouched.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
