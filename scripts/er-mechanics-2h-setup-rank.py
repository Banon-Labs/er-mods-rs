#!/usr/bin/env python3
"""Every weapon's two-handed single-weapon setups at its own RL build, greased where the game allows,
ranked on the ash, ash + R1 string and R1 chain measures, as JSON lines.

    python3 scripts/er-mechanics-2h-setup-rank.py --out rows.jsonl
    python3 scripts/er-mechanics-2h-setup-rank.py --out rows.jsonl --only "Carian Thrusting Shield,Club"
    python3 scripts/er-mechanics-2h-setup-rank.py --build <build.json> --weapon Shamshir --affinity Heavy \\
        --ash "Lion's Claw" "Savage Lion's Claw"

No damage model of its own. Per weapon:

* The build is the grease sweep's best two-handed configuration at `--rl`
  (`~/.cache/er-build-planner/grease-sweep-dlc-drawstring-150-200.jsonl`, `er-builds-optimize.py
  --grease-sweep`): the highest `dmg` of its `greased`, `quality` and `elemental` rows, the same
  per-hit rule `er-mechanics-ash-stats.optimal` uses to pick the affinity and grease.
* The grease is that configuration's element at the DLC drawstring tier (+135) when the configuration
  carries one, and only then: the sweep greases only an affinity row with `isEnhance`
  (`er-builds-optimize.greasable`), so an elemental, unique or ungreasable build is scored ungreased.
* The ashes are `er-mechanics-ash-table.Table`'s: every skill `mountable_skills` gives at that
  affinity and level, less the blacklisted, unique and unobtainable ones, each stance button its
  own row, casts with untimed hits left out.
* Each ash is scored as `--ash` (below) scores one: the cast's hits with the grease
  added to its melee hits from the weapon times `spEffectAtkPowerCorrectRate_byPoint`
  (`er-mechanics-ash-stats.AshScorer`), PvP damage on the ash table's RL150 reference defender
  (`A.pvp_damage`), the ash table's category rule for which hits the cast is scored on, the R1
  gate from `Table.gates`, and the ash + R1 string from `Table.string` over the greased R1 rows.
  The R1 rows are `Table.r1_slots` with the grease added after the motion value times the row's
  byPoint, as `er-builds-pvp.slot_hit` adds it.
* A cast that takes HP from its user pays it as `Table.rows` charges it (`AT.apply_hp_cost`, the
  `Table.hp_cost` rows at the build's own max HP from its VIG, as `er-mechanics-ash-stats.Conflict
  .table_rows` reads it): off `cast_dps` over the cast's clock and off `string_dps` over the
  string's, with `cast_dmg` and `string_dmg` left as what the cast delivers (`hp_cost` on the row).
* The R1 chain alone is `Table.string` with no ash: R1 #1..#k back to back, the k with the best
  damage per second to the last R1's roll cancel.

Not scored: a buff an ash puts on its own weapon (the ash table's `buff_gain`), and the steps and
buffs that deal no damage (`utility`), which have no cast damage or string to rank.

`--ash NAME...` (with `--build`, `--weapon`, `--affinity`) is one weapon's greased and ungreased R1
chain against the named ashes, as JSON on stdout, at a planner build's stats, armor and
talismans (`ash_report`). The R1 rows are `Table.r1_slots`, the ash and its R1 string
`Table.string` with `Table.gates` and `Table.hyperarmor`, the ash with grease `AshScorer`, and the
grease is the DLC drawstring tier on the element that maximises one R1 #1, as
`er-mechanics-weapon-embed.py` picks it; its greased R1 rows raise the AR so that AR x MV / 100
gains exactly flat x byPoint / 100 (`ash_report`'s own `greased_slots`). Two-handed only.
"""
from __future__ import annotations

import argparse
import copy
import importlib.util
import json
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("er_mechanics_ash_table", HERE / "er-mechanics-ash-table.py")
AT = importlib.util.module_from_spec(spec)
sys.modules["er_mechanics_ash_table"] = AT
spec.loader.exec_module(AT)
S, A, OPT = AT.S, AT.A, AT.OPT
MODEL = OPT.RES.Model()
SWEEP = Path.home() / ".cache/er-build-planner/grease-sweep-dlc-drawstring-150-200.jsonl"
GREASE_TIER = "dlc-drawstring"
STATS = ("str", "dex", "int", "fth", "arc")


