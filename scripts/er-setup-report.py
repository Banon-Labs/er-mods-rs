#!/usr/bin/env python3
"""Two numbers docs/er-mechanics/combo.md section 11a cites for `er-builds-pvp.py --setup`.

    python3 scripts/er-setup-report.py mountable --ash Cragblade [--list]
    python3 scripts/er-setup-report.py stamina --right Halberd --left "Hand Axe" [--rl 150] [--window 10]

`mountable`: which off-hand candidates can carry a given ash, by the game's own mount check.
Candidates are the left weapons `er-builds-pvp.py --setup --setup-lefts all` scores: every base
weapon whose L1 is an off-hand attack (`er-mechanics-offhand.Scorer.candidates`'s rule). The
mount check is `er-mechanics-ashes.mountable_skills` (`can_mount`, `VERIFIED` 0x140d549d0, with
the affinities the ash itself allows), per affinity at max upgrade.

`stamina`: stamina of the paired loop, running R1 -> off-hand L1 -> (roll-catch) L1 -> running
R1. Costs are `er-mechanics-exchange.stamina_total` (the AtkParam `stamina_cost` per hitbox
event, `VERIFIED` charge site) of the right weapon's one-handed `run_r1` and the left weapon's
off-hand L1 rows (`er-mechanics-combo.Model.offhand`), plus the run entry (`ENTRY_STAMINA`). The
bar is the exchange pool's (`Pool.bar`, the RL window's median), regeneration
`STAMINA_REGEN_PER_S` while it runs; this report charges every cost at once and credits no
regeneration inside the loop, so the loop count is a floor on what a full bar pays for
(`INFERRED` bound).
"""

from __future__ import annotations

import argparse
import collections
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import er_sibling  # noqa: E402

CACHE = Path.home() / ".cache/er-build-planner"


def _sibling(name: str):
    """A private, unregistered copy of a model module, as this report has always loaded them."""
    return er_sibling.load(f"{name}.py", fresh=True)


def mountable(a) -> int:
    ash, combo, ar = _sibling("er-mechanics-ashes"), _sibling("er-mechanics-combo"), _sibling("er-mechanics-ar")
    t, tab, model = ash.AshTables(), ar.Tables(None), combo.Model(mirror=None)
    sid = t.find_arts(a.ash)
    cands, seen = [], set()
    for wid in combo.base_weapons(model.reg):
        name = model.reg.weapon_names[wid]
        if name in seen:
            continue
        seen.add(name)
        cat = model.reg.weapon[wid]["wepmotionCategory"]
        if cat in combo.LEFT_NO_ATTACK or cat in combo.psg().GUARD_LEFT_ONE_HAND:
            continue
        if model.offhand(wid).get("left_1"):
            cands.append((name, wid))
    yes, no = [], []
    by_type = collections.Counter()
    for name, wid in cands:
        affs = [ar.AFFINITIES[i] for i in range(len(ar.AFFINITIES)) if wid + i * 100 in tab.weapons and
                sid in ash.mountable_skills(t, wid, i, tab.max_level(tab.weapons[wid + i * 100]["reinforceTypeId"]))]
        (yes if affs else no).append((name, affs))
        if affs:
            by_type[model.reg.weapon[wid]["wepType"]] += 1
    print(f"{len(cands)} off-hand candidates; {a.ash} mountable on {len(yes)}, not on {len(no)}")
    print(f"mountable, by wepType: {sorted(by_type.items())}")
    print(f"not mountable (first 30): {[n for n, _ in no[:30]]}")
    if a.list:
        for name, affs in yes:
            print(f"  {name}: {', '.join(affs)}")
    return 0


def stamina(a) -> int:
    exch, combo, atk = _sibling("er-mechanics-exchange"), _sibling("er-mechanics-combo"), _sibling("er-mechanics-attacks")
    reg = atk.Regulation(None)
    pool = exch.Pool(exch.opponent_pool(reg, CACHE / "builds.jsonl", a.rl - a.window, a.rl + a.window))
    model = combo.Model(mirror=None)
    names = {}
    for wid in combo.base_weapons(model.reg):
        names.setdefault(model.reg.weapon_names[wid], wid)
    rid, lid = names[a.right], names[a.left]
    run = next(x for x in atk.weapon_attacks(reg, rid, "one") if x["slot"] == "run_r1")
    run_cost = exch.stamina_total(reg, rid, run) + exch.ENTRY_STAMINA.get("run_r1", 0)
    rows = model.offhand(lid)
    l1 = rows["left_1"]
    l1_cost = exch.stamina_total(reg, lid, l1)
    l2 = rows.get("left_2")
    l2_cost = exch.stamina_total(reg, lid, l2) if l2 else l1_cost
    loop = run_cost + l1_cost + l2_cost
    print(f"bar (pool median) {pool.bar:.0f}, regen {exch.STAMINA_REGEN_PER_S:.0f}/s")
    print(f"{a.right} running R1 {run_cost} (entry {exch.ENTRY_STAMINA.get('run_r1', 0)} included), "
          f"{a.left} L1 #1 {l1_cost}, L1 #2 {l2_cost}")
    print(f"one loop (run R1 + L1 + catch L1) {loop}; without the catch {run_cost + l1_cost}")
    print(f"full loops from a full bar, no regeneration: {pool.bar / loop:.2f} "
          f"(without the catch {pool.bar / (run_cost + l1_cost):.2f}); "
          f"a roll after it needs {exch.ENTRY_STAMINA.get('roll_r1', 12)} more")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="report", required=True)
    m = sub.add_parser("mountable", help="off-hand candidates that can carry --ash")
    m.add_argument("--ash", default="Cragblade")
    m.add_argument("--list", action="store_true", help="print every candidate with its mountable affinities")
    s = sub.add_parser("stamina", help="stamina of the running R1 / off-hand L1 loop")
    s.add_argument("--right", default="Halberd")
    s.add_argument("--left", default="Hand Axe")
    s.add_argument("--rl", type=int, default=150)
    s.add_argument("--window", type=int, default=10)
    a = ap.parse_args()
    return mountable(a) if a.report == "mountable" else stamina(a)


if __name__ == "__main__":
    raise SystemExit(main())
