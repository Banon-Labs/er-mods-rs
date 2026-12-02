#!/usr/bin/env python3
"""Derive the effects this mod may put on a player while a peer is in the session.

An allowlist, not a blocklist, and the direction matters. There are 11354 rows in
``SpEffectParam``; the ones fit to travel to another player are a small, describable
subset, and everything else -- including a row nobody has looked at, and a row added by a
future patch -- must be refused by default. A blocklist gets that backwards: it passes
whatever it has not heard of, which is the whole catalog on the day the game updates.

The same holds field by field, which is what the previous version of this script got wrong.
It reused ``is_visuals_only`` from ``generate-effect-discriminator-catalogs.py``, which only
rejects a field whose name contains a substring it knows (hp, attack, defence, motion ...).
Every other mechanical field passed as cosmetic: ``changeSuperArmorPoint`` (poise),
``disablePoison``, ``haveSoulRate``, ``behaviorId``, ``animIdOffset``, ``throwCondition`` and a
non-zero ``stateInfo`` on 193 of the 810 rows it allowed (measured on regulation 1.17.3).

So a row is allowed only when all of these hold, read straight out of ``regulation.bin``:

1. It references at least one ``SpEffectVfxParam`` row, by a ``vfxId*`` above 0, and every
   ``vfxId*`` it sets names a row that exists.
2. Every field that differs from the paramdef default is in ``COSMETIC_FIELDS``, or is a
   ``spCategory``/``categoryPriority`` pair ``category_is_clash_free`` admits, or is a chain
   link (rule 4). Anything else -- including a field added by a later paramdef -- refuses.
   ``stateInfo`` and ``iconId`` are not cosmetic, so a non-zero ``stateInfo`` (a state the
   engine acts on, the curers among them) and a status-bar icon both refuse here.
3. Every ``SpEffectVfxParam`` row it references sets only fields in ``VFX_COSMETIC_FIELDS``:
   no camouflage, silence, invisible weapon, transform armor, forced appearance, phantom or
   material overwrite, or sound.
4. Each ``replaceSpEffectId`` / ``cycleOccurrenceSpEffectId`` it sets names a row that is
   itself allowed, iterated to a fixed point. The engine applies these rows on its own
   (docs/er-mechanics/buffs.md section 3, R4), and the gate checks only the id it is handed.

The ``effectTarget*`` and ``vowType*`` fields are left out of rule 2: they narrow who the
engine accepts the effect on and add nothing to what it does.

This file is the derived artifact. The rules live here; a hand edit to the JSON is reverted by
the next regeneration without anyone being told.

    python3 scripts/generate-pvp-allowed.py              write data/pvp-allowed-effects.json
    python3 scripts/generate-pvp-allowed.py --check      compare against the installed game
    python3 scripts/generate-pvp-allowed.py --why 4090   why one row is allowed or refused
    python3 scripts/generate-pvp-allowed.py --selftest   the rules, on hand-built rows
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import pathlib
import re
import sys
import xml.etree.ElementTree as ET
from collections import Counter

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPTS = REPO_ROOT / "scripts"
DEFAULT_OUTPUT = REPO_ROOT / "data" / "pvp-allowed-effects.json"

SCHEMA_VERSION = 2

ALLOW_MISSING_REGULATION_ENV = "ER_ALLOW_MISSING_REGULATION"

VFX_FIELDS = ("vfxId", *(f"vfxId{index}" for index in range(1, 8)))
CHAIN_FIELDS = ("replaceSpEffectId", "cycleOccurrenceSpEffectId")

# SpEffectParam fields whose non-default value changes only what the effect looks like or how
# long it lasts. Each value is the citation, or `INFERRED` with the read that would settle it.
COSMETIC_FIELDS = {
    **{
        name: "the visual; vetted row by row against SpEffectVfxParam (rule 3). Not read on "
        "the add path: docs/er-mechanics/buffs.md section 3, 'Fields that don't matter'"
        for name in VFX_FIELDS
    },
    "effectEndurance": "duration only: the add path copies it as rate * effectEndurance "
    "(buffs.md section 3, R3, 0x140500de0 / 0x140501bb0)",
    "isExtendSpEffectLife": "duration only: the Old Lord's Talisman scaling (stateInfo 193) "
    "reads it, docs/er-mechanics/talismans.md, FUN_1404fae40",
    "isContractSpEffectLife": "INFERRED duration only, from the paramdef ('shortened by a "
    "lifetime-shortening effect'); its reader is not traced",
    "enableLifeTime": "INFERRED duration only, from the paramdef ('extend lifetime when a TAE "
    "flag is set'); its reader is not traced",
    "isWaitModeDelete": "INFERRED duration only, from the paramdef ('delete on entering the "
    "wait state'); its reader is not traced",
    "dontDeleteOnDead": "INFERRED duration only, from the paramdef ('not deleted when the "
    "character dies; mainly death effects'); crates/er-death-persist reads it on respawn",
}

# The spCategory values a pushed row may carry: ones shown to clash with no entry the
# recipient already has, so the push neither replaces nor blocks one of theirs. An allowlist
# like the rest. The clash rule FUN_1405005a0 / 0x140501370 and the replace rule
# FUN_140500c40 / 0x140501a10 (docs/er-mechanics/buffs.md section 3, R2c and R3) say:
#   100, 200, 201         clash on same category and categoryPriority -> the live entry is replaced
#   110, 130-133, 140,
#   150-164, 180          clash on same category -> replaced
#   165-174               clash with a live entry of that category -> replaced
#   1003-1006             clash on same category -> replaced when the live priority is >= ours
#   anything else         no clash: a second, independent entry
# but a category can matter outside the add path, and two such readers are known:
#   1001                  R6, FUN_1404f8640 / 0x1404f9410: the lowest categoryPriority among live
#                         1001 entries feeds poise, so ours could displace theirs
#   >= 10000              R1, FUN_1404fc690 / 0x1404fd460: while ours lives, the recipient's own
#                         status of that category is refused (docs/er-mechanics/status.md)
# So "no clash" is not enough, and only these are admitted:
#   0                     the paramdef default; a row that sets no category
#   20                    every entry stacks and the same id refreshes in place (buffs.md R3;
#                         the physick tears and great runes, section 3's category map)
#   10                    R2a exempts it even from the same-id clash, and R2c names it nowhere
# Refused for want of a read, not because a harm is shown: 1000 and 1002. The clash rule names
# neither, but the 16 cosmetic-looking rows that carry them (10100, 13330, 14888 ...) also set a
# categoryPriority, which nothing on the add path reads for them -- so something else orders
# entries within those categories, as R6 does for 1001 (`INFERRED`; the read is of who reads
# +0x13e for 1000 and 1002 on 2.7.2.0).
CLASH_FREE_CATEGORIES = frozenset({0, 10, 20})


def category_is_clash_free(category: int) -> bool:
    return category in CLASH_FREE_CATEGORIES


# SpEffectVfxParam fields that only place or pick what is drawn. Everything else on a vfx row
# refuses the effect, which is what keeps these out (paramdef display names in brackets):
#   useCamouflage, halfCamouflage, camouflage*  [hide the character] -- the camouflage family of
#       docs/recon/marked-effect-provenance.md
#   isSilence                                   [silence]
#   isInvisibleWeapon                           [hide the weapon]
#   isVisibleDeadChr                            [draw on a corpse]: the spirit-dissolve and
#       Clayman corpse rows 295190 / 295902 of marked-effect-provenance.md
#   transformProtectorId, isFullBodyTransformProtectorId  [transform armor]
#   forceDeceasedType                           [force living/deceased appearance]
#   phantomParamOverwrite*, soulParamIdForWepEnchant      [change the phantom param applied]
#   materialParam*                              [material extension params]
#   midstSeId, initSeId, finishSeId             the row's own sounds, which the SpEffectParam
#       side never shows
#   unknown_*                                   nobody knows what they do
# `INFERRED` as a whole: these are paramdef names and descriptions, not engine reads.
VFX_COSMETIC_FIELDS = frozenset(
    {
        "midstSfxId",
        "initSfxId",
        "finishSfxId",
        "midstDmyId",
        "initDmyId",
        "finishDmyId",
        "effectType",
        "playCategory",
        "playPriority",
        "existEffectForLarge",
        "existEffectForSoul",
        "effectInvisibleAtCamouflage",
        "invisibleAtFriendCamouflage",
        "isHideFootEffect_forCamouflage",
        "isMidstFullbody",
        "isInitFullbody",
        "isFinishFullbody",
        "isUseOffsetEnchantSfxSize",
        "decalId1",
        "decalId2",
        "footEffectPriority",
        "footEffectOffset",
        "traceSfxIdOffsetType",
        "SfxIdOffsetType",
        "wetAspectType",
        "footDecalMaterialOffsetOverwriteId",
        *(f"enchant{edge}DmyId_{index}" for edge in ("Start", "End") for index in range(8)),
    }
)

# Fields the paramdef gives a default of 0 where the neutral value is 1. The master catalog
# generator applies the same list (`SemanticDefaultFor` in generate-effect-master-catalog.py),
# so the two agree on which fields a row sets.
NEUTRAL_ONE_FIELDS = frozenset(
    {
        "allItemWeightChangeRate",
        "equipWeightChangeRate",
        "fallDamageRate",
        "hpRecoverRate",
        "lifeReductionRate",
        "soulRate",
        "soulStealRate",
    }
)

RULES = (
    "vfx: references an existing SpEffectVfxParam row",
    "fields: every non-default field is cosmetic (stateInfo and iconId are not)",
    "category: spCategory clashes with no live entry",
    "vfx row: no camouflage, silence, transform, overwrite or sound",
    "chains: replace and cycle targets are themselves allowed",
)

DEFRE = re.compile(
    r"^\s*(\w+)\s+([A-Za-z_]\w*)\s*(?:\[(\d+)\])?\s*(?::\s*(\d+))?\s*(?:=\s*(\S+))?"
)


def is_applicability(name: str) -> bool:
    return name.startswith("effectTarget") or re.fullmatch(r"vowType\d+", name) is not None


def paramdef_defaults(path: pathlib.Path) -> dict[str, float]:
    """Each field's default out of a paramdef XML; a field with no `= x` defaults to 0."""
    defaults = {}
    for field in ET.parse(path).getroot().find("Fields"):
        match = DEFRE.match(field.get("Def", ""))
        if match is None:
            continue
        name, default = match.group(2), match.group(5)
        defaults[name] = float(default) if default is not None else 0.0
    return defaults