def best_config(row):
    """(name, config) of the sweep row's highest-damage configuration, or None."""
    cfg = [(k, row[k]) for k in ("greased", "quality", "elemental") if row.get(k)]
    return max(cfg, key=lambda kv: kv[1]["dmg"]) if cfg else None


def greased_slots(tab, slots, grease):
    """`Table.r1_slots` rows with `grease` (element, flat) added after the motion value."""
    if not grease:
        return slots
    el, flat = grease
    out = []
    for s in slots:
        r = s["attack"]
        bp = tab.t.atk_extra.get(r["atk_row"], {}).get("spEffectAtkPowerCorrectRate_byPoint", 100) / 100.0
        mv = {"physical": r["mv_phys"], "magic": r["mv_mag"], "fire": r["mv_fire"],
              "lightning": r["mv_light"], "holy": r["mv_holy"]}
        hit = {"attack": {e: s["_ar"][e] * mv[e] / 100.0 for e in A.ELEMENTS},
               "final_rate_id": tab.t.atk_extra.get(r["atk_row"], {}).get("finalDamageRateId", -1),
               "atk_row": r["atk_row"], "count": max(1, r.get("own_sweep_hits") or 1)}
        hit["attack"][el] += flat * bp
        out.append(dict(s, dmg=A.pvp_damage(tab.t, tab.wid, [hit], tab.defender, OPT.DEF)))
    return out


def priced(tab, cat, dmg_dps, last, st, cost):
    """(cast dps, string dps, `hp_cost`) after the cast's own HP cost, charged as
    `er-mechanics-ash-table.Table.rows` charges it: `apply_hp_cost` on a row of the same shape,
    off the cast's clock to its last scored hit and off the string's clock to its end."""
    x = {"cat": cat, "quick": False, "dps": dmg_dps, "score": dmg_dps, "last": last,
         "string": {"dps": round(st[0]), "end": st[3]} if st else None}
    hp, ids, why = cost
    AT.apply_hp_cost(x, hp, tab.max_hp, ids, why)
    return x["dps"], (x["string"]["dps"] if st else None), x.get("hp_cost")


