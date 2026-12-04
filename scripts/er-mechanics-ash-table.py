#!/usr/bin/env python3
"""Every ash of war one weapon can carry, ranked for PvP and written as an HTML page.

    python3 scripts/er-mechanics-ash-table.py "Guardian's Swordspear" --out <file.html>
    python3 scripts/er-mechanics-ash-table.py Wakizashi --affinity Keen --grip 1H \
        --stats str=18,dex=80,int=7,fth=8,arc=9 \
        --armor "Verdigris Gauntlets,Verdigris Armor,Verdigris Greaves" --bull-goat --out <file.html>

Each mountable ash is put in one category:

- `melee bullet` (`MELEE_BULLET`): its projectile needs the blade to connect, so the whole cast is
  scored;
- `bullet`: only its projectiles that travel more than `MIN_TRAVEL_M` from where they spawn are
  scored, never the blade hit of the cast;
- `non-bullet`: no projectile, the whole cast is scored.

Damage is PvP damage against the RL150 reference defender (`er-mechanics-ash-stats.py`). Ashes are
ranked by damage per second from the start of the cast to its last scored frame (TAE frames, 30
fps), so windup counts against them. Hyperarmor is the first window of the FP animation:
effective PvP poise = `1000 * (armor poise * proCorrectionRate + correctionRate * weapon
toughnessCorrectRate)`, divided by 0.75 with Bull-Goat's Talisman and by the ToughnessParam row's
PvP poise-damage rate (attacks.md, hyperarmor). Each hit group's damage is split by where its
attack comes from: the attack at +0 before stat scaling, what the weapon's upgrade adds, and each
stat's share of the scaling.

Extra columns in `--json` rows, for `er-mechanics-combo-loadout.py`:

- `utility`: an ash with no damaging hit (steps, buffs) is scored by the fastest follow-up pressed at
  its R1 gate (`FOLLOW_UP_SLOTS`, the gate from `er-mechanics-disengage.clip`): `first` is the
  frame that R1 lands, `last` the frame a roll is possible, `dps` its damage over `last`. A buff
  adds the damage its buff adds on the carrier (`BUFF_MODEL`, `Table.buff_gain`): `dmg` is the
  follow-up (`follow_dmg`) plus that, and `buff` holds the reading;
- `string`: the cast followed by R1 #1..#k at the R1 gate (no earlier than the cast's last hit),
  the k with the best damage per second, timed to the last R1's roll cancel; `score` is that for a
  quick weapon (`QUICK_R1_CANCEL`) and `dps` otherwise;
- `area`: ground covered in m^2, damaging bullets swept along their path at their largest radius
  plus the blade's part: for a melee bullet its angle-weighted swept volume over the defender's
  height (`Table.area`), otherwise world reach x effective arc;
- `status_hp`: per status, the HP the cast plus the string's R1s are worth against a 60 VIG RL150
  target (`TARGET_HP`), damage-over-time procs cut to one 30 s battle
  (`er-mechanics-status.BATTLE_SECONDS`).

`--variants` also sweeps Blood, Cold and Poison for weapons with an innate status and Cold for
weapons that mount Waves of Darkness; `--status-weapons` sweeps the status ones for the weapons it
names whatever their innate status; `--extra-weapons` adds weapons outside the build. `--left`
names the weapon in the left hand: its resident SpEffects, and the swept weapon's own, reach every
hit they gate on whatever the grip (`Table.held_rate`). `--talisman`, `--armor-gear` and
`--consumable` name gear whose SpEffects price the hits too (`gear_rows`), none by default: worn,
used before the engagement, or on from the first proc of the status whose presence gates them
(Lord of Blood's Exultation, White Mask and Sacred Bloody Flesh on a bleed proc, `Table.proc_gates`).
`--gear-report ASH` prints that ash's R2 strings with all of it, without each item, and with none.

Ashes left out: those in `data/ash-blacklist.toml`, unique ones (an EquipParamGem row mountable on
fewer than two weapon classes) and unobtainable ones (every row for the skill has sortId 999999).
"""
from __future__ import annotations

import argparse
import collections
import html
import importlib.util
import json
import math
import sys
import tomllib
import unicodedata
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("er_mechanics_ash_stats", HERE / "er-mechanics-ash-stats.py")
S = sys.modules.get("er_mechanics_ash_stats") or importlib.util.module_from_spec(spec)
if "er_mechanics_ash_stats" not in sys.modules:
    sys.modules["er_mechanics_ash_stats"] = S
    spec.loader.exec_module(S)
A, OPT, AR = S.A, S.OPT, S.AR

BLACKLIST = HERE.parent / "data" / "ash-blacklist.toml"
PREFERENCES = HERE.parent / "data" / "ash-preferences.toml"
API = "https://er-inventory-api.nyasu.business/inventories"
UA = {"User-Agent": "er-mods-rs build-import (+github.com/Banon-Labs)"}
MELEE_BULLET = {"Lightning Slash", "Phantom Slash", "Stormcaller"}
MIN_TRAVEL_M = 1.2
UNOBTAINABLE_SORT_ID = 999999
BULL_GOAT_CUT = 0.75
#: PvP poise damage of a longsword 1H R1 #1 in menu units (attacks.md, defender pools).
LONGSWORD_R1_POISE = 110.0
FPS = 30.0
SOURCES = ("fixed", "weapon level", "str", "dex", "int", "fth", "arc")
LABEL = {"fixed": "fixed (+0)", "weapon level": "weapon level", "str": "STR", "dex": "DEX",
         "int": "INT", "fth": "FTH", "arc": "ARC"}
CATEGORIES = {"bullet": f"Bullet (bullet damage only, travels &gt;{MIN_TRAVEL_M} m)",
              "non-bullet": "Non-bullet (whole cast)",
              "melee bullet": "Melee bullet (whole cast, blade must connect)",
              "utility": "Steps and buffs (no damage; scored by the fastest R1 out of them: damage = that R1 "
                         "plus, for a buff, what the buff adds to the hits it covers; first = the R1 lands, "
                         "last = a roll is possible)"}
REACH_HEADER = {"bullet": "bullet reach min / max (m)",
                "non-bullet": "weapon reach from start position (m)",
                "melee bullet": "reach (m): blade from start position; bullet min / max",
                "utility": "weapon reach from start position (m)"}
#: A weapon whose 1H R1 #1 can be cancelled into R1 #2 by this frame is quick: its damaging ashes
#: rank by the ash + R1 string (`string`), every other weapon's by the cast alone.
QUICK_R1_CANCEL = 18
#: R1 slots of a string, in order (`er-mechanics-attacks.SLOTS_ONE_HAND`).
R1_SLOTS = ("r1_1", "r1_2", "r1_3", "r1_4", "r1_5", "r1_6")
#: Follow-ups tried after a no-damage ash, all pressed at the ash's R1 gate. A jump attack has no
#: gate in the ash clips and is not tried.
#:
#: A step plays the rolling R1 (`STEP_FOLLOW_UP_SLOTS`), traced in the 1.17.1 `c0000.hks`:
#: `GetSwordArtsRequestNew` turns a skill in `IsRollingArts` (`ROLLING_ARTS`) into
#: `SWORDARTS_REQUEST_RIGHT_STEP`; `ExecAttack` sends that to `W_SwordArtsRolling` (or `_SelfTrans`
#: / `_SelfTrans2` when chained), and `SwordArtsRolling_onUpdate` hands `EvasionCommonFunction` the
#: R1 event `W_AttackRightLightStep`, which `c0000.behbnd` maps to `AttackRightLightStep`, clip
#: 030300 (032300 two-handed). The exception is `SwordArtsRollingDirection ~= 0`: a locked-on step
#: back or sideways plays `W_AttackRightBackstep` (030400) instead. Not locked on, the direction is
#: always 0, which is also the 040080 opening these tables score. The crouch R1
#: (`AttackRightLightStealth`, 030310) is not reachable from a step.
#:
#: A buff is still the faster of the plain and the rolling R1 (`INFERRED`): `SwordArtsOneShot_onUpdate`
#: defaults to `W_AttackRightLight1` but switches to the rolling R1 or R1 #2 for listed skills, and
#: which buffs run in that state is not traced.
FOLLOW_UP_SLOTS = ("r1_1", "roll_r1")
STEP_FOLLOW_UP_SLOTS = ("roll_r1",)
#: A buff ash is also worth the damage its buff adds on its own carrier (`Table.buff_gain`). The
#: rows are the skill's own SpEffects (`er-mechanics-ashes.skill_buffs`, walked through
#: `er-mechanics-buffs.Buffs.skill_rows`), each read through `Buffs.attack_context` with the follow-up's hand, grip, physical type and AtkParam
#: `spEffectAtkPowerCorrectRate_by*`, so a rate, a flat add, a scaling-rate add and a post-defense
#: rate all go through the carrier's own AR and the RL150 defender. Measured in the 1.17.1
#: regulation (`MEASURED`): Determination 1691 and Royal Knight's Resolve 1701 are
#: `atkPlayerDmgCorrectRate` 1.3 and 1.4 (after defense) for 10 s, `stateInfo` 384; War Cry 1811
#: and Barbaric Roar 1681 `physicsAttackPowerRate` 1.075 plus `changeStrengthPoint` 5 for 40 s;
#: Cragblade 1821 `physicsAttackPowerRate` 1.15 for 60 s; Braggart's Roar 1861 1.1 for 60 s;
#: Seppuku 1755 `physicsAttackPower` 30 plus `atkOccurrenceSpEffectId` 1756 (`bloodAttackPower`
#: 30 on whoever is hit) for 60 s; Golden Vow 1730 `atkPlayerDmgCorrectRate` 1.025 for 45 s.
#:
#: Which hits a buff covers:
#:
#: - a next-hit row (`Buffs.one_hit`: `stateInfo` 384/385) covers the follow-up only. Nothing on
#:   the buff row ends it (`deleteCriteriaDamage` 0); the AtkParam rows carry SpEffect
#:   1665/1667, which the hit sends back to the attacker and which, gated on 384/385, overwrites
#:   the weapon-buff slot (`VERIFIED`, buffs.md section 8). So the first registered hit spends it,
#:   and the follow-up the row is timed on is that hit. A heavier next attack (a charged R2) would
#:   need its own gate out of the buff, which is not traced, so it is not tried;
#: - a timed row covers the hits in the row's own clock plus, for the rest of one engagement
#:   window (`BUFF_WINDOW_S`, or the buff's duration if shorter), the carrier's R1 chain at its
#:   best damage per second (R1 #1..#k, `Table.string`), each R1 buffed. Later engagements the
#:   buff still covers are not counted: the cast is charged once, against one engagement, the
#:   way every damaging ash's score is one cast's;
#: - a row with a duration under `Buffs`' `REFRESHED_ROW_S` that is not next-hit gets nothing, as
#:   `Buffs.uptime` gives it none, unless another row of the skill keeps re-applying it
#:   (`Buffs.kept_on`: a `cycleOccurrenceSpEffectId` every `motionInterval` s no longer than the
#:   row's life), when it is timed on that keeper's duration (buff-v4: Flare, O Serpent's
#:   20000852, `fireAttackPower` 90 for 0.1 s, kept on for 30 s by 20000851). A row with
#:   `throwAttackParamChange` applies to critical hits only: Determination's 1694 and Royal
#:   Knight's Resolve's 1704, `*AttackRate` 0.75, duration 0.
#: - buff-v4 also counts attribute adds (`addStrengthStatus` and the other `Buffs.STATS` columns)
#:   as a buff in `er-mechanics-ashes.AshTables.is_buff`: Oath of Vengeance's 1850, +5 to every attribute for
#:   60 s, applied by its own event 66, which the walk had filed as a marker.
#:
#: Each copy is valued alone. Every weapon-buff ash here is `spCategory` 162 (163 on the left
#: hand), one live entry per hand, so two of them never stack and a grease displaces them;
#: Golden Vow is 160 and stacks with them (`er-mechanics-buffs.stack`). Not valued: the
#: damage-taken cuts (Golden Vow 0.985, Braggart's Roar 0.9), `staminaAttackRate` (guard
#: stamina damage) and poise rates.
#:
#: buff-v3: while a `HEAVY_SPECIAL_SPEFFECTS` row is
#: on, the R2 is the skill's own heavy (`Table.special_r2`), so a timed buff's window is the
#: better of the buffed R1 chain and that R2 string, each on its own frames and hits
#: (`Table.special_string`), against the plain R1 chain. Interrupt enters through
#: `Table.chain_net` when the caller supplies one (`er-mechanics-combo-loadout.set_buff_values`
#: does, from `er-mechanics-ash-interrupt.simulate`); the sweep alone compares raw HP a second.
#:
#: buff-v5: every hit the table prices, plain or buffed, also takes the resident SpEffects of the
#: weapons held in the selected slot of each hand (`Table.held_rate`): the carrier's own and the
#: left hand's (`Table.left`), whatever the grip. The roar-empowered R2s Barbaric Roar and War Cry
#: swap in are AtkParam rows carrying subcategory 106 (`REGULATION` 1.17.1, Pata 21510000:
#: 302122950..302122969 for Barbaric Roar's, 302122980..302122996 for War Cry's, read through
#: `er-mechanics-talismans.attack_subcategories`; the plain R2s 2122100..2122310 carry none), so
#: a Highland Axe in either hand multiplies them by 1.10 (its resident 5141000, gated on 106/116).
#: A bleeding weapon's window strings are played back to back over the engagement window, the
#: gauge carried, and each bleed proc on the way adds its HP (`Table.chain_rate`), so a faster or
#: heavier-building string is credited the procs it lands.
BUFF_MODEL = "buff-v5"
#: Gear a run can name (`Table.gear`; `--talisman`, `--armor-gear`, `--consumable`, since
#: `--armor` already lists the pieces the poise is read from): where its SpEffects come from,
#: `gear_rows`.
GEAR_KINDS = ("talisman", "armor", "consumable")
GEAR_FLAG = {"talisman": "talisman", "armor": "armor-gear", "consumable": "consumable"}
#: Stat adds a gear row makes, the `add*Status` columns `CollectStatBuffs` reads into the effective
#: stats (buffs.md section 2; `er-mechanics-buffs.STATS` names the same columns).
GEAR_STAT_FIELDS = {"str": "addStrengthStatus", "dex": "addDexterityStatus", "int": "addMagicStatus",
                    "fth": "addFaithStatus", "arc": "addLuckStatus"}
#: Presence stateInfo -> the status whose proc starts it. A row gated on it
#: (`invocationConditionsStateChange1..3`) is enabled only while its owner has an effect with that
#: stateInfo (`FUN_1405013b0`, talismans.md section 3b, `VERIFIED`), and its
#: `cycleOccurrenceSpEffectId` buff then runs its own `effectEndurance`. 379 is the blood-loss
#: presence (row 501, from bullet 1000, 7 m radius, 0.5 s life): Lord of Blood's Exultation
#: 321600 -> 321601 (20 s), White Mask 6068000 -> 6068001 (20 s) and Sacred Bloody Flesh 20501211
#: -> 20501212 (30 s) all wait on it (`REGULATION` 1.17.1). That a bleed proc on the opponent
#: fires the presence bullet is `INFERRED` (talismans.md section 3b, `er-mechanics-status.EXULTATIONS`).
PRESENCE_STATUS = {379: "bleed"}


def gear_rows(TL, tt, kind, name):
    """([{"id", "gate", "status", "duration_s"}], [(SpEffect, why unpriced)]): the SpEffects item
    `name` of `kind` (`GEAR_KINDS`) puts on its user's hits.

    The roots are a talisman's `refId` and `residentSpEffectId1..4`, an armor piece's
    `residentSpEffectId..3` (gate "worn"), or a consumable's `EquipParamGoods.refId_default`
    (gate "used": its row runs `effectEndurance` from the use, and the table counts it on for the
    whole engagement, `INFERRED`: used before the fight closes in, Sacred Bloody Flesh's 30 s
    outlasting `BUFF_WINDOW_S`). Each root's `cycleOccurrenceSpEffectId` chain is followed; a row
    gated on a `PRESENCE_STATUS` stateInfo makes the rows it cycles gate "proc", on for their own
    `effectEndurance` from that status's proc (`Table.proc_gates`). A row gated on any other
    presence, or reached through another link, is returned as unpriced, and so is a column the
    table does not price (a flat `*AttackPower`, a non-physical `*AttackPowerRate`, a scaling
    `change*Point`, `staminaAttackRate`)."""
    PR = TL.PR
    if kind == "talisman":
        tal = tt.get(name)
        if tal is None:
            raise SystemExit(f"no talisman named {name!r}")
        row = next(a for a in tt.all_rows if a["id"] == tal.id)
        roots = [row["refId"]] + [row[f"residentSpEffectId{i}"] for i in range(1, 5)]
        gate = "worn"
    elif kind == "armor":
        names = PR.row_names("EquipParamProtector")
        fields = ["residentSpEffectId", "residentSpEffectId2", "residentSpEffectId3"]
        row = next((r for r in PR.rows(PR.param_bytes(tt._files, "EquipParamProtector"), fields)[0]
                    if names.get(r["id"]) == name), None)
        if row is None:
            raise SystemExit(f"no armor named {name!r}")
        roots, gate = [row[f] for f in fields], "worn"
    elif kind == "consumable":
        names = PR.row_names("EquipParamGoods")
        row = next((r for r in PR.rows(PR.param_bytes(tt._files, "EquipParamGoods"), ["refId_default", "refCategory"])[0]
                    if names.get(r["id"]) == name and r["refCategory"] == 2), None)
        if row is None:
            raise SystemExit(f"no consumable named {name!r} that applies a SpEffect")
        roots, gate = [row["refId_default"]], "used"
    else:
        raise SystemExit(f"gear kind {kind!r} is not one of {GEAR_KINDS}")
    priced = (set(TL.ATTACK_RATE.values()) | set(TL.POWER_RATE) | set(GEAR_STAT_FIELDS.values())
              | {"atkPlayerDmgCorrectRate_" + s for s in TL.EL_SUFFIX.values()})
    out, unpriced, seen = [], [], set()

    def attackish(f):
        return (("AttackPower" in f or "AttackRate" in f or f.startswith("atkPlayerDmgCorrectRate_")
                 or f in GEAR_STAT_FIELDS.values() or (f.startswith("change") and f.endswith("Point")))
                and not f.startswith("atkEnemy"))

    def walk(sid, g, status, via):
        if sid is None or sid <= 0 or sid in seen or sid not in tt.sp:
            return
        seen.add(sid)
        r = tt.sp[sid]
        inv = {r.get(f"invocationConditionsStateChange{i}", 0) for i in (1, 2, 3)} - {0}
        if inv - set(PRESENCE_STATUS):
            g = "unmodelled"
        elif inv:
            g, status = "proc", PRESENCE_STATUS[next(iter(inv))]
        nd = tt._nondefault(r)
        cols = {f for f in nd if attackish(f)}
        if cols:
            if g == "unmodelled":
                unpriced.append((sid, f"gated on presence stateInfo {sorted(inv)}, which no modelled proc starts"))
            elif via not in ("root", "cycleOccurrenceSpEffectId"):
                unpriced.append((sid, f"reached through {via}, an event the table does not model"))
            else:
                if cols & priced:
                    out.append({"id": sid, "gate": g, "status": status, "duration_s": float(r["effectEndurance"])})
                for f in sorted(cols - priced):
                    unpriced.append((sid, f"{f} is not priced by the table"))
        for f in TL.LINK_FIELDS:
            v = r.get(f, -1)
            if v and v > 0:
                walk(v, g, status, f)

    for root in roots:
        walk(root, gate, None, "root")
    return out, unpriced