def non_default(row: dict, defaults: dict[str, float], neutral_one=frozenset()) -> dict:
    """The fields of one row that differ from their default, applicability and padding left out."""
    out = {}
    for name, value in row.items():
        if name in ("id", "_off") or name.lower().startswith("pad") or is_applicability(name):
            continue
        default = 1.0 if name in neutral_one else defaults.get(name, 0.0)
        if abs(float(value) - default) >= 1e-6:
            out[name] = value
    return out


def vfx_refs(fields: dict) -> list[int]:
    return [int(fields[name]) for name in VFX_FIELDS if name in fields]


def own_refusal(fields: dict, vfx_rows: dict[int, dict]) -> str | None:
    """Rules 1-3 for one row's non-default fields. None when it passes them."""
    refs = vfx_refs(fields)
    if not any(ref > 0 for ref in refs):
        return "no vfx"
    missing = [ref for ref in refs if ref not in vfx_rows]
    if missing:
        return f"missing vfx row {missing[0]}"
    category = int(fields.get("spCategory", 0))
    if not category_is_clash_free(category):
        return f"field spCategory = {category}"
    for name in sorted(fields):
        # categoryPriority orders entries only within a clashing category (buffs.md R2c, R3,
        # R6), and the category was just shown not to be one.
        if name in COSMETIC_FIELDS or name in CHAIN_FIELDS or name in (
            "spCategory",
            "categoryPriority",
        ):
            continue
        return f"field {name} = {fields[name]}"
    for ref in refs:
        for name in sorted(vfx_rows[ref]):
            if name not in VFX_COSMETIC_FIELDS:
                return f"vfx-field {name} = {vfx_rows[ref][name]} (vfx row {ref})"
    return None


