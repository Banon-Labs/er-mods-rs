#!/usr/bin/env python3
"""Best stat spread, class and affinity for one Elden Ring weapon at one rune level.

    python3 scripts/er-builds-optimize.py "Devourer's Scepter" --rl 150
    python3 scripts/er-builds-optimize.py Uchigatana --rl 125 --two-handed --floor vig=50
    python3 scripts/er-builds-optimize.py "Rivers of Blood" --rl 150 --objective ar
    python3 scripts/er-builds-optimize.py --weapons-for str=42,dex=42,int=8,fth=25,arc=6 --rl 150

`--weapons-for` turns the question around: every armament the game names, every affinity it has,
one- and two-handed, at max level, ranked by the same objective for a fixed stat block. Anything
whose requirements the stats miss is left out, since the 40% penalty makes it a strictly worse
pick than something the stats can wield.

What "best" means here, stated so it can be argued with:

* Survivability is a floor, not a trade. Vigor starts at the median of corpus builds at this RL
  that use this weapon (the whole pool when fewer than `--min-peers` do), narrowed to PvP builds
  of the weapon's stat archetype (the damage stat that raises its AR most, `candidate_archetype`)
  with `--floors pvp` (default). The corpus is `scripts/er-builds-scrape.py`'s mirror.
* Mind and Endurance follow the build's own damage stats (`CONDITIONED`, `spend_floored`): each is
  the median of the window's PvP builds nearest the spread -- in INT and FTH for Mind, counted as
  levels above the starting class (`LEVELLED`), in STR and DEX for Endurance -- re-read after
  every spend until it stops rising. One median over every build gave a melee build a caster's
  Mind (the pool is two populations), where 81% of builds that cast nothing put no level into it.
  `--floor` pins any of the three instead. The `--grease-sweep` and `--quality-sweep` walks
  condition the same way, walking an RL again on its own when its floors rise (`_snapshots`).
* Roll tier is a floor too (`--roll medium`, default): Endurance rises until the weapon plus the pool's
  median rest-of-kit load (armor, talismans, the other weapons) is at most 70% of max load
  (`GetWeightType` 0x14068d930). Load talismans are not assumed.
* Every requirement of the weapon is met, two-handing's STR x1.5 included. An unmet requirement
  costs the whole element 40% (`docs/er-mechanics/attack-rating.md`), which no spread recovers.
* Every other point goes where it buys the most `--objective`:
  - `damage` (default): one motion-value-100 hit on the median defender of the RL window, using
    the defense curve and absorption of `docs/er-mechanics/defense.md`. Defense and absorption are
    the planner's computed values for those builds, which agree with the game model on 99% and
    92% of builds.
  - `ar`: the attack-rating total, which overvalues splitting damage across elements.
  - `hit_skill`: the normal hit and one cast of the weapon's skill together, each at its share
    (`--skill-weight`, default `SKILL_SHARE`): `(1 - w) x` the `damage` hit `+ w x` the cast's
    damage on the same defender (`skill_damage`: every hit `er-mechanics-ashes.skill_hits` lists,
    with the weapon's vsPlayer rates and each hit's FinalDamageRateParam row), less the HP the cast
    takes from its user (`Scorer.skill_hp_cost`: Bloody Slash's 5% of max HP + 50 at the build's
    VIG, `er-mechanics-self-damage`), plus the HP the buff the cast puts on its user adds to the
    hits after it (`Scorer.skill_buff`: `er-mechanics-ash-table.Table.buff_gain`, the ash table's
    own reading, at the spread's stats; nothing on a greased build when the buff sits in the
    grease's weapon-buff slot). The skill is the weapon's own unless `--skill` names an
    ash it can mount; a skill with no damaging hit and no buff the ash table prices (a step) is no
    attack, and the objective is then the hit alone. Death's Poker shows why it matters: the hit
    wants STR and DEX, its Ghostflame Ignition wants INT.
* Every starting class and every affinity the weapon has is tried; the level is the weapon's max.
* A physical build on a greasable affinity is scored with its best DLC grease element. Physical
  means most infusable weapons the stats can wield do best (by AR, ungreased) on Standard, Heavy,
  Keen or Quality -- `physical_build` (`--grease`, default the drawstring tier, +135 flat before defense; `none`
  turns it off). The grease sweep measured that choice winning on 98% of infusable weapons at RL
  150-200, so leaving grease out would rank the wrong affinity first.

`--grease-sweep` covers every melee armament: the greasable ones as above, and since 2026-09-29
fixed-affinity weapons too (`sweep_kind`: uniques with their one affinity and own skill, and
ash-of-war weapons with no greasable affinity such as shields). Each row carries `weight`, the
`weight_charge` of its highest-damage configuration: the mean over the floor pool's kits of the
damage left after the Endurance each kit needs to keep medium roll with this weapon, relative to
the row's own damage, plus `fit`, the share of kits that already carry it at medium roll.

Gear comes from the embeddings (`scripts/er-builds-embed.py fit`): the talismans, armor, ashes of
war and tears that EASE scores highest for a build holding this weapon.

The spread is found by a greedy walk that buys whichever stat gains most per point over the next
1..10 points, then a swap pass that moves single points between stats until nothing improves.
AR is not concave across soft caps, so the look-ahead is what lets it cross one; the swap pass is
what makes the result a local optimum rather than an order artefact.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import statistics
import sys
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import er_corpus  # noqa: E402  the corpus floor every mirror read goes through
CACHE = Path.home() / ".cache/er-build-planner"


def _sibling(name: str):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), HERE / f"{name}.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


AR = _sibling("er-mechanics-ar")
DEF = _sibling("er-mechanics-defense")
RES = _sibling("er-mechanics-resources")
EMBED = _sibling("er-builds-embed")

# Attribute keys. The planner spells Endurance `vit`; `EMBED.from_planner` translates at the corpus read.
STATS = ("vig", "mnd", "end", "str", "dex", "int", "fth", "arc")
SURVIVAL = ("vig", "mnd", "end")
DAMAGE_STATS = ("str", "dex", "int", "fth", "arc")
#: The survival stats whose floor follows the build's own damage stats, and the stats each one
#: follows. Measured on the RL 140-160 PvP corpus on 2026-10-14 (1094 builds): Mind correlates with
#: max(INT, FTH) at +0.49 and Endurance with STR at +0.44, while Vigor follows none of the five
#: (|r| at most 0.14). Mind by max(INT, FTH): 12 or less, p25/median/p75 10/10/10 (317 builds);
#: 40 or more, 15/20/25 (379). Endurance follows DEX too, by the user's rule (2026-10-14).
CONDITIONED = {"mnd": ("int", "fth"), "end": ("str", "dex")}
#: Conditioned stats measured as levels above the build's starting class rather than as the stat:
#: absolute Mind mixes class bases (Heavy Knight 8 to Astrologer 15), and what a build that does not
#: cast does is leave it where its class started -- 81% of the 308 PvP builds above with INT and FTH
#: at 12 or less put no level into Mind (median 0), against a median of 8 levels at 25 or more.
#: Endurance stays absolute, because equip load is read off the absolute stat.
LEVELLED = frozenset({"mnd"})
#: A conditioned floor is the median of this share of the pool, its builds nearest the spread.
NEIGHBOUR_SHARE = 0.25
MIN_NEIGHBOURS = 15
#: Suffix of the sweep caches built with the floors above (`sweep_cache`). The caches are shared by
#: every checkout, and one that still floors Mind and Endurance at the archetype median must keep
#: reading its own file: `gen-r3-weapon-boards.py --check` hashes it.
FLOOR_MODEL = "cond-floors"
#: Spend-and-re-floor rounds `spend_floored` runs at most. Floors only rise, so the sequence is
#: bounded; on the corpus it settles in two or three.
CONDITION_ROUNDS = 4
LEVEL_OFFSET = 79
STAT_CAP = 99
LOOKAHEAD = 10
ELEMENTS = ("physical", "magic", "fire", "lightning", "holy")
OBJECTIVES = ("damage", "ar", "hit_skill")
#: The skill's share of the `hit_skill` objective. No measurement says how often a player casts
#: the skill against how often they swing (`INFERRED`); half each is the repo's convention for two
#: attacks a line mixes: line-fit's kit deals "their share-weighted mean", and a split line gives
#: its spell and its weapon's R1 half each (`er-mechanics-line-fit.py`,
#: `er-mechanics-attack-similarity.SPLIT_MELEE_SHARE` 0.5, attack-similarity.md section 1, "The
#: split lines"). Like that kit, the two are added as damage, so a cast that deals more than one
#: hit weighs more.
SKILL_SHARE = 0.5
ABSORB_KEY = {"physical": "physical", "magic": "magic", "fire": "fire", "lightning": "lightning", "holy": "holy"}


# --------------------------------------------------------------------------------------------
# corpus: floors and the bracket defender

#: Planner tags that mark a build as made for player fights (same rule as `er-builds-pvp.is_pvp`).
PVP_TAGS = {"Invasions", "Duels", "Co-op/Gank", "2v2", "Ladder", "Fishing"}
#: Weapon positions 0-2 of a planner set are the right hand, 3-5 the left.
RIGHT_HAND = (0, 1, 2)
#: Burden / max load above this is heavy roll (`GetWeightType` 0x14068d930, resources.md section 5).
MEDIUM_ROLL_MAX = RES.WEIGHT_HEAVY
FLOOR_SOURCES = ("pvp", "all")


def is_pvp(build: dict) -> bool:
    if build.get("isPvE") is True:
        return False
    return build.get("isPvE") is False or bool(set(build.get("tags") or []) & PVP_TAGS)


def archetype(stats: dict) -> str:
    """The damage stat a build or spread invests most in (ties go to the earlier of DAMAGE_STATS)."""
    return max(DAMAGE_STATS, key=lambda k: stats[k])


_WEIGHTS: dict = {}


def _weights():
    """(weapon weight by planner name, resource model for armor and talisman weights)."""
    if not _WEIGHTS:
        import unicodedata
        rows, _, _ = AR.EPR.rows(AR.EPR.param_bytes(AR.EPR.load(None), "EquipParamWeapon"), ["weight"])
        names = AR.EPR.row_names("EquipParamWeapon")
        by_name = {}
        for r in sorted(rows, key=lambda r: r["id"]):
            n = names.get(r["id"])
            if n and r["id"] % 10000 == 0 and n not in by_name:
                by_name[n] = r["weight"]
        _WEIGHTS["plain"] = lambda s: "".join(c for c in unicodedata.normalize("NFKD", s)
                                              if not unicodedata.combining(c))
        _WEIGHTS["weapon"], _WEIGHTS["model"] = by_name, RES.Model()
    return _WEIGHTS["weapon"], _WEIGHTS["model"], _WEIGHTS["plain"]


def load_profile(build: dict) -> dict | None:
    """What a swapped-in primary weapon has to fit beside, or None when a weapon name is unknown:
    `rest` is the burden of everything but the heaviest right-hand weapon, `rate` the max-load
    multiplier of the worn talismans, armor and great rune (Arsenal Charm x1.15 and up), and
    `end_bonus` the Endurance they add (Radagon's Soreseal)."""
    rest = other_load(build)
    if rest is None:
        return None
    _, model, _ = _weights()
    pa = EMBED.active_set(build, "protectors")
    armor = [s["name"] for part in ("head", "body", "arms", "legs")
             for s in EMBED.equipped(((build.get("protectors") or {}).get(part) or {}).get("slots"), pa)]
    tal = [s["name"] for s in EMBED.equipped((build.get("talismans") or {}).get("slots"),
                                             EMBED.active_set(build, "talismans"))]
    effects, _ = model.speffects_for(tal, armor, build.get("greatRune"))
    bonus = sum(int(e[RES.STAT_FIELDS["end"]]) for e in effects)
    return {"rest": rest, "rate": model.rate(effects, "equipWeightChangeRate"), "end_bonus": bonus}


def other_load(build: dict) -> float | None:
    """Burden of everything but the heaviest right-hand weapon. None when a weapon name is unknown."""
    weapon_w, model, plain = _weights()
    weps, right = [], []
    active = EMBED.active_set(build, "weapons")
    for s in (build.get("inventory") or {}).get("slots") or []:
        es = s.get("equipSet")
        pos = (es[active] if active < len(es) else None) if isinstance(es, list) else s.get("equipIndex")
        if pos is None or not s.get("name"):
            continue
        w = weapon_w.get(plain(s["name"]))
        if w is None:
            return None
        weps.append(w)
        if pos in RIGHT_HAND:
            right.append(w)
    pa = EMBED.active_set(build, "protectors")
    armor = [s["name"] for part in ("head", "body", "arms", "legs")
             for s in EMBED.equipped(((build.get("protectors") or {}).get(part) or {}).get("slots"), pa)]
    tal = [s["name"] for s in EMBED.equipped((build.get("talismans") or {}).get("slots"),
                                             EMBED.active_set(build, "talismans"))]
    total = model.burden(weps, armor, tal)
    return total - (max(right) if right else 0.0)


def corpus_rows(mirror: Path, rl_lo: int, rl_hi: int) -> list[dict]:
    out = []
    for row in er_corpus.iter_rows(mirror):
        b = row["build"]
        st = EMBED.stats_of(b)
        if st is None or not rl_lo <= st["rl"] <= rl_hi:
            continue
        if sum(st[k] for k in EMBED.ATTRS) - LEVEL_OFFSET != st["rl"]:
            continue
        load = load_profile(b)
        if load is not None:
            load["end"] = st["end"]  # the build's own Endurance, for `weight_charge`'s fit share
        out.append({"stats": st, "cls": b.get("characterClass"), "tokens": EMBED.tokens(b),
                    "computed": b.get("computed") or {},
                    "pvp": is_pvp(b), "archetype": archetype(st), "load": load})
    return out


def floor_pool(rows: list[dict], source: str = "all", arch: str | None = None,
               min_peers: int = 0) -> tuple[list[dict], str]:
    """The corpus rows survivability floors are taken from: PvP builds of the same archetype when
    `source` is `pvp` and there are at least `min_peers` of them, else all PvP builds, else all."""
    if source == "pvp":
        pvp = [r for r in rows if r["pvp"]]
        same = [r for r in pvp if arch and r["archetype"] == arch]
        if arch and len(same) >= max(min_peers, 1):
            return same, f"{len(same)} PvP {arch.upper()} builds"
        if len(pvp) >= max(min_peers, 1):
            return pvp, f"{len(pvp)} PvP builds"
    return rows, f"all {len(rows)} builds"


def floors(rows: list[dict], weapon: str, min_peers: int, source: str = "all",
           arch: str | None = None) -> tuple[dict, int, str]:
    pool, pool_scope = floor_pool(rows, source, arch, min_peers)
    peers = [r for r in pool if f"w:{weapon}" in r["tokens"]]
    src, scope = (peers, f"{len(peers)} builds with {weapon} (of {pool_scope})") if len(peers) >= min_peers else \
        (pool, f"{pool_scope} (only {len(peers)} use {weapon})")
    return {k: int(statistics.median(r["stats"][k] for r in src)) for k in SURVIVAL}, len(peers), scope


def sweep_cache(kind: str, grease: str | None, lo: int, hi: int, every_class: bool = False,
                objective: str = "damage", skill_weight: float | None = None) -> Path:
    """Where a `--grease-sweep` or `--quality-sweep` is cached, tagged with `FLOOR_MODEL`. A sweep
    on another objective than `damage` is tagged with it (and a `hit_skill` one with its skill
    weight when that is not `SKILL_SHARE`), so it never replaces the file the boards read."""
    tier = f"-{grease}" if grease else ""
    obj = "" if objective == "damage" else f"-{objective}"
    if objective == "hit_skill" and skill_weight is not None and abs(skill_weight - SKILL_SHARE) > 1e-9:
        obj += f"{skill_weight:g}"
    return CACHE / f"{kind}-sweep{tier}-{lo}-{hi}{'-every-class' if every_class else ''}{obj}-{FLOOR_MODEL}.jsonl"


_CLASS_BASES: dict = {}


def class_bases() -> dict:
    """{starting class: its level-1 stats}, as the planner names the classes."""
    if not _CLASS_BASES:
        model = RES.Model()
        _CLASS_BASES.update({c: model.class_base(c)[1] for c in RES.CLASS_ROWS})
    return _CLASS_BASES


def conditioning_pool(rows: list[dict], source: str = "all") -> tuple[list[tuple[dict, dict]], str]:
    """(stats, starting class stats) of the builds `CONDITIONED` floors are read from: every PvP
    build of the window under `--floors pvp`, not one archetype's, because the conditioning is what
    separates them now. A build whose class the planner left empty is left out."""
    pool, _ = floor_pool(rows, source, None, 0)
    bases = class_bases()
    out = [(r["stats"], bases[r["cls"]]) for r in pool if r.get("cls") in bases]
    return out, f"{len(out)} {'PvP ' if source == 'pvp' else ''}builds"


def conditioned_floors(pool: list[tuple[dict, dict]], stats: dict, start: dict) -> dict:
    """Each `CONDITIONED` stat's median over the pool builds nearest `stats` in the stats it
    follows; a `LEVELLED` one is their median levels above their class, added to `start` (this
    build's class base). Builds tied with the last one taken are all taken, so the result does not
    depend on the pool's order."""
    k = min(len(pool), max(MIN_NEIGHBOURS, round(len(pool) * NEIGHBOUR_SHARE)))
    out = {}
    for target, by in CONDITIONED.items():
        dist = [sum((s[c] - stats[c]) ** 2 for c in by) for s, _ in pool]
        cut = sorted(dist)[k - 1]
        near = [(s, b) for (s, b), d in zip(pool, dist) if d <= cut]
        if target in LEVELLED:
            out[target] = start[target] + int(statistics.median(s[target] - b[target] for s, b in near))
        else:
            out[target] = int(statistics.median(s[target] for s, _ in near))
    return out


def spend_floored(start: dict, rl: int, scorer, pool: list[dict] | None = None,
                  pinned=()) -> tuple[dict, dict] | None:
    """`spend` from `start` to `rl`, then raise each `CONDITIONED` floor not in `pinned` to what
    builds like the result carry and spend again from the raised floors, until none rises or
    `CONDITION_ROUNDS` is reached. Points no damage stat wants go to survival. Returns the spread
    and the floors it was spent from, or None when the floors leave no points; without `pool`
    this is one plain spend."""
    floor = dict(start)
    for round_ in range(CONDITION_ROUNDS + 1):
        points = rl - (sum(floor.values()) - LEVEL_OFFSET)
        if points < 0:
            return None
        scorer.floor = dict(floor)
        st, left = spend(dict(floor), points, scorer)
        for k in ("vig", "end", "mnd"):
            add = min(left, STAT_CAP - st[k])
            st[k] += add
            left -= add
        if not pool or round_ == CONDITION_ROUNDS:
            break
        raise_to = {k: v for k, v in conditioned_floors(pool, st, start).items()
                    if k not in pinned and v > floor[k]}
        if not raise_to:
            break
        floor.update(raise_to)
    return st, {k: floor[k] for k in SURVIVAL}


def load_pool(rows: list[dict], source: str = "all", arch: str | None = None,
              min_peers: int = 0) -> list[dict]:
    """The floor pool's `load_profile`s."""
    pool, _ = floor_pool(rows, source, arch, min_peers)
    return [r["load"] for r in pool if r["load"] is not None]


_LOAD_CURVE: list = []


def end_for_load(load: float, rate: float = 1.0, end_bonus: int = 0) -> int:
    """The least base Endurance whose max load (`rate` x curve 220 at Endurance + `end_bonus`) keeps
    `load` at medium roll; STAT_CAP + 1 when none does."""
    if not _LOAD_CURVE:
        model = _weights()[1]
        _LOAD_CURVE.extend(model.calc_correct(RES.GRAPH_EQUIP_LOAD, e) for e in range(STAT_CAP + 1))
    for end in range(1, STAT_CAP + 1):
        if load <= MEDIUM_ROLL_MAX * rate * _LOAD_CURVE[min(STAT_CAP, end + end_bonus)]:
            return end
    return STAT_CAP + 1


def medium_roll_end(weight: float, pool: list[dict]) -> int:
    """The Endurance the pool's median build needs to keep medium roll with `weight` swapped in for
    its heaviest right-hand weapon: each build's own requirement (its rest-of-kit burden, load
    multiplier and Endurance bonus), then the median. Per build rather than from a median burden,
    because half the STR PvP builds wear an Arsenal talisman and that is not a median effect."""
    if not pool:
        return 1
    return min(STAT_CAP, int(statistics.median(end_for_load(weight + p["rest"], p["rate"], p["end_bonus"])
                                               for p in pool)))


#: Grid step, in Endurance points, at which `weight_charge` evaluates damage and interpolates.
WEIGHT_CHARGE_END_STEP = 3


def weight_charge(weight: float, pool: list[dict], end_floor: int, dmg_at, end_row: int | None = None) -> dict:
    """What carrying a weapon of `weight` at medium roll costs, against the corpus kits in `pool`.

    Each pool entry is a `load_profile` (its rest-of-kit burden, load multiplier, Endurance bonus
    and, when known, the build's own Endurance `end`). For each one the Endurance it needs is
    `need_i = max(end_floor, end_for_load(weight + rest_i, rate_i, end_bonus_i))`: that build's
    kit with this weapon swapped in for its heaviest right-hand one, kept at medium roll, never
    below the survivability floor. Endurance above the floor comes out of the damage stats, so
    `dmg_at(e)` is the damage of the weapon's best spread with Endurance `e` (the sweep's walk),
    or None when the weapon's requirements and the floors leave no spread at `e`.

    Returns:
      `fit`      share of pool builds that keep medium roll at their own Endurance (needs `end`),
                 the corpus accessibility figure of giant-crusher-adoption-gap.md section 1;
      `end_mean` mean of `need_i`; `over` share of the pool with `need_i` above the floor;
      `dmg_free` damage at `end_floor`, the weapon weightless;
      `dmg_expected` mean over the pool of `dmg_at(need_i)`, linear between grid points
                 `WEIGHT_CHARGE_END_STEP` apart; a `need_i` with no spread (or above STAT_CAP)
                 takes the damage of the highest feasible grid point, that build going heavy
                 roll rather than dropping the weapon (`INFERRED` choice);
      `factor`   `dmg_expected / dmg_at(end_row)` when `end_row` is given (the Endurance the
                 build's damage was computed at, so the charge is not counted twice), else
                 `dmg_expected / dmg_free`.
    None when the pool is empty or the weapon has no spread even at the floor."""
    if not pool:
        return None
    raw = [end_for_load(weight + p["rest"], p["rate"], p["end_bonus"]) for p in pool]
    needs = [min(STAT_CAP + 1, max(end_floor, n)) for n in raw]
    known = [(n, p["end"]) for n, p in zip(raw, pool) if p.get("end") is not None]
    cache: dict = {}

    def at(e: int):
        if e not in cache:
            cache[e] = dmg_at(e) if e <= STAT_CAP else None
        return cache[e]

    free = at(end_floor)
    if free is None:
        return None
    top = max(needs)
    grid = list(range(end_floor, top + 1, WEIGHT_CHARGE_END_STEP))
    if grid[-1] != top:
        grid.append(top)
    pts = []
    for e in grid:
        d = at(e)
        if d is None:
            break
        pts.append((e, d))

    def interp(e: int) -> float:
        if e >= pts[-1][0]:
            return pts[-1][1]
        for (e0, d0), (e1, d1) in zip(pts, pts[1:]):
            if e0 <= e <= e1:
                return d0 + (d1 - d0) * (e - e0) / (e1 - e0)
        return pts[0][1]

    expected = statistics.fmean(interp(n) for n in needs)
    ref = free
    if end_row is not None:
        ref = at(end_row) if end_row <= pts[-1][0] and at(end_row) is not None else interp(end_row)
    return {"weight": weight, "pool": len(pool), "end_floor": end_floor, "end_row": end_row,
            "fit": (sum(n <= own for n, own in known) / len(known)) if known else None,
            "end_mean": statistics.fmean(needs), "over": sum(n > end_floor for n in needs) / len(needs),
            "dmg_free": free, "dmg_expected": expected, "factor": expected / ref if ref else 1.0}


def candidate_archetype(tables, weapon, affinity: str, level: int, two_handed: bool, need: dict) -> str:
    """The damage stat ten more points of which raise this weapon's AR most, from its requirements:
    the archetype a build around it belongs to, so its floors come from builds of that kind."""
    base = {k: max(10, need.get(k, 0)) for k in DAMAGE_STATS}
    ar0 = AR.attack_rating(tables, weapon, affinity, level, base, two_handed)["total"]
    gain = {k: AR.attack_rating(tables, weapon, affinity, level, dict(base, **{k: min(STAT_CAP, base[k] + 10)}),
                                two_handed)["total"] - ar0 for k in DAMAGE_STATS}
    return max(DAMAGE_STATS, key=lambda k: gain[k])


def sweep_floor(weapon_id: int, affinity: str, level: int, two: bool, need: dict, rl: int) -> dict:
    """A sweep candidate's survivability floor at `rl` (`_SWEEP` holds the per-RL corpus stats).
    With `_SWEEP["pools"]`, Mind and Endurance follow the spread (`_snapshots`) and only their
    minimums are here: none for Mind, the medium-roll requirement for Endurance."""
    t = _SWEEP["tables"]
    arch = candidate_archetype(t, weapon_id, affinity, level, two, need)
    fl = dict(_SWEEP["floors"][rl][arch])
    if _SWEEP.get("pools"):
        fl.update(mnd=0, end=0)
    if _SWEEP.get("roll") == "medium":
        weight = t.weapons[weapon_id + AR.AFFINITIES.index(affinity) * 100]["weight"]
        fl["end"] = max(fl["end"], medium_roll_end(weight, _SWEEP["other_load"][rl][arch]))
    return fl


def sweep_corpus_stats(rows_by_rl: dict, rls, min_peers: int, source: str) -> tuple[dict, dict]:
    """Per RL and archetype: the survivability floor and the pool's load profiles."""
    fl, load = {}, {}
    for rl in rls:
        rows = rows_by_rl[rl]
        fl[rl] = {a: floors(rows, "", min_peers, source, a)[0] for a in DAMAGE_STATS}
        load[rl] = {a: load_pool(rows, source, a, min_peers) for a in DAMAGE_STATS}
    return fl, load


def bracket_defender(rows: list[dict]) -> dict:
    """The median defender of the window, in the shape `er-mechanics-defense.damage` reads."""
    have = [r["computed"] for r in rows if r["computed"].get("defenses") and r["computed"].get("absorption")]
    if not have:
        raise SystemExit("no corpus build in the RL window carries computed defenses")
    dfn = {el: statistics.median(c["defenses"][el] for c in have) for el in ELEMENTS}
    types = ("physical", "strike", "slash", "pierce", "magic", "fire", "lightning", "holy")
    armor = {k: 1.0 - statistics.median(c["absorption"][k if k != "pierce" else "pierce"] for c in have) / 100.0
             for k in types}
    return {"defense": dfn, "armor_mult": armor, "effect_mult": {k: 1.0 for k in types}, "n": len(have)}


# --------------------------------------------------------------------------------------------
# search

_CAPS: dict = {}


def stat_caps(tables, weapon, affinity, level=None) -> dict:
    """{damage stat: highest value `spend` may raise it to}: the top soft cap of the weapon and
    affinity (`AR.soft_caps`), `STAT_CAP` for a stat with no curve. Cached per weapon row."""
    key = (weapon, affinity, level)
    if key not in _CAPS:
        if tables is None:                    # a caller whose tables load lazily (ash levers)
            # Built once: a `setdefault` default is built on every call, a full param read.
            if "_tables" not in _CAPS:
                _CAPS["_tables"] = AR.Tables(None)
            tables = _CAPS["_tables"]
        caps = {k: STAT_CAP for k in DAMAGE_STATS}
        try:
            caps.update(AR.soft_caps(tables, weapon, affinity, level))
        except (KeyError, SystemExit):
            pass
        _CAPS[key] = caps
    return _CAPS[key]


_LEVERS: list = []


def skill_levers(levers=None):
    """The skill tables (`er-mechanics-ash-levers.Levers`), built once per process: about 7 s.
    A caller that already holds a `Levers` passes it the first time, so the tables are not decoded
    twice. `optimize` builds them before it forks, so its workers share them."""
    if not _LEVERS:
        if levers is None:
            lev = sys.modules.get("er_mechanics_ash_levers")
            if lev is None:
                lev = _sibling("er-mechanics-ash-levers")
                sys.modules["er_mechanics_ash_levers"] = lev
            levers = lev.Levers()
        _LEVERS.append(levers)
    return _LEVERS[0]


_ASH_TABLE: list = []


def skill_table(tab=None):
    """`er-mechanics-ash-table.Table` on the levers `skill_levers` holds, built once per process,
    for `Scorer.skill_buff`. A caller that already holds one passes it the first time
    (`er-mechanics-ash-stats.Conflict` does). Every reader sets the weapon and stats it needs
    before it reads rows, so sharing one is safe."""
    if not _ASH_TABLE:
        if tab is None:
            T = sys.modules.get("er_mechanics_ash_table")
            if T is None:
                spec = importlib.util.spec_from_file_location("er_mechanics_ash_table",
                                                              HERE / "er-mechanics-ash-table.py")
                T = importlib.util.module_from_spec(spec)
                sys.modules["er_mechanics_ash_table"] = T
                spec.loader.exec_module(T)
            # Armor moves only the table's hyperarmor columns, never a buff's gain.
            tab = T.Table("Dagger", "Keen", dict.fromkeys(DAMAGE_STATS, 10), list(T.S.ASH_TABLE_ARMOR), True,
                          levers=skill_levers())
        _ASH_TABLE.append(tab)
    return _ASH_TABLE[0]


def _self_damage():
    """`er-mechanics-self-damage`, one copy per process under its module name, so its cost memo
    and its `er_mechanics_ashes` are the ones the levers already loaded."""
    m = sys.modules.get("er_mechanics_self_damage")
    if m is None:
        spec = importlib.util.spec_from_file_location("er_mechanics_self_damage", HERE / "er-mechanics-self-damage.py")
        m = importlib.util.module_from_spec(spec)
        sys.modules["er_mechanics_self_damage"] = m
        spec.loader.exec_module(m)
    return m


_MAX_HP: dict = {}


def _max_hp(st: dict) -> float:
    """Max HP of a build of stats `st`, no talismans (`er-mechanics-resources.Model.resources`;
    it reads VIG alone, CalcCorrectGraph 100), memoised per VIG."""
    v = st["vig"]
    if v not in _MAX_HP:
        if "model" not in _MAX_HP:
            _MAX_HP["model"] = RES.Model()
        _MAX_HP[v] = float(_MAX_HP["model"].resources({**{k: 10 for k in STATS}, "vig": v})["max_hp"])
    return _MAX_HP[v]


def skill_cast_hits(levers, weapon, affinity, sid, st, two_handed, grease=None, stance=None) -> list:
    """The hits of one cast of skill `sid` at damage stats `st` (`er-mechanics-ashes.skill_hits`,
    at the weapon's max level), with `grease` (element, flat) added to its melee hits that come
    from the weapon, times each hit's `spEffectAtkPowerCorrectRate_byPoint` (grease.md section 1).
    Skill bullets get none: a right-hand grease row is `wepParamChange 1`, and category 0 (skill
    bullets) accepts only the 0/5/6 group (ashes-of-war.md section 4). `stance` is the button a
    stance skill hands over on."""
    _, hits, _ = levers.cast(weapon, affinity, sid, {k: st[k] for k in DAMAGE_STATS}, two_handed, stance)
    if grease:
        el, flat = grease
        for h in hits:
            # A hit the cast's own weapon-buff row covers (`er-mechanics-ashes.cast_buff` 'slot':
            # Rancor Slash's 20000871, 162) has that row in the grease's slot: the two replace each
            # other (buffs.md section 3), and the cast applies its row after the grease.
            if h["kind"] == "melee" and h["from_weapon"] and not (h.get("cast_buff") or {}).get("slot"):
                by_point = levers.t.atk_extra.get(h["atk_row"], {}).get(
                    "spEffectAtkPowerCorrectRate_byPoint", 100) / 100.0
                h["attack"] = dict(h["attack"], **{el: h["attack"].get(el, 0.0) + flat * by_point})
    return hits


def skill_damage(levers, weapon, affinity, sid, st, two_handed, defender, grease=None, stance=None) -> float:
    """One cast of skill `sid` on `defender` after PvP defense: `skill_cast_hits` through
    `er-mechanics-ashes.pvp_damage` (the weapon's vsPlayer rates, each hit's FinalDamageRateParam
    row)."""
    hits = skill_cast_hits(levers, weapon, affinity, sid, st, two_handed, grease, stance)
    ash = sys.modules[type(levers.t).__module__]
    return ash.pvp_damage(levers.t, levers.t.find_weapon(weapon), hits, defender, DEF)


class Scorer:
    def __init__(self, tables, weapon, affinity, level, two_handed, objective, defender, grease=None,
                 skill=None, skill_weight=SKILL_SHARE, stance=None):
        self.args = (tables, weapon, affinity, level)
        self.two_handed, self.objective, self.defender = two_handed, objective, defender
        self.grease = grease  # (element, flat attack) or None
        self.cache: dict = {}
        # No damage stat is raised past its top soft cap (`AR.soft_caps`, user directive
        # 2026-10-04: a build past it is one nobody makes). A requirement above the cap still
        # holds, through the floor `spend` starts from.
        self.cap = stat_caps(tables, weapon, affinity, level)
        # `hit_skill`: the skill (a SwordArtsParam id or name, the weapon's own when None), its
        # share, and the stance button a stance skill is cast through.
        self.skill_weight, self.stance, self.skill_cache = skill_weight, stance, {}
        self.skill = None
        self.skill_cost = None
        #: False when the skill has no damaging hit (a buff, a step).
        self.skill_attacks = False
        #: True when the cast puts a buff on its user (`er-mechanics-ashes.skill_buffs`, effect
        #: 'buff': the roots `er-mechanics-ash-table.Table.buff_gain` reads). Its gain is part of
        #: the cast's worth (`skill_buff`). A skill that neither attacks nor buffs (a step) is no
        #: attack, and the objective is the hit alone, as line-fit's kit holds attacks only.
        self.skill_buffs = False
        self.buff_cache: dict = {}
        if objective == "hit_skill":
            lv = skill_levers()
            if skill is None:
                self.skill = lv.t.reg.weapon[lv.t.find_weapon(weapon)]["swordArtsParamId"]
            else:
                self.skill = skill if isinstance(skill, int) else lv.t.find_arts(skill)
            self.skill_attacks = bool(skill_cast_hits(lv, weapon, affinity, self.skill, dict.fromkeys(DAMAGE_STATS, 99),
                                                      two_handed, None, stance))
            ash = sys.modules[type(lv.t).__module__]
            prof = ash.skill_profile(lv.t, self.skill, lv.t.find_weapon(weapon), level, two_handed, stance)
            if any(s.get("effect") == "buff" for s in ash.skill_buffs(lv.t, prof)):
                # A buff the table prices at nothing even at 99 in every damage stat (Sacred Order,
                # whose rows change no hit on a player; a cast the table gives no row) is no part
                # of the cast's worth.
                self.skill_buffs = True
                self.skill_buffs = self.skill_buff(dict.fromkeys(DAMAGE_STATS, STAT_CAP)) > 0.0
                self.buff_cache.clear()
            # What one cast takes from its own user: `changeHpRate` percent of max HP plus
            # `changeHpPoint` (`er-mechanics-self-damage.skill_cost`, `VERIFIED` 2.7.2.0 there),
            # charged against the cast whether or not it hits.
            self.skill_cost = _self_damage().skill_cost(lv.t, self.skill, lv.t.find_weapon(weapon), level,
                                                        two_handed, stance)

    def skill_hp_cost(self, st: dict) -> float:
        """HP one cast of the skill takes from a build of stats `st`: its `skill_cost` at the build's
        max HP (`er-mechanics-resources.Model.resources`, no talismans), 0 for a skill that takes
        none. A cost row that needs the caster's own status resistance is not priced
        (`er-mechanics-self-damage.status_cost`)."""
        if not self.skill_cost or not (self.skill_cost["pct"] or self.skill_cost["flat"]):
            return 0.0
        return _self_damage().cost_at(self.skill_cost, _max_hp(st))

    def skill_buff(self, st: dict) -> float:
        """HP the buff one cast puts on its user adds to the hits after it, at damage stats `st`:
        the `added` of the ash table's own row for this skill, weapon, affinity, grip and stance
        (`er-mechanics-ash-table.Table.rows`, whose `Table.buff_gain` reads every buff row through
        `er-mechanics-buffs.Buffs.attack_context` on the carrier's own AR at `st`, so a rate, a
        flat add and a scaling-rate add move with the stats as they do in the game's AR). 0 for a
        skill with no buff, or one the table gives no row (unmet requirement, blacklisted,
        untimed). Cached by the damage stats.

        The table values the buff on the ungreased carrier against the RL 150 window's defender,
        and its coverage (a next-hit row on one follow-up, a timed row on the follow-up plus the
        R1 chain for the rest of one 5 s engagement) is its own (`INFERRED` there, `BUFF_MODEL`).
        Status the buff builds (Seppuku's bleed) stays out, as it does for every hit here.

        On a greased build a buff whose rows sit in the weapon-buff slot (`spCategory` 162/163,
        `er-mechanics-buffs.WEAPON_BUFF_CATS`: War Cry, Royal Knight's Resolve, Sacred Blade, ...)
        is worth nothing: the slot holds one entry, so the grease and the buff replace each other
        (`VERIFIED`, buffs.md section 3), and the grease the hit is scored with holds it, as
        `er-mechanics-buffs.Buffs.kit_factors(drop_skill_weapon_buffs=True)` does for a greased kit.
        Whether a player would cast the buff in place of the grease is the other affinity's
        question: the ungreased configuration prices the buff."""
        if not self.skill_buffs:
            return 0.0
        key = tuple(st[k] for k in DAMAGE_STATS)
        if key not in self.buff_cache:
            _, w, a, _ = self.args
            tab = skill_table()
            tab.set_weapon(w, a)
            tab.stats = {k: st[k] for k in DAMAGE_STATS}
            row = next((r for r in tab.rows((self.two_handed,), only={self.skill})
                        if r.get("stance") == self.stance), None)
            buff = (row or {}).get("buff") or {}
            added = float(buff.get("added") or 0.0)
            if added and self.grease:
                B, m, _, _ = tab.buff_tables()
                # A row dies with the row that keeps it on (`buff["keepers"]`, `Buffs.kept_on`), so
                # a keeper in the slot counts too: Sacred Order's 1849 (20) lives on 1841 (162).
                if any(m.sp[i]["spCategory"] in B.WEAPON_BUFF_CATS
                       for i in [*(buff.get("rows") or ()), *(buff.get("keepers") or ())]):
                    added = 0.0
            self.buff_cache[key] = added
        return self.buff_cache[key]

    def cast_damage(self, st: dict) -> float:
        """One cast of the skill on the defender (`skill_damage`), 0 for one with no damaging hit;
        cached by the damage stats."""
        key = tuple(st[k] for k in DAMAGE_STATS)
        if key not in self.skill_cache:
            _, w, a, _ = self.args
            self.skill_cache[key] = skill_damage(skill_levers(), w, a, self.skill, st, self.two_handed,
                                                 self.defender, self.grease, self.stance) \
                if self.skill_attacks else 0.0
        return self.skill_cache[key]

    def skill_score(self, st: dict) -> float:
        """One cast of the skill on the defender (`cast_damage`), less the HP it takes from its
        user (`skill_hp_cost`), plus what its buff adds to the hits after it (`skill_buff`): the
        net is HP dealt less HP paid, the punish model's currency
        (`er-mechanics-attack-similarity`)."""
        return self.cast_damage(st) - self.skill_hp_cost(st) + self.skill_buff(st)

    def combine(self, hit: float, skill: float) -> float:
        """The `hit_skill` objective from its two parts: the hit alone for a skill that neither
        attacks nor buffs, else each at its share."""
        if not (self.skill_attacks or self.skill_buffs):
            return hit
        return (1.0 - self.skill_weight) * hit + self.skill_weight * skill

    def hit_score(self, st: dict) -> float:
        """The `damage` objective: one motion-value-100 hit on the defender."""
        return DEF.damage(self.by_element(st), 100.0, self.defender)["total"]

    def ar(self, st: dict) -> dict:
        key = tuple(st[k] for k in DAMAGE_STATS)
        if key not in self.cache:
            t, w, a, lv = self.args
            self.cache[key] = AR.attack_rating(t, w, a, lv, {k: st[k] for k in DAMAGE_STATS}, self.two_handed)
        return self.cache[key]

    def by_element(self, st: dict) -> dict:
        r = self.ar(st)
        by = {el: r["damage"].get(el, {}).get("total", 0.0) for el in ELEMENTS}
        if self.grease:
            by[self.grease[0]] += self.grease[1]
        return by

    def score(self, st: dict) -> float:
        if self.objective == "spell_buff":
            # A catalyst's sorcery or incantation scaling; one that does both counts its better.
            return max(self.ar(st)["spell_buff"].values(), default=0.0)
        if self.objective == "hit_skill":
            if not (self.skill_attacks or self.skill_buffs):
                return self.hit_score(st)
            return self.combine(self.hit_score(st), self.skill_score(st))
        by = self.by_element(st)
        if self.objective == "ar":
            return sum(by.values())
        return DEF.damage(by, 100.0, self.defender)["total"]


def requirements(tables, weapon: str, affinity: str, level: int, two_handed: bool) -> dict:
    """The smallest value of each damage stat at which that stat stops costing the 40% penalty.
    Found by asking the calculator rather than re-reading requirement fields, so two-handing and
    anything else it models are honoured by construction."""
    need = {}
    base = {k: STAT_CAP for k in DAMAGE_STATS}
    for k in DAMAGE_STATS:
        lo, hi = 0, STAT_CAP
        # The penalty drops the element's multiplier below 1, so its scaling term turns negative;
        # it is a step in the stat, so the first value that clears it bisects cleanly.
        while lo < hi:
            mid = (lo + hi) // 2
            r = AR.attack_rating(tables, weapon, affinity, level, dict(base, **{k: mid}), two_handed)
            if any(v.get("scaling", 0.0) < 0 for v in r["damage"].values()):
                lo = mid + 1
            else:
                hi = mid
        need[k] = lo
    return need


def spend(st: dict, points: int, scorer: Scorer, stats=DAMAGE_STATS) -> tuple[dict, int]:
    st = dict(st)
    cur = scorer.score(st)
    while points > 0:
        best = None
        for k in stats:
            for n in range(1, min(LOOKAHEAD, points, scorer.cap.get(k, STAT_CAP) - st[k]) + 1):
                gain = (scorer.score(dict(st, **{k: st[k] + n})) - cur) / n
                if best is None or gain > best[0]:
                    best = (gain, k, n)
        if best is None or best[0] <= 0:
            break
        _, k, n = best
        st[k] += n
        points -= n
        cur = scorer.score(st)
    # Swap pass: move one point from any stat above its floor to any other, while it helps.
    improved = True
    while improved:
        improved = False
        for a in stats:
            for b in stats:
                if a == b or st[a] <= scorer.floor[a] or st[b] >= scorer.cap.get(b, STAT_CAP):
                    continue
                trial = dict(st, **{a: st[a] - 1, b: st[b] + 1})
                s = scorer.score(trial)
                if s > cur + 1e-9:
                    st, cur, improved = trial, s, True
    return st, points


PHYSICAL_AFFINITIES = {"Standard", "Heavy", "Keen", "Quality"}
_PHYSICAL: dict = {}


def physical_build(tables, st: dict, defender: dict) -> tuple[bool, int, int]:
    """Whether a stat block is a physical build, and the vote behind it.

    Every infusable armament the stats can wield (some grip meets every requirement) votes with
    the affinity that deals it the most damage per hit on `defender`, grease left out so the
    answer does not assume itself. The build is physical when most votes land on Standard,
    Heavy, Keen or Quality, the affinities a grease can be applied to. Returns (physical,
    physical votes, votes).

    The vote is by damage and not by AR because AR sums a split weapon's elements at face value:
    measured on STR 88 / DEX 9, Fire wins 90 of 98 votes by AR and Heavy wins 95 of 98 by damage,
    since each element meets its own defense and a split hit loses more to it."""
    # The defender is in the key: each RL window has its own median defender, and the vote is by
    # damage on it, so a verdict cached under one window's defender is wrong for another's. Keyed
    # by the stats alone, the answer depended on which RL a process happened to ask first.
    key = (tuple(st[k] for k in DAMAGE_STATS), json.dumps(defender, sort_keys=True))
    if key in _PHYSICAL:
        return _PHYSICAL[key]
    dmg = {k: st[k] for k in DAMAGE_STATS}
    real = _real_weapon_ids()
    phys = votes = 0
    for base_id, wep in tables.weapons.items():
        if base_id % 10000 or wep.get("gemMountType") != INFUSABLE_GEM_MOUNT or not tables.names.get(base_id):
            continue
        if (real and base_id not in real) or wep.get("wepType") in AMMO_WEP_TYPES:
            continue
        best = (-1.0, None)
        for aff in affinities(tables, base_id):
            row = tables.weapons[base_id + AR.AFFINITIES.index(aff) * 100]
            level = tables.max_level(row["reinforceTypeId"])
            for two in (False, True):
                r = AR.attack_rating(tables, base_id, aff, level, dmg, two)
                if any(v.get("scaling", 0.0) < 0 for v in r["damage"].values()):
                    continue
                by = {el: r["damage"].get(el, {}).get("total", 0.0) for el in ELEMENTS}
                d = DEF.damage(by, 100.0, defender)["total"]
                if d > best[0]:
                    best = (d, aff)
        if best[1]:
            votes += 1
            phys += best[1] in PHYSICAL_AFFINITIES
    _PHYSICAL[key] = (votes > 0 and 2 * phys > votes, phys, votes)
    return _PHYSICAL[key]


def _real_weapon_ids() -> set:
    """Armament rows the game's own message files name (`scripts/er-builds-catalog.py`), so cut
    content with a regulation row does not vote."""
    path = CACHE / "catalog.json"
    return set(json.loads(path.read_text())["armament"].values()) if path.exists() else set()


def greasable(tables, weapon, affinity) -> bool:
    """`isEnhance` on the affinity row: `CanUseGoods` refuses a grease without it (grease.md)."""
    return bool(tables.weapons[tables.find_weapon(weapon, affinity)].get("isEnhance"))


def grease_options(tables, weapon, affinity, tier):
    if tier is None or not greasable(tables, weapon, affinity):
        return [None]
    return [None] + [(el, GREASES[tier]) for el in GREASE_ELEMENTS]


def optimize(tables, model, weapon, rl, two_handed, objective, floor, defender, affinities,
             grease_tier=None, keep=10, pool=None, pinned=(), skill=None, skill_weight=SKILL_SHARE):
    """Every class and affinity; a greasable affinity is also tried with each grease element of
    `grease_tier`. Greased results are kept only when the spread they land on is a physical build
    (`physical_build`); that check costs about a second, so it runs on results in score order and
    stops once enough have passed. With `pool` (`conditioning_pool`), each spread's Mind and
    Endurance floors follow it (`spend_floored`) and `floor` is only a minimum; each result's
    `floors` is what it was spent from. `skill` and `skill_weight` are the `hit_skill`
    objective's (`Scorer`)."""
    import multiprocessing as mp
    if objective == "hit_skill":
        skill_levers()  # decoded once here, so the forked workers inherit it
        skill_table()   # and the ash table a buff skill is priced by (`Scorer.skill_buff`)
    jobs = []
    for aff in affinities:
        try:
            probe = AR.attack_rating(tables, weapon, aff, 0, {k: 10 for k in DAMAGE_STATS}, two_handed)
        except (KeyError, ValueError, SystemExit):
            continue
        level = probe["max_level"]
        need = requirements(tables, weapon, aff, level, two_handed)
        for grease in grease_options(tables, weapon, aff, grease_tier):
            for cls in RES.CLASS_ROWS:
                cls_level, base = model.class_base(cls)
                st = {k: max(base[k], floor.get(k, 0), need.get(k, 0)) for k in STATS}
                if rl - (sum(st.values()) - LEVEL_OFFSET) < 0 or rl < cls_level:
                    continue
                jobs.append((cls, aff, level, grease, st))
    _OPT.update(tables=tables, weapon=weapon, rl=rl, two=two_handed, objective=objective, defender=defender,
                pool=pool, pinned=frozenset(pinned), skill=skill, skill_weight=skill_weight)
    with mp.get_context("fork").Pool() as pool:
        results = [r for r in pool.map(_optimize_one, jobs) if r]
    results.sort(key=lambda r: -r["score"])
    kept = []
    for r in results:
        if r["grease"] and not physical_build(tables, r["stats"], defender)[0]:
            continue
        kept.append(r)
        if len(kept) > keep:
            break
    return kept


def weapon_best(tables, rows, weapon, rl, two_handed=False, objective="damage", pins=None, affinity=None,
                min_peers=15, source="pvp", roll="medium", grease_tier="dlc-drawstring", keep=10,
                skill=None, skill_weight=SKILL_SHARE) -> dict:
    """The single-weapon search the CLI runs, as a call over corpus `rows` (`corpus_rows` of the RL
    window): Vigor floored from the weapon's archetype pool, Mind and Endurance following the
    spread with Endurance at least the medium-roll requirement under `roll` "medium", `pins`
    ({stat: value}) fixed, and `optimize` over every class and `affinity` (all the weapon has by
    default). Returns the results, best first, with what they were floored from. `skill` and
    `skill_weight` are the `hit_skill` objective's (`Scorer`)."""
    base_id = tables.find_weapon(weapon)
    # The archetype of the first affinity asked for (Standard by default) picks the floor pool.
    aff0 = (affinity or ["Standard"])[0]
    lvl0 = tables.max_level(tables.weapons[tables.find_weapon(weapon, aff0)]["reinforceTypeId"])
    arch = candidate_archetype(tables, weapon, aff0, lvl0, two_handed,
                               requirements(tables, weapon, aff0, lvl0, two_handed))
    fl, n_peers, scope = floors(rows, weapon, min_peers, source, arch)
    pool, pool_scope = conditioning_pool(rows, source)
    # Mind and Endurance follow the spread (`spend_floored`); what is left of them here is a minimum.
    fl.update(mnd=0, end=0)
    roll_end = 0
    if roll == "medium":
        roll_end = fl["end"] = medium_roll_end(tables.weapons[base_id]["weight"],
                                               load_pool(rows, source, arch, min_peers))
    fl.update(pins or {})
    dfn = bracket_defender(rows)
    res = optimize(tables, RES.Model(), weapon, rl, two_handed, objective, fl, dfn,
                   affinity or affinities(tables, base_id), grease_tier, keep, pool=pool, pinned=set(pins or ()),
                   skill=skill, skill_weight=skill_weight)
    return {"results": res, "floors": fl, "defender": dfn, "scope": scope, "pool": pool, "pool_scope": pool_scope,
            "n_peers": n_peers, "roll_end": roll_end}


_OPT: dict = {}


def _optimize_one(job):
    cls, aff, level, grease, st = job
    o = _OPT
    scorer = Scorer(o["tables"], o["weapon"], aff, level, o["two"], o["objective"], o["defender"], grease,
                    o.get("skill"), o.get("skill_weight", SKILL_SHARE))
    spent = spend_floored(st, o["rl"], scorer, o.get("pool"), o.get("pinned", ()))
    if spent is None:
        return None
    st, fl = spent
    out = {"class": cls, "affinity": aff, "level": level, "stats": st, "grease": grease, "floors": fl,
           "score": scorer.score(st), "ar": scorer.ar(st), "by_element": scorer.by_element(st)}
    if scorer.skill is not None:
        out.update(hit=scorer.hit_score(st), skill_damage=scorer.skill_score(st), skill_id=scorer.skill,
                   skill_buff=scorer.skill_buff(st))
    return out


# --------------------------------------------------------------------------------------------
# weapons for a stat block

AMMO_WEP_TYPES = {81, 83, 85, 86}  # arrows, greatarrows, bolts, greatbolts: not wielded
INFUSABLE_GEM_MOUNT = 2


def affinities(tables, base_id: int) -> list[str]:
    """The affinities a player can actually give this weapon.

    A weapon that takes no ash of war (`gemMountType` other than 2) still has a full set of
    affinity rows in the regulation, e.g. Serpentbone Blade, but they are placeholders that no
    whetblade can reach, so it gets its standard row only."""
    if tables.weapons[base_id].get("gemMountType") != INFUSABLE_GEM_MOUNT:
        return ["Standard"]
    return [a for i, a in enumerate(AR.AFFINITIES) if base_id + i * 100 in tables.weapons]


def weapons_for(tables, stats: dict, objective: str, defender: dict, catalog: Path,
                grease_tier=None, skill_weight: float = SKILL_SHARE) -> list[dict]:
    """Every weapon's best affinity, grip and grease at `stats`, ranked by `objective`; under
    `hit_skill` each weapon counts its own skill (`Scorer`)."""
    greased = grease_tier is not None and physical_build(tables, stats, defender)[0]
    names = json.loads(catalog.read_text())["armament"] if catalog.exists() else {}
    real = set(names.values())
    out = []
    for base_id, wep in tables.weapons.items():
        if base_id % 10000 or (real and base_id not in real) or wep.get("wepType") in AMMO_WEP_TYPES:
            continue
        name = tables.names.get(base_id)
        if not name:
            continue
        for aff in affinities(tables, base_id):
            aff_i = AR.AFFINITIES.index(aff)
            level = tables.max_level(tables.weapons[base_id + aff_i * 100]["reinforceTypeId"])
            for two in (False, True):
                r = AR.attack_rating(tables, base_id, aff, level, stats, two)
                if any(v.get("scaling", 0.0) < 0 for v in r["damage"].values()):
                    continue  # a requirement is unmet
                options = [None]
                if greased and tables.weapons[base_id + aff_i * 100].get("isEnhance"):
                    options = [(el, GREASES[grease_tier]) for el in GREASE_ELEMENTS]
                for g in options:
                    by = {el: r["damage"].get(el, {}).get("total", 0.0) for el in ELEMENTS}
                    if g:
                        by[g[0]] += g[1]
                    score = sum(by.values()) if objective == "ar" else DEF.damage(by, 100.0, defender)["total"]
                    row = {"name": name, "affinity": aff, "level": level, "two": two,
                           "score": score, "ar": r, "grease": g, "total_ar": sum(by.values())}
                    if objective == "hit_skill":
                        # The weapon's own skill through `Scorer`, buff and all. The block's VIG,
                        # when given, prices the cast's HP cost; without it the cost is left out.
                        sc = Scorer(tables, base_id, aff, level, two, "hit_skill", defender, g,
                                    skill_weight=skill_weight)
                        sk = sc.skill_score(stats) if "vig" in stats else \
                            sc.cast_damage(stats) + sc.skill_buff(stats)
                        row.update(hit=score, skill_damage=sk, score=sc.combine(score, sk))
                    out.append(row)
    # One row per weapon: its best affinity and grip.
    best: dict[str, dict] = {}
    for r in out:
        if r["name"] not in best or r["score"] > best[r["name"]]["score"]:
            best[r["name"]] = r
    return sorted(best.values(), key=lambda r: -r["score"])


# --------------------------------------------------------------------------------------------
# quality sweep: does Quality ever win on a build made for another affinity?

QUALITY = "Quality"
SWEEP_CLASS = "Wretch"  # every base stat 10 at level 1, so no class shapes the spread
_SWEEP: dict = {}


def _snapshots(tables, weapon_id, aff, level, two, floor, need, rls, defender,
               objective="ar", grease=None, base=None, pinned=()) -> dict:
    """Optimise one affinity for every RL in `rls` from a single greedy walk.

    The walk from the floors to the highest RL passes through every lower RL's point count, so
    each RL takes the state the walk held there and then runs its own swap pass. `base` is a
    starting class's level-1 stats; without it every stat starts at 10, the Wretch. With
    `_SWEEP["pools"]` set, an RL whose spread builds like it would floor higher in a
    `CONDITIONED` stat not in `pinned` is walked again on its own from the raised floor, the way
    `spend_floored` does it."""
    out = _walk_snapshots(tables, weapon_id, aff, level, two, floor, need, rls, defender, objective, grease, base)
    pools = _SWEEP.get("pools")
    if not pools:
        return out
    start = {k: max((base or {}).get(k, 10), floor.get(k, 0), need.get(k, 0)) for k in STATS}
    for rl in list(out):
        fl = dict(floor)
        for _ in range(CONDITION_ROUNDS):
            raise_to = {k: v for k, v in conditioned_floors(pools[rl], out[rl][0], start).items()
                        if k not in pinned and v > max(fl.get(k, 0), start[k])}
            if not raise_to:
                break
            fl.update(raise_to)
            again = _walk_snapshots(tables, weapon_id, aff, level, two, fl, need, [rl], defender, objective,
                                    grease, base)
            if rl not in again:
                del out[rl]
                break
            out[rl] = again[rl]
    return out


def _walk_snapshots(tables, weapon_id, aff, level, two, floor, need, rls, defender,
                    objective="ar", grease=None, base=None) -> dict:
    """`_snapshots`' greedy walk, without the conditioned floors. A `hit_skill` walk counts the
    weapon's own skill at `_SWEEP["skill_weight"]`."""
    scorer = Scorer(tables, weapon_id, aff, level, two, objective, defender, grease,
                    skill_weight=_SWEEP.get("skill_weight", SKILL_SHARE))
    start = {k: max((base or {}).get(k, 10), floor.get(k, 0), need.get(k, 0)) for k in STATS}
    scorer.floor = dict(start)
    used = sum(start.values()) - LEVEL_OFFSET
    out = {}
    st = dict(start)
    for rl in sorted(rls):
        if rl < used:
            continue
        spent = sum(st.values()) - LEVEL_OFFSET
        st, _ = spend(st, rl - spent, scorer)
        # A look-ahead step can land a few points short of this RL when no stat gains; top up
        # survival so every snapshot sits exactly at its RL.
        gap = rl - (sum(st.values()) - LEVEL_OFFSET)
        for k in ("vig", "end", "mnd"):
            add = min(gap, STAT_CAP - st[k])
            st[k] += add
            gap -= add
        out[rl] = (dict(st), scorer.score(st))
    return out


def _sweep_one(job):
    weapon_id, two = job
    t = _SWEEP["tables"]
    rls, floors_by_rl = _SWEEP["rls"], _SWEEP["floors"]
    affs = affinities(t, weapon_id)
    if QUALITY not in affs or len(affs) < 2:
        return []
    level = t.max_level(t.weapons[weapon_id]["reinforceTypeId"])
    rows = []
    best: dict = {}  # rl -> (ar, affinity, stats)
    for aff in affs:
        if aff == QUALITY:
            continue
        need = requirements(t, weapon_id, aff, level, two)
        # Floors differ per RL window, so each RL gets its own walk only when its floors differ.
        by_floor: dict = {}
        for rl in rls:
            fl = sweep_floor(weapon_id, aff, level, two, need, rl)
            by_floor.setdefault(tuple(sorted(fl.items())), []).append(rl)
        for floor_key, group in by_floor.items():
            for rl, (st, ar) in _snapshots(t, weapon_id, aff, level, two, dict(floor_key), need, group,
                                           None).items():
                if rl not in best or ar > best[rl][0]:
                    best[rl] = (ar, aff, st)
    if best:
        for rl, (ar, aff, st) in sorted(best.items()):
            dmg = {k: st[k] for k in DAMAGE_STATS}
            per = {a: AR.attack_rating(t, weapon_id, a, level, dmg, two)["total"] for a in affs}
            top = max(per, key=per.get)
            rows.append({"weapon": t.names.get(weapon_id), "two": two, "rl": rl, "built_for": aff,
                         "built_ar": ar, "quality_ar": per[QUALITY], "best_on_build": top,
                         "best_ar": per[top], "stats": st})
    return rows


def quality_sweep(tables, rows_by_rl, rls, grips, jobs, out_path: Path, min_peers: int,
                  source: str = "pvp", roll: str = "medium") -> list[dict]:
    import multiprocessing as mp
    fl, load = sweep_corpus_stats(rows_by_rl, rls, min_peers, source)
    _SWEEP.update(tables=tables, rls=rls, floors=fl, other_load=load, roll=roll,
                  pools={rl: conditioning_pool(rows_by_rl[rl], source)[0] for rl in rls})
    weapon_ids = sorted(i for i in tables.weapons if i % 10000 == 0 and i + 300 in tables.weapons
                        and tables.names.get(i))
    work = [(w, two) for w in weapon_ids for two in grips]
    with mp.get_context("fork").Pool(jobs) as pool:
        results = [r for part in pool.imap_unordered(_sweep_one, work) for r in part]
    results.sort(key=lambda r: (r["weapon"], r["two"], r["rl"]))
    out_path.write_text("\n".join(json.dumps(r) for r in results) + "\n")
    return results


# --------------------------------------------------------------------------------------------
# grease sweep: buffable affinity plus grease against the best affinity that cannot be greased

# `SpEffectParam` <element>AttackPower of each grease's effect, read from the 1.17.1 regulation.
# That it is added flat to the element's attack, unscaled, is `COMMUNITY`, not traced.
GREASES = {
    "dlc-drawstring": 135,  # Drawstring Messmerfire/Dragonbolt/Royal Magic/Golden, 25 s
    "dlc": 120,             # Messmerfire/Dragonbolt/Royal Magic/Golden Grease, 60 s
    "drawstring": 110,      # Drawstring Fire/Lightning/Magic/Holy Grease, 11 s
    "base": 85,             # Fire/Lightning/Magic/Holy Grease, 60 s
}
GREASE_ELEMENTS = ("fire", "lightning", "magic", "holy")
GREASE_NAMES = {
    "dlc-drawstring": {"fire": "Drawstring Messmerfire Grease", "lightning": "Drawstring Dragonbolt Grease",
                       "magic": "Drawstring Royal Magic Grease", "holy": "Drawstring Golden Grease"},
    "dlc": {"fire": "Messmerfire Grease", "lightning": "Dragonbolt Grease",
            "magic": "Royal Magic Grease", "holy": "Golden Grease"},
    "drawstring": {el: f"Drawstring {el.title()} Grease" for el in GREASE_ELEMENTS},
    "base": {el: f"{el.title()} Grease" for el in GREASE_ELEMENTS},
}


#: Weapon types the fixed-affinity half of the grease sweep leaves out: ammunition, bows,
#: crossbows and ballistae (their damage is the projectile's), staves and seals (their damage is
#: the spell's), throwables and consumable-like rows (type 0), Unarmed and perfume bottles.
SWEEP_SKIP_WEP_TYPES = AMMO_WEP_TYPES | {0, 33, 50, 51, 53, 55, 56, 57, 61, 89}


def sweep_kind(tables, weapon_id: int, real: set) -> str | None:
    """How the grease sweep treats a weapon, or None when it skips it.

    `greasable`: an ash-of-war weapon with at least one greasable and one ungreasable affinity,
    the original sweep (greased buffable affinity against the best ungreasable one). The other two
    were left out before 2026-09-29 and are swept since, every affinity they have tried, greased
    only where `isEnhance` allows it: `unique`, a weapon that takes no ash of war (its one
    affinity and its own skill), and `ungreasable`, an ash-of-war weapon none of whose affinities
    takes grease (shields, hand-to-hand arts, Smithscript weapons). Those two skip weapons the
    game's message files do not name and `SWEEP_SKIP_WEP_TYPES`."""
    affs = affinities(tables, weapon_id)
    ids = [weapon_id + AR.AFFINITIES.index(a) * 100 for a in affs]
    buff = sum(bool(tables.weapons[i].get("isEnhance")) for i in ids)
    if buff and buff < len(ids):
        return "greasable"
    wep = tables.weapons[weapon_id]
    if (real and weapon_id not in real) or wep.get("wepType") in SWEEP_SKIP_WEP_TYPES:
        return None
    return "unique" if wep.get("gemMountType") != INFUSABLE_GEM_MOUNT else "ungreasable"


def _grease_one(job):
    weapon_id, two = job
    t = _SWEEP["tables"]
    rls, dfn, amount = _SWEEP["rls"], _SWEEP["defender"], _SWEEP["amount"]
    kind = sweep_kind(t, weapon_id, _SWEEP.get("real") or set())
    if kind is None:
        return []
    affs = affinities(t, weapon_id)
    ids = {a: weapon_id + AR.AFFINITIES.index(a) * 100 for a in affs}
    buff = [a for a in affs if t.weapons[ids[a]].get("isEnhance")]
    level = t.max_level(t.weapons[weapon_id]["reinforceTypeId"])
    rows = []
    cand: dict = {}  # rl -> list of (damage, affinity, grease element or None, stats, class)
    needs: dict = {}
    classes = _SWEEP.get("classes") or [(SWEEP_CLASS, None)]
    for aff in affs:
        need = needs[aff] = requirements(t, weapon_id, aff, level, two)
        by_floor: dict = {}
        for rl in rls:
            fl = sweep_floor(weapon_id, aff, level, two, need, rl)
            by_floor.setdefault(tuple(sorted(fl.items())), []).append(rl)
        greases = [(el, amount) for el in GREASE_ELEMENTS] if aff in buff and amount else []
        # The original sweep tries a buffable affinity greased only; a fixed-affinity weapon is
        # also tried without, since it may have no ungreasable affinity to fall back on. With no
        # grease (`--grease none`, amount None: a duel, whose ladder bans every damage grease)
        # every affinity is tried ungreased, Standard, Heavy, Keen and Quality included, so
        # `elemental` is the best ungreased build over all of them.
        if aff not in buff or kind != "greasable" or not amount:
            greases = [None] + greases
        for floor_key, group in by_floor.items():
            for g in greases:
                for cls, base in classes:
                    snaps = _snapshots(t, weapon_id, aff, level, two, dict(floor_key), need, group, dfn,
                                       _SWEEP.get("objective", "damage"), g, base)
                    for rl, (st, dmg) in snaps.items():
                        cand.setdefault(rl, []).append((dmg, aff, g[0] if g else None, st, cls))
    for rl, cs in sorted(cand.items()):
        e = max((c for c in cs if c[2] is None), key=lambda c: c[0], default=None)
        b = max((c for c in cs if c[2] is not None), key=lambda c: c[0], default=None)
        q = max((c for c in cs if c[1] == QUALITY and c[2] is not None), key=lambda c: c[0], default=None)
        row = {"weapon": t.names.get(weapon_id), "two": two, "rl": rl, "kind": kind,
               "elemental": {"dmg": e[0], "aff": e[1], "stats": e[3], "class": e[4]} if e else None,
               "greased": {"dmg": b[0], "aff": b[1], "grease": b[2], "stats": b[3], "class": b[4]} if b else None,
               "quality": ({"dmg": q[0], "grease": q[2], "stats": q[3], "class": q[4]} if q else None)}
        # The weight charge of the configuration `er-builds-pvp.build_for` picks (highest damage).
        win = max((c for c in (e, b, q) if c), key=lambda c: c[0])
        row["weight"] = _row_weight_charge(t, weapon_id, win[1], level, two, needs[win[1]], rl, dfn,
                                           (win[2], amount) if win[2] else None, win[3]["end"])
        rows.append(row)
    return rows


def _row_weight_charge(t, weapon_id, aff, level, two, need, rl, dfn, grease, end_row):
    """`weight_charge` for one sweep configuration at one RL, `dmg_at` being the sweep's walk
    with the Endurance floor set to each grid value."""
    if not _SWEEP.get("weight_charge", True):
        return None
    arch = candidate_archetype(t, weapon_id, aff, level, two, need)
    base = dict(_SWEEP["floors"][rl][arch])
    if _SWEEP.get("pools"):
        base["mnd"] = 0
    pool = _SWEEP["other_load"][rl][arch]
    weight = t.weapons[weapon_id + AR.AFFINITIES.index(aff) * 100]["weight"]

    def dmg_at(e):
        # Endurance is the variable here, so only Mind follows the spread.
        snap = _snapshots(t, weapon_id, aff, level, two, dict(base, end=e), need, [rl], dfn,
                          _SWEEP.get("objective", "damage"), grease, pinned=("end",))
        return snap[rl][1] if rl in snap else None

    wc = weight_charge(weight, pool, base["end"], dmg_at, end_row)
    if wc:
        wc["archetype"] = arch
    return wc


def grease_sweep(tables, rows_by_rl, rls, grips, jobs, amount, defender, out_path, min_peers,
                 source: str = "pvp", roll: str = "medium", charge: bool = True, every_class: bool = False,
                 objective: str = "damage", skill_weight: float = SKILL_SHARE):
    """`objective` is what every row's `dmg` is: `damage` (the board ranking's), or `hit_skill`
    with each weapon's own skill at `skill_weight`."""
    import multiprocessing as mp
    fl, load = sweep_corpus_stats(rows_by_rl, rls, min_peers, source)
    classes = None
    if every_class:
        model = RES.Model()
        classes = [(cls, model.class_base(cls)[1]) for cls in RES.CLASS_ROWS]
    if objective == "hit_skill":
        skill_levers()  # decoded once here, so the forked workers inherit it
        skill_table()   # and the ash table a buff skill is priced by (`Scorer.skill_buff`)
    _SWEEP.update(tables=tables, rls=rls, defender=defender, amount=amount, floors=fl, other_load=load,
                  roll=roll, real=_real_weapon_ids(), weight_charge=charge, classes=classes,
                  pools={rl: conditioning_pool(rows_by_rl[rl], source)[0] for rl in rls},
                  objective=objective, skill_weight=skill_weight)
    weapon_ids = sorted(i for i in tables.weapons if i % 10000 == 0 and tables.names.get(i))
    work = [(w, two) for w in weapon_ids for two in grips]
    with mp.get_context("fork").Pool(jobs) as pool:
        results = [r for part in pool.imap_unordered(_grease_one, work) for r in part]
    results.sort(key=lambda r: (r["weapon"], r["two"], r["rl"]))
    # Written beside the target and renamed over it, so a reader never sees half a file.
    tmp = out_path.with_name(out_path.name + ".partial")
    tmp.write_text("\n".join(json.dumps(r) for r in results) + "\n")
    os.replace(tmp, out_path)
    return results


# --------------------------------------------------------------------------------------------
# gear

def gear(weapon: str, affinity: str, model_path: Path, n: int) -> dict:
    if not model_path.exists():
        return {}
    m = EMBED.load_model(model_path)
    vocab = {t: i for i, t in enumerate(m["vocab"])}
    idx = [vocab[t] for t in (f"w:{weapon}", f"wa:{weapon}|{affinity}") if t in vocab]
    if not idx:
        return {}
    x = np.zeros(len(vocab), dtype=np.float32)
    x[idx] = 1
    s = x @ m["B"]
    s[idx] = -np.inf
    out = {}
    for kind in ("t", "a", "aow", "ct", "gr"):
        out[EMBED.KINDS[kind]] = [m["vocab"][j].split(":", 1)[1] for j in np.argsort(-s)
                                  if m["vocab"][j].startswith(kind + ":") and s[j] > 0][:n]
    return out


# --------------------------------------------------------------------------------------------
# self test

def selftest() -> int:
    ok = True

    def check(cond, msg):
        nonlocal ok
        print(("ok   " if cond else "FAIL ") + msg)
        ok = ok and bool(cond)

    # end_for_load against the curve.
    check(all(end_for_load(w) <= end_for_load(w + 5) for w in range(0, 120, 5)),
          "end_for_load never falls as the load rises")
    check(end_for_load(10_000.0) == STAT_CAP + 1, "a load no Endurance carries at medium roll returns STAT_CAP + 1")
    check(end_for_load(60.0, rate=1.15) <= end_for_load(60.0), "a max-load multiplier never raises the Endurance needed")

    # weight_charge on synthetic kits: linear damage in Endurance above a floor of 40.
    def lin(e):
        return 1000.0 - 5.0 * (e - 40)

    light = [{"rest": 20.0, "rate": 1.0, "end_bonus": 0, "end": 45}] * 4
    wc = weight_charge(1.0, light, 40, lin)
    check(wc and wc["over"] == 0 and abs(wc["factor"] - 1.0) < 1e-9 and wc["fit"] == 1.0,
          "a weapon every kit carries at the floor costs nothing and fits every build")
    mixed = [{"rest": r, "rate": 1.0, "end_bonus": 0, "end": 45} for r in (20.0, 40.0, 55.0, 70.0)]
    lo, hi = weight_charge(10.0, mixed, 40, lin), weight_charge(25.0, mixed, 40, lin)
    check(hi["factor"] < lo["factor"] <= 1.0 and hi["end_mean"] > lo["end_mean"] and hi["fit"] <= lo["fit"],
          f"a heavier weapon costs more (factor {lo['factor']:.3f} -> {hi['factor']:.3f}, fit {lo['fit']} -> {hi['fit']})")
    want = statistics.fmean(lin(max(40, end_for_load(25.0 + p["rest"]))) for p in mixed)
    check(abs(hi["dmg_expected"] - want) < 1e-6, "linear damage interpolates exactly between grid points")
    er = round(hi["end_mean"])
    check(abs(weight_charge(25.0, mixed, 40, lin, er)["factor"] - hi["dmg_expected"] / lin(er)) < 1e-9,
          "end_row makes the factor relative to the damage the row was built at")
    capped = weight_charge(25.0, mixed, 40, lambda e: lin(e) if e <= 45 else None)
    check(capped and capped["dmg_expected"] >= hi["dmg_expected"],
          "an Endurance with no spread takes the highest feasible grid point, not zero")
    check(weight_charge(5.0, [], 40, lin) is None and weight_charge(5.0, light, 40, lambda e: None) is None,
          "no pool or no spread at the floor gives no charge")
    check(weight_charge(5.0, [{"rest": 20.0, "rate": 1.0, "end_bonus": 0}], 40, lin)["fit"] is None,
          "fit is None when no pool build carries its own Endurance")

    # sweep_kind on the regulation.
    tables = AR.Tables(None)
    real = _real_weapon_ids()
    kinds = {n: sweep_kind(tables, tables.find_weapon(n), real) for n in
             ("Giant-Crusher", "Greatsword", "Misericorde", "Bloodhound's Fang", "Icon Shield", "Kite Shield",
              "Longbow", "Finger Seal", "Arrow")}
    check(kinds == {"Giant-Crusher": "greasable", "Greatsword": "greasable", "Misericorde": "greasable",
                    "Bloodhound's Fang": "unique", "Icon Shield": "unique", "Kite Shield": "ungreasable",
                    "Longbow": None, "Finger Seal": None, "Arrow": None}, f"sweep_kind {kinds}")

    # The corpus: Giant-Crusher weighs more than the Greatsword, so it fits fewer STR PvP kits.
    mirror = CACHE / "builds.jsonl"
    if not mirror.exists():
        print("skip corpus checks: no mirror at", mirror)
    else:
        rows = corpus_rows(mirror, 140, 160)
        pool = load_pool(rows, "pvp", "str", 15)
        fl = floors(rows, "", 15, "pvp", "str")[0]
        w = {n: tables.weapons[tables.find_weapon(n)]["weight"] for n in ("Giant-Crusher", "Greatsword")}
        fit = {n: weight_charge(w[n], pool, fl["end"], lin)["fit"] for n in w}
        check(w["Giant-Crusher"] > w["Greatsword"] and fit["Giant-Crusher"] < fit["Greatsword"],
              f"STR PvP RL 140-160 ({len(pool)} kits, END floor {fl['end']}): fit at own END "
              f"Giant-Crusher {fit['Giant-Crusher']:.2f} < Greatsword {fit['Greatsword']:.2f}")
        # Mind and Endurance follow the spread (`CONDITIONED`).
        cpool, _ = conditioning_pool(rows, "pvp")
        hk = class_bases()["Heavy Knight"]
        cm = conditioned_floors(cpool, dict(hk, str=15, dex=22, int=7, fth=8, arc=80), hk)
        cc = conditioned_floors(cpool, dict(hk, str=12, dex=12, int=7, fth=60, arc=9), hk)
        check(cm["mnd"] == hk["mnd"] and cc["mnd"] > hk["mnd"] + 3,
              f"a build that casts nothing puts no level into Mind ({cm['mnd']} on a class base of "
              f"{hk['mnd']}); a FTH 60 one does ({cc['mnd']})")
        heavy = conditioned_floors(cpool, dict(hk, str=66, dex=15), hk)
        light = conditioned_floors(cpool, dict(hk, str=12, dex=40), hk)
        check(heavy["end"] > light["end"],
              f"a STR 66 spread floors Endurance higher ({heavy['end']}) than a DEX 40 one ({light['end']})")
        # One fixed-affinity weapon through the sweep job, one RL, floors conditioned.
        dfn = bracket_defender(rows)
        f2, l2 = sweep_corpus_stats({150: rows}, [150], 15, "pvp")
        _SWEEP.update(tables=tables, rls=[150], defender=dfn, amount=GREASES["dlc-drawstring"], floors=f2,
                      other_load=l2, roll="medium", real=real, weight_charge=True, pools={150: cpool})
        # With no grease (a duel's sweep) a greasable weapon's buffable affinities are scored
        # ungreased too: Giant-Crusher's best is Heavy (516 at RL 150, 2026-10-19), which the
        # greased sweep's `elemental` never sees (its best ungreasable is Fire, 477).
        import time
        _SWEEP.update(amount=None, weight_charge=False)
        t0 = time.time()
        plain = (_grease_one((tables.find_weapon("Giant-Crusher"), False)) or [{}])[0]
        took = time.time() - t0
        _SWEEP.update(amount=GREASES["dlc-drawstring"])
        old = (_grease_one((tables.find_weapon("Giant-Crusher"), False)) or [{}])[0]
        pe, oe = plain.get("elemental") or {}, old.get("elemental") or {}
        check(plain.get("greased") is None and plain.get("quality") is None and pe.get("aff") == "Heavy"
              and pe.get("dmg", 0) > oe.get("dmg", 0) and oe.get("aff") not in ("Heavy", "Standard", "Keen", "Quality"),
              f"no-grease sweep: Giant-Crusher's ungreased best is {pe.get('aff')} {pe.get('dmg', 0):.0f}, above the "
              f"greased sweep's ungreasable {oe.get('aff')} {oe.get('dmg', 0):.0f} ({took:.1f}s for one weapon and grip)")
        _SWEEP.update(amount=GREASES["dlc-drawstring"], weight_charge=True)
        out = _grease_one((tables.find_weapon("Bloodhound's Fang"), True))
        r = out[0] if out else {}
        check(r.get("kind") == "unique" and r.get("elemental") and r["elemental"]["aff"] == "Standard"
              and r.get("quality") is None,
              f"Bloodhound's Fang 2H gets a Standard build ({(r.get('elemental') or {}).get('dmg', 0):.0f} dmg)")
        # No damage stat is spent past its top soft cap, even at RL 200 where points are spare.
        lvl = tables.max_level(tables.weapons[tables.find_weapon("Claymore", "Heavy")]["reinforceTypeId"])
        caps = stat_caps(tables, "Claymore", "Heavy", lvl)
        sc = Scorer(tables, "Claymore", "Heavy", lvl, False, "damage", dfn)
        need = requirements(tables, "Claymore", "Heavy", lvl, False)
        start = {k: max(10, need.get(k, 0)) for k in STATS}
        sc.floor = dict(start)
        st, left = spend(start, 200 - (sum(start.values()) - LEVEL_OFFSET), sc)
        check(caps["str"] == 80 and st["str"] == 80 and all(st[k] <= caps[k] for k in DAMAGE_STATS),
              f"a Heavy Claymore at RL 200 stops STR at its soft cap 80 ({st['str']}, {left} points left)")
        start2 = {k: max(hk[k], need.get(k, 0)) for k in STATS}
        got = spend_floored(dict(start2), 150, Scorer(tables, "Claymore", "Heavy", lvl, False, "damage", dfn), cpool)
        check(got is not None and sum(got[0].values()) - LEVEL_OFFSET == 150
              and all(got[0][k] >= got[1][k] >= start2[k] for k in SURVIVAL)
              and got[1]["mnd"] == hk["mnd"] and got[1]["end"] > hk["end"],
              f"spend_floored: a Heavy Claymore at RL 150 meets the floors it reports, Mind at the class "
              f"base and Endurance raised ({got[1] if got else None})")
        # `hit_skill`: Death's Poker's hit scales with STR and DEX, its own skill (Ghostflame
        # Ignition) with its magic, so counting the skill moves points into INT.
        dp = "Death's Poker"
        dlvl = tables.max_level(tables.weapons[tables.find_weapon(dp)]["reinforceTypeId"])
        dneed = requirements(tables, dp, "Standard", dlvl, False)
        dfl = sweep_floor(tables.find_weapon(dp), "Standard", dlvl, False, dneed, 150)
        dstart = {k: max(hk[k], dfl.get(k, 0), dneed.get(k, 0)) for k in STATS}
        t0 = time.time()
        by_obj = {}
        for obj in ("damage", "hit_skill"):
            sc = Scorer(tables, dp, "Standard", dlvl, False, obj, dfn)
            st_o, _ = spend_floored(dict(dstart), 150, sc, cpool)
            hs = Scorer(tables, dp, "Standard", dlvl, False, "hit_skill", dfn)
            by_obj[obj] = (st_o, hs.hit_score(st_o), hs.skill_score(st_o), hs.skill)
        (sd, hd, kd, sid), (ss, hh, kh, _) = by_obj["damage"], by_obj["hit_skill"]
        check(ss["int"] > sd["int"] and kh > kd and hh < hd and sid == skill_levers().t.find_arts("Ghostflame Ignition"),
              f"hit_skill raises Death's Poker's INT ({sd['int']} -> {ss['int']}) from a Heavy Knight start: hit "
              f"{hd:.0f} -> {hh:.0f}, Ghostflame Ignition {kd:.0f} -> {kh:.0f} ({time.time() - t0:.1f}s)")
        # The skill's own HP cost: Bloody Slash's 1763 takes 5% of max HP + 50 at f15, hit or not.
        ulvl = tables.max_level(tables.weapons[tables.find_weapon("Uchigatana", "Keen")]["reinforceTypeId"])
        bs = Scorer(tables, "Uchigatana", "Keen", ulvl, False, "hit_skill", dfn, skill="Bloody Slash")
        ust = {**{k: 10 for k in STATS}, "vig": 40, "str": 16, "dex": 60}
        hp40 = float(RES.Model().resources(dict(ust))["max_hp"])
        raw = skill_damage(skill_levers(), "Uchigatana", "Keen", bs.skill, ust, False, dfn)
        check(abs(bs.skill_hp_cost(ust) - (0.05 * hp40 + 50)) < 1e-9 and abs(bs.skill_score(ust) - (raw - 0.05 * hp40 - 50)) < 1e-9,
              f"hit_skill: Bloody Slash nets its cast ({raw:.1f}) less 5% of max HP + 50 at VIG 40 "
              f"({hp40:.0f} HP: {bs.skill_hp_cost(ust):.1f})")
        gi = Scorer(tables, dp, "Standard", dlvl, False, "hit_skill", dfn)
        check(gi.skill_hp_cost(dstart) == 0.0 and gi.skill_score(dstart) == skill_damage(
            skill_levers(), dp, "Standard", gi.skill, dstart, False, dfn),
              "hit_skill: Ghostflame Ignition, which takes no HP, is its cast's damage unchanged")
        # A skill that only buffs is worth what its buff adds (`Scorer.skill_buff`, the ash table's
        # `buff`). War Cry's 1811 is physicsAttackPowerRate 1.075 plus changeStrengthPoint 5
        # (regulation SpEffectParam 1811): the STR scaling-rate add makes STR worth more, so the
        # spread the objective spends for moves into STR on Gargoyle's Black Axe (STR, DEX and FTH).
        # Royal Knight's Resolve's 1701 is atkPlayerDmgCorrectRate 1.4 after defense on the next
        # hit: a constant share of the follow-up, which on an all-physical Quality Longsword rises
        # with the same physical attack the hit does, so the spread stays the hit's.
        t0 = time.time()

        def buff_spreads(weapon, aff, skill=None):
            lvl_ = tables.max_level(tables.weapons[tables.find_weapon(weapon, aff)]["reinforceTypeId"])
            need_ = requirements(tables, weapon, aff, lvl_, False)
            fl_ = sweep_floor(tables.find_weapon(weapon), aff, lvl_, False, need_, 150)
            start_ = {k: max(hk[k], fl_.get(k, 0), need_.get(k, 0)) for k in STATS}
            out_ = {}
            for obj in ("damage", "hit_skill"):
                sc_ = Scorer(tables, weapon, aff, lvl_, False, obj, dfn, skill=skill)
                out_[obj] = spend_floored(dict(start_), 150, sc_, cpool)[0]
            return out_, Scorer(tables, weapon, aff, lvl_, False, "hit_skill", dfn, skill=skill)

        gb, gsc = buff_spreads("Gargoyle's Black Axe", "Standard")
        gh, gc = gb["damage"], gb["hit_skill"]
        check(gsc.skill_buffs and not gsc.skill_attacks and gc["str"] > gh["str"]
              and gsc.skill_buff(gc) > gsc.skill_buff(gh) > 0 and gsc.score(gc) > gsc.score(gh),
              f"hit_skill prices War Cry's buff on Gargoyle's Black Axe and spends for it: STR {gh['str']} -> "
              f"{gc['str']}, FTH {gh['fth']} -> {gc['fth']}, buff {gsc.skill_buff(gh):.1f} -> {gsc.skill_buff(gc):.1f} HP")
        tab = skill_table()
        tab.set_weapon("Gargoyle's Black Axe", "Standard")
        tab.stats = {k: gc[k] for k in DAMAGE_STATS}
        row = next(r for r in tab.rows((False,), only={gsc.skill}))
        check(gsc.skill_buff(gc) == row["buff"]["added"],
              f"Scorer.skill_buff is the ash table's own reading ({row['buff']['added']} HP)")
        rb, rsc = buff_spreads("Longsword", "Quality", "Royal Knight's Resolve")
        check(rsc.skill_buffs and rsc.skill_buff(rb["hit_skill"]) > 0 and rb["hit_skill"] == rb["damage"],
              f"Royal Knight's Resolve on a Quality Longsword: priced ({rsc.skill_buff(rb['hit_skill']):.1f} HP) "
              f"and the spread stays the hit's ({rb['damage']['str']}/{rb['damage']['dex']} STR/DEX)")
        # Barbaric Roar's 1681 is spCategory 162, the grease's slot (regulation SpEffectParam 1681,
        # buffs.md section 3): a greased Heavy Greataxe keeps its grease and the roar adds nothing.
        galvl = tables.max_level(tables.weapons[tables.find_weapon("Greataxe", "Heavy")]["reinforceTypeId"])
        g_plain = Scorer(tables, "Greataxe", "Heavy", galvl, False, "hit_skill", dfn)
        g_greased = Scorer(tables, "Greataxe", "Heavy", galvl, False, "hit_skill", dfn,
                           grease=("fire", GREASES["dlc-drawstring"]))
        gst = {**dstart, "str": 60, "dex": 20}
        check(g_plain.skill_buffs and g_plain.skill_buff(gst) > 0 and not g_greased.skill_buffs
              and g_greased.score(gst) == g_greased.hit_score(gst),
              f"Barbaric Roar is priced on an ungreased Heavy Greataxe ({g_plain.skill_buff(gst):.1f} HP) and not "
              f"on a greased one, whose grease holds the weapon-buff slot")
        tlvl = tables.max_level(tables.weapons[tables.find_weapon("Treespear")]["reinforceTypeId"])
        # Sacred Order: 1841 (60 s, `motionInterval` 0.06, spCategory 162) keeps 1849 (0.1 s,
        # `atkPlayerDmgCorrectRate_*` 1.025) on (regulation SpEffectParam 1841/1849,
        # `Buffs.kept_on`). Until 2026-12-02 the walk gave 1849 no duration and this check said
        # Sacred Order changes no hit on a player. Greased, the grease takes 1841's slot and 1849
        # dies with it, though 1849 itself is spCategory 20.
        ts = Scorer(tables, "Treespear", "Standard", tlvl, False, "hit_skill", dfn)
        ts_g = Scorer(tables, "Treespear", "Standard", tlvl, False, "hit_skill", dfn,
                      grease=("fire", GREASES["dlc-drawstring"]))
        tst = {**dstart, "str": 30, "dex": 40, "fth": 40}
        check(ts.skill_buffs and ts.skill_buff(tst) > 0 and not ts_g.skill_buffs,
              f"Sacred Order's x1.025 (1849, kept on by 1841) is priced on an ungreased Treespear "
              f"({ts.skill_buff(tst):.1f} HP) and not on a greased one, whose grease holds 1841's slot "
              f"({time.time() - t0:.1f}s for the buff checks)")
        check(bool(r.get("greased")) == greasable(tables, "Bloodhound's Fang", "Standard"),
              "a unique weapon is greased exactly when its row has isEnhance")
        wc = r.get("weight") or {}
        check(wc.get("factor") is not None and 0.5 < wc["factor"] <= 1.0 + 1e-6,
              f"its weight charge is a factor in (0.5, 1] ({wc.get('factor')})")
    print("selftest", "passed" if ok else "FAILED")
    return 0 if ok else 1


# --------------------------------------------------------------------------------------------

def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("weapon", nargs="?")
    ap.add_argument("--weapons-for", metavar="STATS", help="str=42,dex=42,int=8,fth=25,arc=6: rank weapons instead")
    ap.add_argument("--quality-sweep", metavar="LO-HI", help="150-200: does Quality win on builds made for other affinities")
    ap.add_argument("--grease-sweep", metavar="LO-HI", help="150-200: buffable affinity + grease vs best ungreasable affinity")
    ap.add_argument("--grease", choices=list(GREASES) + ["none"], default="dlc-drawstring",
                    help="grease a STR/DEX build is scored with on a greasable affinity (default: DLC drawstring, +135)")
    ap.add_argument("--every-class", action="store_true",
                    help=f"grease sweep: start each build from every class and keep the best, not only {SWEEP_CLASS}")
    ap.add_argument("--rl-step", type=int, default=5)
    ap.add_argument("--grip", choices=["1h", "2h", "both"], default="both")
    ap.add_argument("--jobs", type=int, default=16)
    ap.add_argument("--rl", type=int, default=150)
    ap.add_argument("--two-handed", action="store_true")
    ap.add_argument("--affinity", action="append", help="limit to these affinities (repeatable)")
    ap.add_argument("--objective", choices=list(OBJECTIVES), default="damage",
                    help="damage: one hit; ar: the AR total; hit_skill: the hit and one cast of the skill, "
                         "--skill-weight the skill's share (also what --grease-sweep rows rank by)")
    ap.add_argument("--skill", help="hit_skill: the skill counted (default the weapon's own)")
    ap.add_argument("--skill-weight", type=float, default=SKILL_SHARE,
                    help=f"hit_skill: the skill's share (default {SKILL_SHARE:g}, the split line's half each)")
    ap.add_argument("--floor", action="append", default=[], help="vig=60 / mnd=15 / end=30 (repeatable)")
    ap.add_argument("--window", type=int, default=10, help="corpus RL window is rl +- this")
    ap.add_argument("--min-peers", type=int, default=15)
    ap.add_argument("--floors", choices=FLOOR_SOURCES, default="pvp",
                    help="survivability floors from PvP builds (of the weapon's stat archetype in sweeps) "
                         "or from every build of the window")
    ap.add_argument("--roll", choices=["medium", "any"], default="medium",
                    help="medium: raise END until the weapon plus the pool's typical rest-of-kit load "
                         "is at medium roll")
    ap.add_argument("--out", type=Path, help="sweep output path (default under the cache)")
    ap.add_argument("--mirror", type=Path, default=CACHE / "builds.jsonl")
    ap.add_argument("--model", type=Path, default=CACHE / "embeddings.npz")
    ap.add_argument("--top", type=int, default=3, help="alternatives shown")
    ap.add_argument("--top-weapons", type=int, default=20, help="rows shown by --weapons-for")
    ap.add_argument("-n", type=int, default=4, help="gear suggestions per kind")
    ap.add_argument("--no-weight-charge", action="store_true",
                    help="grease sweep: skip each row's weight charge (`weight_charge`), about 40%% of the run time")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        return selftest()

    if not a.weapon and not a.weapons_for and not a.quality_sweep and not a.grease_sweep:
        ap.error("name a weapon, or pass --weapons-for or --quality-sweep")
    tables = AR.Tables(None)

    if a.grease_sweep:
        lo, hi = (int(x) for x in a.grease_sweep.split("-"))
        rls = sorted(set(list(range(lo, hi + 1, a.rl_step)) + [hi]))
        rows_by_rl = {rl: corpus_rows(a.mirror, rl - a.window, rl + a.window) for rl in rls}
        dfn = bracket_defender(corpus_rows(a.mirror, lo - a.window, hi + a.window))
        grips = {"1h": [False], "2h": [True], "both": [False, True]}[a.grip]
        amount = GREASES.get(a.grease)  # None for `none`: every affinity ungreased (`_grease_one`)
        if a.objective == "ar":
            ap.error("--grease-sweep ranks by damage or hit_skill")
        if a.skill:
            ap.error("--grease-sweep counts each weapon's own skill; --skill names one weapon's")
        out = a.out or sweep_cache("grease", a.grease, lo, hi, a.every_class, a.objective, a.skill_weight)
        res = grease_sweep(tables, rows_by_rl, rls, grips, a.jobs, amount, dfn, out, a.min_peers,
                           a.floors, a.roll, not a.no_weight_charge, a.every_class, a.objective, a.skill_weight)
        if amount is None:
            print(f"grease sweep RL {lo}-{hi}, grips {a.grip}, no grease: {len(res)} rows "
                  f"({len({r['weapon'] for r in res})} weapons) in {out}")
            return 0
        from collections import Counter
        kinds = Counter(r.get("kind", "greasable") for r in res)
        print("rows by kind: " + ", ".join(f"{k} {v} ({len({r['weapon'] for r in res if r.get('kind') == k})} weapons)"
                                           for k, v in kinds.most_common()))
        wcs = [r["weight"] for r in res if r.get("weight")]
        if wcs:
            fs = sorted(w["factor"] for w in wcs)
            print(f"  weight charge factor over {len(fs)} rows: min {fs[0]:.3f}, median {fs[len(fs) // 2]:.3f}, "
                  f"max {fs[-1]:.3f}")
        # A row the stats cannot fill on one side (no ungreasable affinity, or no greased one,
        # within the RL: seen at RL 125) has nothing to compare, so the summary leaves it out.
        res = [r for r in res if r.get("kind", "greasable") == "greasable" and r["greased"] and r["elemental"]]
        n = len(res)
        win = [r for r in res if r["greased"]["dmg"] > r["elemental"]["dmg"]]
        qwin = [r for r in res if r["quality"] and r["quality"]["dmg"] > r["elemental"]["dmg"]]
        print(f"grease sweep RL {lo}-{hi} step {a.rl_step}, grips {a.grip}, grease {a.grease} (+{amount}), "
              f"one MV-100 hit on the median RL {lo - a.window}-{hi + a.window} defender "
              f"({', '.join(f'{el} {dfn['defense'][el]:.0f}' for el in ELEMENTS)}); rows in {out}")
        print(f"  greased buffable affinity beats the best ungreasable affinity: {len(win)}/{n} "
              f"({len(win) / n:.0%}), {len({r['weapon'] for r in win})}/{len({r['weapon'] for r in res})} weapons")
        print(f"  greased Quality alone beats it: {len(qwin)}/{n} ({len(qwin) / n:.0%})")
        print("  winning greased affinity: " + ", ".join(f"{k} {v}" for k, v in
              Counter(r["greased"]["aff"] for r in win).most_common()))
        print("  winning grease element: " + ", ".join(f"{k} {v}" for k, v in
              Counter(r["greased"]["grease"] for r in win).most_common()))
        print("  ungreasable affinity it beat: " + ", ".join(f"{k} {v}" for k, v in
              Counter(r["elemental"]["aff"] for r in win).most_common()))
        lose = sorted((r for r in res if r not in win), key=lambda r: r["elemental"]["dmg"] - r["greased"]["dmg"])
        if lose:
            print("  largest losses of greased to ungreasable:")
            for r in lose[-5:][::-1]:
                print(f"    {r['weapon'][:30]:<30} {'2H' if r['two'] else '1H'} RL {r['rl']}: {r['elemental']['aff']} "
                      f"{r['elemental']['dmg']:.0f} vs {r['greased']['aff']}+{r['greased']['grease']} {r['greased']['dmg']:.0f}")
        return 0

    if a.quality_sweep:
        lo, hi = (int(x) for x in a.quality_sweep.split("-"))
        rls = list(range(lo, hi + 1, a.rl_step))
        if rls[-1] != hi:
            rls.append(hi)
        rows_by_rl = {rl: corpus_rows(a.mirror, rl - a.window, rl + a.window) for rl in rls}
        grips = {"1h": [False], "2h": [True], "both": [False, True]}[a.grip]
        out = a.out or sweep_cache("quality", None, lo, hi)
        res = quality_sweep(tables, rows_by_rl, rls, grips, a.jobs, out, a.min_peers, a.floors, a.roll)
        wins = [r for r in res if r["best_on_build"] == QUALITY and r["quality_ar"] > r["built_ar"] + 1e-6]
        print(f"quality sweep RL {lo}-{hi} step {a.rl_step}, grips {a.grip}, class {SWEEP_CLASS}: "
              f"{len(res)} (weapon, grip, RL) builds, {len({r['weapon'] for r in res})} weapons; all rows in {out}")
        print(f"Quality beats every affinity on a build made for the best non-Quality affinity: {len(wins)} cases, "
              f"{len({r['weapon'] for r in wins})} weapons")
        for r in sorted(wins, key=lambda r: -(r["quality_ar"] - r["built_ar"]))[:a.top_weapons]:
            s = r["stats"]
            print(f"  {r['weapon'][:32]:<32} {'2H' if r['two'] else '1H'} RL {r['rl']}: built for {r['built_for']} "
                  f"{r['built_ar']:.0f}, Quality {r['quality_ar']:.0f} (+{r['quality_ar'] - r['built_ar']:.0f})  "
                  f"STR {s['str']} DEX {s['dex']}")
        return 0
    rows = corpus_rows(a.mirror, a.rl - a.window, a.rl + a.window)

    if a.weapons_for:
        stats = {k: 10 for k in DAMAGE_STATS}
        stats.update({k: int(v) for k, v in (kv.split("=") for kv in a.weapons_for.split(",") if kv)})
        dfn = bracket_defender(rows)
        tier = None if a.grease == "none" else a.grease
        ranked = weapons_for(tables, stats, a.objective, dfn, CACHE / "catalog.json", tier, a.skill_weight)
        print(f"weapons for {', '.join(f'{k.upper()} {stats[k]}' for k in DAMAGE_STATS)}, objective {a.objective}"
              + (f" (one hit on the median RL {a.rl - a.window}-{a.rl + a.window} defender)" if a.objective == "damage" else "")
              + (f" (one hit and one cast of the weapon's own skill, skill share {a.skill_weight:g}, on the median "
                 f"RL {a.rl - a.window}-{a.rl + a.window} defender)" if a.objective == "hit_skill" else "")
              + (f", greasable affinities scored with {a.grease} grease" if tier and physical_build(tables, stats, dfn)[0] else ""))
        ph, pv, nv = physical_build(tables, stats, dfn)
        print(f"physical build: {'yes' if ph else 'no'} ({pv} of {nv} wieldable infusable weapons do best on "
              f"Standard/Heavy/Keen/Quality)")
        print(f"{'score':>7}  {'AR':>5}  {'weapon':<34} {'affinity':<10} grip  grease / status")
        for r in ranked[:a.top_weapons]:
            st = ", ".join(f"{k} {v['total']:.0f}" for k, v in r["ar"].get("status", {}).items())
            gname = GREASE_NAMES[tier][r["grease"][0]] if r["grease"] else ""
            print(f"{r['score']:7.1f}  {r['total_ar']:5.0f}  {r['name'][:34]:<34} {r['affinity']:<10} "
                  f"{'2H' if r['two'] else '1H'}    {', '.join(x for x in (gname, st) if x)}")
        print(f"({len(ranked)} weapons usable at these stats)")
        return 0

    pins = {}
    for kv in a.floor:
        k, v = kv.split("=")
        pins[{"vit": "end", "endurance": "end", "vigor": "vig", "mind": "mnd"}.get(k, k)] = int(v)
    tier = None if a.grease == "none" else a.grease
    wb = weapon_best(tables, rows, a.weapon, a.rl, a.two_handed, a.objective, pins, a.affinity, a.min_peers,
                     a.floors, a.roll, tier, skill=a.skill, skill_weight=a.skill_weight)
    model, res, dfn, pinned = RES.Model(), wb["results"], wb["defender"], set(pins)
    scope, pool_scope, n_peers = wb["scope"], wb["pool_scope"], wb["n_peers"]
    roll_note = f", at least {wb['roll_end']} for medium roll" if wb["roll_end"] else ""
    if not res:
        print(f"no class reaches RL {a.rl} with {a.weapon}'s requirements and floors {wb['floors']}")
        return 1

    best = res[0]
    grip = "two-handed" if a.two_handed else "one-handed"
    print(f"{a.weapon}, RL {a.rl}, {grip}, objective {a.objective}")
    bf = best["floors"]
    print(f"floors: VIG {bf['vig']} from {scope}; "
          + ", ".join(f"{k.upper()} {bf[k]}" + (" (--floor)" if k in pinned else "")
                      for k in CONDITIONED)
          + f" from the {pool_scope} nearest this spread in INT/FTH and STR/DEX{roll_note}")
    print(f"defender: median of {dfn['n']} builds at RL {a.rl - a.window}-{a.rl + a.window}: defense " +
          ", ".join(f"{el} {dfn['defense'][el]:.0f}" for el in ELEMENTS))
    print()
    st = best["stats"]
    gtxt = f" with {GREASE_NAMES[tier][best['grease'][0]]} (+{best['grease'][1]} {best['grease'][0]})" \
        if best.get("grease") else ""
    print(f"best: {best['affinity']} +{best['level']}{gtxt}, start as {best['class']}")
    print("  " + "  ".join(f"{k.upper()} {st[k]}" for k in STATS) +
          f"   (RL {sum(st.values()) - LEVEL_OFFSET})")
    ar = best["ar"]
    by = best["by_element"]
    print("  AR " + ", ".join(f"{el} {v:.0f}" for el, v in by.items() if v) + f"  = {sum(by.values()):.0f}"
          + (" (grease included)" if best.get("grease") else ""))
    if ar.get("status"):
        print("  status " + ", ".join(f"{k} {v['total']:.0f}" for k, v in ar["status"].items()))
    if ar.get("spell_buff"):
        print("  spell buff " + ", ".join(f"{k} {v:.0f}" for k, v in ar["spell_buff"].items()))
    if a.objective == "damage":
        print(f"  one motion-value-100 hit on the median defender: {best['score']:.0f}")
    if a.objective == "hit_skill":
        name = skill_levers().t.arts_name(best["skill_id"])
        print(f"  {1 - a.skill_weight:g} x one motion-value-100 hit ({best['hit']:.0f}) + {a.skill_weight:g} x one "
              f"cast of {name} ({best['skill_damage']:.0f}"
              + (f", of which its buff adds {best['skill_buff']:.0f}" if best.get("skill_buff") else "")
              + f") on the median defender: {best['score']:.0f}")
    r = model.resources(dict(st))
    print(f"  HP {r['max_hp']}, FP {r['max_fp']}, stamina {r['max_stamina']}, "
          f"equip load {r['max_equip_load']:.1f}")
    if len(res) > 1:
        print("\nnext best:")
        seen = {(best["class"], best["affinity"])}
        shown = 0
        for r2 in res[1:]:
            if shown >= a.top or (r2["affinity"], tuple(r2["stats"].values())) == (best["affinity"], tuple(st.values())):
                continue
            s2 = r2["stats"]
            g2 = f"+{r2['grease'][0]}" if r2.get("grease") else ""
            print(f"  {r2['score']:7.1f}  {(r2['affinity'] + g2):<20} {r2['class']:<12} " +
                  " ".join(f"{k.upper()} {s2[k]}" for k in STATS))
            shown += 1
    g = gear(a.weapon, best["affinity"], a.model, a.n)
    if g:
        print(f"\ngear builds with {a.weapon} use most (EASE, {n_peers} such builds in the window):")
        for kind, items in g.items():
            if items:
                print(f"  {kind}: " + ", ".join(items))
    return 0


if __name__ == "__main__":
    sys.exit(main())