#: SpEffects whose presence swaps the R2 events for the skill's heavy special, with the
#: `AttackRightHeavySpecialType` each writes (`VERIFIED`, c0000.hks `ExecAttack` heavy branch,
#: docs/er-mechanics/chainsaw/fallback-test-plan.md section 6): Barbaric Roar 1681/1686, War Cry
#: 1811/1816, 1716, 1721 and 102101. War Cry's TAE event 331 adds 1810, which links to 1811.
HEAVY_SPECIAL_SPEFFECTS = {1681: 0, 1686: 0, 1716: 0, 1721: 0, 102101: 0, 1811: 1, 1816: 1}
#: One-handed (Start #1, End #1, Start #2, End #2) clips per special type; two-handed + 2000.
#: Start #1 is `VERIFIED` (`AttackRightHeavySpecial1Start_CMSG` 030600, `...Warrior1Start_CMSG`
#: 030620). The End and #2 ids are `INFERRED` from the numbering of the plain heavy (030500 Start,
#: 030505 End, 030510/030515 #2) and from the clips' TAE: each Start carries the release SpEffect
#: 100280 (War Cry's at f11) and its slow multi-hit swing, each End one hit and a
#: roll cancel (Stone Club a033_030625: judge 3981, MV 135, hit f15, hyperarmor f0-25).
HEAVY_SPECIAL_ANIMS = {0: (30600, 30605, 30610, 30615), 1: (30620, 30625, 30630, 30635)}
#: The plain R2's clips in the same order (`er-mechanics-attacks.SLOTS_ONE_HAND`: Heavy1Start
#: 030500, Heavy1End 030505, Heavy2Start 030510, Heavy2End 030515).
PLAIN_HEAVY_ANIMS = (30500, 30505, 30510, 30515)
#: The engagement window a timed buff is valued over, in s: `er-mechanics-buffs.ENGAGEMENT_SECONDS`
#: (5 s, `INFERRED` there, the status module's engagement spacing), restated so a change there is
#: seen here.
BUFF_WINDOW_S = 5.0
#: `swordArtsTypeNew` values `IsRollingArts` accepts (Quickstep 155, Bloodhound's Step 156,
#: Raging Beast 273, Blind Spot 276, Dynastic Sickleplay 313).
ROLLING_ARTS = (155, 156, 273, 276, 313)
#: Skills that deal no damage, are not a step and add no buff the buff model measures, and still
#: do something to a player. Every other skill like that does nothing in PvP and gets no row
#: (`pvp_utility`, user 2026-10-18: White Shadow's Lure only draws enemy attention).
NO_HIT_KEEP = {
    "Parry": "deflects a hit; valued by the parry model (er-mechanics-parry.py), not as a buff",
    "Lifesteal Fist": "a grab whose hit and heal are not timed as hits here, so it reads as no-hit",
}
#: Skills whose effect is camouflage, with the SpEffect rows that carry it. The link is recorded,
#: not read: Assassin's Gambit's TAE applies only 1765 (a 0.1 s, 35 HP cost), and 1766/1767 come
#: from outside the events `skill_profile` reads. The distance it hides you at is read from the
#: rows' `SpEffectVfxParam` (`camouflage_m`), so the loadout can drop it from a fight whose arena
#: never gets that far apart (`er-mechanics-combo-loadout.py --arena-m`).
CAMOUFLAGE_SKILLS = {"Assassin's Gambit": (1767,)}


def pvp_utility(name, art_type, buff) -> bool:
    """Whether a skill with no hits of its own is worth a row: a step (`ROLLING_ARTS`), a buff
    with a measured gain, a `NO_HIT_KEEP` skill, or a `CAMOUFLAGE_SKILLS` one."""
    return art_type in ROLLING_ARTS or bool(buff) or name in NO_HIT_KEEP or name in CAMOUFLAGE_SKILLS


_VFX = {}


def camouflage_m(sids, vfx=None, sp=None):
    """The distance in m past which SpEffects `sids` hide their wearer fully: each row's
    `SpEffectVfxParam` `useCamouflage` with the far end of its fade band (`camouflageBeginDist` /
    `camouflageEndDist`, Assassin's Gambit 17 / 12), 0.0 for a band of -1 (hidden at any
    distance), the nearest over the rows; None when no row camouflages."""
    if vfx is None or sp is None:
        if not _VFX:
            B = _buffs_mod()
            files = B.PR.load(None)

            def rows(stem, fields):
                return {r["id"]: r for r in B.PR.rows(B.PR.param_bytes(files, stem), fields)[0]}
            _VFX["sp"] = rows("SpEffectParam", {"vfxId"})
            _VFX["vfx"] = rows("SpEffectVfxParam", {"useCamouflage", "camouflageBeginDist", "camouflageEndDist"})
        vfx, sp = _VFX["vfx"], _VFX["sp"]
    out = []
    for s in sids:
        v = vfx.get((sp.get(s) or {}).get("vfxId"))
        if v and v["useCamouflage"]:
            far = max(v["camouflageBeginDist"], v["camouflageEndDist"])
            out.append(0.0 if far < 0 else float(far))
    return min(out) if out else None


#: The proc target: 60 VIG at RL150 (user, 2026-10-08), resistances the RL150 PvP corpus median.
TARGET_HP = 1900
#: Fight model status is valued in (`er-mechanics-buffs.FIGHT_KINDS`, `--fight`): its `pressure`,
#: the opponents on the target at once, limits the target's room to back off and bolus
#: (`er-mechanics-status.sequence_hp`). Set by `main` before the sweep forks its workers; None is
#: `er-mechanics-buffs.DEFAULT_FIGHT`.
FIGHT = None
#: Grid cell for the hit-area union, metres.
AREA_CELL_M = 0.25


_MODS = {}
#: (talismans module, its `Talismans`) for `Table.held_rate`, read once per process.
_TAL = []


def _sibling(name, fname):
    if name not in _MODS:
        _MODS[name] = sys.modules.get(name)
        if _MODS[name] is None:
            s = importlib.util.spec_from_file_location(name, HERE / fname)
            _MODS[name] = importlib.util.module_from_spec(s)
            sys.modules[name] = _MODS[name]
            s.loader.exec_module(_MODS[name])
    return _MODS[name]


def _disengage():
    return _sibling("er_mechanics_disengage", "er-mechanics-disengage.py")


def _status_mod():
    return _sibling("er_mechanics_status", "er-mechanics-status.py")


def _buffs_mod():
    return _sibling("er_mechanics_buffs", "er-mechanics-buffs.py")


def _self_mod():
    return _sibling("er_mechanics_self_damage", "er-mechanics-self-damage.py")


def apply_hp_cost(x, hp, max_hp=None, rows=(), unpriced=()):
    """Charge the HP a cast takes from its own user (`er-mechanics-self-damage.skill_cost`, `hp` at
    `max_hp`) against a cast-relative row: off the cast's damage per second over `last` (`dps`),
    off the string's over its `end` when it has one, and so off `score`, whichever clock it is
    read on. `dmg` and the string's `dmg` stay what the cast delivers. The game takes it at the
    TimeAct event that applies the row, whether or not the cast hits (`VERIFIED`,
    er-mechanics-self-damage module docstring), so every cast pays it. A row already carrying
    `hp_cost` is left alone; a cast that takes nothing gets none. Applied before `apply_buff`."""
    if "hp_cost" in x or (not hp and not unpriced):
        return x
    on_string = string_scored(x)
    st = x.get("string")
    cast_rate = hp / (x["last"] / FPS) if x.get("last") else float(hp)
    string_rate = (hp / (st["end"] / FPS) if st.get("end") else float(hp)) if st else 0.0
    x["dps"] = round(x["dps"] - cast_rate)
    if st:
        x["string"] = dict(st, dps=round(st["dps"] - string_rate))
    x["score"] = x["string"]["dps"] if on_string else round(x["score"] - cast_rate)
    x["hp_cost"] = {"hp": round(float(hp), 1), "max_hp": max_hp, "rows": list(rows), "unpriced": list(unpriced),
                    "cast_rate": round(cast_rate, 3), "string_rate": round(string_rate, 3)}
    return x


def unapply_hp_cost(x):
    """Take `apply_hp_cost` back out of a row, for a caller that prices the cost itself
    (`er-mechanics-combo-loadout.set_self_costs`, at its build's max HP). A buff's `share` is
    re-read against the restored `score`. Rounded figures can come back 1 off."""
    c = x.pop("hp_cost", None)
    if not c:
        return x
    on_string = bool(x["cat"] != "utility" and x.get("quick") and x.get("string") and x["score"] == x["string"]["dps"])
    x["dps"] = round(x["dps"] + c["cast_rate"])
    if x.get("string"):
        x["string"] = dict(x["string"], dps=round(x["string"]["dps"] + c["string_rate"]))
    x["score"] = x["string"]["dps"] if on_string else round(x["score"] + c["cast_rate"])
    b = x.get("buff")
    if b and b.get("rate"):
        b["share"] = round(b["rate"] / x["score"], 4) if x["score"] else 0.0
    return x


def string_scored(x):
    """True when the row's `score` is its string's damage per second (a quick weapon's damaging
    ash), so its clock ends at the string's last roll cancel instead of at `last`."""
    st = x.get("string")
    return bool(x["cat"] != "utility" and x.get("quick") and st and x["score"] == st["dps"])


def ha_windows(tae, shift=0.0):
    """The hyperarmor windows of one `er-mechanics-attacks.tae_details` record moved by `shift`, as
    `er-mechanics-ash-interrupt.simulate` takes them: bonus in menu units
    (`er-mechanics-exchange.POISE_MENU` 10), no floor (`INFERRED`)."""
    return [(shift + h["frames"][0], shift + h["frames"][1], h["poise_bonus"] * 10.0,
             h.get("pvp_poise_damage_taken") or 1.0, 0.0, h.get("pvp_hp_damage_taken") or 1.0)
            for h in tae.get("hyperarmor") or []]


def buff_hits(x, slots):
    """(`first_hits`, `rep`, `end_s`, `chain`) of a cast-relative sweep row for `Table.buff_gain`,
    from its grip's `r1_slots`: a utility row's follow-up (`follow_up`) on its own clock; a
    damaging row's string R1s when it is scored on the string, R1 #1 as its next attack. None
    when the slots have no such hit."""
    by = {s["slot"]: s for s in slots}
    chain = [s for s in slots if s["slot"] in R1_SLOTS]
    if x["cat"] == "utility":
        f = by.get(x.get("follow_up"))
        return ([f], f, x["last"] / FPS, chain) if f else None
    rep = by.get("r1_1") or next((s for s in slots if s["slot"] in FOLLOW_UP_SLOTS), None)
    if rep is None:
        return None
    if string_scored(x):
        return chain[:x["string"]["r1s"]], rep, x["string"]["end"] / FPS, chain
    return [], rep, x["last"] / FPS, chain


def apply_buff(x, gain):
    """Fold `Table.buff_gain` into a cast-relative row: the HP the buff adds over the row's own
    clock (cast start to the string's last roll cancel when the row is scored on its string, else
    to `last`) is added to that clock's damage per second, `score` with it, and the build-up it
    adds joins `status_hp`. `gain` gets `rate` (HP a second added) and `share` (its part of the
    new `score`, which `er-mechanics-combo-loadout.status_rate` takes back out so the status
    clock stays the plain one). `dmg` keeps the cast's (a utility row's: the follow-up's) own
    damage. A row already carrying `buff` is left alone."""
    if "buff" in x:
        return x
    x["buff"] = gain
    if not gain:
        return x
    rate = 0.0
    if gain["added"]:
        st = x.get("string")
        on_string = string_scored(x)
        clock = (st["end"] if on_string else x["last"]) / FPS
        rate = gain["added"] / clock if clock else 0.0
        if on_string:
            x["string"] = dict(st, dps=round(st["dps"] + rate))
            x["score"] = x["string"]["dps"]
        else:
            x["dps"] = round(x["dps"] + rate)
            x["score"] = round(x["score"] + rate)
    gain["rate"] = round(rate, 1)
    gain["share"] = round(rate / x["score"], 4) if x["score"] else 0.0
    if gain["status_hp"]:
        st = dict(x.get("status_hp") or {})
        for k, v in gain["status_hp"].items():
            st[k] = st.get(k, 0) + v
        x["status_hp"] = st
    return x


def unapply_buff(x):
    """Take `apply_buff` back out of a row, so a sweep valued under an older `BUFF_MODEL` can be
    valued again: its `rate` off the clock it went into and its build-up off `status_hp`. The
    figures `apply_buff` rounded can come back 1 off."""
    gain = x.pop("buff", None)
    if not gain:
        return x
    rate = gain.get("rate") or 0.0
    if rate:
        st = x.get("string")
        if string_scored(x):
            x["string"] = dict(st, dps=round(st["dps"] - rate))
            x["score"] = x["string"]["dps"]
        else:
            x["dps"] = round(x["dps"] - rate)
            x["score"] = round(x["score"] - rate)
    if gain.get("status_hp"):
        st = dict(x.get("status_hp") or {})
        for k, v in gain["status_hp"].items():
            st[k] = st.get(k, 0) - v
        x["status_hp"] = {k: v for k, v in st.items() if v}
    return x


_DEFENDER = []


def window_defender() -> dict:
    """The RL 150 window's median defender (`er-builds-optimize.bracket_defender` over the corpus's
    builds of RL 140-160), read once per process. It has no weapon in it; building it through
    `er-mechanics-infusions.Builder(weapon).setup(150)` on every weapon switch re-decoded the
    regulation and re-read the corpus, 2 s a switch and 315 switches in one build's sweep
    (measured 2026-10-14)."""
    if not _DEFENDER:
        _DEFENDER.append(OPT.bracket_defender(OPT.corpus_rows(OPT.CACHE / "builds.jsonl", 140, 160)))
    return _DEFENDER[0]