def decide(rows: dict[int, dict], vfx_rows: dict[int, dict]) -> dict[int, str | None]:
    """Every row's verdict: None when allowed, else the first reason it is refused.

    `rows` and `vfx_rows` map an id to that row's non-default fields.
    """
    verdict = {row_id: own_refusal(fields, vfx_rows) for row_id, fields in rows.items()}
    changed = True
    while changed:
        changed = False
        for row_id, fields in rows.items():
            if verdict[row_id] is not None:
                continue
            for name in CHAIN_FIELDS:
                if name not in fields:
                    continue
                target = int(fields[name])
                if target not in rows:
                    verdict[row_id] = f"chain-missing {name} -> {target}"
                elif verdict[target] is not None:
                    verdict[row_id] = f"chain-refused {name} -> {target}"
                else:
                    continue
                changed = True
                break
    return verdict


def reason_kind(reason: str) -> str:
    """A refusal without its value or ids: `field stateInfo`, `chain-missing replaceSpEffectId`."""
    return " ".join(reason.split(" ")[:2])


def build(rows: dict[int, dict], vfx_rows: dict[int, dict], source: dict) -> dict:
    verdict = decide(rows, vfx_rows)
    return {
        "schema_version": SCHEMA_VERSION,
        "kind": "pvp_allowed_effects",
        "source": source,
        "rules": list(RULES),
        "effects": sorted(row_id for row_id, reason in verdict.items() if reason is None),
    }