def weapon_rows(tab, weapon, aff, stats, grease, full_stats=None):
    tab.set_weapon(weapon, aff)
    tab.stats = stats
    # The caster's max HP the cast's own HP cost is a share of: the build's VIG, as
    # `er-mechanics-ash-stats.Conflict.table_rows` reads it; the table's `TARGET_HP` without one.
    tab.max_hp = (float(MODEL.resources(dict(full_stats))["max_hp"]) if full_stats and "vig" in full_stats
                  else float(AT.TARGET_HP))
    two = True
    need = OPT.requirements(tab.art, weapon, aff, tab.level, two)
    if not all(stats[k] >= need[k] for k in stats):
        return None, []
    ctx, _ = tab.contexts(two)
    slots = tab.r1_slots(two, ctx)
    for s in slots:
        s["_ar"] = dict(ctx.ar_by)
    gslots = greased_slots(tab, slots, grease)
    r1 = tab.string(0, gslots, 0.0, 0.0)
    r1u = tab.string(0, slots, 0.0, 0.0)
    r1_1 = next((s["dmg"] for s in gslots if s["slot"] == "r1_1"), None)
    head = {"r1_chain_dps": round(r1[0]) if r1 else None, "r1_chain_r1s": r1[1] if r1 else None,
            "r1_chain_dps_ungreased": round(r1u[0]) if r1u else None,
            "r1_1_dmg": round(r1_1, 1) if r1_1 is not None else None}
    fixed = tab.fixed_skill()
    out = []
    for sid in A.mountable_skills(tab.t, tab.wid, AT.AR.AFFINITIES.index(aff), tab.level):
        name = tab.t.arts_name(sid)
        if name in tab.blacklist or (not fixed and (tab.classes.get(sid, 0) < 2 or sid not in tab.obtainable)):
            continue
        stances = A.skill_profile(tab.t, sid, tab.wid, tab.level, two)["stance_buttons"] or [None]
        for stance in stances:
            prof = A.skill_profile(tab.t, sid, tab.wid, tab.level, two, stance)
            # What the cast takes from its user (Bloody Slash, Blood Blade), the same either grease.
            cost = tab.hp_cost(sid, two, stance)
            res = {}
            for label, g in (("greased", grease), ("ungreased", None)):
                if label == "greased" and not grease:
                    continue
                hits = S.AshScorer(tab.lev, weapon, aff, sid, two, tab.defender, g, stance).hits(stats)
                if not hits:
                    break
                if A.untimed_hits(prof, hits):
                    hits = None
                    break
                clip = tab.gates(sid, prof)
                gate = clip["gates"]["r1"] if clip else None
                lead = A.lead_in(tab.t, sid, prof)
                if lead:
                    for h in hits:
                        h["frame"] = round(h["frame"] + lead, 1)
                    gate = round(gate + lead, 1) if gate is not None else None
                A.pvp_damage(tab.t, tab.wid, hits, tab.defender, OPT.DEF)
                bullets = [h for h in hits if h["kind"] == "bullet"]
                if name in AT.MELEE_BULLET:
                    cat, scored = "melee bullet", hits
                elif not bullets:
                    cat, scored = "non-bullet", hits
                else:
                    scored = [h for h in bullets if tab.travel(h["root_bullet"]) > AT.MIN_TRAVEL_M]
                    cat = "bullet"
                    if not scored:
                        if not any(h["kind"] == "melee" for h in hits):
                            res = None
                            break
                        cat, scored = "non-bullet", hits
                dmg = A.pvp_damage(tab.t, tab.wid, scored, tab.defender, OPT.DEF)
                A.pvp_damage(tab.t, tab.wid, hits, tab.defender, OPT.DEF)
                last = max(h["frame"] for h in scored)
                all_dmg = sum(h["pvp_damage_total"] for h in hits)
                all_last = max(h["frame"] for h in hits)
                sl = gslots if label == "greased" else slots
                st = tab.string(max(gate, all_last), sl, all_dmg, all_last) if gate is not None else None
                cast_dps, string_dps, hp_cost = priced(
                    tab, cat, round(dmg / (last / AT.FPS)) if last else round(dmg), last, st, cost)
                res[label] = {"cat": cat, "cast_dmg": round(dmg, 1), "cast_dps": cast_dps,
                              "first": min(h["frame"] for h in scored), "last": last, "gate": gate,
                              "string_dps": string_dps, "string_r1s": st[1] if st else None,
                              "string_dmg": round(st[2]) if st else None, "string_end": st[3] if st else None,
                              "hp_cost": hp_cost}
            if not res:
                continue
            main = res.get("greased") or res["ungreased"]
            out.append({"ash": name, "stance": stance, **main,
                        "ungreased": {k: res["ungreased"][k] for k in ("cast_dmg", "cast_dps", "string_dps")},
                        "skill_buffs": bool(A.skill_buffs(tab.t, prof))})
    return head, out


def r1_window(slots, frames):
    """(damage, R1 count) of R1s pressed back to back from frame 0, each at the previous R1's
    cancel and the chain restarting at its last slot's roll cancel, counting hits landed by
    `frames`."""
    ch = [s for s in slots if s["slot"] in AT.R1_SLOTS]
    t, dmg, n = 0.0, 0.0, 0
    while True:
        s = ch[n % len(ch)]
        if t + s["hit"] > frames:
            return round(dmg, 1), n
        dmg += s["dmg"]
        n += 1
        t += s["r1"] if s["r1"] is not None else s["roll"]