class Table:
    def __init__(self, weapon, affinity, stats, armor_names, bull_goat, levers=None):
        # `levers`: an `er-mechanics-ash-levers.Levers` already built (`er-builds-optimize.skill_table`
        # passes its own), so the skill tables are not decoded twice in one process.
        self.lev = levers or S.LEV.Levers()
        self.art = AR.Tables(None)
        self.t = self.lev.t
        self.affinity, self.stats = affinity, stats
        self.set_weapon(weapon)
        self.bull_goat = bull_goat
        self.armor = self._armor(armor_names)
        self.armor_names = list(armor_names)
        self.blacklist = tomllib.loads(BLACKLIST.read_text())
        #: Casts left out by `untimed_hits`, counted per ash and reported once (`untimed_summary`)
        #: instead of a line per weapon and grip.
        self.untimed = collections.Counter()
        self.classes, self.obtainable = collections.defaultdict(int), set()
        flags = [f for f in next(iter(self.t.gem.values())) if f.startswith("canMountWep_")]
        for g in self.t.gem.values():
            sid = g.get("swordArtsParamId", -1)
            if sid and sid > 0:
                self.classes[sid] = max(self.classes[sid], sum(1 for f in flags if g[f]))
                if g["sortId"] != UNOBTAINABLE_SORT_ID:
                    self.obtainable.add(sid)
        self._travel = {}
        self._status = None
        self._buff = None
        #: `chain_net(hits, windows, gate)` -> HP the chain nets against the opponent's replies,
        #: `hits` [(frame, poise dealt, HP)] and `windows` as `er-mechanics-ash-interrupt.simulate`
        #: takes them; None compares raw HP (`special_string`).
        self.chain_net = None
        #: The caster's max HP a cast's own HP cost is a share of (`apply_hp_cost`). The table's
        #: stats carry no VIG, so it defaults to `TARGET_HP`, the 60 VIG RL150 player the table's
        #: status values are read against (`INFERRED`: a mirror of that player);
        #: `er-mechanics-ash-stats.Conflict.table_rows` sets each spread's own.
        self.max_hp = float(TARGET_HP)
        #: False leaves the HP cost out (the selftest's plain rows).
        self.price_hp = True
        #: The EquipParamWeapon row in the left hand's selected slot, None for an empty hand. Its
        #: resident SpEffects reach every hit of the carrier whatever its grip (`held_rate`).
        self.left = None
        self._held_rates = {}
        #: Gear the run names, [(kind, name)] with kind in `GEAR_KINDS` (`--talisman`,
        #: `--armor-gear`, `--consumable`); nothing by default, since an item that buys an effect is a choice. Its
        #: rows price every hit through `held_rate` (`gear_model` has how each is gated).
        self.gear = []
        self._gear = None
        self._ws = {}

    def set_gear(self, gear):
        """Wear `gear` ([(kind, name)]) from here on; the rates read with the old gear are dropped."""
        self.gear = list(gear)
        self._gear, self._held_rates, self._ws = None, {}, {}

    def gear_model(self):
        """`gear_rows` of every item in `gear`, folded: {"worn": [`Talisman`-shaped sources, every
        hit], "proc": {item: (source, status, duration in frames)}, "stats": {stat: add while it
        is worn or used}, "rows": [(item, SpEffect, gate, duration s)], "unpriced": [(item,
        SpEffect, why)]}. Read once per `set_gear`."""
        if self._gear is None:
            TL, tt = self.talisman_tables()
            out = {"worn": [], "proc": {}, "stats": {}, "rows": [], "unpriced": []}
            for kind, name in self.gear:
                rows, unpriced = gear_rows(TL, tt, kind, name)
                out["unpriced"] += [(name, s, why) for s, why in unpriced]
                for r in rows:
                    out["rows"].append((name, r["id"], r["gate"], r["duration_s"]))
                    src = TL.Talisman({"id": r["id"], "weight": 0.0, "accessoryGroup": ("gear", name, r["id"])}, name,
                                      None, [TL.SpEffect(r["id"], tt.sp_names.get(r["id"]),
                                                         tt._nondefault(tt.sp[r["id"]]), {}, r["gate"])])
                    if r["gate"] == "proc":
                        prev = out["proc"].get(name)
                        frames = r["duration_s"] * FPS
                        out["proc"][name] = (prev[0] + [src] if prev else [src], r["status"],
                                             max(frames, prev[2]) if prev else frames)
                    else:
                        out["worn"].append(src)
                        for stat, field in GEAR_STAT_FIELDS.items():
                            v = int(tt.sp[r["id"]].get(field, 0) or 0)
                            if v:
                                out["stats"][stat] = out["stats"].get(stat, 0) + v
            self._gear = out
        return self._gear

    def eff_stats(self):
        """The damage stats a hit is read at: `stats` plus what the gear worn or used adds
        (`add*Status`, which `CollectStatBuffs` folds into the effective stats before AR, buffs.md
        section 2): Sacred Bloody Flesh's 20501210 `addLuckStatus` 10 is +10 ARC, for scaling and
        for bleed build-up (`er-mechanics-status.weapon_status` reads the arcane at these stats)."""
        # Read through `getattr`: `er-mechanics-weapon-embed.status_shim` runs `status_seq` on a
        # namespace that carries `stats` and no gear.
        adds = Table.gear_model(self)["stats"] if getattr(self, "gear", None) else {}
        return {k: v + adds.get(k, 0) for k, v in self.stats.items()}

    def weapon_status_at(self, two):
        """`er-mechanics-status.weapon_status` of this weapon at `eff_stats`, read once per them."""
        ST, st, _ = self.status_tables()
        key = (self.weapon, self.affinity, self.level, tuple(sorted(self.eff_stats().items())), two)
        if key not in self._ws:
            self._ws[key] = ST.weapon_status(st, self.weapon, self.affinity, self.level, self.eff_stats(), two)
        return self._ws[key]

    def procs_along(self, hits, two, status="bleed"):
        """The frames of every `status` proc along `hits` [(frame, AtkParam row, applications)] on
        the table's status defender (`status_tables`: the median of `er-mechanics-status.
        corpus_rows(rl=150)`, the RL 150 PvP corpus, its resistance in the status's group), the
        gauge starting full and carried from hit to hit, so across back-to-back strings. The rule
        is `er-mechanics-status.simulate`'s: build-up per hit is `hit_buildup` at `eff_stats`;
        between hits the gauge refills by the status's `recover` per second (`FUN_14043ea30`); a
        hit procs when `int(gauge) - build-up < 1` and puts the gauge back to full
        (`FUN_14043de90`); while the proc row is live (its `effectEndurance`) a hit builds nothing
        (`EXCLUSIVE_CATEGORY_MIN`)."""
        ST, st, d = self.status_tables()
        ws = self.weapon_status_at(two)
        resist = float(d["resist"][ST.GROUP_OF[status]])
        recover = st.recover[status]
        row = ST.proc_row_for(st, ws, status)
        lock = float(st.sp[row]["effectEndurance"]) * FPS if row else 0.0
        gauge, last, until, out = resist, None, -math.inf, []
        for f, atk_row, n in sorted(hits, key=lambda h: h[0]):
            if last is not None:
                gauge = min(resist, gauge + recover * (f - last) / FPS)
            last = f
            b = self.hit_buildup(st, ws, atk_row)[0].get(status, 0)
            for _ in range(max(1, n)):
                if not b or f < until:
                    continue
                if int(gauge) - b < 1:
                    gauge, until = resist, f + lock
                    out.append(f)
                else:
                    gauge -= b
        return out

    def first_proc(self, hits, two, status="bleed"):
        """The frame of the first `status` proc along `hits` (`procs_along`), None when none."""
        p = self.procs_along(hits, two, status)
        return p[0] if p else None

    def proc_hp(self, two, status="bleed"):
        """HP one `status` proc takes from the `TARGET_HP` target: `er-mechanics-status.proc_effect`
        of the weapon's own proc row (bleed on a Blood Pata: 385 of 1900), 0 without one."""
        ST, st, _ = self.status_tables()
        row = ST.proc_row_for(st, self.weapon_status_at(two), status)
        return float(ST.proc_effect(st, row, TARGET_HP)["hp_total"]) if row else 0.0

    def proc_gates(self, hits, two):
        """Per hit of `hits` [(frame, attack row)], the frozenset of gear items whose trigger-gated
        rows are on for it (`gear_model`'s "proc"): a row gated on a status presence is on from
        each proc of that status in `hits` (`procs_along`) for its own duration, a later proc
        renewing it, so a proc hit itself is not covered (`INFERRED`: the presence follows the hit
        that empties the gauge)."""
        proc = self.gear_model()["proc"] if self.gear else {}
        if not proc:
            return [frozenset()] * len(hits)
        seq = [(f, a["atk_row"], max(1, a.get("own_sweep_hits") or 1)) for f, a in hits]
        starts = {s: self.procs_along(seq, two, s) for s in {v[1] for v in proc.values()}}
        out = []
        for f, _ in hits:
            out.append(frozenset(item for item, (_, s, frames) in proc.items()
                                 if any(p < f <= p + frames for p in starts[s])))
        return out

    @staticmethod
    def talisman_tables():
        """(`er-mechanics-talismans`, its `Talismans`), read once per process (about 7 s)."""
        if not _TAL:
            TL = _sibling("er_mechanics_talismans", "er-mechanics-talismans.py")
            _TAL.extend((TL, TL.Talismans()))
        return _TAL[0], _TAL[1]

    def held_rate(self, atk_row, two, pt, on=frozenset()):
        """What the resident SpEffects of the held weapons put on one hit of this carrier, or None
        when they put nothing: {"pre": {element: AR rate}, "post": {element: rate after defense},
        "rows": the SpEffects applied}.

        The held weapons are this carrier and `left`, the selected slot of each hand, whatever
        the grip (`VERIFIED`, `er-mechanics-powerstance-guard.weapon_regen_add` has the
        addresses). Their rows go through `er-mechanics-talismans.multipliers` like a talisman's,
        gated on the hit's own AtkParam subcategories (`attack_subcategories`): a Highland Axe
        (resident 5141000, `*AttackRate` 1.10 on subcategory 106 or 116) multiplies a roar R2 by
        1.10 and leaves a plain R2 alone.

        The worn or used gear (`gear_model`'s "worn") joins them on every hit, and the items in
        `on` add their trigger-gated rows (`proc_gates` says which are on). Every row is one
        SpEffect entry on the player, so the `atkPlayerDmgCorrectRate` columns multiply:
        `CalculateAtkPlayerDmgCorrectRates` 0x1404f5080 takes their product over every active,
        applicable entry (attack-rating.md section 5, `VERIFIED`). That the entries are all live
        together is the add path's rule: Lord of Blood's 321601, White Mask's 6068001 and Sacred
        Bloody Flesh's 20501212 are `spCategory` 20 with three ids, no clash (buffs.md section 3,
        R2 (c)); its 20501210 is 151, which clashes only with another 151 body buff."""
        key = (self.wid, self.left, tuple(self.gear), atk_row, two, pt, on)
        if key not in self._held_rates:
            TL, tt = self.talisman_tables()
            g = self.gear_model() if self.gear else {"worn": [], "proc": {}}
            srcs = (TL.held_weapons(tt, [self.left, self.wid]) + g["worn"]
                    + [s for item in sorted(on) for s in g["proc"].get(item, ((),))[0]])
            m = TL.multipliers(tt, srcs,
                               {"subcategories": TL.attack_subcategories(tt, atk_row), "grip": "2h" if two else "1h",
                                "hand": "right", "phys_type": pt, "pvp": True, "active": set(TL.TIMED.values()),
                                "equip_weight": self.equip_weight() if g["worn"] else None})
            post = {e: m["damage_rate"][e] * m["damage_correct"][e] for e in A.ELEMENTS}
            pre = {e: m["power_rate"][e] for e in A.ELEMENTS}
            same = all(v == 1.0 for v in post.values()) and all(v == 1.0 for v in pre.values())
            self._held_rates[key] = None if same else {"pre": pre, "post": post,
                                                       "rows": sorted({a[1] for a in m["applied"]})}
        return self._held_rates[key]

    def pvp_damage(self, hits, two):
        """`A.pvp_damage` of `hits` on the RL150 defender, each hit also taking what the held
        weapons' residents and the gear put on it (`held_rate`); a hit they change gets
        `held_rows`. A cast's hits carry their frames, so the gear's trigger-gated rows reach the
        ones after the cast's own first proc (`proc_gates`); a lone hit gets none."""
        total = A.pvp_damage(self.t, self.wid, hits, self.defender, OPT.DEF)
        gates = ([frozenset()] * len(hits) if not all("frame" in h for h in hits) else
                 self.proc_gates([(h["frame"], {"atk_row": h["atk_row"], "own_sweep_hits": h.get("count", 1)})
                                  for h in hits], two))
        rated = [(h, self.held_rate(h["atk_row"], two, h["phys_type"], on)) for h, on in zip(hits, gates)]
        if not any(r for _, r in rated):
            return total
        w = self.t.reg.weapon[self.wid]
        for h, r in rated:
            if not r:
                continue
            attack = {el: v * r["pre"].get(el, 1.0) * w.get(f"vsPlayerDmgCorrectRate_{A.VS_PLAYER[el]}", 1.0)
                      for el, v in h["attack"].items()}
            fr = self.t.final_rate.get(h["final_rate_id"]) if h["final_rate_id"] >= 0 else None
            by = OPT.DEF.damage(attack, 100.0, self.defender, h["phys_type"], fr)["by_type"]
            d = sum(v * r["post"].get(el, 1.0) for el, v in by.items())
            if 0.0 < d < 1.0:
                d = math.ceil(d)
            h["pvp_damage"], h["pvp_damage_total"], h["held_rows"] = round(d, 1), d * h.get("count", 1), r["rows"]
        total = 0.0
        for h, ok in zip(hits, A.cast_mask(hits, lambda h: h["pvp_damage_total"])):
            h["lands"] = ok
            total += h["pvp_damage_total"] if ok else 0.0
        return total

    def hp_cost(self, sid, two, stance):
        """(HP, cost rows, unpriced) one cast of skill `sid` takes from its user at `max_hp`
        (`er-mechanics-self-damage.skill_cost`, its paid-for animation on this weapon and grip)."""
        if not self.price_hp:
            return 0.0, [], []
        SD = _self_mod()
        c = SD.skill_cost(self.t, sid, self.wid, self.level, two, stance)
        return SD.cost_at(c, self.max_hp), [r["id"] for r in c["rows"]], [u["why"] for u in c["unpriced"]]

    def set_weapon(self, weapon, affinity=None):
        self.weapon = weapon
        if affinity:
            self.affinity = affinity
        self.wid = self.t.find_weapon(weapon)
        self.defender = window_defender()
        self.level = self.art.max_level(self.t.reg.weapon[self.wid]["reinforceTypeId"])

    def fixed_skill(self, weapon=None):
        """True when the weapon cannot mount an ash of war (`EquipParamWeapon.gemMountType` 0), so
        its own skill is the only one it has: Bloodhound's Fang, Hand of Malenia, Reduvia, ..."""
        wid = self.t.find_weapon(weapon) if weapon else self.wid
        return self.t.reg.weapon[wid].get("gemMountType") == 0

    def has_affinity(self, weapon, affinity):
        try:
            self.art.find_weapon(weapon, affinity)
            return True
        except SystemExit:
            return False

    # ---- the ash + R1 string, follow-ups after a step or buff, hit area, status

    def r1_slots(self, two, ctx):
        """[(slot, first hit, R1 cancel, roll cancel, PvP damage, attack row)] of the R1 string."""
        atk_mod = sys.modules[type(self.t.reg).__module__]
        grip = "both" if two else "one"
        rows = {r["slot"].removeprefix("2h_"): r for r in atk_mod.weapon_attacks(self.t.reg, self.wid, grip, self.level)}
        out = []
        for key in R1_SLOTS + FOLLOW_UP_SLOTS:
            r = rows.get(key)
            if not r or not r.get("hit_windows") or not r.get("cancel_frame"):
                continue
            mv = {"physical": r["mv_phys"], "magic": r["mv_mag"], "fire": r["mv_fire"],
                  "lightning": r["mv_light"], "holy": r["mv_holy"]}
            hit = {"attack": {el: ctx.ar_by[el] * mv[el] / 100.0 for el in A.ELEMENTS},
                   "final_rate_id": self.t.atk_extra.get(r["atk_row"], {}).get("finalDamageRateId", -1),
                   "atk_row": r["atk_row"], "count": max(1, r.get("own_sweep_hits") or 1)}
            dmg = self.pvp_damage([hit], two)
            c = r["cancel_frame"]
            out.append({"slot": key, "hit": r["hit_windows"][0][0], "r1": c.get("r1"), "roll": c.get("dodge"),
                        "dmg": dmg, "attack": r})
        return out

    @staticmethod
    def string(gate, slots, ash_dmg, ash_last):
        """Best (damage per second, R1 count, damage, end frame) of the ash followed by R1 #1..#k
        pressed at the ash's R1 gate, each next R1 at the previous one's R1 cancel; the clock stops
        at the last R1's roll cancel, or the ash's last hit if that is later."""
        chain = [s for s in slots if s["slot"] in R1_SLOTS]
        best = None
        t, dmg = gate, ash_dmg
        for k, s in enumerate(chain, 1):
            if s["roll"] is None:
                break
            dmg += s["dmg"]
            end = max(t + s["roll"], ash_last)
            cand = (dmg / (end / FPS), k, dmg, round(end, 1))
            if best is None or cand[0] > best[0]:
                best = cand
            if s["r1"] is None:
                break
            t += s["r1"]
        return best

    # ---- the R2 a heavy-special buff swaps in (`HEAVY_SPECIAL_SPEFFECTS`)

    def special_clip(self, anim):
        """(hits [(frame, attack row)], `tae_details`) of one heavy-special clip on this weapon, or
        None when it opens no damaging hit. Every judge the clip's TAE opens (not SpEffect-gated)
        with motion value counts, each window that opens a hit record once (Stone Club a033_030620:
        judges 3982 and 3983 are MV 0, 3980 MV 175 at f67), on real frames from the clip start."""
        atk_mod = sys.modules[type(self.t.reg).__module__]
        reg = self.t.reg
        cat = atk_mod.motion_category(reg.weapon[self.wid], anim, right_hand_fallback=False)
        _, _, events = atk_mod.resolve_events(cat, anim)
        if events is None:
            return None
        judges = list(dict.fromkeys(
            int.from_bytes(e.params[8:12], "little", signed=True) for e in events
            if e.type == atk_mod.TAE_ATTACK_BEHAVIOR
            and not int.from_bytes(e.params[atk_mod.ATTACK_STATE_GATE_OFFSET:atk_mod.ATTACK_STATE_GATE_OFFSET + 2],
                                   "little")))
        hits, tae = [], None
        for j in judges:
            n = atk_mod.attack_numbers(reg, self.wid, j, self.level)
            if not n or not n["can_hit_enemy"] or n["mv_phys"] + n["mv_mag"] + n["mv_fire"] + n["mv_light"] \
                    + n["mv_holy"] <= 0:
                continue
            d = atk_mod.tae_details(reg, self.wid, anim, j, cat)
            if not d or not d["hit_windows"]:
                continue
            tae = tae or d
            row = {**n, "own_sweep_hits": 1}
            hits += [(wd["frames"][0], row) for wd in d["hit_window_detail"] if wd["hits"]]
        return (sorted(hits, key=lambda h: h[0]), tae) if hits else None

    def special_r2(self, kind, two):
        """{slot: {"hits" [(frame, attack row)], "r2", "roll", "windows"}} of heavy-special type
        `kind` on this weapon and grip (None: the plain R2, `PLAIN_HEAVY_ANIMS`), frames from the
        R2 press. `r2_1` / `r2_2`: the Start clip up
        to its release SpEffect (`er-mechanics-attacks.release_lead_in`, released at the earliest
        frame, `INFERRED` as for the plain R2), then the End clip; `r2_1c`: Start #1 held through
        (charged). `windows` are the clip's hyperarmor as `er-mechanics-ash-interrupt.simulate`
        takes them, bonus in menu units (`er-mechanics-exchange.POISE_MENU` 10) and no floor
        (`INFERRED`)."""
        atk_mod = sys.modules[type(self.t.reg).__module__]
        w = self.t.reg.weapon[self.wid]
        ids = [a + (2000 if two else 0) for a in (PLAIN_HEAVY_ANIMS if kind is None else HEAVY_SPECIAL_ANIMS[kind])]

        def slot(got, lead):
            hits, tae = got
            c = tae["cancel_frame"] or {}
            wins = ha_windows(tae, lead)
            return {"hits": [(lead + f, a) for f, a in hits], "lead": lead,
                    "r2": lead + c["r2"] if c.get("r2") is not None else None,
                    "roll": lead + c["dodge"] if c.get("dodge") is not None else None, "windows": wins}

        out = {}
        for key, start, end in (("r2_1", ids[0], ids[1]), ("r2_2", ids[2], ids[3])):
            lead = atk_mod.release_lead_in(w, start)
            got = self.special_clip(end)
            if lead is not None and got is not None:
                out[key] = slot(got, float(lead[0]))
        got = self.special_clip(ids[0])
        if got is not None:
            out["r2_1c"] = slot(got, 0.0)
        return {k: v for k, v in out.items() if v["roll"] is not None}

    def hit_poise(self, attack):
        """PvP poise damage of one hit in menu units: `poise_damage` x 10 x its
        `FinalDamageRateParam.saRate` (`er-mechanics-exchange`'s expression)."""
        fid = self.t.atk_extra.get(attack["atk_row"], {}).get("finalDamageRateId", -1)
        sa = (self.t.final_rate.get(fid) or {}).get("saRate", 1.0) if fid is not None and fid >= 0 else 1.0
        return attack["poise_damage"] * 10.0 * sa

    def gear_window(self, hits, end, windows, two=False):
        """(hits, end, windows) of a chain played back to back over one engagement window
        (`BUFF_WINDOW_S`) when the weapon bleeds (`proc_hp`) or the gear has trigger-gated rows:
        one chain may not proc, the gauge carries into the next, and the rows a proc turns on
        cover the chains after it. Otherwise the chain is left as it is; a whole number of chains
        has the same HP a second as one."""
        if not hits or not end or not ((self.gear and self.gear_model()["proc"]) or self.proc_hp(two)):
            return hits, end, windows
        n = max(1, math.ceil(BUFF_WINDOW_S * FPS / end))
        return ([(f + k * end, a) for k in range(n) for f, a in hits], end * n,
                [(s + k * end, e + k * end, *r) for k in range(n) for s, e, *r in windows])

    def chain_rate(self, hits, end, windows, hp, two=False):
        """HP a second of a chain: `hits` [(frame, attack row)] each worth `hp(attack row, on)`
        (`on`: the gear items `proc_gates` turns on for that hit), from the press to the roll
        cancel `end`, netted against the opponent through `chain_net` when one is set. With
        trigger-gated gear the chain is played over the engagement window (`gear_window`).

        A bleeding weapon's procs along the window (`procs_along`) add `proc_hp` each. Netted, a
        proc is credited at the share of the chain's HP the net keeps (`INFERRED`: a proc lands
        as often as the hits that build it)."""
        hits, end, windows = self.gear_window(hits, end, windows, two)
        vals = [hp(a, on=on) for (_, a), on in zip(hits, self.proc_gates(hits, two))]
        procs = self.proc_hp(two) * len(self.procs_along(
            [(f, a["atk_row"], max(1, a.get("own_sweep_hits") or 1)) for f, a in hits], two)) if self.proc_hp(two) else 0.0
        if self.chain_net is not None:
            net = self.chain_net([(f, self.hit_poise(a), v) for (f, a), v in zip(hits, vals)], windows, end)
            net += procs * max(0.0, net / sum(vals)) if sum(vals) > 0 else 0.0
        else:
            net = sum(vals) + procs
        return net / (end / FPS) if end else 0.0

    def special_string(self, sp, hp, two=False):
        """Best (HP a second, label, end frame, hits, windows) of the heavy-special R2s `sp`
        (`special_r2`): R2 #1 alone, R2 #1 then R2 #2 pressed at #1's R2 cancel (`INFERRED`:
        buffered, as the R1 strings are), or the charged R2 #1; each to its last roll cancel.
        None without one. `hp(attack row, on)` as `chain_rate` takes it."""
        cands = []
        a = sp.get("r2_1")
        if a:
            cands.append(("R2", a["hits"], a["roll"], a["windows"]))
            b = sp.get("r2_2")
            if b and a["r2"] is not None:
                t = a["r2"]
                cands.append(("R2 x2", a["hits"] + [(t + f, x) for f, x in b["hits"]], t + b["roll"],
                              a["windows"] + [(t + s, t + e, *r) for s, e, *r in b["windows"]]))
        c = sp.get("r2_1c")
        if c:
            cands.append(("charged R2", c["hits"], c["roll"], c["windows"]))
        best = None
        for label, hits, end, wins in cands:
            r = self.chain_rate(hits, end, wins, hp, two)
            if best is None or r > best[0]:
                best = (r, label, end, hits, wins)
        return best

    def string_hp(self, hits, end, windows, hp, two=False):
        """One chain and the engagement window it is played over, in game terms: {"string_hp":
        HP of one chain from a full gauge, its bleed procs included ("string_procs" of them),
        "window_hp": HP of the chains played back to back over `BUFF_WINDOW_S` (a whole number of
        chains, `window_s` long), the gauge carried from chain to chain, every proc in it
        ("procs") at `proc_hp` included, "hit_hp": the window's hits alone, "proc_s": seconds from
        the window's first press to its first bleed proc (None: none in the window),
        "after_proc_hp": the window's hits and procs after that proc, "proc_hp": HP one bleed proc
        takes from the `TARGET_HP` target}. Raw HP, not netted against the opponent's replies."""
        def seq(hs):
            return [(f, a["atk_row"], max(1, a.get("own_sweep_hits") or 1)) for f, a in hs]
        php = self.proc_hp(two)
        one_procs = self.procs_along(seq(hits), two) if php else []
        one = sum(hp(a, on=on) for (_, a), on in zip(hits, self.proc_gates(hits, two))) + php * len(one_procs)
        n = max(1, math.ceil(BUFF_WINDOW_S * FPS / end)) if end else 1
        long = [(f + k * end, a) for k in range(n) for f, a in hits]
        vals = [hp(a, on=on) for (_, a), on in zip(long, self.proc_gates(long, two))]
        procs = self.procs_along(seq(long), two) if php else []
        p = procs[0] if procs else None
        after = (sum(v for (f, _), v in zip(long, vals) if f > p) + php * (len(procs) - 1)) if p is not None else 0.0
        return {"string_hp": round(one, 1), "string_procs": len(one_procs),
                "window_hp": round(sum(vals) + php * len(procs), 1), "hit_hp": round(sum(vals), 1),
                "procs": len(procs), "window_s": round(n * end / FPS, 2),
                "proc_s": round(p / FPS, 2) if p is not None else None, "after_proc_hp": round(after, 1),
                "proc_hp": round(php)}

    def gates(self, sid, prof):
        D = _disengage()
        cat = A.SKILL_TAE_BASE + self.t.arts[sid]["swordArtsTypeNew"]
        anim = A.main_anim(prof)    # the opening this weapon and grip play
        return D.clip(cat, int(anim)) if anim is not None else None

    def area(self, hits, scored, cat, melee_reach_arc):
        """Union of the ground a damaging bullet sweeps (its player-relative path widened by its
        largest radius), plus the blade's part, in m^2.

        The blade's part of a `melee bullet` row is its angle-weighted swept volume
        (`er-mechanics-reach.blade_sweep`, `melee_reach_arc[3]`) divided by the idle defender's
        hurtbox height: the ground area of a defender-tall column holding the same volume, the
        same footing as the bullet's ground area, which counts its whole path at every height.
        Other rows keep the sector world reach x effective arc (`melee_reach_arc[0]`, `[2]`): the
        angle weight would score a thrust's blade near zero, which their ranking has not been
        checked against."""
        cells = set()
        k = AREA_CELL_M
        for root in {h["root_bullet"] for h in scored if h["kind"] == "bullet"}:
            bt = A.bullet_tree(self.t, root)
            for n, path, _, _ in (A.fly_tree(self.t, bt) if bt else None) or ():
                if not A._bullet_damages_self(n):
                    continue
                r = self.t.bullet.get(n["bullet"], {})
                rad = max(r.get("hitRadius", 0.0), r.get("hitRadiusMax", 0.0), k / 2)
                pts = [(x, z) for x, _, z in path]
                dense = []
                for (x0, z0), (x1, z1) in zip(pts, pts[1:]):
                    steps = max(1, int(math.hypot(x1 - x0, z1 - z0) / k))
                    dense += [(x0 + (x1 - x0) * i / steps, z0 + (z1 - z0) * i / steps) for i in range(steps)]
                dense += pts[-1:]
                ri = int(rad / k) + 1
                for x, z in dense:
                    cx, cz = int(round(x / k)), int(round(z / k))
                    for i in range(-ri, ri + 1):
                        for j in range(-ri, ri + 1):
                            if (i * k) ** 2 + (j * k) ** 2 <= rad ** 2:
                                cells.add((cx + i, cz + j))
        bullet_area = len(cells) * k * k
        blade = 0.0
        height = self.defender_height()
        if cat == "melee bullet" and melee_reach_arc and melee_reach_arc[3] is not None and height:
            blade = melee_reach_arc[3] / height
        elif cat != "bullet" and melee_reach_arc and melee_reach_arc[0] and melee_reach_arc[2]:
            blade = math.pi * melee_reach_arc[0] ** 2 * melee_reach_arc[2] / 360.0
        return round(bullet_area + blade, 1)

    @staticmethod
    def defender_height():
        """Vertical span of the idle defender's hurtbox (m), or None without the pose decoder."""
        _, reach_mod, _ = A._pose()
        hb = reach_mod.defender_hurtbox("idle") if reach_mod else None
        return hb["top_m"] - hb["bottom_m"] if hb else None

    def status_tables(self):
        if self._status is None:
            ST = _status_mod()
            st = ST.Tables(ar_tables=self.art)
            rows = ST.corpus_rows(rl=150)
            d = ST.corpus_defender(rows)
            d["hp"] = TARGET_HP
            # The corpus as defenders, for `buildup_hp`'s engagement model, under `FIGHT`'s pressure.
            d["dfs"] = ST.Defenders(st, rows)
            B = _buffs_mod()
            d["pressure"] = B.FIGHT_KINDS[FIGHT or B.DEFAULT_FIGHT]["pressure"]
            self._status = (ST, st, d)
        return self._status

    def hit_buildup(self, st, ws, atk_row, bullet=None):
        """({status: build-up}, {status: first row that built it}) of one hit, from the 13 slots
        `FUN_140d27980` fills (`VERIFIED`, 1.16.2 :8765, where it is `FUN_140d24b10`):

        - slots 0..4: a bullet hit takes the Bullet row's `spEffectId0..4`
          (`BulletParamEntry::GetSpEffectIds` in the bullet-hit caller `FUN_140527410`), a swing
          its AtkParam's; scaled by the AtkParam's `statusAilmentAtkPowerCorrectRate` x `_byPoint`;
        - slots 5..7: the weapon's rows (`spEffectBehaviorId0..2` + reinforce `spEffectId1..3`),
          the same for a bullet as for a swing, scaled by `statusAilmentAtkPowerCorrectRate` alone
          (`CalculateDamage2` 0x1404489f0, the `< 5` branch).

        A scale applies only to a row with `isUseStatusAilmentAtkPowerCorrect`: every weapon and
        infusion status row has it, a skill bullet's own status rows (Hoarfrost 1800/1801, Ice
        Spear 1530) do not. The AtkParam is the hitting bullet's own `atkId_Bullet`: Waves of
        Darkness's waves (30000812) are scale 0, so a Cold weapon's frost and an innate bleed or
        rot never ride them."""
        ST = self.status_tables()[0]
        atk = st.atk.get(atk_row)
        if atk and atk["disableHitSpEffect"]:
            return {}, {}
        if bullet is not None:
            own = [self.t.bullet[bullet][f"spEffectId{i}"] for i in range(5)]
        else:
            own = [atk[f"spEffectId{i}"] for i in range(5)] if atk else []
        rows = [(rid, True) for rid in own if rid > 0] + [(s["speffect"], False) for s in ws["sources"]]
        out, first = {}, {}
        for rid, both in rows:
            r = ST._row_amount(st, ws, rid, atk, both, 1.0, None)
            if r:
                out[r[0]] = out.get(r[0], 0) + r[1]
                first.setdefault(r[0], rid)
        return out, first

    def status_hp(self, two, hits, string_slots):
        """{status: HP} the cast's hits plus the string's R1s are worth as one engagement that
        lands them all, per hit as `hit_buildup` reads it (`buildup_hp`)."""
        ws, build, first, seq = self.status_seq(two, hits, string_slots)
        return self.buildup_hp(ws, build, first, seq)

    def status_seq(self, two, hits, string_slots):
        """(weapon status, {status: total build-up}, {status: first row that built it}, [{status:
        build-up} per landed hit, in order]) of the cast's hits plus the string's R1s."""
        ST, st, d = self.status_tables()
        ws = ST.weapon_status(st, self.weapon, self.affinity, self.level, Table.eff_stats(self), two)
        build, first, seq = {}, {}, []
        for atk_row, n, bullet in ([(h["atk_row"], h.get("count", 1), h.get("bullet")) for h in hits]
                                   + [(s["attack"]["atk_row"], max(1, len(s["attack"].get("hit_windows") or [])),
                                       None) for s in string_slots]):
            b, f = self.hit_buildup(st, ws, atk_row, bullet)
            seq += [b] * n
            for name, v in b.items():
                build[name] = build.get(name, 0) + v * n
                first.setdefault(name, f[name])
        return ws, build, first, seq

    def buildup_hp(self, ws, build, first, seq=None):
        """{status: HP} of the build-up `build` ({status: amount}), landed as the hits `seq`
        ({status: amount} each; one hit carrying all of `build` when omitted), the proc row being
        the weapon's own for that status, else `first[status]`, the first row that built it.

        With the corpus defenders this is `er-mechanics-status.sequence_hp`: a proc counts only
        when the gauge empties, carriers of the bolus clear it after every engagement and
        everyone else keeps it minus the refill, so build-up short of a proc is worth only what
        the non-carriers accumulate. User, 2026-10-19: "If it takes 10 hits with a bleed weapon to
        build up bleed, that's 10 hits with a lower damage dealing weapon that may never proc
        bleed". Without them (an old shim) it is the linear model below."""
        ST, st, d = self.status_tables()
        if d.get("dfs") is not None:
            hp = ST.sequence_hp(st, ws, seq or [build], first, d["dfs"], pressure=d.get("pressure", 1.0))
            return {k: round(v) for k, v in hp.items() if round(v)}
        out = {}
        for name, b in build.items():
            resist = d["resist"][next(s[7] for s in ST.STATUSES if s[0] == name)]
            # The proc row: the weapon's own, else the first row that built the status (a skill
            # bullet's own frost or poison).
            src = ST.proc_row_for(st, ws, name, first[name])
            if not (src and resist):
                continue
            pe = ST.proc_effect(st, src, d["hp"])
            cut = 1.0
            if pe["ticks"] > 1 and pe["interval"] > 0 and pe["hp_total"]:
                # A damage-over-time proc (poison, rot) only counts the ticks inside one battle
                # (`er-mechanics-status.BATTLE_SECONDS`): the full duration is longer than a PvP
                # fight and is cured or outlasted.
                cut = min(pe["ticks"], int(ST.BATTLE_SECONDS / pe["interval"])) / pe["ticks"]
            out[name] = pe["hp_total"] * b / resist * cut
        return {k: round(v) for k, v in out.items() if v}

    # ---- what a buff ash adds on its own carrier (`BUFF_MODEL`)

    def buff_tables(self):
        """(buffs module, `Buffs`, {AtkParam_Pc row: by-point/rate/dmg}, {SpEffect:
        atkOccurrenceSpEffectId}), read once."""
        if self._buff is None:
            B = _buffs_mod()
            m = B.Buffs()
            pr = B.PR
            by = ("spEffectAtkPowerCorrectRate_byPoint", "spEffectAtkPowerCorrectRate_byRate",
                  "spEffectAtkPowerCorrectRate_byDmg")
            atk = {r["id"]: r for r in pr.rows(pr.param_bytes(m._files, "AtkParam_Pc"), list(by))[0]}
            occ = {r["id"]: r["atkOccurrenceSpEffectId"]
                   for r in pr.rows(pr.param_bytes(m._files, "SpEffectParam"), ["atkOccurrenceSpEffectId"])[0]}
            self._buff = (B, m, atk, occ)
        return self._buff

    def follow_damage(self, ctx, attack, pt, pre=None, flat=None, post=None, on=frozenset()):
        """PvP damage of one follow-up attack row (`r1_slots`' `attack`) on the RL150 defender, the
        way `er-builds-pvp.slot_hit` takes a buff: `pre[e]` scales the AR before the motion value,
        `flat[e]` is added after it, `post[e]` multiplies each element after defense. With none
        of them it is the slot's own `dmg`. The held weapons' residents (`held_rate`) join `pre`
        and `post`, on the plain hit as on the buffed one; `on` names the gear items whose
        trigger-gated rows are on for this hit (`proc_gates`)."""
        mv = {"physical": attack["mv_phys"], "magic": attack["mv_mag"], "fire": attack["mv_fire"],
              "lightning": attack["mv_light"], "holy": attack["mv_holy"]}
        held = self.held_rate(attack["atk_row"], ctx.two_handed, pt, on)
        if held:
            pre = {el: (pre or {}).get(el, 1.0) * held["pre"][el] for el in A.ELEMENTS}
            post = {el: (post or {}).get(el, 1.0) * held["post"][el] for el in A.ELEMENTS}
        w = self.t.reg.weapon[self.wid]
        hit = {el: (ctx.ar_by[el] * mv[el] / 100.0 * (pre or {}).get(el, 1.0) + (flat or {}).get(el, 0.0))
               * w.get(f"vsPlayerDmgCorrectRate_{A.VS_PLAYER[el]}", 1.0) for el in A.ELEMENTS}
        fid = self.t.atk_extra.get(attack["atk_row"], {}).get("finalDamageRateId", -1)
        fr = self.t.final_rate.get(fid) if fid >= 0 else None
        by = OPT.DEF.damage(hit, 100.0, self.defender, pt, fr)["by_type"]
        total = sum(v * (post or {}).get(el, 1.0) for el, v in by.items())
        if 0.0 < total < 1.0:
            total = math.ceil(total)
        return total * max(1, attack.get("own_sweep_hits") or 1)

    def buff_gain(self, sid, prof, two, ctx, first_hits, rep, end_s, chain=()):
        """What skill `sid`'s buff adds on this carrier (`BUFF_MODEL`), or None when the skill puts
        no buff on its user.

        `first_hits` are the `r1_slots` entries the row's own clock already holds after the buff
        is on (a utility row's follow-up, a quick weapon's string R1s; none for a cast scored
        alone), `rep` the next attack when the clock holds none (the follow-up, else R1 #1),
        `end_s` the end of the row's clock in seconds from cast start, and `chain` the weapon's
        R1 slots in order. A next-hit row covers the first of `first_hits`, or one `rep` hit when
        there is none and its duration outlasts `end_s`. A timed row covers every one of
        `first_hits` plus the R1 chain's buffed damage per second over the rest of the
        engagement window, min(duration, `BUFF_WINDOW_S`) - `end_s`. The cast's own hits are not
        counted here: `er-mechanics-ashes.cast_buff` puts the rows live at each of their frames
        into the cast's damage (Sacred Blade's swing after its 821, Rancor Slash's under 20000871).

        Returns {`rows` (SpEffects that change a hit, after the hand gate), `kind` ("next hit" /
        "timed", None when no row changes a hit), `duration_s`, `hits` covered inside the clock,
        `window_s` chain seconds covered after it, `per_hit` HP added to `rep`, `mult` buffed /
        plain `rep`, `added` HP over everything covered, `status_hp` the build-up its
        `atkOccurrenceSpEffectId` rows add, as HP}."""
        roots = [s["id"] for s in A.skill_buffs(self.t, prof) if s.get("effect") == "buff"]
        if not roots:
            return None
        B, m, atk_by, occ = self.buff_tables()
        groups = {}
        # `Buffs.skill_rows` keeps the rows that change a hit; a row whose only effect is an
        # `atkOccurrenceSpEffectId` (Chilling Mist's 826 -> 880, frost 60 on whoever is hit) is
        # kept too. The buff row's own `freezeAttackPower` 30 builds nothing: the hit path
        # dispatches on `stateInfo` (`er-mechanics-status.row_status`), and 826 is 152.
        # A short row another row of the closure keeps re-applying lives as long as that keeper
        # (`Buffs.kept_on`): Flare, O Serpent's +90 fire 20000852 (0.1 s) is cycled every 0.05 s by
        # its 30 s 20000851, so it is a 30 s timed row, not a refreshed one.
        closure = list(dict.fromkeys(i for r in roots for i, _ in m._closure([r])))
        kept, keep_map = m.kept_on(closure), m.keepers(closure)
        for i in closure:
            if not (m.relevant(i) or occ.get(i, -1) > 0):
                continue
            row = m.sp[i]
            d = kept.get(i, row["effectEndurance"])
            if row["throwAttackParamChange"]:
                continue
            if m.one_hit(i):
                groups.setdefault(("next hit", d), []).append(i)
            elif d < 0 or d >= B.REFRESHED_ROW_S:
                groups.setdefault(("timed", d), []).append(i)
        horizon_mean = sum(B.FIGHT_SECONDS) / len(B.FIGHT_SECONDS)
        ST, st, _ = self.status_tables()
        ws = ST.weapon_status(st, self.weapon, self.affinity, self.level, self.eff_stats(), two)
        ratio = [None]
        build, first, best = {}, {}, None
        out = {"model": BUFF_MODEL, "rows": [], "kind": None, "duration_s": 0.0, "hits": 0.0, "window_s": 0.0,
               "per_hit": 0.0, "added": 0.0, "status_hp": {}, "mult": 1.0}

        def gain(ids, slot, on=frozenset()):
            """(HP the rows add to one `slot` hit, the rows that passed the hand gate, the
            build-up they add {status: amount}, the slot's plain damage), with the gear items
            `on` names turned on for it (`proc_gates`)."""
            attack = slot["attack"]
            pt = A.phys_type(self.t, self.wid, attack["atk_row"])
            by = atk_by.get(attack["atk_row"], {})
            c = m.attack_context(ids, pvp=True, phys_type=pt, two_handed=two,
                                 by_point=by.get("spEffectAtkPowerCorrectRate_byPoint", 100),
                                 by_rate=by.get("spEffectAtkPowerCorrectRate_byRate", 100),
                                 by_dmg=by.get("spEffectAtkPowerCorrectRate_byDmg", 100))
            used = [i for i, _ in c["entries"]]
            plain = self.follow_damage(ctx, attack, pt, on=on)
            if not used:
                return 0.0, used, {}, plain        # the hand gate refused it (the left-hand twin)
            pre = dict(c["ar_rate"])
            if any(c["stats"].values()) or any(c["rate_points"].values()):
                if ratio[0] is None:
                    ratio[0] = B.ar_stat_ratio(self.weapon, self.affinity, self.level, self.eff_stats(), two,
                                               self.art)
                sr = ratio[0](c["stats"], c["rate_points"])
                pre = {e: v * sr.get(e, 1.0) for e, v in pre.items()}
            post = {e: c["pvp_rate"][e] * c["atk_rate"][e] for e in A.ELEMENTS}
            add = self.follow_damage(ctx, attack, pt, pre, c["flat_add"], post, on) - plain
            status = {}
            for i in used:
                o = occ.get(i, -1)
                got = ST._row_amount(st, ws, o, st.atk.get(attack["atk_row"]), False, 1.0, None) if o > 0 else None
                if got:
                    status[got[0]] = status.get(got[0], 0) + got[1] * max(1, attack.get("own_sweep_hits") or 1)
                    first.setdefault(got[0], o)
            return add, used, status, plain

        # The R1 chain a timed buff covers after the row's clock: the k of R1 #1..#k with the best
        # damage per second from frame 0 to the last R1's roll cancel (`Table.string`).
        sc = self.string(0.0, chain, 0.0, 0.0) if chain else None
        run = list(chain[:sc[1]]) if sc else [rep]
        run_s = (sc[3] if sc else rep["roll"] or rep["hit"]) / FPS
        for (kind, d), ids in sorted(groups.items()):
            horizon = d if d >= 0 else horizon_mean
            window_s = max(0.0, min(horizon, BUFF_WINDOW_S) - end_s) if kind == "timed" else 0.0
            if kind == "next hit":
                covered = first_hits[:1] if first_hits else ([rep] if horizon > end_s else [])
                weights = [1.0] * len(covered)
            else:
                covered = list(first_hits) + run
                weights = [1.0] * len(first_hits) + [window_s / run_s if run_s else 0.0] * len(run)
            special = next((HEAVY_SPECIAL_SPEFFECTS[i] for i in ids if i in HEAVY_SPECIAL_SPEFFECTS), None)
            sp = self.special_r2(special, two) if kind == "timed" and special is not None and sc else {}
            if sp:
                # The window's R1 chain is weighed as a whole instead, against the R2 string the
                # buff swaps in (`BUFF_MODEL` buff-v3).
                covered, weights = covered[:len(first_hits)], weights[:len(first_hits)]
            added = 0.0
            for slot, w in zip(covered, weights):
                if w:
                    add, _, status, _ = gain(ids, slot)
                    added += add * w
                    for k, v in status.items():
                        build[k] = build.get(k, 0) + v * w
            spec_out = None
            if sp:
                hits, wins, t = [], [], 0.0
                for s in run:
                    hits.append((t + s["hit"], s["attack"]))
                    wins += ha_windows(s["attack"], t)
                    t += s["r1"] or 0.0
                cache = {}

                def hp(attack, buffed=True, on=frozenset()):
                    k = (attack["atk_row"], buffed, on)
                    if k not in cache:
                        a, _, _, p = gain(ids, {"attack": attack}, on)
                        cache[k] = p + a if buffed else p
                    return cache[k]

                def plain_hp(attack, on=frozenset()):
                    return hp(attack, False, on)

                plain_r1 = self.chain_rate(hits, sc[3], wins, plain_hp, two)
                plain_r2 = self.special_string(self.special_r2(None, two), plain_hp, two)
                buffed_r1 = self.chain_rate(hits, sc[3], wins, hp, two)
                r2 = self.special_string(sp, hp, two)
                # Without the buff the window plays the better of the plain R1 chain and the plain
                # R2, with it the better of the buffed R1 chain and the swapped-in R2; a string
                # that nets less than nothing is not thrown (`INFERRED`), so each side is at least 0.
                base = max(0.0, plain_r1, plain_r2[0] if plain_r2 else 0.0)
                top = max(0.0, buffed_r1, r2[0] if r2 else 0.0)
                added += window_s * max(0.0, top - base)
                spec_out = {"type": special, "r2": r2[1] if r2 else None, "r2_end": r2[2] if r2 else None,
                            "r2_rate": round(r2[0], 1) if r2 else None, "r1_rate": round(buffed_r1, 1),
                            "plain_rate": round(plain_r1, 1),
                            "plain_r2_rate": round(plain_r2[0], 1) if plain_r2 else None,
                            "netted": self.chain_net is not None,
                            "window": "R2" if r2 and r2[0] > buffed_r1 else "R1",
                            # The same strings in game terms (`string_hp`): one string's HP, the
                            # engagement window's, its first bleed proc and the HP after it.
                            "r2_hp": self.string_hp(r2[3], r2[2], r2[4], hp, two) if r2 else None,
                            "plain_r2_hp": (self.string_hp(plain_r2[3], plain_r2[2], plain_r2[4], plain_hp, two)
                                            if plain_r2 else None)}
            rep_add, used, _, plain = gain(ids, rep)
            if not used:
                continue
            out["rows"] += used
            # `kind` .. `mult` describe the group that adds the most (one group on every buff ash
            # in the 1.17.1 regulation: the rows of one skill share a duration).
            if best is None or added > best:
                best = added
                out.update(kind=kind, duration_s=d, hits=round(sum(weights[:len(first_hits)]) if kind == "timed"
                                                                 else sum(weights), 2),
                           window_s=round(window_s, 2), per_hit=round(rep_add, 1),
                           mult=round((plain + rep_add) / plain, 4) if plain else 1.0)
                if spec_out:
                    out["special"] = spec_out
            out["added"] += added
        out["added"] = round(out["added"], 1)
        # The rows that keep a counted row on (`Buffs.kept_on`), down every level: a caller that
        # asks which slot a buff needs reads these too, since a row dies with its keeper (Sacred
        # Order's 1849 is `spCategory` 20, its keeper 1841 is 162, the grease's slot).
        held, todo = [], [i for i in out["rows"] if i in kept]
        while todo:
            for p in keep_map.get(todo.pop(), ()):
                if p not in held:
                    held.append(p)
                    todo.append(p)
        out["keepers"] = held
        out["status_hp"] = self.buildup_hp(ws, build, first) if build else {}
        return out

    def _armor(self, names, field="toughnessCorrectRate"):
        names = set(names)
        rows = S.OPT.AR.EPR.rows(S.OPT.AR.EPR.param_bytes(S.OPT.AR.EPR.load(None), "EquipParamProtector"),
                                 None, strict=False)[0]
        row_names = S.OPT.AR.EPR.row_names("EquipParamProtector")
        found = {}
        for r in rows:
            n = row_names.get(r["id"])
            if n in names and n not in found:
                found[n] = r[field]
        missing = names - set(found)
        if missing:
            raise SystemExit(f"armor not found: {sorted(missing)}")
        return sum(found.values())

    def equip_weight(self):
        """The equipped weight Blue Dancer Charm reads (`er-mechanics-talismans.blue_dancer_factor`:
        weapons, armor and talismans, absolute): the armor the table is read on (`--armor`), the
        armor gear, the carrier and `left`, and the talismans in `gear` (`EquipParamWeapon` /
        `EquipParamProtector` / `EquipParamAccessory` weight). The weapons in the other four
        slots are not known here and count 0, so a kit that carries them weighs more."""
        TL, tt = self.talisman_tables()
        if getattr(self, "_armor_weight", None) is None:
            self._armor_weight = {}
        key = tuple(sorted(self.armor_names + [n for k, n in self.gear if k == "armor"]))
        if key not in self._armor_weight:
            self._armor_weight[key] = self._armor(set(key), "weight")
        w = self._armor_weight[key]
        for wid in (self.wid, self.left):
            if wid is not None:
                w += float(self.art.weapons.get(wid, {}).get("weight", 0.0) or 0.0)
        return w + sum(tt.get(n).weight for k, n in self.gear if k == "talisman" and tt.get(n))

    def travel(self, root):
        if root not in self._travel:
            bt = A.bullet_tree(self.t, root)
            tree = A.fly_tree(self.t, bt) if bt else None
            if not tree:
                self._travel[root] = 0.0
            else:
                o = tree[0][1][0]
                self._travel[root] = max((math.dist(p, o) for n, pa, _, _ in tree
                                          if A._bullet_damages_self(n) for p in pa), default=0.0)
        return self._travel[root]

    def reach(self, root):
        """(min, max) horizontal distance from the player, in metres, over which a damaging bullet
        of this tree can touch a target: its path in `fly_tree`'s player-relative frame, widened by
        the larger of `hitRadius` and `hitRadiusMax`."""
        bt = A.bullet_tree(self.t, root)
        tree = A.fly_tree(self.t, bt) if bt else None
        lo, hi = math.inf, 0.0
        for n, path, _, _ in tree or ():
            if not A._bullet_damages_self(n):
                continue
            r = self.t.bullet.get(n["bullet"], {})
            rad = max(r.get("hitRadius", 0.0), r.get("hitRadiusMax", 0.0))
            for x, _, z in path:
                d = math.hypot(x, z)
                lo, hi = min(lo, max(0.0, d - rad)), max(hi, d + rad)
        return (lo, hi) if hi else None

    def melee_reach(self, sid, hits):
        """(world reach, root motion to that hit, effective arc, blade swept volume) for the cast's
        blade hits, from `er-mechanics-reach.skill_reach`. Reach and root motion (m) and arc (deg)
        are those of the farthest-reaching hit: forward distance of its farthest hit point from
        where the cast started, so a lunge or step is included. The volume (m^3,
        `blade_swept_volume_m3`) is summed over the cast's animations; one animation's row already
        covers every hit window in it, so within an animation the largest is kept rather than one
        per judge. None without a posed hit."""
        _, reach_mod, _ = A._pose()
        cat = A.SKILL_TAE_BASE + self.t.arts[sid]["swordArtsTypeNew"]
        best, volume = None, {}
        for anim, judge in {(h["anim"], h["judge"]) for h in hits if h["kind"] == "melee"}:
            row = reach_mod.skill_reach(self.wid, cat, anim, judge)
            if row and row.get("blade_swept_volume_m3") is not None:
                volume[anim] = max(volume.get(anim, 0.0), row["blade_swept_volume_m3"])
            if row and row.get("world_reach_m") is not None and (best is None or row["world_reach_m"] > best[0]):
                best = (round(row["world_reach_m"], 1), round(row.get("root_motion_to_hit_m") or 0.0, 1),
                        row.get("coverage_arc_eff_deg"))
        return best + (round(sum(volume.values()), 3) if volume else None,) if best else None

    def contexts(self, two):
        eff = self.eff_stats()
        st = {k: eff[k] for k in S.DAMAGE_STATS}
        return (A.WeaponContext(self.weapon, self.affinity, stats=st, two_handed=two, ar_tables=self.art),
                A.WeaponContext(self.weapon, self.affinity, level=0, stats=st, two_handed=two,
                                ar_tables=self.art))

    @staticmethod
    def sources(ctx, ctx0, h):
        out = dict.fromkeys(SOURCES, 0.0)
        for el in A.ELEMENTS:
            terms = S.stat_terms(ctx, el, h["element_correct_override"], h["disable_2h"])
            if not h["from_weapon"]:
                a = h["attack"].get(el, 0.0)
                if not a:
                    continue
                if terms is None:
                    out["fixed"] += a
                    continue
                b = a / (1 + sum(terms.values()))
                out["fixed"] += b
                for s, v in terms.items():
                    out[s] += b * v
                continue
            part = ctx.base_by[el] * h["mv"].get(el, 0) / 100 + h["flat"].get(el, 0.0) * ctx.base_atk_rate
            part0 = ctx0.base_by[el] * h["mv"].get(el, 0) / 100 + h["flat"].get(el, 0.0) * ctx0.base_atk_rate
            if terms is None:
                m = ctx.multiplier(el, h["element_correct_override"], h["disable_2h"])
                out["fixed"] += part0 * m
                out["weapon level"] += (part - part0) * m
                continue
            out["fixed"] += part0
            out["weapon level"] += part - part0
            for s, v in terms.items():
                out[s] += part * v
        return out

    def hyperarmor(self, sid, two=False, stance=None):
        p = A.skill_profile(self.t, sid, self.wid, self.level, two, stance)
        an = p["anims"]
        key = A.main_anim(p)
        ha = [e for e in an.get(key, an.get(str(key), [])) if e["kind"] == "hyperarmor"]
        if not ha:
            return None
        e = min(ha, key=lambda e: e["frames"][0])
        tr = self.t.reg.toughness[e["toughness_row"]]
        weapon_term = (tr["correctionRate"] * self.t.reg.weapon[self.wid]["toughnessCorrectRate"]
                       if e["weapon_term"] in (1, 2) else 0.0)
        menu = 1000 * (self.armor * tr["proCorrectionRate"] + weapon_term)
        poise = menu / (BULL_GOAT_CUT if self.bull_goat else 1.0) / e["pvp_poise_damage_taken"]
        lead = A.lead_in(self.t, sid, p)
        return {"start": A.lead_in_ha_start(p, e["frames"][0] + lead) if lead else e["frames"][0],
                "end": max(h["frames"][1] for h in ha) + lead, "poise": round(poise)}

    def rows(self, grips, only=None):
        """The table's rows for this weapon, affinity and stats; `only` (SwordArtsParam ids)
        scores just those skills, which `er-mechanics-ash-stats.py --conflict` uses to re-score
        one ash at other stats."""
        out = []
        for two in grips:
            need = OPT.requirements(self.art, self.weapon, self.affinity, self.level, two)
            if not all(self.stats[k] >= need[k] for k in self.stats):
                continue
            ctx, ctx0 = self.contexts(two)
            slots = self.r1_slots(two, ctx)
            r1_1 = next((s for s in slots if s["slot"] == "r1_1"), None)
            quick = bool(r1_1 and r1_1["r1"] is not None and r1_1["r1"] <= QUICK_R1_CANCEL)
            # A weapon that takes no ashes of war (`gemMountType` 0) is swept with its own skill; the
            # unique and unobtainable rules are about mounting a gem onto some other weapon.
            fixed = self.fixed_skill()
            for sid in A.mountable_skills(self.t, self.wid, AR.AFFINITIES.index(self.affinity), self.level):
                if only is not None and sid not in only:
                    continue
                name = self.t.arts_name(sid)
                if name in self.blacklist or (not fixed and (self.classes.get(sid, 0) < 2
                                                             or sid not in self.obtainable)):
                    continue
                # A stance skill is swept once per button its stance hands over on (Unsheathe's
                # R1 slash 040060 and R2 slash 040070), each with the stance entry in front
                # (`A.lead_in`), one row per button (`variant`, `stance`): the player picks the
                # button at cast time, so the loadout values the ash on both
                # (`er-mechanics-combo-loadout.merge_stance_buttons`).
                stances = A.skill_profile(self.t, sid, self.wid, self.level, two)["stance_buttons"] or [None]
                for stance in stances:
                    sc = S.AshScorer(self.lev, self.weapon, self.affinity, sid, two, self.defender, None, stance)
                    hits = sc.hits(self.stats)
                    prof = A.skill_profile(self.t, sid, self.wid, self.level, two, stance)
                    clip = self.gates(sid, prof)
                    gate = clip["gates"]["r1"] if clip else None
                    if A.untimed_hits(prof, hits):
                        self.untimed[name] += 1
                        continue
                    # Frames are cast-relative: a cast that plays a clip before its opening
                    # (`A.lead_in`) adds it to the opening's hits and gate.
                    lead = A.lead_in(self.t, sid, prof)
                    if lead:
                        for h in hits:
                            h["frame"] = round(h["frame"] + lead, 1)
                        gate = round(gate + lead, 1) if gate is not None else None
                    if not hits:
                        # A step or buff: scored by the follow-up out of it (`FOLLOW_UP_SLOTS`).
                        if gate is None:
                            continue
                        step = self.t.arts[sid]["swordArtsTypeNew"] in ROLLING_ARTS
                        allowed = STEP_FOLLOW_UP_SLOTS if step else FOLLOW_UP_SLOTS
                        fu = [s for s in slots if s["slot"] in allowed and s["roll"] is not None]
                        if not fu:
                            continue
                        f = min(fu, key=lambda s: s["hit"])
                        land, roll = round(gate + f["hit"], 1), round(gate + f["roll"], 1)
                        ha = self.hyperarmor(sid, two, stance)
                        out.append({"ash": name, "weapon": self.weapon, "affinity": self.affinity, "reach": None,
                                    "melee_reach": None, "grip": "2H" if two else "1H", "cat": "utility",
                                    "dmg": round(f["dmg"]), "dps": round(f["dmg"] / (roll / FPS)),
                                    "first": land, "last": roll, "follow_up": f["slot"], "gate": gate,
                                    "ha": ha, "ha_r1s": int(ha["poise"] // LONGSWORD_R1_POISE) if ha else 0,
                                    "covers": False, "chain": prof["fp_cost"].get("R2", -1) != -1,
                                    "quick": quick, "score": round(f["dmg"] / (roll / FPS)), "area": 0.0,
                                    "string": None, "status_hp": self.status_hp(two, [], [f]), "contrib": {},
                                    **A.stance_row(prof)})
                        if lead:
                            out[-1]["lead"] = lead
                        # What the cast takes from its user (Seppuku, Assassin's Gambit).
                        hp, ids, why = self.hp_cost(sid, two, stance)
                        apply_hp_cost(out[-1], hp, self.max_hp, ids, why)
                        # A buff adds what it buffs on this carrier (`BUFF_MODEL`).
                        if not step:
                            apply_buff(out[-1], self.buff_gain(sid, prof, two, ctx, *buff_hits(out[-1], slots)))
                        if not pvp_utility(name, self.t.arts[sid]["swordArtsTypeNew"], out[-1].get("buff")):
                            out.pop()
                        elif name in CAMOUFLAGE_SKILLS:
                            out[-1]["hidden_beyond_m"] = camouflage_m(CAMOUFLAGE_SKILLS[name])
                        continue
                    self.pvp_damage(hits, two)
                    bullets = [h for h in hits if h["kind"] == "bullet"]
                    if name in MELEE_BULLET:
                        cat, scored = "melee bullet", hits
                    elif not bullets:
                        cat, scored = "non-bullet", hits
                    else:
                        scored = [h for h in bullets if self.travel(h["root_bullet"]) > MIN_TRAVEL_M]
                        cat = "bullet"
                        if not scored:
                            # Bullets that never leave the blade's reach make a melee cast, scored on
                            # every hit: Romina's Purification's blooms travel 1.03 m beside its two
                            # swings, and dropping the cast left Poleblade of the Bud with no row.
                            if not any(h["kind"] == "melee" for h in hits):
                                continue
                            cat, scored = "non-bullet", hits
                    dmg = self.pvp_damage(scored, two)
                    self.pvp_damage(hits, two)
                    first, last = min(h["frame"] for h in scored), max(h["frame"] for h in scored)
                    contrib = {}
                    for h in hits:
                        if h["kind"] == "bullet" and cat == "bullet" and h not in scored:
                            continue
                        src = self.sources(ctx, ctx0, h)
                        atk = sum(src.values())
                        g = contrib.setdefault("bullet" if h["kind"] == "bullet" else "blade", dict.fromkeys(SOURCES, 0.0))
                        for k, v in src.items():
                            g[k] += h["pvp_damage_total"] * v / atk if atk else 0.0
                    ha = self.hyperarmor(sid, two, stance)
                    spans =[r for r in (self.reach(root) for root in {h["root_bullet"] for h in scored
                                                                       if h["kind"] == "bullet"}) if r]
                    reach = (round(min(r[0] for r in spans), 1), round(max(r[1] for r in spans), 1)) if spans else None
                    mr = self.melee_reach(sid, hits)
                    dps = round(dmg / (last / FPS)) if last else round(dmg)
                    # The string counts every hit of the cast, the blade too: it all lands in a string.
                    all_dmg = sum(h["pvp_damage_total"] for h in hits)
                    all_last = max(h["frame"] for h in hits)
                    # An R1 pressed before the cast's last hit would cut it off (a held skill's loop
                    # opens R1 at frame 0), so the string starts no earlier than that hit.
                    st = self.string(max(gate, all_last), slots, all_dmg, all_last) if gate is not None else None
                    used = []
                    if st:
                        used = [s for s in slots if s["slot"] in R1_SLOTS][:st[1]]
                    out.append({"ash": name, "weapon": self.weapon, "affinity": self.affinity, "reach": reach,
                                "melee_reach": mr if cat != "bullet" else None, "grip": "2H" if two else "1H",
                                "cat": cat, "dmg": round(dmg), "dps": dps, "first": first, "last": last,
                                "ha": ha, "ha_r1s": int(ha["poise"] // LONGSWORD_R1_POISE) if ha else 0,
                                "covers": bool(ha) and ha["start"] <= first and ha["end"] >= last,
                                "chain": prof["fp_cost"].get("R2", -1) != -1, "gate": gate, "quick": quick,
                                "string": ({"dps": round(st[0]), "r1s": st[1], "dmg": round(st[2]), "end": st[3]}
                                           if st else None),
                                "score": round(st[0]) if quick and st else dps,
                                "area": self.area(hits, scored, cat, mr),
                                "status_hp": self.status_hp(two, hits, used),
                                "contrib": {g: {k: round(v) for k, v in d.items()} for g, d in contrib.items()},
                                **A.stance_row(prof)})
                    if lead:
                        out[-1]["lead"] = lead
                    # What the cast takes from its user (Bloody Slash, Blood Blade), off its clock.
                    hp, ids, why = self.hp_cost(sid, two, stance)
                    apply_hp_cost(out[-1], hp, self.max_hp, ids, why)
                    # A damaging ash that also buffs its user (Cragblade) adds what the buff adds to
                    # the hits after the cast (`BUFF_MODEL`).
                    bh = buff_hits(out[-1], slots)
                    if bh:
                        apply_buff(out[-1], self.buff_gain(sid, prof, two, ctx, *bh))
        return out


#: Status affinities swept for a weapon that already carries a status (user, 2026-10-08: extra or
#: matching statuses on a status weapon).
STATUS_AFFINITIES = ("Blood", "Cold", "Poison")
#: Waves of Darkness is also swept on Cold (user). The frost lands through its two swings
#: (AtkParam 300000810 / 300000811, scale 100 / 50) and the zero-damage AtkParam 0 carriers at the
#: impact point; the waves themselves (30000812) are scale 0 and build none (`hit_buildup`).
COLD_ASH_AFFINITY = ("Waves of Darkness", "Cold")


def variants(tab, weapon):
    """Extra affinities to sweep for `weapon`: the status ones when it has an innate status, and
    Cold when it can mount Waves of Darkness."""
    ST, st, _ = tab.status_tables()
    out = []
    try:
        if ST.weapon_status(st, weapon, "Standard", 0)["sources"]:
            out += list(STATUS_AFFINITIES)
    except SystemExit:
        return out
    wid = tab.t.find_weapon(weapon)
    waves = tab.t.find_arts(COLD_ASH_AFFINITY[0])
    cold = AR.AFFINITIES.index(COLD_ASH_AFFINITY[1])
    level = tab.art.max_level(tab.t.reg.weapon[wid]["reinforceTypeId"])
    if COLD_ASH_AFFINITY[1] not in out and waves in A.mountable_skills(tab.t, wid, cold, level):
        out.append(COLD_ASH_AFFINITY[1])
    return out


def families():
    return tomllib.loads(PREFERENCES.read_text()).get("family", [])


def drop_superseded(rows, multi):
    """Rows with only one member of each `data/ash-preferences.toml` family: the one whose first
    hit comes soonest, a tie going to the one that chains. Decided per weapon, or over all rows
    when `multi` (each ash judged by its earliest first hit anywhere). Returns the rows and
    {dropped ash: kept ash}."""
    dropped = {}
    scopes = [None] if multi else sorted({x["weapon"] for x in rows})
    for scope in scopes:
        mine = [x for x in rows if scope is None or x["weapon"] == scope]
        for fam in families():
            present = {}
            for x in mine:
                if x["ash"] in fam["members"]:
                    key = (x["first"], not x.get("chain"))
                    present[x["ash"]] = min(present.get(x["ash"], key), key)
            if len(present) > 1:
                keep = min(present, key=present.get)
                for ash in present:
                    if ash != keep:
                        dropped[(scope, ash)] = keep
    kept = [x for x in rows if (None if multi else x["weapon"], x["ash"]) not in dropped]
    return kept, {ash: keep for (_, ash), keep in dropped.items()}


def render(rows, title, subtitle, blacklist, dropped):
    multi = len({x["weapon"] for x in rows}) > 1
    H = (["ash", "bullet reach min / max (m)", "grip", "damage / s to last hit", "damage", "first hit", "last hit", "HA start", "HA end",
          "HA poise", "longsword R1s absorbed", "HA covers every hit"]
         + [f"bullet: {LABEL[s]}" for s in SOURCES] + [f"blade: {LABEL[s]}" for s in SOURCES])
    nb = 12

    def cls(i):
        return " bu" if nb <= i < nb + len(SOURCES) else " bd" if i >= nb + len(SOURCES) else ""

    def cells(x):
        ha = x["ha"] or {}
        bu, bd = x["contrib"].get("bullet", {}), x["contrib"].get("blade", {})
        bullet = f"{x['reach'][0]} / {x['reach'][1]}" if x.get("reach") else ""
        blade = (f"{x['melee_reach'][0]} ({x['melee_reach'][1]} from movement)"
                 if x.get("melee_reach") else "")
        reach = {"bullet": bullet, "non-bullet": blade,
                 "melee bullet": "; ".join(p for p in (blade and f"blade {blade}", bullet and f"bullet {bullet}")
                                           if p), "utility": ""}[x["cat"]]
        name = f"<b>{html.escape(x['ash'])}</b>"
        if x.get("variant"):
            name += f" <small>{html.escape(x['variant'])}</small>"
        if multi:
            name += f"<br><small>{html.escape(x['weapon'])}</small>"
        return ([name, reach, x["grip"], x["dps"], x["dmg"], x["first"], x["last"],
                 ha.get("start", ""), ha.get("end", ""), ha.get("poise", ""), x["ha_r1s"] if ha else "",
                 "yes" if x["covers"] else ""]
                + [bu.get(s) or "" for s in SOURCES] + [bd.get(s) or "" for s in SOURCES])

    def tr(v, pre=""):
        return "<tr>" + pre + "".join(f"<td class='{'' if i in (0, 2) else 'n'}{cls(i)}'>{c}</td>"
                                      for i, c in enumerate(v)) + "</tr>"

    def hdr(pre="", reach="reach (m)"):
        return "<tr>" + pre + "".join(f"<th class='{cls(i)}'>{reach if i == 1 else h}</th>"
                                      for i, h in enumerate(H)) + "</tr>"

    def ranked(c):
        r = sorted((x for x in rows if x["cat"] == c), key=lambda x: -x["dps"])
        if multi:
            seen = set()
            r = [x for x in r if not (x["ash"] in seen or seen.add(x["ash"]))]
        return r

    out = [f"<html><head><meta charset=utf-8><title>{html.escape(title)}</title><style>"
           "body{font-family:sans-serif;margin:24px}table{border-collapse:collapse;margin-bottom:24px}"
           "td,th{border:1px solid #888;padding:4px 8px}th{background:#ddd}td.n{text-align:right}"
           "th.bu{background:#cde}td.bu{background:#eef4ff}th.bd{background:#edc}td.bd{background:#fff4ec}"
           "</style></head><body>",
           f"<h2>{html.escape(title)}</h2><p>{html.escape(subtitle)}</p>",
           "<p>Ranked by damage per second to the last scored frame (30 fps). Contribution columns split each "
           "hit group's PvP damage by source: <b>fixed</b> = the attack at +0 before stat scaling, <b>weapon "
           "level</b> = what the upgrade adds to it, each stat = its share of the scaling. Blue = bullet hits, "
           "orange = blade hits; for bullet-category ashes the blade columns are shown but not counted. HA poise "
           "is effective PvP hyperarmor; a longsword 1H R1 deals 110.</p>",
           "<table>" + hdr("<th>variation</th>")]
    for c, label in CATEGORIES.items():
        r = ranked(c)
        if r:
            out.append(tr(cells(r[0]), f"<td>{label}</td>"))
    out.append("</table><h3>Every ash, by category</h3>")
    for c, label in CATEGORIES.items():
        out.append(f"<h4>{label}</h4><table>" + hdr(reach=REACH_HEADER[c]))
        out += [tr(cells(x)) for x in ranked(c)]
        out.append("</table>")
    out.append("<h3>Look-alike ashes hidden</h3><p>One per family in data/ash-preferences.toml: the one that "
               "hits first, a tie going to the one that chains.</p><table><tr><th>hidden</th><th>shown instead</th>"
               "</tr>" + "".join(f"<tr><td>{html.escape(k)}</td><td>{html.escape(v)}</td></tr>"
                                 for k, v in sorted(dropped.items())) + "</table>")
    out.append("<h3>Blacklisted</h3><table><tr><th>ash</th><th>reason</th></tr>"
               + "".join(f"<tr><td>{html.escape(k)}</td><td>{html.escape(v)}</td></tr>" for k, v in blacklist.items())
               + "</table><p>Unique and unobtainable ashes also excluded. Bullet frames are spawn frames; flight "
               "time is not counted.</p></body></html>")
    return "\n".join(out)


def selftest() -> int:
    """Status per hit on Cold Great Stars Waves of Darkness (1.17.1 regulation)."""
    tab = Table("Great Stars", "Cold", {"str": 30, "dex": 15, "int": 10, "fth": 10, "arc": 10},
                ["Verdigris Armor"], True)
    _, st, _ = tab.status_tables()
    ws = _status_mod().weapon_status(st, tab.weapon, tab.affinity, tab.level, tab.stats, True)
    fails = []

    def check(label, got, want):
        ok = got == want
        print(f"{'ok' if ok else 'FAIL'}  {label}: {got} (want {want})")
        if not ok:
            fails.append(label)

    srcs = {s["speffect"]: s for s in ws["sources"]}
    check("Cold Great Stars weapon rows", sorted(srcs), [6401, 107625])
    # 107600 + reinforce 925 spEffectId2 25 = frost 127; 6401 bleed 50; both PvP rate 1.0.
    frost, bleed = 127, 50
    wave = tab.hit_buildup(st, ws, 30000812, 2811)[0]
    check("wave 2811 (AtkParam 30000812, scale 0): frost", wave.get("frost", 0), 0)
    check("wave 2811: bleed", wave.get("bleed", 0), 0)
    check("swing 300000810 (scale 100): frost", tab.hit_buildup(st, ws, 300000810)[0].get("frost"), frost)
    check("swing 300000811 (scale 50): frost", tab.hit_buildup(st, ws, 300000811)[0].get("frost"), 63)
    check("swing 300000810: bleed", tab.hit_buildup(st, ws, 300000810)[0].get("bleed"), bleed)
    check("carrier 2810 (AtkParam 0, scale 100): frost", tab.hit_buildup(st, ws, 0, 2810)[0].get("frost"), frost)
    # A skill bullet's own row sits in slots 0..4 from the Bullet row, without the scale.
    hoar = next(b for b, r in sorted(tab.t.bullet.items()) if r["spEffectId0"] == 1800)
    hb = tab.hit_buildup(st, ws, tab.t.bullet[hoar]["atkId_Bullet"], hoar)[0]
    check(f"Hoarfrost bullet {hoar} own frost 1800 (+ weapon frost at scale 0)", hb.get("frost"), 70)
    buff_selftest(check)
    check("camouflage_m: Gambit 1767 hides past 17 m, Unseen Form 1467000 at any distance, its cost row 1765 none",
          [camouflage_m((1767,)), camouflage_m((1467000,)), camouflage_m((1765,))], [17.0, 0.0, None])
    # Wild Strikes plays a610_040050 (32 frames, hyperarmor from f10) before its loop 040051.
    ws_sid = tab.t.find_arts("Wild Strikes")
    ws_prof = A.skill_profile(tab.t, ws_sid, tab.wid, tab.level, False)
    check("Wild Strikes lead-in", A.lead_in(tab.t, ws_sid, ws_prof), 32.0)
    check("Wild Strikes hyperarmor start", tab.hyperarmor(ws_sid)["start"], 10)
    check("Sword Dance lead-in", A.lead_in(tab.t, tab.t.find_arts("Sword Dance"),
                                           A.skill_profile(tab.t, tab.t.find_arts("Sword Dance"), tab.wid,
                                                           tab.level, False)), 0.0)
    # Unsheathe is L2 into 040050, then R1 (cancel f8) -> 040060 hitting at clip f13, or R2
    # (cancel f6) -> 040070 hitting at f15. Both are swept, one row per button.
    tab.set_weapon("Uchigatana", "Keen")
    keep = tab.blacklist
    tab.blacklist = {tab.t.arts_name(s) for s in tab.t.arts} - {"Unsheathe"}
    un = [x for x in tab.rows([False]) if x["ash"] == "Unsheathe"]
    tab.blacklist = keep
    want = {"stance R1 040060": ("r1", 8.0, 21.0), "stance R2 040070": ("r2", 6.0, 21.0)}
    check("Unsheathe sweep rows: one per button, each with its own lead-in and first hit (8 + 13 / 6 + 15)",
          sorted((x.get("variant"), (x.get("stance"), x.get("lead"), x["first"]) == want.get(x.get("variant")))
                 for x in un), [(v, True) for v in sorted(want)])
    hp_cost_selftest(tab, check)
    return 1 if fails else 0


def hp_cost_selftest(tab, check):
    """`apply_hp_cost` on a made-up row, then Bloody Slash and a no-cost ash on Keen Uchigatana."""
    x = {"cat": "non-bullet", "quick": False, "string": None, "dmg": 600, "dps": 300, "score": 300, "last": 60.0}
    apply_hp_cost(x, 150.0, 2000.0, [1763])
    check("apply_hp_cost: 150 HP off a 2 s cast clock is 75 a second off dps and score, dmg kept",
          (x["dps"], x["score"], x["dmg"], x["hp_cost"]["hp"]), (225, 225, 600, 150.0))
    unapply_hp_cost(x)
    check("unapply_hp_cost: the row is back to its plain clock", (x["dps"], x["score"], "hp_cost" in x), (300, 300, False))
    q = {"cat": "non-bullet", "quick": True, "dmg": 300, "dps": 300, "score": 400, "last": 30.0,
         "string": {"dps": 400, "r1s": 2, "dmg": 1200, "end": 90.0}}
    apply_hp_cost(q, 150.0, 2000.0)
    check("apply_hp_cost: a string-scored row pays on the string's 3 s clock",
          (q["score"], q["string"]["dps"], q["dps"]), (350, 350, 150))
    n = {"cat": "non-bullet", "quick": False, "string": None, "dmg": 600, "dps": 300, "score": 300, "last": 60.0}
    check("apply_hp_cost: a cast that takes nothing is unchanged", apply_hp_cost(n, 0.0, 2000.0), dict(n))
    tab.set_weapon("Uchigatana", "Keen")
    keep = tab.blacklist
    tab.blacklist = {tab.t.arts_name(s) for s in tab.t.arts} - {"Bloody Slash", "Double Slash"}
    tab.max_hp = 2000.0
    priced = {x["ash"]: x for x in tab.rows([False])}
    tab.price_hp = False
    plain = {x["ash"]: x for x in tab.rows([False])}
    tab.price_hp, tab.blacklist, tab.max_hp = True, keep, float(TARGET_HP)
    bs, bs0 = priced.get("Bloody Slash"), plain.get("Bloody Slash")
    clock = (bs["string"]["end"] if string_scored(bs0) else bs["last"]) / FPS if bs else 1.0
    check("Bloody Slash at 2000 max HP costs 5% + 50 = 150 HP (1763 at f15)",
          (bs or {}).get("hp_cost", {}).get("hp"), 150.0)
    check("Bloody Slash's score falls by its 150 HP over its own clock (within the row's rounding)",
          bool(bs) and abs((bs0["score"] - bs["score"]) - 150.0 / clock) <= 1.0, True)
    ds, ds0 = priced.get("Double Slash"), plain.get("Double Slash")
    check("Double Slash, which takes no HP, is unchanged", (ds or {}).get("score") == (ds0 or {}).get("score")
          and "hp_cost" not in (ds or {}) and ds is not None, True)


def buff_selftest(check):
    """`BUFF_MODEL` on Heavy Stone Club, one-handed, STR 80 (1.17.1 regulation)."""
    stats = {"str": 80, "dex": 20, "int": 7, "fth": 8, "arc": 9}
    tab = Table("Stone Club", "Heavy", stats, ["Verdigris Armor"], True)
    ctx, _ = tab.contexts(False)
    slots = tab.r1_slots(False, ctx)
    r1 = next(s for s in slots if s["slot"] == "r1_1")
    check("follow_damage with no buff is the slot's own damage", round(tab.follow_damage(
        ctx, r1["attack"], A.phys_type(tab.t, tab.wid, r1["attack"]["atk_row"])), 3), round(r1["dmg"], 3))
    check("BUFF_WINDOW_S is er-mechanics-buffs.ENGAGEMENT_SECONDS", BUFF_WINDOW_S, _buffs_mod().ENGAGEMENT_SECONDS)
    chain = [s for s in slots if s["slot"] in R1_SLOTS]

    def gain(ash, end_s=2.0, first=True):
        sid = tab.t.find_arts(ash)
        prof = A.skill_profile(tab.t, sid, tab.wid, tab.level, False)
        return tab.buff_gain(sid, prof, False, ctx, [r1] if first else [], r1, end_s, chain)
    d = gain("Determination")
    # 1691 atkPlayerDmgCorrectRate 1.3 after defense; the 0.75 critical-hit row 1694 is left out.
    check("Determination: next hit, x1.3 on the follow-up", (d["kind"], d["mult"], d["hits"]), ("next hit", 1.3, 1.0))
    check("Determination: right-hand row only (1694 is critical-only)", d["rows"], [1691])
    k = gain("Royal Knight's Resolve")
    check("Royal Knight's Resolve: x1.4, so 4/3 of Determination's added HP",
          round(k["added"] / d["added"], 3), round(0.4 / 0.3, 3))
    check("Royal Knight's Resolve, no follow-up and a 12 s clock: its 10 s cover no hit",
          gain("Royal Knight's Resolve", end_s=12.0, first=False)["hits"], 0.0)
    check("Royal Knight's Resolve, no follow-up and a 2 s clock: the next landed hit",
          gain("Royal Knight's Resolve", first=False)["hits"], 1.0)
    w = gain("War Cry")
    check("War Cry: timed 40 s, the follow-up plus the R1 chain for the window's last 3 s",
          (w["kind"], w["duration_s"], w["hits"], w["window_s"]), ("timed", 40.0, 1.0, BUFF_WINDOW_S - 2.0))
    run = chain[:tab.string(0.0, chain, 0.0, 0.0)[1]]
    check("War Cry: added = follow-up gain x (1 + chain HP / follow-up HP x 3 s / chain time), within 1%",
          abs(w["added"] / (w["per_hit"] * (1 + sum(s["dmg"] for s in run) / r1["dmg"] * 3.0
                                              / (tab.string(0.0, chain, 0.0, 0.0)[3] / FPS))) - 1) < 0.01, True)
    check("War Cry with the clock past the window: the follow-up only",
          gain("War Cry", end_s=6.0)["added"], gain("War Cry", end_s=6.0)["per_hit"])
    # physicsAttackPowerRate 1.075 on the AR plus changeStrengthPoint 5: more than 1.075 on a STR
    # 80 club's AR, less than 1.075 x the AR ratio of 5 more STR scaling points would allow at most.
    check("War Cry: the STR scaling-rate add counts (mult above the bare 1.075)", w["mult"] > 1.08, True)
    check("Barbaric Roar is War Cry's rows (1681 = 1811 fields)", gain("Barbaric Roar")["added"], w["added"])
    c = gain("Cragblade")
    check("Cragblade: timed 60 s, physicsAttackPowerRate 1.15", (c["kind"], c["duration_s"], c["rows"]),
          ("timed", 60.0, [1821]))
    s = gain("Seppuku")
    check("Seppuku: bleed from atkOccurrenceSpEffectId 1756", sorted(s["status_hp"]), ["bleed"])
    cm = gain("Chilling Mist")
    check("Chilling Mist: frost from 826's atkOccurrenceSpEffectId 880, no damage",
          (sorted(cm["status_hp"]), cm["added"]), (["frost"], 0.0))
    check("Golden Vow: x1.025 PvP", gain("Golden Vow")["mult"], 1.025)
    sid = tab.t.find_arts("Flame of the Redmanes")
    check("Flame of the Redmanes puts no buff on its user",
          tab.buff_gain(sid, A.skill_profile(tab.t, sid, tab.wid, tab.level, False), False, ctx, [r1], r1, 2.0), None)
    x = {"cat": "utility", "quick": False, "string": None, "dmg": 300, "dps": 150, "score": 150, "last": 60.0,
         "status_hp": {}}
    apply_buff(x, {"added": 90.0, "status_hp": {}})
    check("apply_buff: added HP over the 2 s clock joins score", (x["score"], x["dmg"], x["buff"]["share"]),
          (195, 300, round(45 / 195, 4)))
    unapply_buff(x)
    check("unapply_buff: the row is back to its plain clock", (x["score"], x["dps"], "buff" in x), (150, 150, False))
    # War Cry's R2 (`HEAVY_SPECIAL_ANIMS` type 1): Stone Club a033_030620 released at f11, then
    # 030625's judge 3981 (MV 135) at f15 with hyperarmor f0-25; 030620 held is judge 3980 (MV 175).
    sp = tab.special_r2(1, False)
    check("special_r2: War Cry's R2 is the 030620 release at f11, then 030625's hit at f15",
          (sp["r2_1"]["lead"], sp["r2_1"]["hits"][0][0], sp["r2_1"]["hits"][0][1]["mv_phys"],
           sp["r2_1"]["windows"][0][:2]), (11.0, 26.0, 135, (11.0, 36.0)))
    check("special_r2: the charged R2 is 030620's one damaging judge (3982/3983 are MV 0)",
          [h[1]["mv_phys"] for h in sp["r2_1c"]["hits"]], [175])
    check("Barbaric Roar's R2 is another clip (type 0)", tab.special_r2(0, False)["r2_1"]["hits"][0][1]["atk_row"]
          != sp["r2_1"]["hits"][0][1]["atk_row"], True)
    # A Highland Axe in the left hand (resident 5141000: `*AttackRate` 1.10 on subcategory 106 or
    # 116) reaches Barbaric Roar's R2 rows (subcategory 106) whatever the right hand's grip, and
    # leaves the plain R2 (no subcategory) alone; the carrier holds nothing that changes either.
    axe = tab.art.find_weapon("Highland Axe")
    ctx2h, _ = tab.contexts(True)
    roar1, plain1 = tab.special_r2(0, False)["r2_1"]["hits"][0][1], tab.special_r2(None, False)["r2_1"]["hits"][0][1]
    roar2 = tab.special_r2(0, True)["r2_1"]["hits"][0][1]

    def held_ratio(c, attack):
        pt = A.phys_type(tab.t, tab.wid, attack["atk_row"])
        tab.left = None
        bare = tab.follow_damage(c, attack, pt)
        tab.left = axe
        held = tab.follow_damage(c, attack, pt)
        tab.left = None
        return round(held / bare, 4)
    check("Highland Axe left: Barbaric Roar's R2 x1.10, the plain R2 x1.00, the two-handed roar R2 x1.10",
          (held_ratio(ctx, roar1), held_ratio(ctx, plain1), held_ratio(ctx2h, roar2)), (1.1, 1.0, 1.1))

    def swept(attack, left):
        tab.left = left
        mv = {"physical": attack["mv_phys"], "magic": attack["mv_mag"], "fire": attack["mv_fire"],
              "lightning": attack["mv_light"], "holy": attack["mv_holy"]}
        h = {"attack": {el: ctx.ar_by[el] * mv[el] / 100.0 for el in A.ELEMENTS}, "atk_row": attack["atk_row"],
             "final_rate_id": tab.t.atk_extra.get(attack["atk_row"], {}).get("finalDamageRateId", -1), "count": 1}
        d = tab.pvp_damage([h], False)
        tab.left = None
        return d, h.get("held_rows")
    (d0, r0), (d1, r1h) = swept(roar1, None), swept(roar1, axe)
    check("pvp_damage (sweep rows): the left Highland Axe's 5141000 makes a roar R2 hit x1.10",
          (round(d1 / d0, 4), r0, r1h), (1.1, None, [5141000]))
    tab.left = axe
    br = gain("Barbaric Roar")["special"]
    tab.left = None
    br0 = gain("Barbaric Roar")["special"]
    check("Barbaric Roar with a left Highland Axe: the swapped-in R2 string x1.10, the plain R2 unchanged",
          (abs(br["r2_rate"] / br0["r2_rate"] - 1.1) < 0.002, br["plain_r2_rate"] == br0["plain_r2_rate"]), (True, True))
    check("War Cry records its R2 against the R1 chain", sorted(w["special"]), sorted(
        ["type", "r2", "r2_end", "r2_rate", "r1_rate", "plain_rate", "plain_r2_rate", "netted", "window",
         "r2_hp", "plain_r2_hp"]))
    pr = tab.special_r2(None, False)
    check("special_r2(None): the plain R2 is 030500 released at f10, then 030505's hit at f12",
          (pr["r2_1"]["lead"], pr["r2_1"]["hits"][0][0], pr["r2_1"]["hits"][0][1]["mv_phys"]), (10.0, 22.0, 125))
    check("Golden Vow swaps no R2", "special" in gain("Golden Vow"), False)
    # The net decides the window: one that stops every hit at f26 or later leaves no R2 (its first
    # hit lands at f26), one that stops every chain without hyperarmor leaves no R1 chain.
    tab.chain_net = lambda hits, wins, end: sum(h for f, _, h in hits)
    raw = gain("War Cry")
    tab.chain_net = lambda hits, wins, end: sum(h for f, _, h in hits if f < 26)
    early = gain("War Cry")["special"]
    tab.chain_net = lambda hits, wins, end: sum(h for f, _, h in hits) if wins else 0.0
    armored = gain("War Cry")["special"]
    tab.chain_net = None
    check("chain_net: a pass-through net is the raw model", raw["added"], w["added"])
    check("chain_net: a net that stops the R2 leaves the R1 window, one that stops the R1s the R2",
          (early["netted"], early["window"], early["r2_rate"], armored["window"], armored["plain_rate"]),
          (True, "R1", 0.0, "R2", 0.0))
    # On a 2H Executioner's Greataxe the buffed R2 string outpaces the buffed R1 chain.
    tab.set_weapon("Executioner's Greataxe", "Heavy")
    ctx2, _ = tab.contexts(True)
    slots2 = tab.r1_slots(True, ctx2)
    r1b = next(s for s in slots2 if s["slot"] == "r1_1")
    sid = tab.t.find_arts("War Cry")
    g2 = tab.buff_gain(sid, A.skill_profile(tab.t, sid, tab.wid, tab.level, True), True, ctx2, [r1b], r1b, 2.0,
                       [s for s in slots2 if s["slot"] in R1_SLOTS])
    check("War Cry on a 2H Executioner's Greataxe: the window is the R2 string",
          (g2["special"]["window"], g2["special"]["r2_rate"] > g2["special"]["r1_rate"]), ("R2", True))
    tab.set_weapon("Stone Club", "Heavy")
    gear_selftest(tab, check)


def talisman_pick_selftest(tab, check):
    """`talisman_candidates`, `kit_rate` and `pick_talismans` on kits of a Blood Pata (2H) and a
    Heavy Longsword (1H), on `tab`'s stats with no other gear."""
    lobe, claw, bg = "Lord of Blood's Exultation", "Claw Talisman", "Bull-Goat's Talisman"
    tab.set_gear([])
    blood = [kit_entry("Pata", "Blood", True)]
    plain = [kit_entry("Longsword", "Heavy", False)]
    mixed = [kit_entry("Pata", "Blood", True, 0.5), kit_entry("Longsword", "Heavy", False, 0.5)]
    cb, cp = talisman_candidates(tab, blood, poise=False), talisman_candidates(tab, plain, poise=False)
    check("talisman_candidates: Lord of Blood's is a candidate on an all-Blood kit and never on a kit with no "
          "status weapon", (lobe in cb, lobe in cp), (True, False))
    p = pick_talismans(tab, blood, slots=1, cands=[lobe, claw])
    s = p["slots"][0]
    check("pick_talismans: the all-Blood kit takes Lord of Blood's over Claw (no jump in its strings), by its whole gain",
          (s["pick"], s["gain"] > 0, s["runner_up"], s["margin"] == round(s["gain"] - s["runner_gain"], 1)),
          (lobe, True, claw, True))
    gain = {n: kit_rate(tab, k, [lobe]) - kit_rate(tab, k, []) for n, k in (("blood", blood), ("mixed", mixed))}
    check("kit_rate: on a half-Blood kit Lord of Blood's is worth half its all-Blood value (the bleed share)",
          round(gain["mixed"] / gain["blood"], 6) if gain["blood"] else None, 0.5)
    p0 = round(tab.armor * 1000)

    def factory(poise):
        return lambda hits, wins, end: sum(h for _, _, h in hits) * (1.0 if poise > p0 else 0.5)
    check("kit_rate: Bull-Goat's is worth nothing un-netted and its poise's trades when netted",
          (kit_rate(tab, blood, [bg]) == kit_rate(tab, blood, []),
           kit_rate(tab, blood, [bg], factory) > kit_rate(tab, blood, [], factory)), (True, True))
    p2 = pick_talismans(tab, blood, named=["Shard of Alexander"], slots=2, cands=["Warrior Jar Shard", lobe])
    check("pick_talismans: a talisman of a worn one's accessoryGroup is never tried (Warrior Jar Shard beside "
          "Shard of Alexander)", ("Warrior Jar Shard" in p2["chosen"], p2["slots"][0]["runner_up"],
                                  p2["chosen"]), (False, None, ["Shard of Alexander", lobe]))
    check("pick_talismans: the audit prices each worn talisman against its best swap",
          [a["worn"] for a in p2["audit"]], ["Shard of Alexander", lobe])
    # Blue Dancer Charm reads the equipped weight; un-weighed it would be the full x1.15.
    TL, tt = tab.talisman_tables()
    keep_w = (tab.weapon, tab.affinity)
    tab.set_weapon("Pata", "Blood")
    tab.set_gear([("talisman", "Blue Dancer Charm")])
    ctx_, _ = tab.contexts(True)
    row_ = next(s for s in tab.r1_slots(True, ctx_) if s["slot"] == "r1_1")["attack"]["atk_row"]
    w = tab.equip_weight()
    got = tab.held_rate(row_, True, "standard")
    want = TL.multipliers(tt, ["Blue Dancer Charm"], {"equip_weight": w})["power_rate"]["physical"]
    check(f"held_rate: Blue Dancer Charm at the table's {w:.1f} equipped weight (armor, weapons, talismans), "
          "not at its full x1.15", (round(got["pre"]["physical"] if got else 1.0, 4), w > tab._armor(tab.armor_names, "weight")),
          (round(want, 4), True))
    tab.set_gear([])
    tab.set_weapon(*keep_w)
    rm = [kit_entry("Pata", "Blood", True, 1.0, "Barbaric Roar")]
    sid = tab.t.find_arts("Barbaric Roar")
    r2 = []
    for g in ([], [("talisman", "Roar Medallion")]):
        tab.set_gear(g)
        row = [x for x in tab.rows([True], only={sid}) if x["ash"] == "Barbaric Roar"][0]
        r2.append(row["buff"]["special"]["r2_rate"])
    tab.set_gear([])
    check("Roar Medallion raises Barbaric Roar's swapped-in R2 (every hit carries 106), by under its x1.15 once "
          "bleed procs it does not touch are counted", 1.0 < r2[1] / r2[0] <= 1.1501, True)
    check("talisman_candidates: Roar Medallion and Bull-Goat's are candidates on a Barbaric Roar kit with netting",
          {"Roar Medallion", bg} <= set(talisman_candidates(tab, rm, poise=True)), True)


def gear_selftest(tab, check):
    """Selectable gear (`gear_rows`, `Table.gear_model`, `held_rate`, `first_proc`, `proc_gates`,
    `string_hp`) on a Blood Pata, two-handed, ARC 40 (1.17.1 regulation)."""
    TL, tt = tab.talisman_tables()
    lobe, mask, flesh = (("talisman", "Lord of Blood's Exultation"), ("armor", "White Mask"),
                         ("consumable", "Sacred Bloody Flesh"))
    got = {n: [(r["id"], r["gate"], r["status"], r["duration_s"]) for r in gear_rows(TL, tt, k, n)[0]]
           for k, n in (lobe, mask, flesh)}
    check("gear_rows: Lord of Blood's 321601 and White Mask's 6068001 on a bleed proc for 20 s; Sacred Bloody "
          "Flesh's 20501210 used for 30 s, then 20501212 on a bleed proc for 30 s", got,
          {lobe[1]: [(321601, "proc", "bleed", 20.0)], mask[1]: [(6068001, "proc", "bleed", 20.0)],
           flesh[1]: [(20501210, "used", None, 30.0), (20501212, "proc", "bleed", 30.0)]})
    keep = (tab.weapon, tab.affinity, dict(tab.stats), list(tab.gear), tab.left)
    try:
        tab.set_weapon("Pata", "Blood")
        tab.stats = dict(tab.stats, arc=40)
        ctx, _ = tab.contexts(True)
        r1 = next(s for s in tab.r1_slots(True, ctx) if s["slot"] == "r1_1")["attack"]
        pt = A.phys_type(tab.t, tab.wid, r1["atk_row"])

        def post(gear, on=frozenset()):
            tab.set_gear(gear)
            r = tab.held_rate(r1["atk_row"], True, pt, on)
            return round(r["post"]["physical"], 4) if r else 1.0
        check("held_rate: a trigger-gated row is off until its item is on, and the PvP rates multiply "
              "(1.12 x 1.06; 1.07 used, x 1.18 on)",
              (post([lobe, mask]), post([lobe, mask], frozenset({lobe[1]})),
               post([lobe, mask], frozenset({lobe[1], mask[1]})), post([flesh]), post([flesh], frozenset({flesh[1]}))),
              (1.0, 1.12, round(1.12 * 1.06, 4), 1.07, round(1.07 * 1.18, 4)))
        tab.set_gear([])
        st_ = tab.status_tables()[1]
        b0 = tab.hit_buildup(st_, tab.weapon_status_at(True), r1["atk_row"])[0]["bleed"]
        tab.set_gear([flesh])
        b1 = tab.hit_buildup(st_, tab.weapon_status_at(True), r1["atk_row"])[0]["bleed"]
        check("Sacred Bloody Flesh used: ARC +10 (addLuckStatus 10) for scaling and for bleed build-up",
              (tab.eff_stats()["arc"], b1 > b0, tab.contexts(True)[0].ar_by["physical"] > ctx.ar_by["physical"]),
              (50, True, True))
        # The proc rule against `er-mechanics-status.hits_to_proc`: R1s one second apart.
        tab.set_gear([lobe])
        ST, st, d = tab.status_tables()
        resist = d["resist"][ST.GROUP_OF["bleed"]]
        n = ST.hits_to_proc(int(b0), resist, 1.0, st.recover["bleed"])
        hits = [(30.0 * k, r1) for k in range(40)]
        p = tab.first_proc([(f, a["atk_row"], 1) for f, a in hits], True)
        check(f"first_proc: hit {n} of R1s 1 s apart procs, as hits_to_proc counts against resistance {resist:g}",
              p, 30.0 * (n - 1) if n else None)
        # Every proc, the gauge carried: the count `er-mechanics-status.simulate` gives for the same
        # hits in one engagement, with the proc row's lock.
        procs = tab.procs_along([(f, a["atk_row"], 1) for f, a in hits], True)
        prow = ST.proc_row_for(st, tab.weapon_status_at(True), "bleed")
        sim = ST.simulate(tuple([int(b0)] * 40), tuple([30.0] * 39), resist, st.recover["bleed"],
                          float(st.sp[prow]["effectEndurance"]), False, 1)
        check(f"procs_along: {len(procs)} procs over 40 R1s 1 s apart, as er-mechanics-status.simulate counts",
              (len(procs), procs[0] if procs else None), (sim[0], p))
        gates = tab.proc_gates(hits, True)
        on = [i for i, g in enumerate(gates) if g]
        last_cover = max(pp + 20 * FPS for pp in procs) if procs else -1
        check("proc_gates: Lord of Blood's is on from the hit after the first proc, each proc renewing its 20 s",
              (on[0] if on else None, on == [i for i, (f, _) in enumerate(hits) if procs[0] < f <= last_cover]),
              (n, True) if n else (None, True))
        # The engagement window: with the proc in it, Lord of Blood's adds HP after the proc only,
        # and every proc adds `proc_hp`.

        def hp(attack, on=frozenset()):
            return tab.follow_damage(ctx, attack, pt, on=on)
        hits_ = [(f, a) for f, a in hits[:n + 3]] if n else hits[:3]
        with_ = tab.string_hp(hits_, 30.0 * len(hits_), [], hp, True)
        tab.set_gear([])
        bare = tab.string_hp(hits_, 30.0 * len(hits_), [], hp, True)
        hits_after = bare["after_proc_hp"] - bare["proc_hp"] * (bare["procs"] - 1)
        check("string_hp: the window's HP is its hits plus every proc's HP (385 on the 1900 HP target)",
              (abs(bare["window_hp"] - (bare["hit_hp"] + bare["procs"] * bare["proc_hp"])) <= 1.0,
               bare["proc_hp"], bare["procs"] >= 1), (True, 385, True))
        check("string_hp: Lord of Blood's adds x0.12 of the hits after the first proc and changes no proc",
              (with_["procs"] == bare["procs"],
               abs((with_["window_hp"] - bare["window_hp"]) - 0.12 * hits_after) <= 0.3), (True, True))
        check("window_rate: the better of the two strings' windows, HP a second",
              (window_rate({"r2_hp": {"window_hp": 100.0, "window_s": 2.0},
                            "plain_r2_hp": {"window_hp": 90.0, "window_s": 1.0}}), window_rate(None)), (90.0, 0.0))
        talisman_pick_selftest(tab, check)
        before = dict(tab.stats)
        tr = spread_trade(tab, "Barbaric Roar", True, "dex", "arc", [0, 1000])
        check("spread_trade: a spread past 99 is refused, the kept one is the table's own, scored, stats put back",
              ([r["stats"] for r in tr], tr[0]["all"] > 0 if tr else None, tab.stats), ([before], True, before))
    finally:
        tab.set_weapon(keep[0], keep[1])
        tab.stats = keep[2]
        tab.set_gear(keep[3])
        tab.left = keep[4]


def gear_report(tab, ash, two, left=None, ends=False):
    """`ash` on `tab`'s weapon and grip with the table's gear and `left` ((name, affinity) or
    None), then without each item in turn (left out with `ends`), then with none: [{"label",
    "gear", "left", "row": the ash's sweep row (`Table.rows`), "special": its buff's `special`
    block (the R2 strings in game terms, `string_hp`), "rows": the gear rows priced, "unpriced":
    the gear rows left out}]. The table's gear and left weapon are put back afterwards."""
    gear, left_id = list(tab.gear), tab.left
    sid = tab.t.find_arts(ash)
    items = [("left", left)] * bool(left) + [("gear", g) for g in gear]
    variants = [("all", gear, left_id)]
    for kind, it in [] if ends else items:
        if kind == "left":
            variants.append((f"without left {it[1]} {it[0]}", gear, None))
        else:
            variants.append((f"without {it[1]}", [g for g in gear if g != it], left_id))
    if items:
        variants.append(("none", [], None))
    out = []
    try:
        for label, g, lid in variants:
            tab.set_gear(g)
            tab.left = lid
            rows = [x for x in tab.rows([two], only={sid}) if x["ash"] == ash]
            row = rows[0] if rows else None
            model = tab.gear_model() if g else {"rows": [], "unpriced": []}
            out.append({"label": label, "gear": [n for _, n in g], "left": lid, "row": row,
                        "special": ((row or {}).get("buff") or {}).get("special"),
                        "rows": model["rows"], "unpriced": model["unpriced"]})
    finally:
        tab.set_gear(gear)
        tab.left = left_id
    return out


def window_rate(special):
    """HP a second of the engagement window a heavy-special buff's `special` block says is played:
    the better of the buffed swapped-in R2 strings and the plain R2 strings, each over its own
    window, procs included (`Table.string_hp`); 0.0 without either."""
    out = 0.0
    for key in ("r2_hp", "plain_r2_hp"):
        s = (special or {}).get(key)
        if s and s["window_s"]:
            out = max(out, s["window_hp"] / s["window_s"])
    return out


def spread_trade(tab, ash, two, src, dst, deltas, left=None):
    """Stat spreads that move points from `src` into `dst` (each of `deltas`, negative moves them
    back), the rest of `tab.stats` and the rune level unchanged, each scored by `ash`'s engagement
    window with all the gear and with none (`gear_report(ends=True)`, `window_rate`):
    [{"stats", "all", "none", "report"}], best first by the all-gear window. A spread the weapon's
    requirements refuse at this grip, or that takes a stat below 1 or past 99, is left out. The
    table's stats are put back afterwards."""
    keep = dict(tab.stats)
    need = OPT.requirements(tab.art, tab.weapon, tab.affinity, tab.level, two)
    out = []
    try:
        for d in deltas:
            st = dict(keep, **{src: keep[src] - d, dst: keep[dst] + d})
            if not all(1 <= v <= 99 for v in st.values()) or not all(st[k] >= need.get(k, 0) for k in st):
                continue
            tab.stats = st
            rep = gear_report(tab, ash, two, left, ends=True)
            rates = {v["label"]: window_rate(v["special"]) for v in rep}
            out.append({"stats": st, "all": round(rates.get("all", 0.0), 1), "none": round(rates.get("none", 0.0), 1),
                        "report": rep})
    finally:
        tab.stats = keep
    return sorted(out, key=lambda r: -r["all"])


#: Talisman slots a build fills (`er-weapon-build.TALISMAN_SLOTS`).
TALISMAN_SLOTS = 4


def kit_entry(weapon, affinity, two, share=1.0, ash=None):
    """One weapon of a build's kit for `kit_rate`: the weapon at its own affinity and grip, the
    `share` of the build's play it gets, and `ash` when the window it plays is that ash's."""
    return {"weapon": weapon, "affinity": affinity, "two": bool(two), "share": float(share), "ash": ash}


def weapon_window_rate(tab, two, ash=None):
    """HP a second of the engagement window `tab`'s weapon plays: with `ash`, the window its buff
    swaps in (`buff_gain`'s `special`: the better of the buffed R1 chain and the swapped-in R2),
    or the row's score for an ash with no such window; otherwise the better of its R1 chain
    (R1 #1..#k, `Table.string`) and its plain R2 strings. Each through `chain_rate`: back to back
    over `BUFF_WINDOW_S`, bleed procs and the gear included, netted when `chain_net` is set."""
    if ash:
        sid = tab.t.find_arts(ash)
        rows = [x for x in tab.rows([two], only={sid}) if x["ash"] == ash]
        if not rows:
            return 0.0
        sp = (rows[0].get("buff") or {}).get("special")
        return max(sp["r1_rate"], sp["r2_rate"] or 0.0) if sp else float(rows[0]["score"])
    ctx, _ = tab.contexts(two)
    chain = [s for s in tab.r1_slots(two, ctx) if s["slot"] in R1_SLOTS]

    def hp(attack, on=frozenset()):
        return tab.follow_damage(ctx, attack, A.phys_type(tab.t, tab.wid, attack["atk_row"]), on=on)
    best = 0.0
    sc = tab.string(0.0, chain, 0.0, 0.0) if chain else None
    if sc:
        hits, wins, t = [], [], 0.0
        for s in chain[:sc[1]]:
            hits.append((t + s["hit"], s["attack"]))
            wins += ha_windows(s["attack"], t)
            t += s["r1"] or 0.0
        best = tab.chain_rate(hits, sc[3], wins, hp, two)
    r2 = tab.special_string(tab.special_r2(None, two), hp, two)
    return max(best, r2[0] if r2 else 0.0)


def kit_rate(tab, kit, talismans, net_factory=None, memo=None):
    """HP a second the build's kit deals with `talismans` worn beside the table's other gear: the
    `share`-weighted sum of each entry's `weapon_window_rate`, each weapon at its own affinity.
    `net_factory(poise)` gives the `chain_net` the strings are netted through at the build's
    poise, the armor's (`Table.armor`) times the talismans' `poise_mult`
    (`er-mechanics-talismans.defender_modifiers`: Bull-Goat's x1/0.75), so a poise talisman is
    priced by the trades it wins; None nets nothing and a poise talisman is worth 0. The table's
    weapon, gear and net are put back afterwards."""
    key = tuple(sorted(talismans))
    if memo is not None and key in memo:
        return memo[key]
    TL, tt = tab.talisman_tables()
    keep = (tab.weapon, tab.affinity, list(tab.gear), tab.chain_net)
    total = 0.0
    try:
        tab.set_gear([g for g in keep[2] if g[0] != "talisman"] + [("talisman", n) for n in talismans])
        poise = round(tab.armor * 1000) * TL.defender_modifiers(tt, list(talismans), {})["poise_mult"]
        tab.chain_net = net_factory(poise) if net_factory else None
        for e in kit:
            tab.set_weapon(e["weapon"], e["affinity"])
            total += e["share"] * weapon_window_rate(tab, e["two"], e["ash"])
    finally:
        tab.set_weapon(keep[0], keep[1])
        tab.set_gear(keep[2])
        tab.chain_net = keep[3]
    if memo is not None:
        memo[key] = total
    return total


def talisman_candidates(tab, kit, poise=True):
    """Every talisman (`er-mechanics-talismans.Talismans`, the cut rows left out) that can change
    what the kit deals: a worn or used row (`gear_rows`) whose rates `multipliers` applies to a
    hit of a kit weapon's strings (its R1s, its plain R2s and, for an entry with an ash, both
    heavy-special R2s), a row a status proc turns on when some kit weapon builds that status
    (`Table.procs_along` needs its build-up), and with `poise` a talisman that changes poise.
    A presence-gated row is never a candidate on a kit with no weapon that builds its status."""
    TL, tt = tab.talisman_tables()
    keep = (tab.weapon, tab.affinity)
    hits, statuses = set(), set()
    try:
        for e in kit:
            tab.set_weapon(e["weapon"], e["affinity"])
            ctx, _ = tab.contexts(e["two"])
            rows = [s["attack"]["atk_row"] for s in tab.r1_slots(e["two"], ctx)]
            for kind in ((None, 0, 1) if e["ash"] else (None,)):
                rows += [a["atk_row"] for v in tab.special_r2(kind, e["two"]).values() for _, a in v["hits"]]
            hits |= {(r, e["two"]) for r in rows}
            statuses |= {s["status"] for s in tab.weapon_status_at(e["two"])["sources"]}
    finally:
        tab.set_weapon(*keep)
    out = []
    for tal in tt:
        if poise and TL.defender_modifiers(tt, [tal], {})["poise_mult"] != 1.0:
            out.append(tal.name)
            continue
        rows, _ = gear_rows(TL, tt, "talisman", tal.name)
        for r in rows:
            if r["gate"] == "proc" and r["status"] not in statuses:
                continue
            src = TL.Talisman({"id": r["id"], "weight": 0.0, "accessoryGroup": ("c", r["id"])}, tal.name, None,
                              [TL.SpEffect(r["id"], None, tt._nondefault(tt.sp[r["id"]]), {}, r["gate"])])
            if any(_moves(TL.multipliers(tt, [src], {"subcategories": TL.attack_subcategories(tt, row),
                                                       "grip": "2h" if two else "1h", "hand": "right", "pvp": True,
                                                       "active": set(TL.TIMED.values())}))
                   for row, two in hits):
                out.append(tal.name)
                break
    return out


def _moves(m):
    return any(v != 1.0 for k in ("damage_rate", "damage_correct", "power_rate") for v in m[k].values())


def pick_talismans(tab, kit, named=(), slots=TALISMAN_SLOTS, cands=None, net_factory=None):
    """Fill the talisman slots `named` leaves free, greedily: each slot takes the candidate
    (`talisman_candidates`, or `cands`) that raises `kit_rate` most, never two of one
    `accessoryGroup`; a slot no candidate raises is left empty. Then every worn talisman, named or
    picked, is audited against the best one that could take its slot. Returns {"chosen",
    "rate": kit_rate of them, "slots": [{"pick", "gain", "runner_up", "runner_gain", "margin"}],
    "audit": [{"worn", "value", "best_swap", "swap_value", "margin"}]}: a swap is worth making
    when `swap_value` beats `value`, by `-margin`."""
    TL, tt = tab.talisman_tables()
    memo = {}

    def rate(ts):
        return kit_rate(tab, kit, ts, net_factory, memo)

    def group(n):
        g = tt.get(n).group
        return g if g is not None and g > 0 else ("own", n)
    cands = list(cands) if cands is not None else talisman_candidates(tab, kit, poise=net_factory is not None)
    chosen = [n for n in named if tt.get(n)]
    out = {"slots": [], "audit": []}
    for _ in range(max(0, slots - len(chosen))):
        base = rate(chosen)
        taken = {group(n) for n in chosen}
        scored = sorted(((rate(chosen + [c]) - base, c) for c in cands if c not in chosen and group(c) not in taken),
                        key=lambda x: (-x[0], x[1]))
        if not scored or scored[0][0] <= 0:
            out["slots"].append({"pick": None, "gain": 0.0, "runner_up": scored[0][1] if scored else None,
                                 "runner_gain": round(scored[0][0], 1) if scored else 0.0, "margin": 0.0})
            break
        gain, c = scored[0]
        ru = scored[1] if len(scored) > 1 else (0.0, None)
        out["slots"].append({"pick": c, "gain": round(gain, 1), "runner_up": ru[1], "runner_gain": round(ru[0], 1),
                             "margin": round(gain - ru[0], 1)})
        chosen.append(c)
    full = rate(chosen)
    for w in chosen:
        rest = [n for n in chosen if n != w]
        taken = {group(n) for n in rest}
        alts = sorted(((rate(rest + [c]) - rate(rest), c) for c in cands if c not in chosen and group(c) not in taken),
                      key=lambda x: (-x[0], x[1]))
        value = full - rate(rest)
        best = alts[0] if alts else (0.0, None)
        out["audit"].append({"worn": w, "value": round(value, 1), "best_swap": best[1], "swap_value": round(best[0], 1),
                             "margin": round(value - best[0], 1)})
    named_ = {s["pick"] for s in out["slots"]} | {s["runner_up"] for s in out["slots"]} | set(chosen)
    # An HP-gated row is priced at full HP (`held_rate` reads hp_ratio 1.0), which the table does
    # not model the uptime of: Ritual Sword Talisman's x1.10 needs every engagement at full HP.
    out["conditions"] = {n: sorted({c for s in tt.get(n).speffects for c in s.condition() if "HP" in c})
                         for n in named_ if n and tt.get(n)}
    out.update(chosen=chosen, rate=round(full, 1))
    return out


def combo_net_factory():
    """`er-mechanics-combo-loadout.chain_net` against the interrupt model's opponent pool
    (`er-mechanics-ash-interrupt.Opponent`), one net per poise, the way `set_buff_values` nets a
    buff's window."""
    CL = _sibling("er_mechanics_combo_loadout", "er-mechanics-combo-loadout.py")
    opp, nets = CL._ai().Opponent(), {}

    def factory(poise):
        k = round(poise)
        if k not in nets:
            nets[k] = CL.chain_net(opp, k)
        return nets[k]
    return factory


def print_talisman_pick(p) -> None:
    """Print `pick_talismans` in game terms."""
    print(f"talismans: {', '.join(p['chosen']) or 'none'} -> {p['rate']} HP a second over the kit's window")
    for i, s in enumerate(p["slots"], 1):
        if s["pick"] is None:
            print(f"   free slot {i}: nothing adds damage (best {s['runner_up']} +{s['runner_gain']})")
            continue
        print(f"   free slot {i}: {s['pick']} +{s['gain']}/s; runner-up {s['runner_up']} +{s['runner_gain']}/s "
              f"(margin {s['margin']}/s)")
    for a in p["audit"]:
        verdict = "swap" if a["margin"] < 0 else "keep"
        print(f"   {a['worn']}: worth {a['value']}/s; best swap {a['best_swap']} {a['swap_value']}/s -> {verdict} "
              f"(margin {a['margin']}/s)")
    for n, conds in sorted((p.get("conditions") or {}).items()):
        if conds:
            print(f"   {n} is priced as if its condition always holds: {'; '.join(conds)}")


def print_gear_report(rep) -> int:
    """Print `gear_report` in game terms, one block per variant; 0, or 1 when the ash has no row."""
    for v in rep:
        row, sp = v["row"], v["special"]
        print(f"== {v['label']}: gear {', '.join(v['gear']) or 'none'}; left {v['left'] or 'empty'}")
        if row is None:
            print("   no row for the ash at these stats and grip")
            return 1
        b = row.get("buff") or {}
        print(f"   row score {row['score']}/s; buff adds {b.get('added', 0)} HP over the engagement window")
        for key, what in (("r2_hp", "buffed swapped-in R2"), ("plain_r2_hp", "plain R2 (no buff)")):
            s = (sp or {}).get(key)
            if not s:
                continue
            name = sp["r2"] if key == "r2_hp" else "R2"
            proc = (f"{s['procs']} bleed proc(s), the first at {s['proc_s']} s" if s["proc_s"] is not None
                    else "no bleed proc")
            print(f"   {what} ({name}): {s['string_hp']} HP a string ({s['string_procs']} proc); {s['window_hp']} HP "
                  f"over {s['window_s']} s of strings ({s['hit_hp']} from hits), {proc}, {s['after_proc_hp']} HP "
                  f"after the first; a proc is {s['proc_hp']} HP")
        for item, sid, gate, dur in v["rows"]:
            print(f"   priced {item} {sid}: {gate}{'' if dur < 0 else f', {dur:g} s'}")
        for item, sid, why in v["unpriced"]:
            print(f"   not priced {item} {sid}: {why}")
    print("   stacking: the atkPlayerDmgCorrectRate rows multiply (CalculateAtkPlayerDmgCorrectRates 0x1404f5080, "
          "attack-rating.md section 5) and no row clashes with another (buffs.md section 3 R2 (c)); that the "
          "trigger-gated rows start at the first proc of the string is INFERRED")
    return 0


#: What a sweep worker reads: the table and the sweep's options, set before the workers fork.
_SWEEP = {}


def _sweep_one(w):
    """(weapon, its rows, the untimed casts its rows added) for one weapon of a build sweep."""
    s, tab = _SWEEP, _SWEEP["tab"]
    affs = ["Standard"] if w in s["fixed"] else [s["affinity"]] + (variants(tab, w) if s["variants"] else [])
    if w not in s["fixed"] and w in s["status_ws"]:
        affs += [x for x in STATUS_AFFINITIES if x not in affs]
    before, rows = collections.Counter(tab.untimed), []
    for aff in affs:
        try:
            tab.set_weapon(w, aff)
            rows += tab.rows(s["grips"])
        except (KeyError, ValueError, SystemExit) as e:
            print(f"skipped {aff} {w}: {e!r}", file=sys.stderr)
    return w, rows, tab.untimed - before


def _sweep_all(todo, jobs):
    """`_sweep_one` of every weapon, in order. A weapon's rows read only its own table state, so
    `jobs` forked workers give the rows one process would, each worker on its own core."""
    if jobs <= 1 or len(todo) < 2:
        yield from map(_sweep_one, todo)
        return
    import multiprocessing as mp
    Table.talisman_tables()    # read once here, not once per forked worker (`held_rate`)
    AI = _sibling("er_mechanics_ash_interrupt", "er-mechanics-ash-interrupt.py")
    cpus = AI.allowed_cpus()
    workers = cpus[1:] or cpus
    AI.throttle(cpus[:1])
    ctx = mp.get_context("fork")
    with ctx.Pool(min(jobs, len(workers)), initializer=AI._worker_init,
                  initargs=(workers, ctx.Value("i", 0))) as pool:
        yield from pool.imap(_sweep_one, todo)


def main() -> int:
    global FIGHT
    if "--selftest" in sys.argv[1:]:
        return selftest()
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("weapon", nargs="?", help="one weapon; omit with --build or --build-file")
    src = ap.add_mutually_exclusive_group()
    src.add_argument("--build", help="planner build id: every weapon in it saved with --affinity, best grip each")
    src.add_argument("--build-file", type=Path,
                     help="a planner build document (.json) read from disk instead of fetching --build, swept the "
                          "same way; an empty inventory.slots means no build weapons")
    ap.add_argument("--affinity", default="Keen")
    ap.add_argument("--grip", choices=("1H", "2H", "both"), default="1H")
    ap.add_argument("--stats", default="str=18,dex=80,int=7,fth=8,arc=9")
    ap.add_argument("--armor", default="Verdigris Gauntlets,Verdigris Armor,Verdigris Greaves",
                    help="comma-separated armor pieces worn")
    ap.add_argument("--bull-goat", action=argparse.BooleanOptionalAction, default=False,
                    help="wear Bull-Goat's Talisman (poise x1/0.75): an explicit choice, off by default; with "
                         "--gear-report the talisman pick may still choose it for a free slot")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--json", type=Path, help="also write the rows here")
    ap.add_argument("--extra-weapons", default="",
                    help="comma-separated weapons swept with --affinity besides the build's (seed weapons)")
    ap.add_argument("--variants", action="store_true",
                    help=f"also sweep {', '.join(STATUS_AFFINITIES)} for weapons with an innate status, and "
                         f"{COLD_ASH_AFFINITY[1]} for weapons that mount {COLD_ASH_AFFINITY[0]}")
    ap.add_argument("--status-weapons", default="",
                    help=f"comma-separated weapons also swept with {', '.join(STATUS_AFFINITIES)} whatever "
                         "their innate status (a class role pick on a status affinity, "
                         "er-mechanics-class-roles.py main_hand/offhand)")
    ap.add_argument("--only-fixed", action="store_true",
                    help="with --build or --build-file: sweep only the weapons saved Standard (own skill or no "
                         "--affinity row)")
    ap.add_argument("--only-extra", action="store_true",
                    help="with --build or --build-file: sweep only the --extra-weapons that are not in the build")
    ap.add_argument("--jobs", type=int, default=1,
                    help="with --build or --build-file: sweep the weapons in this many forked workers, each "
                         "throttled like the interrupt pass (er-mechanics-ash-interrupt.throttle); the rows "
                         "come back in sweep order, so the table is the one a single process writes")
    ap.add_argument("--fight", choices=("duel", "invasion"),
                    help="fight model status is valued in (er-mechanics-buffs FIGHT_KINDS pressure)")
    ap.add_argument("--left", help="the weapon in the left hand's selected slot: its resident SpEffects reach the "
                                   "swept weapon's hits whatever the grip (Table.held_rate; a Highland Axe makes "
                                   "every roar R2 x1.10)")
    ap.add_argument("--left-affinity", default="Standard", help="the --left weapon's affinity")
    for kind in GEAR_KINDS:
        ap.add_argument(f"--{GEAR_FLAG[kind]}", dest=f"gear_{kind}", action="append", default=[],
                        help=f"a {kind} worn or used (repeatable); its SpEffects price every hit they gate on "
                             "(`gear_rows`: worn, used before the engagement, or on from the first proc of a status "
                             "whose presence gates them). None by default: an item is a choice the run names")
    ap.add_argument("--gear-report", metavar="ASH",
                    help="with one weapon and one --grip: print ASH's buffed R2 strings and engagement window with "
                         "all the named gear and --left, without each item in turn, and with none (`gear_report`)")
    ap.add_argument("--trade", metavar="SRC:DST",
                    help="with --gear-report: also try spreads that move points from SRC into DST (e.g. dex:arc), "
                         "score each by the ash's engagement window with all the gear and with none "
                         "(`spread_trade`), and report the gear at the best one")
    ap.add_argument("--trade-deltas", default="-10,-5,0,5,10,15,20,25,30",
                    help="points moved from SRC into DST, comma-separated")
    ap.add_argument("--kit", action="append", default=[], metavar="WEAPON:AFFINITY:GRIP:SHARE",
                    help="with --gear-report: another weapon the build plays and its share of the play "
                         "(repeatable); the swept weapon with the ash gets what is left. The talisman pick "
                         "prices every slot over the whole kit (`kit_rate`)")
    ap.add_argument("--talisman-slots", type=int, default=TALISMAN_SLOTS,
                    help="with --gear-report: talisman slots; the ones --talisman and --bull-goat leave free "
                         "are filled by the model (`pick_talismans`), every free slot every run")
    a = ap.parse_args()
    FIGHT = a.fight
    gear = [(kind, n.strip()) for kind in GEAR_KINDS for n in getattr(a, f"gear_{kind}") if n.strip()]
    stats = {k: int(v) for k, v in (p.split("=") for p in a.stats.split(","))}
    armor = [n.strip() for n in a.armor.split(",") if n.strip()]
    grips = {"1H": (False,), "2H": (True,), "both": (False, True)}[a.grip]
    status_ws = {w.strip() for w in a.status_weapons.split(",") if w.strip()}
    if a.build or a.build_file:
        if a.build_file:
            doc = json.loads(a.build_file.read_text(encoding="utf-8"))
            slots = (doc.get("inventory") or {}).get("slots") or []
        else:
            req = urllib.request.Request(f"{API}/{a.build}", headers=UA)
            slots = json.load(urllib.request.urlopen(req, timeout=20))["inventory"]["slots"]
        weapons = list(dict.fromkeys(s["name"] for s in slots if (s.get("infusion") or "Standard") == a.affinity))
        if a.only_fixed or a.only_extra:
            weapons = []
        build_names = [unicodedata.normalize("NFKD", s["name"]).encode("ascii", "ignore").decode() for s in slots]
        extra = [w.strip() for w in a.extra_weapons.split(",") if w.strip()]
        if a.only_extra:
            extra = [w for w in extra if w not in build_names]
            build_names = []
        weapons += [w for w in extra if w not in weapons]
        tab = Table(weapons[0] if weapons else "Dagger", a.affinity, stats, armor, a.bull_goat)
        if a.left:
            tab.left = tab.art.find_weapon(a.left, a.left_affinity)
        tab.set_gear(gear)
        # Weapons that take no ashes of war, or have no --affinity row (Black Steel Twinblade,
        # Rotten Greataxe), are saved Standard and swept that way.
        fixed = []
        for w in build_names + [w for w in weapons if w not in build_names]:
            if w in fixed or (w in weapons and tab.has_affinity(w, a.affinity) and not tab.fixed_skill(w)):
                continue
            try:
                if tab.fixed_skill(w) or not tab.has_affinity(w, a.affinity):
                    fixed.append(w)
            except SystemExit:
                pass
        weapons = [w for w in weapons if w not in fixed]
        rows = []
        todo = weapons + fixed
        _SWEEP.update(tab=tab, fixed=set(fixed), status_ws=status_ws, affinity=a.affinity,
                      variants=a.variants, grips=grips)
        for i, (w, got, untimed) in enumerate(_sweep_all(todo, a.jobs), 1):
            rows += got
            if a.jobs > 1:
                tab.untimed.update(untimed)
            # `[i/N]` is the counter `er-mechanics-pipeline-watch.py` draws its bar from.
            print(f"[{i}/{len(todo)}] swept {w}: +{len(got)} rows", file=sys.stderr, flush=True)
        if tab.untimed:
            print(f"left out {sum(tab.untimed.values())} casts whose every hit is in a later clip the cast "
                  "reaches at an unmeasured time (`untimed_hits`): "
                  + ", ".join(f"{n} x{k}" for n, k in tab.untimed.most_common()), file=sys.stderr)
        title = f"{a.affinity} weapons in build {a.build or a.build_file}, {a.grip}"
    else:
        if not a.weapon:
            raise SystemExit("name a weapon or pass --build or --build-file")
        tab = Table(a.weapon, a.affinity, stats, armor, a.bull_goat)
        if a.left:
            tab.left = tab.art.find_weapon(a.left, a.left_affinity)
        tab.set_gear(gear)
        if a.gear_report:
            if len(grips) != 1:
                raise SystemExit("--gear-report needs one --grip, 1H or 2H")
            left = a.left and (a.left, a.left_affinity)
            if a.trade:
                src, _, dst = a.trade.partition(":")
                got = spread_trade(tab, a.gear_report, grips[0], src, dst,
                                   [int(x) for x in a.trade_deltas.split(",") if x.strip()], left)
                if not got:
                    raise SystemExit("no traded spread meets the weapon's requirements")
                print(f"spreads by {a.gear_report}'s engagement window, HP a second (all gear / no gear):")
                for r in got:
                    print("   " + " ".join(f"{k.upper()} {v}" for k, v in r["stats"].items())
                          + f": {r['all']} / {r['none']}")
                tab.stats = got[0]["stats"]
                print("at the best: " + " ".join(f"{k.upper()} {v}" for k, v in tab.stats.items()))
            two = grips[0]
            kit = []
            for spec in a.kit:
                w, aff, grip, share = spec.split(":")
                kit.append(kit_entry(w, aff, grip.upper() == "2H", float(share)))
            kit.insert(0, kit_entry(a.weapon, a.affinity, two, max(0.0, 1.0 - sum(e["share"] for e in kit)),
                                    a.gear_report))
            named = [n for k, n in gear if k == "talisman"] + ["Bull-Goat's Talisman"] * bool(a.bull_goat)
            pick = pick_talismans(tab, kit, named, a.talisman_slots, net_factory=combo_net_factory())
            print_talisman_pick(pick)
            gear = [g for g in gear if g[0] != "talisman"] + [("talisman", n) for n in pick["chosen"]]
            tab.set_gear(gear)
            tab.bull_goat = "Bull-Goat's Talisman" in pick["chosen"]
            return print_gear_report(gear_report(tab, a.gear_report, two, left))
        rows = tab.rows(grips)
        title = f"{a.affinity} {a.weapon}, {a.grip}"
    rows, dropped = drop_superseded(rows, multi=bool(a.build or a.build_file))
    # A build file may hold no weapon the sweep takes (a generated build's inventory is empty
    # until its upload): that is an empty table, written as `[]`, not a failure.
    if not rows and not a.build_file:
        raise SystemExit(f"no ash scored for {title} at {stats}")
    sub = (", ".join(f"{k.upper()} {v}" for k, v in stats.items()) + f"; armor {', '.join(armor)} "
           f"({round(tab.armor * 1000)} poise){' + Bull-Goat' + chr(39) + 's' if a.bull_goat else ''}"
           + (f"; left hand {a.left_affinity} {a.left}" if a.left else "")
           + (f"; gear {', '.join(n for _, n in gear)}" if gear else ""))
    if a.json:
        a.json.write_text(json.dumps(rows))
    a.out.write_text(render(rows, title, sub, tab.blacklist, dropped))
    for c in CATEGORIES:
        best = max((x for x in rows if x["cat"] == c), key=lambda x: x["dps"], default=None)
        if best:
            print(f"{c}: {best['ash']} on {best['weapon']} {best['grip']} {best['dps']}/s, {best['dmg']} damage")
    print(a.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