def sha256(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load_sibling(name: str, filename: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / filename)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def vfx_baseline(rows: list[dict]) -> dict[str, float]:
    """What a vfx row that draws nothing holds: row 0, the param's empty placeholder.

    The paramdef defaults `unknown_0x96` and `unknown_0x98` to 0, but 1511 of the 1513 rows
    (row 0 among them, whose only other fields are defaults) hold 150 in both, measured on
    regulation 1.17.3 with `er-param-read.py SpEffectVfxParam`. Measured against the paramdef,
    every vfx row would look set and every effect would be refused; measured against row 0, the
    two rows holding 67 still are, because nobody knows what those bytes do.
    """
    placeholder = next((row for row in rows if row["id"] == 0), None)
    if placeholder is None:
        return {}
    return {name: float(value) for name, value in placeholder.items() if name not in ("id", "_off")}


def read_regulation(regulation: pathlib.Path):
    """Both params' non-default fields, and the provenance to record, from one regulation."""
    reader = load_sibling("er_param_read", "er-param-read.py")
    rp = reader.RP
    bnd = rp.dcx_unpack(rp.decrypt(str(regulation)))
    files = rp.bnd4_entries(bnd)
    defs = reader._index_defs()
    out = {}
    paramdefs = {}
    for stem in ("SpEffectParam", "SpEffectVfxParam"):
        rows, param_type, _size = reader.rows(reader.param_bytes(files, stem))
        paramdef = pathlib.Path(defs[param_type])
        neutral = NEUTRAL_ONE_FIELDS if stem == "SpEffectParam" else frozenset()
        defaults = paramdef_defaults(paramdef)
        if stem == "SpEffectVfxParam":
            defaults.update(vfx_baseline(rows))
        out[stem] = {row["id"]: non_default(row, defaults, neutral) for row in rows}
        paramdefs[stem] = paramdef
    # The BND4 header carries the regulation version as eight ASCII digits at 0x18, the same
    # string SoulsFormats reports as `binder.Version` (11730034 for 1.17.3).
    binder_version = bnd[0x18:0x20].decode("ascii").rstrip("\x00")
    source = {
        "param": "SpEffectParam",
        "binder_version": binder_version,
        "regulation_file": regulation.name,
        "regulation_sha256": sha256(regulation),
        "paramdef_sha256": {
            paramdefs[stem].name: sha256(paramdefs[stem]) for stem in sorted(paramdefs)
        },
    }
    return out["SpEffectParam"], out["SpEffectVfxParam"], source


def default_regulation() -> pathlib.Path:
    explicit = os.environ.get("ER_REGULATION_BIN") or os.environ.get("ER_REGULATION")
    if explicit:
        return pathlib.Path(explicit)
    game = os.environ.get("ER_GAME_DIR") or os.path.join(
        os.environ.get("ME3_STEAM_DIR", os.path.expanduser("~/.local/share/Steam")),
        "steamapps/common/ELDEN RING/Game",
    )
    return pathlib.Path(game) / "regulation.bin"


def could_not_look(why: str) -> int:
    """Exit 2 when the regulation cannot be read, unless the machine is declared gameless.

    'Could not look' is not 'agreed', so it is never a silent 0.
    """
    if os.environ.get(ALLOW_MISSING_REGULATION_ENV) == "1":
        print(f"SKIPPED: {why}, and {ALLOW_MISSING_REGULATION_ENV}=1. "
              "data/pvp-allowed-effects.json was NOT checked.", file=sys.stderr)
        return 0
    print(f"FAIL: {why}", file=sys.stderr)
    print(f"      set ER_REGULATION_BIN or ER_GAME_DIR, or {ALLOW_MISSING_REGULATION_ENV}=1 on a "
          "machine that cannot have the game.", file=sys.stderr)
    return 2


def selftest() -> int:
    """Prove each rule on hand-built rows rather than on the shipped regulation.

    A test that reads the real regulation cannot fail when the derivation is wrong in the same
    direction the data is, so these rows have verdicts known by hand.
    """
    vfx_rows = {
        1: {"midstSfxId": 500},
        2: {"midstSfxId": 501, "useCamouflage": 1},
        3: {"midstSfxId": 502, "midstSeId": 9000},
        4: {"midstSfxId": 503, "isSilence": 1},
        0: {},
    }
    look = {"vfxId": 1, "effectEndurance": 10.0}
    cases = [
        (10, look, True, "a vfx with a duration is allowed"),
        (11, {**look, "dontDeleteOnDead": 1, "isWaitModeDelete": 1}, True,
         "lifetime flags are cosmetic"),
        (12, {"effectEndurance": 10.0}, False, "a row with no vfx at all is refused"),
        (13, {"vfxId": 0}, False, "vfx row 0 alone is not a vfx"),
        (14, {**look, "changeSuperArmorPoint": 100}, False,
         "a field the old substring tags missed (poise) refuses"),
        (15, {**look, "unknown_0x352_6": 1}, False, "an unknown field refuses"),
        (16, {**look, "stateInfo": 8}, False, "a non-zero stateInfo refuses"),
        (17, {**look, "stateInfo": 13}, False, "a curer's stateInfo refuses"),
        (18, {**look, "iconId": 20524}, False, "a status-bar icon refuses"),
        (19, {**look, "spCategory": 20}, True, "a clash-free category is cosmetic"),
        (20, {**look, "spCategory": 151, "categoryPriority": 3}, False,
         "a category that replaces the live entry refuses"),
        (21, {**look, "spCategory": 10003}, False, "a status category refuses"),
        (22, {**look, "spCategory": 1001}, False, "the poise category refuses"),
        (23, {**look, "categoryPriority": 5}, True,
         "a priority under the default category orders nothing"),
        (24, {"vfxId": 2}, False, "a camouflage vfx row refuses"),
        (25, {"vfxId": 3}, False, "a vfx row with its own sound refuses"),
        (26, {"vfxId": 4}, False, "a silence vfx row refuses"),
        (27, {"vfxId": 99}, False, "a vfx row that does not exist refuses"),
        (28, {"vfxId": 1, "vfxId1": 99}, False, "one missing vfx row among several refuses"),
        (29, {**look, "replaceSpEffectId": 10}, True, "a chain to an allowed row is allowed"),
        (30, {**look, "replaceSpEffectId": 14}, False, "a chain to a refused row refuses"),
        (31, {**look, "cycleOccurrenceSpEffectId": 999}, False,
         "a chain to a missing row refuses"),
        (32, {**look, "replaceSpEffectId": 30}, False,
         "a chain to a row refused only for its own chain refuses (fixed point)"),
        (33, {**look, "replaceSpEffectId": 34}, True, "a closed loop of allowed rows is allowed"),
        (34, {**look, "replaceSpEffectId": 33}, True, "...both members of it"),
    ]
    rows = {row_id: fields for row_id, fields, _, _ in cases}
    table = build(rows, vfx_rows, {"binder_version": "test"})
    got = set(table["effects"])
    failures = [
        f"{why} -- id {row_id} came out {row_id in got}"
        for row_id, _, expected, why in cases
        if (row_id in got) != expected
    ]
    if table["effects"] != sorted(table["effects"]):
        failures.append("ids are not sorted")

    defaults = {"vfxId": -1.0, "soulStealRate": 0.0, "spCategory": 0.0, "effectTargetSelf": 1.0}
    raw = {"id": 5, "_off": 0, "vfxId": -1, "soulStealRate": 1.0, "spCategory": 20,
           "effectTargetSelf": 0, "padbit_old": 1}
    got_fields = non_default(raw, defaults, frozenset({"soulStealRate"}))
    if got_fields != {"spCategory": 20}:
        failures.append(f"non_default kept {got_fields}, wanted only spCategory: defaults, the "
                        "neutral-one rates, applicability and padding are all left out")

    vfx_defaults = {"midstSfxId": -1.0, "unknown_0x96": 0.0}
    raw_vfx = [
        {"id": 0, "_off": 0, "midstSfxId": -1, "unknown_0x96": 150},
        {"id": 7, "_off": 0, "midstSfxId": 42, "unknown_0x96": 150},
        {"id": 8, "_off": 0, "midstSfxId": 42, "unknown_0x96": 67},
    ]
    vfx_defaults.update(vfx_baseline(raw_vfx))
    got_vfx = {row["id"]: non_default(row, vfx_defaults) for row in raw_vfx}
    if got_vfx != {0: {}, 7: {"midstSfxId": 42}, 8: {"midstSfxId": 42, "unknown_0x96": 67}}:
        failures.append(f"vfx rows read against row 0 gave {got_vfx}: the value every row holds "
                        "is not a setting, a different one is")

    for failure in failures:
        print(f"selftest: {failure}", file=sys.stderr)
    print(f"selftest: {'failed' if failures else 'ok'} ({len(cases)} rows, "
          f"{len(failures)} problems)")
    return 1 if failures else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--regulation", type=pathlib.Path, default=None,
                        help="default: ER_REGULATION_BIN, else <ER_GAME_DIR>/regulation.bin")
    parser.add_argument("--output", type=pathlib.Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--check", action="store_true",
                        help="derive and compare against the file on disk instead of writing it")
    parser.add_argument("--why", type=int, nargs="+", metavar="ID",
                        help="print each id's verdict and its non-default fields")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()

    if args.selftest:
        return selftest()

    regulation = args.regulation or default_regulation()
    if not regulation.is_file():
        return could_not_look(f"no regulation.bin at {regulation}")
    reader = load_sibling("regulation_params", "regulation-params.py")
    try:
        rows, vfx_rows, source = read_regulation(regulation)
    except reader.ZstdUnavailable as error:
        return could_not_look(str(error))

    if args.why:
        verdict = decide(rows, vfx_rows)
        for row_id in args.why:
            if row_id not in rows:
                print(f"{row_id}: no such row")
                continue
            reason = verdict[row_id]
            print(f"{row_id}: {'allowed' if reason is None else 'refused, ' + reason}")
            print(f"    fields {rows[row_id]}")
            for ref in vfx_refs(rows[row_id]):
                print(f"    vfx {ref} {vfx_rows.get(ref, 'MISSING')}")
        return 0

    table = build(rows, vfx_rows, source)
    body = json.dumps(table, indent=2) + "\n"

    if args.check:
        if not args.output.is_file():
            print(f"missing derived table: {args.output}", file=sys.stderr)
            return 1
        on_disk = json.loads(args.output.read_text(encoding="utf-8"))
        if args.output.read_text(encoding="utf-8") != body:
            old = set(on_disk.get("effects", []))
            new = set(table["effects"])
            print(f"{args.output} is stale against regulation {source['binder_version']}: "
                  f"{len(new - old)} ids to add, {len(old - new)} to drop. Re-run "
                  f"{pathlib.Path(__file__).name} without --check.", file=sys.stderr)
            return 1
        print(f"{args.output}: up to date ({len(table['effects'])} allowed effects, regulation "
              f"{source['binder_version']})")
        return 0

    args.output.write_text(body, encoding="utf-8")
    verdict = decide(rows, vfx_rows)
    reasons = Counter(
        reason_kind(reason) for reason in verdict.values() if reason is not None
    )
    print(f"wrote {len(table['effects'])} allowed effects to {args.output} "
          f"(regulation {source['binder_version']}, {len(rows) - len(table['effects'])} of "
          f"{len(rows)} rows refused with a peer present)")
    for reason, count in reasons.most_common(12):
        print(f"  {count:6d} refused first by {reason}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