def ash_report(build, weapon, affinity, ashes) -> dict:
    """`--ash`: `weapon` at `affinity` with the planner build `build`'s stats, armor and talismans,
    its greased and ungreased R1 chain and each of `ashes` against it (module docstring)."""
    b = json.loads(Path(build).read_text())
    stats = {k: b["stats"][k] for k in ("str", "dex", "int", "fth", "arc")}
    armor = [s["name"] for part in b["protectors"].values() for s in part["slots"] if s.get("equipSet")]
    tals = [s["name"] for s in b["talismans"]["slots"] if s.get("equipSet")]
    tab = AT.Table(weapon, affinity, stats, armor, "Bull-Goat's Talisman" in tals)
    two = True
    ctx, _ = tab.contexts(two)
    flat = OPT.GREASES[GREASE_TIER]

    def r1s(ar_by):
        c = copy.copy(ctx)
        c.ar_by = ar_by
        return tab.r1_slots(two, c)

    base = r1s(dict(ctx.ar_by))
    mv_key = {"physical": "mv_phys", "magic": "mv_mag", "fire": "mv_fire", "lightning": "mv_light", "holy": "mv_holy"}

    def greased_slots(el):
        """R1 rows with the grease added after the motion value, times the row's
        `spEffectAtkPowerCorrectRate_byPoint` (docs/er-mechanics/grease.md section 0): each slot is
        scored with an AR raised so that AR x MV / 100 gains exactly flat x byPoint / 100."""
        out = []
        for s in base:
            r = s["attack"]
            bp = tab.t.atk_extra.get(r["atk_row"], {}).get("spEffectAtkPowerCorrectRate_byPoint", 100)
            mv = r[mv_key[el]] or 100
            sl = r1s(dict(ctx.ar_by, **{el: ctx.ar_by.get(el, 0.0) + flat * bp / mv}))
            out.append(next(x for x in sl if x["slot"] == s["slot"]))
        return out

    best = None
    for el in OPT.GREASE_ELEMENTS:
        sl = greased_slots(el)
        d = next(s["dmg"] for s in sl if s["slot"] == "r1_1")
        if best is None or d > best[0]:
            best = (d, el, sl)
    _, gel, greased = best

    def sa_rate(atk_row):
        fid = tab.t.atk_extra.get(atk_row, {}).get("finalDamageRateId", -1)
        fr = tab.t.final_rate.get(fid) if fid >= 0 else None
        return fr["saRate"] if fr else 1.0

    def chain(slots):
        return [{"slot": s["slot"], "dmg": round(s["dmg"], 1), "first_hit": s["hit"], "r1_cancel": s["r1"],
                 "roll_cancel": s["roll"],
                 "pvp_poise": round(s["attack"]["poise_damage"] * A.POISE_MENU * sa_rate(s["attack"]["atk_row"]), 1),
                 "ha": [h["frames"] for h in (s["attack"].get("hyperarmor") or [])],
                 "stamina": s["attack"]["stamina_cost"]} for s in slots]

    out = {"stats": stats, "armor": armor, "talismans": tals, "grease": OPT.GREASE_NAMES[GREASE_TIER][gel],
           "ar": {k: round(v) for k, v in ctx.ar_by.items() if v}, "defender": tab.defender,
           "r1": {"ungreased": chain(base), "greased": chain(greased)}, "ashes": {}}
    for name in ashes:
        sid = tab.t.find_arts(name)
        prof = A.skill_profile(tab.t, sid, tab.wid, tab.level)
        clip = tab.gates(sid, prof)
        e = {"sid": sid, "gates": clip["gates"] if clip else None, "length": clip["length"] if clip else None,
             "ha": tab.hyperarmor(sid), "fp": prof["fp_cost"]}
        for label, grease, slots in (("ungreased", None, base), ("greased", (gel, flat), greased)):
            hits = S.AshScorer(tab.lev, weapon, affinity, sid, two, tab.defender, grease).hits(stats)
            tot = A.pvp_damage(tab.t, tab.wid, hits, tab.defender, OPT.DEF)
            last = max(h["frame"] for h in hits)
            gate = clip["gates"]["r1"] if clip else None
            st = tab.string(max(gate, last), slots, tot, last) if gate is not None else None
            roll = clip["gates"]["roll"] if clip else None
            e[label] = {
                "dmg": round(tot, 1),
                "hits": [{k: (round(v, 1) if isinstance(v, float) else v) for k, v in h.items()
                          if k in ("kind", "from_weapon", "frame", "pvp_damage_total", "atk_row", "count")}
                         | {"attack": {k: round(v) for k, v in h["attack"].items() if v},
                            "pvp_poise": round((h.get("poise") or 0.0) * sa_rate(h["atk_row"]), 1),
                            "by_point": tab.t.atk_extra.get(h["atk_row"], {}).get(
                                "spEffectAtkPowerCorrectRate_byPoint")} for h in hits],
                "string": {"dps": round(st[0]), "r1s": st[1], "dmg": round(st[2]), "end": st[3]} if st else None,
                "dps_to_roll": round(tot / (roll / AT.FPS)) if roll else None,
                "r1s_in_roll_window": r1_window(slots, roll) if roll else None,
                "r1s_in_string_window": r1_window(slots, st[3]) if st else None,
            }
        e["hit_keys"] = sorted(hits[0])
        out["ashes"][name] = e
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--sweep", type=Path, default=SWEEP)
    ap.add_argument("--rl", type=int, default=150)
    ap.add_argument("--only", default="", help="comma-separated weapons; default every weapon of the sweep")
    ap.add_argument("--out", type=Path, help="the ranking's JSON lines (required unless --ash)")
    ap.add_argument("--ash", nargs="+", metavar="NAME",
                    help="score these ashes on one weapon at a planner build instead (ash_report); "
                         "needs --build, --weapon and --affinity, prints JSON")
    ap.add_argument("--build", type=Path, help="with --ash: the planner build JSON (stats, armor, talismans)")
    ap.add_argument("--weapon", help="with --ash: the weapon")
    ap.add_argument("--affinity", help="with --ash: its affinity")
    a = ap.parse_args()
    if a.ash:
        if not (a.build and a.weapon and a.affinity):
            ap.error("--ash needs --build, --weapon and --affinity")
        print(json.dumps(ash_report(a.build, a.weapon, a.affinity, a.ash), indent=1, default=str))
        return 0
    if a.out is None:
        ap.error("--out is required (or --ash)")
    only = {w.strip() for w in a.only.split(",") if w.strip()}
    rows = [json.loads(line) for line in a.sweep.open()]
    rows = [r for r in rows if r["rl"] == a.rl and r["two"] and (not only or r["weapon"] in only)]
    tab = AT.Table(rows[0]["weapon"], "Standard", {k: 10 for k in STATS},
                   ["Verdigris Gauntlets", "Verdigris Armor", "Verdigris Greaves"], True)
    flat = OPT.GREASES[GREASE_TIER]
    done = set()
    if a.out.exists():
        done = {json.loads(line)["weapon"] for line in a.out.open() if line.strip()}
    with a.out.open("a") as f:
        for i, r in enumerate(rows, 1):
            if r["weapon"] in done:
                continue
            bc = best_config(r)
            if bc is None:
                continue
            kind, cfg = bc
            aff = cfg.get("aff") or ("Quality" if kind == "quality" else None)
            el = cfg.get("grease")
            grease = (el, flat) if el else None
            stats = {k: cfg["stats"][k] for k in STATS}
            t0 = time.time()
            try:
                head, ashes = weapon_rows(tab, r["weapon"], aff, stats, grease, cfg["stats"])
            except (KeyError, ValueError, SystemExit, TypeError) as e:
                print(f"skipped {r['weapon']}: {e!r}", file=sys.stderr, flush=True)
                continue
            rec = {"weapon": r["weapon"], "kind": r["kind"], "config": kind, "aff": aff,
                   "grease": OPT.GREASE_NAMES[GREASE_TIER][el] if el else None, "stats": cfg["stats"],
                   "sweep_dmg": round(cfg["dmg"], 1), "wieldable": head is not None, **(head or {}), "ashes": ashes}
            f.write(json.dumps(rec) + "\n")
            f.flush()
            print(f"[{i}/{len(rows)}] {r['weapon']}: {len(ashes)} ashes, {time.time() - t0:.1f}s",
                  file=sys.stderr, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
