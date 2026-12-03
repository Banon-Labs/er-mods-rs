#!/usr/bin/env python3
"""The whole Barbaric Roar build at one rune level, every slot ranked over the candidates the game
data gives it.

    python3 scripts/er-mechanics-roar-build.py candidates
    python3 scripts/er-mechanics-roar-build.py screen --only "Pata:Blood" >> screen.jsonl
    python3 scripts/er-mechanics-roar-build.py screen --done screen.jsonl >> screen.jsonl
    python3 scripts/er-mechanics-roar-build.py refine --screen screen.jsonl --top 12 \\
        --done refine.jsonl >> refine.jsonl
    python3 scripts/er-mechanics-roar-build.py gear --refine refine.jsonl --top 3 \\
        --done gear.jsonl >> gear.jsonl

Each stage prints one JSON line per finished unit and nothing else on stdout; the shell appends
it to the stage's file, and `--done` reads that file back, so a stopped run resumes at the first
unit it has not written (AGENTS.md: a long run keeps each finished unit on disk). Progress goes to
stderr.

The currency every slot is ranked in is the roar's engagement window, HP a second
(`er-mechanics-ash-table.weapon_window_rate` with the ash): the better of the buffed R1 chain and
the R2 strings Barbaric Roar swaps in, played back to back over `BUFF_WINDOW_S` with the bleed
procs and the gear's proc-gated rows on the way (`Table.chain_rate`). The gear stage nets it
against the interrupt model's opponent pool at the build's poise (`combo_net_factory`, as
`pick_talismans` does), so a poise item is priced by the trades it wins; the screen and refine
stages read it raw (no net), since they compare weapons on one reference armor.

| slot | candidates | picked by |
| --- | --- | --- |
| weapon, affinity, grip | every (weapon, affinity) whose `er-mechanics-ashes.mountable_skills` at max level holds Barbaric Roar, both grips (`mounts`) | `screen`: the raw window at the line's `damage`-objective spread; `refine` re-reads the leaders at their `hit_skill` spread |
| stats | `er-builds-optimize.weapon_best` per line (Vigor floor, Mind and Endurance as it chooses them, Endurance for medium roll) | `refine`: objective `hit_skill` with Barbaric Roar (one hit and one cast at half share each, the roar's buff priced by the ash table), no grease (a grease and the roar share `spCategory` 162 and replace each other); then every one-pair point move of 5 or 10 between damage stats (`spread_trade`) is scored by the window |
| off-hand | every weapon whose resident SpEffects change a hit of the line's strings (`er-mechanics-talismans.held_weapons` + `multipliers`, gated on the hit's subcategories), and an empty hand | the netted window |
| armor with an effect | every `EquipParamProtector` row whose `gear_rows` prices a row, one per slot | the netted window |
| consumable | every `EquipParamGoods` row `gear_rows` prices (refCategory 2), each used before the engagement; a second only when its rows stack with the first's (`Buffs.stack`) | the netted window |
| talismans | `pick_talismans` over the line (four slots, candidates from `talisman_candidates`) | the netted window, with the audit |
| armor set | `er-mechanics-armor-targets.ArmorModel` frontier at the line's Endurance, medium roll after the weapons and talismans, armor poise at least `melee_poise_floor`, with each effect piece forced into its slot or left out | damage x EHP (the window times `ArmorModel.ehp`'s pool hits to die), `er-weapon-build.joint_pick`'s currency |
| great rune, crystal tears | `er-mechanics-rune-tears.pick` | that tool's own total (offense on a motion-value-100 hit, defense, sustain), for a duel and an invasion |
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ASH = "Barbaric Roar"
RL = 150
GRIPS = {"1H": False, "2H": True}
#: `EquipParamProtector.protectorCategory` -> slot (`er-mechanics-armor-targets.armor_candidates`).
SLOT_NAMES = {0: "head", 1: "body", 2: "arms", 3: "legs"}
#: `EquipParamGoods.goodsType` of the crystal tears (`er-mechanics-rune-tears` reads the same).
CRYSTAL_TEAR_GOODS_TYPE = 10
#: Points a `refine` spread trade moves between two damage stats.
TRADE_DELTAS = (-10, -5, 5, 10)
_MODS = {}


def _mod(name, fname):
    if name not in _MODS:
        m = sys.modules.get(name)
        if m is None:
            spec = importlib.util.spec_from_file_location(name, HERE / fname)
            m = importlib.util.module_from_spec(spec)
            sys.modules[name] = m
            spec.loader.exec_module(m)
        _MODS[name] = m
    return _MODS[name]


def T():
    return _mod("er_mechanics_ash_table", "er-mechanics-ash-table.py")


def say(text):
    print(f"[{time.strftime('%H:%M:%S')}] {text}", file=sys.stderr, flush=True)


def emit(obj):
    print(json.dumps(obj), flush=True)


def done_keys(path):
    """The `key`s already written to `path` (a stage's own JSON-lines output), so a restart skips them."""
    if not path or not Path(path).exists():
        return set()
    out = set()
    for line in Path(path).read_text().splitlines():
        try:
            out.add(json.loads(line)["key"])
        except (ValueError, KeyError):
            continue
    return out


def read_lines(path):
    return [json.loads(x) for x in Path(path).read_text().splitlines() if x.strip()]


# ---- candidates ---------------------------------------------------------------------------------

def mounts(tab):
    """[(weapon name, [affinities])]: every real weapon (named in the game's own message files,
    `er-builds-optimize._real_weapon_ids`, when that catalog exists) whose `mountable_skills` at
    its max level, at that affinity, holds Barbaric Roar (`can_mount`, `VERIFIED` 0x140d57e70)."""
    A = T().A
    t = tab.t
    roar = t.find_arts(ASH)
    real = T().OPT._real_weapon_ids()
    out = []
    for wid, w in sorted(t.reg.weapon.items()):
        name = t.reg.weapon_names.get(wid)
        if wid % 10000 or not name or (real and wid not in real):
            continue
        affs = []
        for i, aff in enumerate(A.AFFINITIES):
            row = wid + 100 * i
            if row not in t.reg.weapon:
                continue
            level = tab.art.max_level(t.reg.weapon[row]["reinforceTypeId"])
            if roar in A.mountable_skills(t, wid, i, level):
                affs.append(aff)
        if affs:
            out.append((name, affs))
    return out


# ---- one line's window ----------------------------------------------------------------------------

def line_window(tab, weapon, affinity, two, stats, net=None):
    """{"rate", "special", "score"}: the raw roar window of `weapon` at `affinity` and grip `two`
    with damage stats `stats` (the table's gear and left hand as they stand), None when the table
    gives the ash no row there (an unmet requirement). With `net` (`combo_net_factory`) the same
    window netted against the opponent pool at the table armor's poise is added as "net_rate" and
    "net_special"."""
    tab.set_weapon(weapon, affinity)
    tab.stats = {k: stats[k] for k in ("str", "dex", "int", "fth", "arc")}
    sid = tab.t.find_arts(ASH)
    keep = ("r2", "r2_rate", "r1_rate", "plain_rate", "plain_r2_rate", "window", "r2_hp", "plain_r2_hp")

    def read():
        rows = [x for x in tab.rows([two], only={sid}) if x["ash"] == ASH]
        if not rows:
            return None
        sp = (rows[0].get("buff") or {}).get("special")
        rate = max(sp["r1_rate"], sp["r2_rate"] or 0.0) if sp else float(rows[0]["score"])
        return {"rate": round(rate, 1), "score": rows[0]["score"], "added": (rows[0].get("buff") or {}).get("added"),
                "special": {k: sp.get(k) for k in keep} if sp else None}
    keep_net = tab.chain_net
    tab.chain_net = None
    try:
        out = read()
        if out and net:
            tab.chain_net = net(round(tab.armor * 1000))
            n = read()
            out.update(net_rate=n["rate"], net_special={k: v for k, v in (n["special"] or {}).items()
                                                        if k not in ("r2_hp", "plain_r2_hp")})
    finally:
        tab.chain_net = keep_net
    return out


def optimizer():
    """(`er-builds-optimize`, its `AR.Tables`, the RL window's corpus rows), loaded once."""
    if "opt" not in _MODS:
        OPT = T().OPT
        _MODS["opt"] = (OPT, OPT.AR.Tables(None), OPT.corpus_rows(OPT.CACHE / "builds.jsonl", RL - 10, RL + 10))
    return _MODS["opt"]


def best_spreads(weapon, two, objective, affinities=None):
    """{affinity: the optimizer's best result there}: `weapon_best` at `RL`, no grease, every class,
    `affinities` (all the weapon has by default), the roar as the `hit_skill` skill."""
    OPT, tables, rows = optimizer()
    wb = OPT.weapon_best(tables, rows, weapon, RL, two, objective, None, affinities, grease_tier=None, keep=100000,
                         skill=ASH if objective == "hit_skill" else None)
    out = {}
    for r in wb["results"]:
        out.setdefault(r["affinity"], r)
    return out


def spread_of(r):
    return {"class": r["class"], "stats": r["stats"], "level": r["level"], "score": round(r["score"], 2),
            "floors": r.get("floors")}


# ---- stages -----------------------------------------------------------------------------------

def stage_candidates(a):
    tab = T().Table("Dagger", "Standard", dict.fromkeys(("str", "dex", "int", "fth", "arc"), 10),
                    list(T().S.ASH_TABLE_ARMOR), False)
    got = mounts(tab)
    emit({"key": "candidates", "ash": ASH, "weapons": [{"weapon": w, "affinities": affs} for w, affs in got],
          "lines": sum(len(affs) for _, affs in got) * len(GRIPS)})
    return 0


def parse_only(s):
    """"W:AFF[:GRIP],..." -> {(weapon, affinity or None, grip or None)}."""
    out = set()
    for part in (s or "").split(","):
        if part.strip():
            bits = part.strip().split(":")
            out.add((bits[0], bits[1] if len(bits) > 1 and bits[1] else None,
                     bits[2].upper() if len(bits) > 2 and bits[2] else None))
    return out


def wanted(only, weapon, aff, grip):
    return not only or any(w == weapon and a in (None, aff) and g in (None, grip) for w, a, g in only)


def stage_screen(a):
    """Every mountable (weapon, affinity, grip): the optimizer's `damage` spread, then the raw roar
    window there on the reference armor, no gear. One unit = one weapon and grip (one optimizer
    call covers its affinities), written as one line per affinity."""
    tab = T().Table("Dagger", "Standard", dict.fromkeys(("str", "dex", "int", "fth", "arc"), 10),
                    list(T().S.ASH_TABLE_ARMOR), False)
    only, done = parse_only(a.only), done_keys(a.done)
    net = T().combo_net_factory() if a.net else None
    todo = [(w, affs, g) for w, affs in mounts(tab) for g in GRIPS
            if any(wanted(only, w, x, g) for x in affs)]
    say(f"screen: {len(todo)} weapon-grip units, {sum(len(x[1]) for x in todo)} lines")
    for i, (w, affs, g) in enumerate(todo, 1):
        unit = f"screen|{w}|{g}"
        if unit in done:
            continue
        t0 = time.time()
        affs = [x for x in affs if wanted(only, w, x, g)]
        try:
            best = best_spreads(w, GRIPS[g], "damage", affs)
        except (KeyError, ValueError, SystemExit) as e:
            best = {}
            say(f"{w} {g}: optimizer refused: {e!r}")
        lines = []
        for aff in affs:
            r = best.get(aff)
            if r is None:
                lines.append({"affinity": aff, "rate": None, "why": "no class reaches the RL with the requirements"})
                continue
            win = line_window(tab, w, aff, GRIPS[g], r["stats"], net)
            lines.append({"affinity": aff, **spread_of(r), **(win or {"rate": None, "why": "no row for the ash"})})
        emit({"key": unit, "weapon": w, "grip": g, "lines": lines, "seconds": round(time.time() - t0, 1)})
        top = max((x for x in lines if x.get("rate")), key=lambda x: x["rate"], default=None)
        say(f"[{i}/{len(todo)}] {w} {g}: {round(time.time() - t0)} s; best {top['affinity'] + ' ' + str(top['rate']) if top else 'none'}")
    return 0


def stage_netscreen(a):
    """The screen's lines netted against the interrupt model's pool at the reference armor's poise
    (`line_window` with `net`), at the spreads the screen wrote, best raw window first, until the
    `--top`-th best netted window found so far beats the next line's raw window.

    The stop is exact, not a sample: a netted window is never above its raw one. `chain_net` is
    the HP of the hits each lands with probability p <= 1 less the HP his replies take (>= 0), and
    the procs are credited at the share the net keeps (`Table.chain_rate`), so the netted top
    `--top` is the top `--top` of every line. One line a unit (key `net|W|G|AFF`)."""
    tab = T().Table("Dagger", "Standard", dict.fromkeys(("str", "dex", "int", "fth", "arc"), 10),
                    list(T().S.ASH_TABLE_ARMOR), False)
    only, done = parse_only(a.only), done_keys(a.done)
    net = T().combo_net_factory()
    rows = [r for r in screen_rows(a.screen, "rate") if wanted(only, r["weapon"], r["affinity"], r["grip"])]
    have = [x for x in read_lines(a.done)] if a.done and Path(a.done).exists() else []
    nets = sorted((x["net_rate"] for x in have if x.get("net_rate")), reverse=True)
    say(f"netscreen: {len(rows)} lines by raw window; {len(done)} already netted")
    for i, r in enumerate(rows, 1):
        bar = nets[a.top - 1] if len(nets) >= a.top else None
        if bar is not None and r["rate"] < bar:
            say(f"stop at line {i}: raw {r['rate']} is below the {a.top}th netted window {bar}")
            break
        unit = f"net|{r['weapon']}|{r['grip']}|{r['affinity']}"
        if unit in done:
            continue
        t0 = time.time()
        win = line_window(tab, r["weapon"], r["affinity"], GRIPS[r["grip"]], r["stats"], net)
        out = {"key": unit, **r, **({k: win[k] for k in ("net_rate", "net_special")} if win else {}),
               "seconds": round(time.time() - t0, 1)}
        emit(out)
        if out.get("net_rate"):
            nets = sorted(nets + [out["net_rate"]], reverse=True)
        say(f"[{i}/{len(rows)}] {r['weapon']} {r['affinity']} {r['grip']}: raw {r['rate']}, netted "
            f"{out.get('net_rate')} ({round(time.time() - t0, 1)} s)")
    return 0


def screen_rows(path, rank="rate"):
    """Every screened line, best first by `rank`. A `net|` line (`stage_netscreen`) is one line;
    a `screen|` unit holds a weapon grip's lines."""
    out = []
    for u in read_lines(path):
        kind = u["key"].partition("|")[0]
        if kind == "screen":
            out += [{"weapon": u["weapon"], "grip": u["grip"], **x} for x in u["lines"] if x.get(rank)]
        elif kind == "net" and u.get(rank):
            out.append({k: v for k, v in u.items() if k not in ("key", "seconds")})
    return sorted(out, key=lambda x: -x[rank])


def trades(tab, weapon, aff, two, stats, net=None, rank="rate", cls=None):
    """Every spread one move of `TRADE_DELTAS` points from one damage stat to another away from
    `stats` that keeps every requirement and stays in 1..99 (`spread_trade`'s rule), never below
    the starting class `cls`'s own value or above the optimizer's soft cap, each with its window
    (`rank`: raw, or netted with `net`); best first."""
    DMG = ("str", "dex", "int", "fth", "arc")
    tab.set_weapon(weapon, aff)
    need = dict(T().OPT.requirements(tab.art, weapon, aff, tab.level, two))
    if cls:
        base = T().OPT.RES.Model().class_base(cls)[1]
        need = {k: max(need.get(k, 0), base[k]) for k in DMG}
    # The optimizer raises no damage stat past its top soft cap (`er-builds-optimize.stat_caps`,
    # user directive 2026-10-04); a trade holds the same line.
    cap = T().OPT.stat_caps(tab.art, weapon, aff, tab.level)
    seen, out = set(), []
    for src in DMG:
        for dst in DMG:
            if src == dst:
                continue
            for d in TRADE_DELTAS:
                st = dict(stats, **{src: stats[src] - d, dst: stats[dst] + d})
                k = tuple(st[x] for x in DMG)
                if (k in seen or not all(1 <= st[x] <= 99 for x in DMG) or not all(st[x] >= need.get(x, 0) for x in DMG)
                        or st[dst] > max(stats[dst], cap.get(dst, 99))):
                    continue
                seen.add(k)
                win = line_window(tab, weapon, aff, two, st, net if rank == "net_rate" else None)
                if win:
                    out.append({"move": f"{d:+d} {src}->{dst}", "stats": st, "rate": win["rate"],
                                "net_rate": win.get("net_rate")})
    return sorted(out, key=lambda x: -(x[rank] or 0.0))


def stage_refine(a):
    """The screen's top `--top` lines (and every `--only` line): the optimizer's `hit_skill` spread
    with the roar, its raw window, and the spread trades around it."""
    tab = T().Table("Dagger", "Standard", dict.fromkeys(("str", "dex", "int", "fth", "arc"), 10),
                    list(T().S.ASH_TABLE_ARMOR), False)
    only, done = parse_only(a.only), done_keys(a.done)
    net = T().combo_net_factory() if a.net else None
    rows = screen_rows(a.screen, a.rank)
    pick = [r for r in rows if only and wanted(only, r["weapon"], r["affinity"], r["grip"])] if only else rows[:a.top]
    say(f"refine: {len(pick)} lines")
    for i, r in enumerate(pick, 1):
        unit = f"refine|{r['weapon']}|{r['affinity']}|{r['grip']}"
        if unit in done:
            continue
        t0 = time.time()
        two = GRIPS[r["grip"]]
        best = best_spreads(r["weapon"], two, "hit_skill", [r["affinity"]]).get(r["affinity"])
        if best is None:
            emit({"key": unit, "weapon": r["weapon"], "affinity": r["affinity"], "grip": r["grip"], "rate": None})
            continue
        win = line_window(tab, r["weapon"], r["affinity"], two, best["stats"], net)
        tr = (trades(tab, r["weapon"], r["affinity"], two, best["stats"], net, a.rank, best["class"])
              if win and not a.no_trades else [])
        out = {"key": unit, "weapon": r["weapon"], "affinity": r["affinity"], "grip": r["grip"],
               "screen_rate": r["rate"], "screen_stats": r["stats"], **spread_of(best), **(win or {"rate": None}),
               "trades": tr[:5], "seconds": round(time.time() - t0, 1)}
        emit(out)
        say(f"[{i}/{len(pick)}] {r['weapon']} {r['affinity']} {r['grip']}: {round(time.time() - t0)} s; window "
            f"{out.get('rate')} (screen {r['rate']}); best trade {tr[0]['move'] + ' ' + str(tr[0]['rate']) if tr else 'none'}")
    return 0


# ---- gear -----------------------------------------------------------------------------------------

class Rater:
    """The netted window of one line with a given left hand, gear and talismans: `kit_rate` over
    the line alone with the roar, netted at the armor's poise times the talismans' poise rate."""

    def __init__(self, tab, line, net):
        AT = T()
        self.tab, self.net = tab, net
        self.kit = [AT.kit_entry(line["weapon"], line["affinity"], GRIPS[line["grip"]], 1.0, ASH)]
        self.memo = {}

    def __call__(self, left=None, gear=(), talismans=()):
        tab = self.tab
        key = (left, tuple(sorted(gear)), tuple(sorted(talismans)), tab.armor, tuple(sorted(tab.stats.items())))
        if key not in self.memo:
            tab.left = left
            tab.set_gear(list(gear))
            self.memo[key] = T().kit_rate(tab, self.kit, list(talismans), self.net)
        return self.memo[key]


def hit_rows(tab, line):
    """{(AtkParam row, two)} of every hit the line's window can play: its R1s, its plain R2s and
    both heavy-special R2s (`talisman_candidates`' set)."""
    two = GRIPS[line["grip"]]
    tab.set_weapon(line["weapon"], line["affinity"])
    ctx, _ = tab.contexts(two)
    rows = [s["attack"]["atk_row"] for s in tab.r1_slots(two, ctx)]
    for kind in (None, 0, 1):
        rows += [x["atk_row"] for v in tab.special_r2(kind, two).values() for _, x in v["hits"]]
    return {(r, two) for r in rows}


def moves_any(TL, tt, srcs, hits):
    return any(T()._moves(TL.multipliers(tt, srcs, {"subcategories": TL.attack_subcategories(tt, row),
                                                    "grip": "2h" if two else "1h", "hand": "right", "pvp": True,
                                                    "active": set(TL.TIMED.values())}))
               for row, two in hits)


def offhand_candidates(tab, line):
    """[(name, EquipParamWeapon row)]: every weapon (its Standard row; a resident SpEffect is set on
    each affinity row alike, `INFERRED` from the rows read) whose resident rows change a hit of the
    line (`held_weapons` + `multipliers`)."""
    TL, tt = tab.talisman_tables()
    TL.held_weapons(tt, [])
    hits = hit_rows(tab, line)
    real = T().OPT._real_weapon_ids()
    out = []
    for wid, r in sorted(tt._weapons.items()):
        name = tt._weapon_names.get(wid)
        if wid % 10000 or not name or (real and wid not in real):
            continue
        if not any(r[f] and r[f] > 0 for f in TL.RESIDENT_FIELDS["EquipParamWeapon"]):
            continue
        if moves_any(TL, tt, TL.held_weapons(tt, [wid]), hits):
            out.append((name, wid))
    return out


def gear_candidates(tab, line, kind):
    """Names of every `kind` item ("armor" / "consumable") with a `gear_rows` row that changes a hit
    of the line, or, gated on a status proc, whose status the line builds."""
    AT = T()
    TL, tt = tab.talisman_tables()
    PR = TL.PR
    hits = hit_rows(tab, line)
    statuses = {s["status"] for s in tab.weapon_status_at(GRIPS[line["grip"]])["sources"]}
    if kind == "armor":
        names = sorted(set(PR.row_names("EquipParamProtector").values()) - {None, ""})
    else:
        gn = PR.row_names("EquipParamGoods")
        rows = PR.rows(PR.param_bytes(tt._files, "EquipParamGoods"), ["refId_default", "refCategory", "goodsType"])[0]
        # Crystal tears (`goodsType` 10) are the physick's slot, chosen by `runes` (rune-tears).
        names = sorted({gn.get(r["id"]) for r in rows if r["refCategory"] == 2 and gn.get(r["id"])
                        and r["goodsType"] != CRYSTAL_TEAR_GOODS_TYPE})
    out = []
    for n in names:
        try:
            rows_, _ = AT.gear_rows(TL, tt, kind, n)
        except (SystemExit, StopIteration, KeyError):
            continue
        for r in rows_:
            if r["gate"] == "proc" and r["status"] not in statuses:
                continue
            src = TL.Talisman({"id": r["id"], "weight": 0.0, "accessoryGroup": ("c", r["id"])}, n, None,
                              [TL.SpEffect(r["id"], None, tt._nondefault(tt.sp[r["id"]]), {}, r["gate"])])
            stat = any(int(tt.sp[r["id"]].get(f, 0) or 0) for f in AT.GEAR_STAT_FIELDS.values())
            if stat or moves_any(TL, tt, [src], hits):
                out.append(n)
                break
    return out


def ranked(rate_of, cands, base):
    """[(name, gain over `base`)] best first."""
    return sorted(((c, rate_of(c) - base) for c in cands), key=lambda x: (-x[1], str(x[0])))


def slot_report(rows, chosen_label=None):
    """{"pick", "gain", "runner_up", "runner_gain", "margin"} of a ranked slot, the pick None when
    nothing gains."""
    top = rows[0] if rows and rows[0][1] > 0 else (None, 0.0)
    rest = [r for r in rows if r[0] != top[0]]
    ru = rest[0] if rest else (None, 0.0)
    return {"pick": top[0], "gain": round(top[1], 1), "runner_up": ru[0], "runner_gain": round(ru[1], 1),
            "margin": round(top[1] - ru[1], 1), "ranked": [(n, round(g, 1)) for n, g in rows[:8]]}


#: Points a gear-stage spread trade moves between two damage stats, and how many trades it takes.
GEAR_TRADE_DELTAS = (-20, -10, -5, 5, 10, 20)
GEAR_TRADE_ROUNDS = 3


def gear_trades(tab, line, st, score):
    """[{"move", "stats", "rate"}] best first: every spread one move of `GEAR_TRADE_DELTAS` points
    between two damage stats away from `st`, within the line's requirements, its class's own
    values and the optimizer's soft caps (`trades`' floors), each scored by `score()` with the
    table's stats set to it. The table's stats are put back."""
    DMG = ("str", "dex", "int", "fth", "arc")
    keep = dict(tab.stats)
    two = GRIPS[line["grip"]]
    tab.set_weapon(line["weapon"], line["affinity"])
    need = dict(T().OPT.requirements(tab.art, line["weapon"], line["affinity"], tab.level, two))
    base = T().OPT.RES.Model().class_base(line["class"])[1]
    need = {k: max(need.get(k, 0), base[k]) for k in DMG}
    cap = T().OPT.stat_caps(tab.art, line["weapon"], line["affinity"], tab.level)
    out, seen = [], set()
    try:
        for src in DMG:
            for dst in DMG:
                for d in GEAR_TRADE_DELTAS if src != dst else ():
                    s = dict(st, **{src: st[src] - d, dst: st[dst] + d})
                    k = tuple(s[x] for x in DMG)
                    if (k in seen or not all(need[x] <= s[x] <= 99 for x in DMG)
                            or any(s[x] > max(st[x], cap.get(x, 99)) for x in DMG)):
                        continue
                    seen.add(k)
                    tab.stats = {x: s[x] for x in DMG}
                    out.append({"move": f"{d:+d} {src}->{dst}", "stats": {x: s[x] for x in DMG},
                                "rate": round(score(), 1)})
    finally:
        tab.stats = keep
    return sorted(out, key=lambda x: -x["rate"])


def stage_cands(a):
    """The gear stage's candidate lists for each `--only` line (W:AFF:GRIP), with nothing priced:
    off-hands, armor with an effect, consumables and talismans."""
    AT = T()
    for w, aff, g in sorted(parse_only(a.only)):
        line = {"weapon": w, "affinity": aff, "grip": g}
        tab = AT.Table(w, aff, dict.fromkeys(("str", "dex", "int", "fth", "arc"), 40), list(AT.S.ASH_TABLE_ARMOR), False)
        t0 = time.time()
        out = {"key": f"cands|{w}|{aff}|{g}", "offhands": [n for n, _ in offhand_candidates(tab, line)]}
        out["armor"] = gear_candidates(tab, line, "armor")
        out["consumables"] = gear_candidates(tab, line, "consumable")
        out["talismans"] = AT.talisman_candidates(tab, [AT.kit_entry(w, aff, GRIPS[g], 1.0, ASH)])
        out["seconds"] = round(time.time() - t0, 1)
        emit(out)
    return 0


def stage_gear(a):
    AT = T()
    only, done = parse_only(a.only), done_keys(a.done)
    lines = sorted((r for r in read_lines(a.refine) if r.get(a.rank)), key=lambda r: -r[a.rank])
    lines = [r for r in lines if wanted(only, r["weapon"], r["affinity"], r["grip"])] if only else lines[:a.top]
    net = AT.combo_net_factory()
    for line in lines:
        unit = f"gear|{line['weapon']}|{line['affinity']}|{line['grip']}"
        if unit in done:
            continue
        t0 = time.time()
        st = dict(line["stats"])
        if line.get("trades") and (line["trades"][0][a.rank] or 0) > line[a.rank] and not a.no_trades:
            st.update(line["trades"][0]["stats"])
        dmg = {k: st[k] for k in ("str", "dex", "int", "fth", "arc")}
        tab = AT.Table(line["weapon"], line["affinity"], dmg, list(AT.S.ASH_TABLE_ARMOR), False)
        rate = Rater(tab, line, net)
        TL, tt = tab.talisman_tables()
        say(f"gear {line['weapon']} {line['affinity']} {line['grip']}: candidates")
        offs = offhand_candidates(tab, line)
        armors = gear_candidates(tab, line, "armor")
        cons = gear_candidates(tab, line, "consumable")
        pn = TL.PR.row_names("EquipParamProtector")
        slot_of = {pn.get(r["id"]): r["protectorCategory"] for r in
                   TL.PR.rows(TL.PR.param_bytes(tt._files, "EquipParamProtector"), ["protectorCategory"])[0]
                   if pn.get(r["id"]) in armors}
        say(f"  off-hands {[n for n, _ in offs]}; armor {armors}; consumables {cons}")
        left, gear, tals = None, [], []
        report = {}
        for rnd in range(2):
            # Off-hand.
            base = rate(None, gear, tals)
            rows = ranked(lambda c: rate(c[1], gear, tals), offs, base)
            rep = slot_report([((n, w), g) for (n, w), g in rows])
            left = rep["pick"][1] if rep["pick"] else None
            report["offhand"] = {**rep, "pick": rep["pick"] and rep["pick"][0],
                                 "runner_up": rep["runner_up"] and rep["runner_up"][0],
                                 "ranked": [(x[0][0], x[1]) for x in rep["ranked"]], "empty_hand": round(base, 1)}
            # Armor with an effect: the best piece, then the best of another slot, while one gains.
            gear = [g for g in gear if g[0] != "armor"]
            report["armor_gear"] = []
            while True:
                taken = {slot_of[n] for k, n in gear if k == "armor"}
                base = rate(left, gear, tals)
                rows = ranked(lambda c: rate(left, gear + [("armor", c)], tals),
                              [c for c in armors if slot_of.get(c) not in taken], base)
                rep = slot_report(rows)
                if not rep["pick"]:
                    break
                report["armor_gear"].append({**rep, "slot": SLOT_NAMES[slot_of[rep["pick"]]]})
                gear.append(("armor", rep["pick"]))
            # Consumables: the best, then a second that stacks with it.
            gear = [g for g in gear if g[0] != "consumable"]
            base = rate(left, gear, tals)
            rows = ranked(lambda c: rate(left, gear + [("consumable", c)], tals), cons, base)
            report["consumable"] = slot_report(rows)
            first = report["consumable"]["pick"]
            if first:
                gear.append(("consumable", first))
                B, m, _, _ = tab.buff_tables()
                frow = [r["id"] for r in AT.gear_rows(TL, tt, "consumable", first)[0]]

                def stacks(c):
                    crow = [r["id"] for r in AT.gear_rows(TL, tt, "consumable", c)[0]]
                    live = m.stack([(i, first) for i in frow] + [(i, c) for i in crow])
                    return len(live) == len(frow) + len(crow)
                base2 = rate(left, gear, tals)
                rows2 = ranked(lambda c: rate(left, gear + [("consumable", c)], tals),
                               [c for c in cons if c != first and stacks(c)], base2)
                report["consumable_2"] = slot_report(rows2)
                if report["consumable_2"]["pick"]:
                    gear.append(("consumable", report["consumable_2"]["pick"]))
            # Talismans.
            tab.left = left
            tab.set_gear(gear)
            cands = AT.talisman_candidates(tab, rate.kit)
            p = AT.pick_talismans(tab, rate.kit, (), AT.TALISMAN_SLOTS, cands, net)
            tals = list(p["chosen"])
            report["talismans"] = {k: p[k] for k in ("chosen", "rate", "slots", "audit", "conditions")}
            say(f"  round {rnd + 1}: left {report['offhand']['pick']}, gear {gear}, talismans {tals}, "
                f"{round(rate(left, gear, tals), 1)}/s")
        out = {"key": unit, "weapon": line["weapon"], "affinity": line["affinity"], "grip": line["grip"],
               "class": line["class"], "stats": st, "netted_on_reference_armor": round(rate(left, gear, tals), 1),
               "left": report["offhand"]["pick"], "gear": list(gear), "talismans": list(tals), "report": report}
        effect_pieces = [n for k, n in gear if k == "armor"]
        out.update(armor_set(line, st, tals, left, gear, rate, armors))
        # The chosen set's poise and effect pieces from here on: the talismans are picked again at
        # that poise (Bull-Goat's is priced by the trades it wins there), and the totals read there.
        best = out["armor"]["best"]
        if best:
            names = [n for n in best["pieces"] if n != "-"]
            tab.armor, tab.armor_names = tab._armor(names), names
            gear = [g for g in gear if g[0] != "armor"] + [("armor", n) for n in best["priced_effects"]]
            tab.left = left
            tab.set_gear(gear)
            p = AT.pick_talismans(tab, rate.kit, (), AT.TALISMAN_SLOTS, AT.talisman_candidates(tab, rate.kit), net)
            out["talismans_at_set"] = {k: p[k] for k in ("chosen", "rate", "slots", "audit", "conditions")}
            tals = list(p["chosen"])
        # The spread again with everything worn: the gear moves what a point buys (Sacred Bloody
        # Flesh's +10 ARC, the bleed rows that wait on a proc), so every one-pair move of
        # `GEAR_TRADE_DELTAS` points is scored by this netted window, under the same floors as
        # `trades` (requirements, the class's own values, the optimizer's soft caps); the best is
        # taken while one beats the spread, at most `GEAR_TRADE_ROUNDS` times.
        out["stat_trades"] = []
        for _ in range(GEAR_TRADE_ROUNDS):
            here = rate(left, gear, tals)
            moves = gear_trades(tab, line, st, lambda: rate(left, gear, tals))
            out["stat_trades"].append({"from": dict(st), "rate": round(here, 1), "best": moves[:3]})
            if not moves or moves[0]["rate"] <= here:
                break
            st = dict(st, **moves[0]["stats"])
            tab.stats = {k: st[k] for k in ("str", "dex", "int", "fth", "arc")}
        out["stats"] = st
        tab.stats = {k: st[k] for k in ("str", "dex", "int", "fth", "arc")}
        if len(out["stat_trades"]) > 1:
            # A traded spread moves what each set and talisman is worth (Sacred Bloody Flesh's
            # ARC, White Mask's proc-gated row), so the set and the talismans are chosen again
            # at it, with the effect pieces the gear stage found.
            out["armor_before_trades"] = out["armor"]
            gear = [g for g in gear if g[0] != "armor"] + [("armor", n) for n in effect_pieces]
            out.update(armor_set(line, st, tals, left, gear, rate, armors))
            best = out["armor"]["best"]
            if best:
                names = [n for n in best["pieces"] if n != "-"]
                tab.armor, tab.armor_names = tab._armor(names), names
                gear = [g for g in gear if g[0] != "armor"] + [("armor", n) for n in best["priced_effects"]]
                tab.left = left
                tab.set_gear(gear)
                p = AT.pick_talismans(tab, rate.kit, (), AT.TALISMAN_SLOTS, AT.talisman_candidates(tab, rate.kit), net)
                out["talismans_at_set"] = {k: p[k] for k in ("chosen", "rate", "slots", "audit", "conditions")}
                tals = list(p["chosen"])
        raw = Rater(tab, line, None)
        out.update(gear=gear, talismans=tals, netted_rate=round(rate(left, gear, tals), 1),
                   netted_bare=round(rate(None, [], []), 1), raw_rate=round(raw(left, gear, tals), 1),
                   raw_bare=round(raw(None, [], []), 1))
        # The raw strings in game terms, with everything and with nothing (`gear_report`).
        tab.left = left
        tab.set_gear(gear + [("talisman", n) for n in tals])
        tab.chain_net = None
        gr = AT.gear_report(tab, ASH, GRIPS[line["grip"]], left and (TL.held_weapons(tt, [left])[0].name, "Standard"),
                            ends=True)
        out["strings"] = [{"label": v["label"], "special": v["special"], "row_score": (v["row"] or {}).get("score")}
                          for v in gr]
        out.update(runes(line, st, tals))
        out["seconds"] = round(time.time() - t0, 1)
        emit(out)
        say(f"gear {line['weapon']} {line['affinity']} {line['grip']}: {round(time.time() - t0)} s, netted "
            f"{out['netted_rate']}/s")
    return 0


#: SpEffect columns of the damage a player takes, one per damage type (`er-mechanics-ashes`'
#: `improves` reads them as lower-is-better).
CUT_FIELDS = ("slashDamageCutRate", "blowDamageCutRate", "thrustDamageCutRate", "neutralDamageCutRate",
              "magicDamageCutRate", "fireDamageCutRate", "thunderDamageCutRate", "darkDamageCutRate")


def damage_taken_rate(pieces):
    """The factor on the damage the wearer of `pieces` takes from their resident SpEffects, which
    `ArmorModel`'s absorption leaves out: the product over every ungated row the residents reach
    (`Talismans._closure`, as `held_weapons` walks a weapon's) of its mean `*DamageCutRate`, each
    copy counted, since `spCategory` 10 rows of one id stack (`STACKING_SAME_ID_CATEGORY`,
    `VERIFIED` there). Rakshasa's 6516000 is 1.02 on every type, so four pieces take x1.0824. The
    mean over the eight types is exact when they are equal (every row met on 1.17) and `INFERRED`
    otherwise: the pool's type mix is not applied."""
    TL, tt = T().Table.talisman_tables()
    PR = TL.PR
    names = PR.row_names("EquipParamProtector")
    fields = list(TL.RESIDENT_FIELDS["EquipParamProtector"])
    rows = {names.get(r["id"]): r for r in PR.rows(PR.param_bytes(tt._files, "EquipParamProtector"), fields)[0]}
    out = 1.0
    for p in pieces:
        r = rows.get(p)
        if r is None:
            continue
        ids = [r[f] for f in fields] + [-1] * (3 - len(fields))
        fake = {"refId": -1, "residentSpEffectId1": ids[0], "residentSpEffectId2": ids[1],
                "residentSpEffectId3": ids[2], "residentSpEffectId4": -1}
        for s in tt._closure(fake, []):
            row = tt.sp[s.id]
            if any(row.get(f"invocationConditionsStateChange{i}", 0) for i in (1, 2, 3)):
                continue
            out *= sum(float(row.get(f, 1.0)) for f in CUT_FIELDS) / len(CUT_FIELDS)
    return out


def armor_set(line, st, tals, left, gear, rate, effect_cands=()):
    """The armor set: the `ArmorModel` frontier at the line's Endurance with medium roll after
    the weapons and talismans and armor poise at least its melee floor, once with no piece forced
    and once with each subset of the effect pieces the gear stage chose forced into their slots.
    Every set is priced with the effect rows of whichever of its pieces are in `effect_cands`
    (the gear stage's armor candidates), the poise it gives the net, and its EHP; scored by the
    netted window times EHP (`er-weapon-build.joint_pick`'s damage x EHP)."""
    import itertools
    import math
    AT = T()
    AM = _mod("er_mechanics_armor_targets", "er-mechanics-armor-targets.py")
    OPT = AT.OPT
    model = AM.ArmorModel(st, tals, None, RL, 10)
    res = OPT.RES.Model().resources(st, tals, (), None)
    tab = rate.tab
    carried = float(tab.art.weapons[tab.art.find_weapon(line["weapon"], line["affinity"])]["weight"])
    if left:
        carried += float(tab.art.weapons.get(left, {}).get("weight", 0.0) or 0.0)
    budget = OPT.MEDIUM_ROLL_MAX * res["max_equip_load"] - carried - model.talisman_weight
    effect = [n for k, n in gear if k == "armor"]
    options, seen = [], set()
    plain_gear = [g for g in gear if g[0] != "armor"]
    allc = AM.armor_candidates(model.t)
    slot = {p["name"]: c for c, ps in allc.items() for p in ps}
    for k in range(len(effect) + 1):
        for wear in itertools.combinations(effect, k):
            cands = dict(model.cands)
            for n in wear:
                cands[slot[n]] = [p for p in allc[slot[n]] if p["name"] == n]
            fr = AM.Frontier(cands, model.share, model.MAX_BUDGET) if wear else model.frontier
            for floor in (model.melee_floor, 0):
                pieces = fr.pick(budget, floor) if budget >= 0 else None
                if not pieces:
                    continue
                names = [p["name"] for p in pieces if p["name"] != "-"]
                if tuple(names) in seen:
                    continue
                seen.add(tuple(names))
                pk = {"pieces": [p["name"] for p in pieces], "weight": round(sum(p["weight"] for p in pieces), 1),
                      "armor_poise": round(sum(p["poise"] for p in pieces), 1),
                      "kept": round(AM.kept(pieces, model.share), 4),
                      "cut": {t: math.prod(p["cut"][t] for p in pieces) for t in AM.TYPES}}
                e = model.ehp(st, pk)
                taken = damage_taken_rate(names)
                if taken != 1.0:
                    e = {**e, "ehp": e["ehp"] / taken, "taken_rate": round(taken, 4)}
                tab.armor, tab.armor_names = tab._armor(names), names
                g = plain_gear + [("armor", n) for n in names if n in effect_cands]
                r = rate(left, g, tals)
                options.append({"wear": list(wear), "floor": floor, **{k_: v for k_, v in pk.items() if k_ != "cut"},
                                **e, "priced_effects": [n for n in names if n in effect_cands],
                                "rate": round(r, 1), "value": round(r * e["ehp"], 1)})
    floored = [o for o in options if o["armor_poise"] >= model.melee_floor]
    best = max(floored or options, key=lambda o: o["value"], default=None)
    rest = sorted((o for o in floored if o is not best), key=lambda o: -o["value"])
    return {"armor": {"budget": round(budget, 1), "max_load": round(res["max_equip_load"], 1), "carried": round(carried, 1),
                      "floor": model.melee_floor, "best": best, "runner_up": rest[0] if rest else None,
                      "margin_pct": round(100 * (best["value"] / rest[0]["value"] - 1), 2) if best and rest else None,
                      "options": options}}


def runes(line, st, tals):
    """`er-mechanics-rune-tears.pick` for the line, a duel and an invasion: the winner, the
    runner-up kit and the margin in that tool's own total."""
    RT = _mod("er_mechanics_rune_tears", "er-mechanics-rune-tears.py")
    AT = T()
    tab = AT.Table(line["weapon"], line["affinity"], {k: st[k] for k in ("str", "dex", "int", "fth", "arc")},
                   list(AT.S.ASH_TABLE_ARMOR), False)
    out = {}
    for fight in ("duel", "invasion"):
        try:
            res = RT.pick(line["weapon"], line["affinity"], tab.level, st, GRIPS[line["grip"]], fight=fight, rl=RL,
                          talismans=tals)
        except Exception as e:  # noqa: BLE001  the slot is reported as not chosen, with why
            out[fight] = {"error": repr(e)}
            continue
        sc = res.get("scores") or []
        out[fight] = {"great_rune": res["great_rune"], "crystal_tears": res["crystal_tears"], "role": res.get("role"),
                      "top": [{k: s.get(k) for k in ("great_rune", "crystal_tears", "total", "offense", "defense",
                                                     "sustain")} for s in sc[:4]]}
    return {"runes": out}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("stage", choices=("candidates", "screen", "netscreen", "refine", "gear", "cands"))
    ap.add_argument("--only", help="W:AFF[:GRIP],... lines to run (the model check before a full sweep)")
    ap.add_argument("--done", help="this stage's own output so far; units already in it are skipped")
    ap.add_argument("--screen", help="netscreen / refine: the screen stage's output (refine also reads the "
                                     "netscreen units in it)")
    ap.add_argument("--refine", help="gear: the refine stage's output")
    ap.add_argument("--top", type=int, default=12, help="refine / gear: lines taken from the stage before")
    ap.add_argument("--no-trades", action="store_true", help="refine: skip the spread trades; gear: ignore them")
    ap.add_argument("--net", action="store_true",
                    help="screen / refine: also read each window netted against the interrupt model's pool at "
                         "the reference armor's poise (`combo_net_factory`), as `net_rate`")
    ap.add_argument("--rank", choices=("rate", "net_rate"), default="rate",
                    help="refine / gear: which window the stage before is ranked by")
    a = ap.parse_args()
    return {"candidates": stage_candidates, "screen": stage_screen, "refine": stage_refine, "gear": stage_gear,
            "netscreen": stage_netscreen, "cands": stage_cands}[a.stage](a)


if __name__ == "__main__":
    sys.exit(main())
