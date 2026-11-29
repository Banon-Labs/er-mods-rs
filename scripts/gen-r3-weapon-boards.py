#!/usr/bin/env python3
"""The R3 weapon board of every weapon the item list can show, generated from the mechanics tools.

    python3 scripts/gen-r3-weapon-boards.py --jobs 3        # write the Rust (hours, resumable)
    python3 scripts/gen-r3-weapon-boards.py --only Misericorde   # one board, as Rust, to stdout
    python3 scripts/gen-r3-weapon-boards.py --check         # exit 1 when the file is stale
    python3 scripts/gen-r3-weapon-boards.py --selftest      # the text rules, on fixtures

Output: `crates/er-r3-view/src/weapon_boards.rs`, `WEAPON_BOARDS: &[(u32, Board)]` sorted by the
base weapon's `EquipParamWeapon` id, one `crate::board::Board` per weapon.

Where each part of a board comes from
-------------------------------------
These are the scripts `board.rs` names beside its hand-written Misericorde board, and this file
only arranges what they print:

| board field | source |
| --- | --- |
| `icon_id`, `class`, `name`, `rule` | `EquipParamWeapon` `iconId`, `wepType` (Smithbox's `WEP_TYPE` names), the row name, and `gemMountType` / `disableGemAttr` |
| `unique_intro`, `unique` | `er-mechanics-weapon-twins.py`: the comparable weapons (same class and build rules), their moveset match, and each advantage this weapon holds over them |
| `infusions_intro`, `infusions` | `er-mechanics-infusions.py`: `rank_text`, and the `top physical` / `top elemental` / `top status` rows; for a class the melee ranking skips, `er-mechanics-class-best.py`: its rank within its class and the build behind it |
| `speed` | `er-mechanics-weapon-card.py`: R1 first hit, reach and stamina, each ranked |
| `gear` | `er-mechanics-gear-synergy.py --top 6`: the powerstance pair, the critical gear when the critical is above the median, the six best rows after the setup discount, and Spear Talisman when any hit pierces; the powerstance row names the best partner of the class at the RL 150 build when it is another weapon; a bow's range gear (Arrow's Reach); every scored row adding more than 1% to the weapon and in the top 35% of its item's scores across base weapons, and Two-Handed Sword and Axe Talisman only on a top-35%-AR, Heavy-first weapon whose two-handed moveset is worth more (`two_hand_build` hands it the RL 150 build) |

The unique rows are this script's own arrangement of `weapon-twins`' advantages, and the rule is
the one the hand-written board followed: one row each for a motion value, a first-hit frame and a
build field (requirement, scaling, weight, stamina use), each the advantage held over the most
comparable weapons, ordered by that count. Numbered strings of one slot that share a value merge
("R2 #1 charged" and "R2 #2 charged", both 155, become "Charged R2s"). Up to four weapons are
named; more are counted ("seven of the nine other daggers that can be infused").

Which weapons
-------------
Every base row (`id % 10000 == 0`) the game's message files name (`er-builds-catalog.py`'s
`catalog.json`, as the optimizer reads it). The infusion section ranks a weapon by one melee hit
against every other weapon's, so for the classes `er-builds-optimize.py`'s RL 150 sweep skips
(`SWEEP_SKIP_WEP_TYPES`: ammunition, bows, crossbows, ballistae, staves, seals, perfume bottles
and Unarmed) it comes from `er-mechanics-class-best.py` instead, which ranks each within its own
class by what the class is used for: spell buff, attack rating, or for ammunition its own damage.
Ammunition is not wielded, so its board has no unique, speed or gear rows. A weapon that a source
script cannot evaluate is left out and named in the generated header.

Cost, and why `--check` does not regenerate
--------------------------------------------
The infusion section runs the build optimizer at fifteen rune levels for every affinity, about
450 CPU-seconds per weapon, so a full run is hours. What the four scripts print for each weapon
is cached under `~/.cache/er-build-planner/r3-boards/<key>/` (override `ER_R3_BOARDS_CACHE`),
keyed by every other script in `scripts/`, so an interrupted run resumes and a change to this
file's wording re-renders without recomputing. `--check` therefore checks inputs
rather than output: `weapon_boards.inputs`, beside the module, records the sha256 of every
repository source file and every data file the generation opened (read with an audit hook and the
loaded modules, not listed by hand), and the module's header records the sha256 of that list and
of its own Rust body. A changed source or a hand-edited body makes the file stale. A data file is
not part of any commit: one that is absent (a machine with no game install) or that differs here
(the sweep was re-run from another checkout) is named by `--check` and does not fail it.

Memory
------
`--jobs` is a request. Each host, the remote one and then this one, runs as many shards as fit its
`MemAvailable` after a 4 GiB reserve for its desktop, at 3 GiB a shard, and never more than its
cores less two (`grant_shards`). A remote shard runs at nice 10 and first in line for the kernel's
OOM killer, and where `systemd-run --user` can make a scope there, in one capped at 3 GiB with no
swap that the kernel kills whole at the cap. A shard writes a weapon's result only once the weapon
is done, so a killed shard's unfinished weapons are computed by the local pass.
"""

from __future__ import annotations

import argparse
import ast
import hashlib
import importlib.util
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import time
import unicodedata
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import er_source_stamp  # noqa: E402  the hash a cache keys a source file on
REPO_ROOT = HERE.parent
#: The main tree, when this checkout is one of its worktrees (`.worktrees/<name>` or
#: `.claude/worktrees/<name>`); the board cache is shared between them.
MAIN_ROOT = next((a for a in (REPO_ROOT.parent.parent, REPO_ROOT.parent.parent.parent)
                  if REPO_ROOT.parent in (a / ".worktrees", a / ".claude" / "worktrees")), REPO_ROOT)
OUT_RS = REPO_ROOT / "crates" / "er-r3-view" / "src" / "weapon_boards.rs"
REL_OUT = OUT_RS.relative_to(REPO_ROOT).as_posix()
SELF_REL = Path(__file__).resolve().relative_to(REPO_ROOT).as_posix()
CACHE_ROOT = Path(os.environ.get("ER_R3_BOARDS_CACHE", Path.home() / ".cache" / "er-build-planner" / "r3-boards"))
WEP_TYPE_ENUM = (Path.home() / ".local/share/smithbox/app/Assets/PARAM/ER/Param Enums/WEP_TYPE.json")
#: A script's own scratch file (`tempfile`) is gone by the time the inputs are hashed, so it is no
#: input. Read once here: `gettempdir` opens files the first time, and calling it from inside the
#: audit hook re-enters its lock and hangs the process.
TEMP_DIR = tempfile.gettempdir()
GEAR_TOP = 6
#: Version of the board layout this script writes; bump it to invalidate every cached board.
LAYOUT = 1

WORDS = ("zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen "
         "fifteen sixteen seventeen eighteen nineteen twenty").split()
ORDINALS = ("zeroth first second third fourth fifth sixth seventh eighth ninth tenth").split()
#: Plurals the trailing-s rule gets wrong.
PLURAL = {"Staff": "staves", "Torch": "torches", "Hand-to-Hand": "hand-to-hand arts",
          "Great Katana": "great katanas", "Ballista": "ballistae"}
STAT_LABEL = {"str": "STR", "dex": "DEX", "int": "INT", "fth": "FTH", "arc": "ARC"}
#: The game's `TAL.SUBCAT` noun for each move channel, where the board says it differently.
MOVE_TEXT = {104: "the final hit of a chain", 120: "two-handed attacks", 112: "its skill"}
STATUS_TEXT = {"bleed": "blood loss", "poison": "poison or rot", "scarlet_rot": "poison or rot",
               "madness": "madness", "sleep": "sleep"}


def word(n: int) -> str:
    return WORDS[n] if 0 <= n < len(WORDS) else str(n)


def num(v) -> str:
    """An int as itself, a float to three places without trailing zeros."""
    if isinstance(v, float):
        return f"{round(v, 3):g}"
    return str(v)


def join_names(names: list[str]) -> str:
    return names[0] if len(names) == 1 else ", ".join(names[:-1]) + " and " + names[-1]


def plural(cls: str) -> str:
    return PLURAL.get(cls, cls.lower() + "s")


def rule_of(gem_mount: int, disable_gem_attr: int) -> tuple[str, str]:
    """(the board's rule line, the clause that names the comparison population).

    Modal verbs on purpose, so the clause reads for one weapon and for nine."""
    if gem_mount == 2 and not disable_gem_attr:
        return "Can be infused", "that can be infused"
    if gem_mount == 2:
        return "Takes ashes of war; cannot be infused", "that can take ashes of war but not be infused"
    return "Unique skill; cannot be infused", "that cannot take ashes of war"


# --------------------------------------------------------------------------------------------
# unique rows, from `er-mechanics-weapon-twins.py --json`

LABEL_RE = re.compile(r"^(?P<twoh>2H )?(?P<base>.*?)(?: #(?P<num>\d+))?(?P<charged> charged)?$")
SHORT = {"running ": "run ", "rolling ": "roll ", "backstep ": "bstep ", "crouch ": "crouch ",
         "jump ": "jump ", "guard counter": "GC"}
BUILD_KEYS = {"requirement": ("{stat} {v}", "To wield it"), "scaling": ("{v} {stat}", "{stat} scaling")}


def parse_label(label: str):
    m = LABEL_RE.match(label)
    return bool(m["twoh"]), m["base"], int(m["num"]) if m["num"] else None, bool(m["charged"])


def slot_phrase(twoh: bool, base: str, nums: set, charged: bool) -> tuple[str, bool]:
    """("Charged R2s", plural) for merged numbered hits, ("First R2", singular) for one of them,
    and ("Jump R2", singular) for a slot that has no number."""
    noun = ("two-handed " if twoh else "") + ("charged " if charged else "") + base
    many = len(nums) > 1
    if len(nums) == 1:
        text = f"{ORDINALS[next(iter(nums))]} {noun}"
    else:
        text = noun + ("s" if many else "")
    return text[0].upper() + text[1:], many


def slot_key(twoh: bool, base: str, charged: bool) -> str:
    short = base
    for long, s in SHORT.items():
        short = short.replace(long, s)
    return ("2H " if twoh else "") + short + ("c" if charged else "")


def advantage_groups(comparable: list[dict]) -> list[dict]:
    """Every advantage over the comparable weapons, grouped: one group per slot (numbered hits
    merged when the value is the same) or per build field, holding the weapons it is held over."""
    groups: dict = {}
    for c in comparable:
        for adv in c["advantages"]:
            what, this = adv["what"], adv["this"]
            if what.endswith(" motion value"):
                kind, label = "mv", what[: -len(" motion value")]
            elif what.endswith(" first hit frame"):
                kind, label = "frame", what[: -len(" first hit frame")]
            else:
                kind, label = "build", what
            if kind == "build":
                key, parsed, n = (kind, label, this), None, None
            else:
                twoh, base, n, charged = parse_label(label)
                parsed = (twoh, base, charged)
                key = (kind, twoh, base, charged, this)
            g = groups.setdefault(key, {"kind": kind, "label": label, "parsed": parsed, "nums": set(),
                                        "this": this, "over": {}, "first": len(groups)})
            if n is not None:
                g["nums"].add(n)
            g["over"].setdefault(c["id"], {"name": c["name"], "values": []})["values"].append(adv["other"])
    return list(groups.values())


def who(group: dict, n: int, pop: str, cls: str) -> str:
    over = list(group["over"].values())
    k = len(over)
    if k <= 4:
        return join_names([o["name"] for o in over])
    if k == n:
        return f"all {word(n)} other {plural(cls)} {pop}"
    return f"{word(k)} of the {word(n)} other {plural(cls)} {pop}"


def against(group: dict) -> str:
    vals = sorted(v for o in group["over"].values() for v in o["values"])
    lo, hi = vals[0], vals[-1]
    return num(lo) if lo == hi else f"{num(lo)} to {num(hi)}"


def unique_line(group: dict, n: int, pop: str, cls: str) -> dict:
    this, tail = num(group["this"]), f"against {against(group)} on {who(group, n, pop, cls)}."
    if group["kind"] == "build":
        label = group["label"]
        stat, _, field = label.partition(" ")
        if field in BUILD_KEYS:
            key_fmt, lead = BUILD_KEYS[field]
            return {"key": key_fmt.format(stat=stat, v=this), "text": f"{lead.format(stat=stat)}, {tail}"}
        if label == "weight":
            return {"key": f"{this} wt", "text": f"Weight, {tail}"}
        if label == "stamina use x":
            return {"key": f"x{this} sp", "text": f"Stamina use, {tail}"}
        raise ValueError(f"no board text for the build advantage {label!r}")
    twoh, base, charged = group["parsed"]
    phrase, many = slot_phrase(twoh, base, group["nums"], charged)
    if group["kind"] == "mv":
        return {"key": f"{this} MV", "text": f"{phrase}, {tail}"}
    return {"key": f"{slot_key(twoh, base, charged)} f{this}",
            "text": f"{phrase} {'hit' if many else 'hits'} on frame {this}, {tail}"}


def unique_section(twins: dict, cls: str, pop: str) -> tuple[str, list[dict]]:
    comparable = twins["comparable"]
    n = len(comparable)
    if not n:
        return f"No other {cls.lower()} {pop}, so there is nothing to compare it against.", []
    noun = plural(cls) if n > 1 else cls.lower()
    intro = f"Against the {word(n) + ' ' if n > 1 else ''}other {noun} {pop}"
    twin_rows = [c for c in comparable if c["twin"]]
    if twin_rows:
        names = join_names([c["name"] for c in twin_rows])
        verb = "is its twin" if len(twin_rows) == 1 else "are its twins"
        intro += f"; {names} {verb}, sharing all {twin_rows[0]['slots']} moves."
    else:
        top = max(comparable, key=lambda c: c["moveset_match"] / max(c["slots"], 1))
        if top["moveset_match"]:
            intro += (f"; none is a twin, and {top['name']} shares the most of its moveset, "
                      f"{top['moveset_match']} of {top['slots']} moves.")
        else:
            intro += "; none shares any of its moveset."
    best = {}
    for g in advantage_groups(comparable):
        cur = best.get(g["kind"])
        if cur is None or len(g["over"]) > len(cur["over"]):
            best[g["kind"]] = g
    chosen = [best[k] for k in ("mv", "frame", "build") if k in best]
    chosen.sort(key=lambda g: -len(g["over"]))
    return intro, [unique_line(g, n, pop, cls) for g in chosen]


def length_line(length: dict | None) -> dict | None:
    """The weapon's reach from the grip (`er-mechanics-reach.weapon_length`) ranked among every
    weapon that plays the same animations (`er-mechanics-weapon-twins.moveset_peers`), whatever
    their class or build rules. None when it has no such peer or no measured length."""
    if not length or length.get("this") is None:
        return None
    this = length["this"]
    peers = sorted((p for p in length["peers"] if p.get("length_m") is not None), key=lambda p: -p["length_m"])
    if not peers:
        return None
    place = 1 + sum(p["length_m"] > this for p in peers)
    tied = any(p["length_m"] == this for p in peers)
    n = len(peers) + 1
    where = ("the longest" if place == 1 and not tied else
             f"{'tied ' if tied else ''}{ordinal_n(place)} longest")
    shown = peers if len(peers) <= 5 else peers[:4]
    named = [f"{p['name']} {p['length_m']:.2f}" for p in shown]
    rest = peers[len(shown):]
    if rest:
        named.append(f"{word(len(rest))} more at {rest[-1]['length_m']:.2f} to {rest[0]['length_m']:.2f}")
    return {"key": f"{this:.2f} m",
            "text": f"Reach from the grip, {where} of the {word(n)} weapons sharing its moveset: "
                    f"{join_names(named)} m."}


# --------------------------------------------------------------------------------------------
# ash of war rows, for a weapon with its own skill or no infusion

#: SpEffect fields a skill's buff adds, as the board names them.
BUFF_FLAT = {"physicsAttackPower": "physical", "magicAttackPower": "magic", "fireAttackPower": "fire",
             "thunderAttackPower": "lightning", "darkAttackPower": "holy"}
BUFF_STATUS = {"bloodAttackPower": "blood loss", "freezeAttackPower": "frost", "poizonAttackPower": "poison",
               "diseaseAttackPower": "scarlet rot", "sleepAttackPower": "sleep", "madnessAttackPower": "madness"}
BUFF_RATE = {"physicsAttackRate": "physical", "magicAttackRate": "magic", "fireAttackRate": "fire",
             "thunderAttackRate": "lightning", "darkAttackRate": "holy"}


def buff_effect(s: dict | None) -> str:
    """One buff (`er-mechanics-ashes` SpEffect summary, links followed) as the board says it:
    the attack it adds and how long it lasts."""
    parts, dur = [], 0.0

    def walk(x):
        nonlocal dur
        if not x:
            return
        e = x["effects"]
        if x["duration_s"] > 0 and any(k in e for k in (*BUFF_FLAT, *BUFF_STATUS, *BUFF_RATE)):
            dur = max(dur, x["duration_s"])
        for k, v in e.items():
            if k in BUFF_FLAT and v > 0:
                parts.append(f"+{v:g} {BUFF_FLAT[k]} attack")
            elif k in BUFF_STATUS and v > 0:
                parts.append(f"{v:g} {BUFF_STATUS[k]} buildup a hit")
            elif k in BUFF_RATE and v > 1:
                parts.append(f"+{(v - 1) * 100:.0f}% {BUFF_RATE[k]} damage")
        for c in x["links"].values():
            walk(c)

    walk(s)
    seen = list(dict.fromkeys(parts))
    if not seen:
        return ""
    return ", ".join(seen) + (f" for {dur:g} s" if dur else "")


def ash_section(ash: dict) -> tuple[str, list[dict]]:
    fp = ash.get("fp")
    intro = f"{ash['name']}" + (f", {fp} FP" if fp else "") + ", the skill it comes with."
    rows = []
    if ash.get("dmg"):
        text = (f"{ash['hits']} {'hit' if ash['hits'] == 1 else 'hits'} for {ash['dmg']:.0f} damage a cast, the "
                f"hardest {ash['best_hit']:.0f}, at its best RL 150 build ({ash['affinity']}, fully upgraded) "
                f"against the median RL 150 defender")
        if ash.get("roll") is not None:
            text += f"; it can roll on frame {ash['roll']:g}"
        text += ". It can be parried." if ash.get("parryable") else ". It cannot be parried."
        rows.append({"key": f"{ash['dmg']:.0f} dmg", "text": text})
    buffs = [b for b in dict.fromkeys(ash.get("buffs") or []) if b]
    if buffs:
        rows.append({"key": "Buff", "text": "; ".join(buffs).capitalize() + "."})
    return intro, rows


# --------------------------------------------------------------------------------------------
# gear rows, from `er-mechanics-gear-synergy.py --json`

def costs(survivability: float, other: list[str]) -> str:
    downs = ([f"{survivability * 100:.1f}% more damage taken"] if survivability >= 0.005 else []) + list(other)
    return f" Costs {', '.join(downs)}." if downs else ""


def setup_clause(discount: float) -> str:
    if discount >= 0.95:
        return ""
    share = "half" if round(discount * 20) == 10 else f"{discount * 100:.0f}%"
    return f", worth {share} for the setup they need"


def channel_text(c: dict, subcat: dict) -> str:
    pct = f"+{c['gain'] * 100:.0f}%"
    kind, _, arg = c["channel"].partition(":")
    det = c.get("detail") or {}
    if c["channel"] == "move:104" and det:
        return (f"{pct} on the final hit of a chain; its {det['grip_text']} string reaches it in "
                f"{det['to_chain_s']:.1f} s and repeats every {det['period_s']:.1f} s, more chain damage a second "
                f"than {c['engagement'] * 100:.0f}% of weapons")
    if kind == "successive" and det:
        return (f"{pct} on successive hits; its {det['grip_text']} string outpaces the decay by "
                f"{det['net_per_s']:.1f} a second, faster than {c['engagement'] * 100:.0f}% of weapons")
    if kind == "move":
        sc = int(arg)
        noun = MOVE_TEXT.get(sc) or f"{subcat.get(sc, arg)}s"
        return f"{pct} on {noun}{setup_clause(c['discount'])}"
    if kind == "pierce":
        return f"{pct} counter-hit damage; {c['engagement'] * 100:.0f}% of its hits pierce"
    if kind == "ammo":
        return f"{pct} on arrows and bolts"
    if kind == "status":
        return f"{pct} damage after {STATUS_TEXT.get(arg, arg)} procs nearby"
    if kind == "successive":
        return f"{pct} on successive hits"
    if kind == "stat":
        return f"{pct} from its {arg}"
    if kind == "element":
        return f"{pct} {arg} damage"
    return f"{pct} {c['channel']}"


def gear_line(row: dict, subcat: dict) -> str:
    """The channels in the script's order, those discounted for a setup after the rest."""
    chans = sorted(row["channels"], key=lambda c: c["discount"] < 0.95)
    parts = []
    for c in chans:
        t = channel_text(c, subcat)
        if t not in parts:
            parts.append(t)
    if row.get("two_hand"):
        parts.append(two_hand_text(row["two_hand"]))
    return ". ".join(parts) + "." + costs(row["survivability_cost"], row["other_costs"])


def two_hand_text(th: dict) -> str:
    """Why Two-Handed Sword Talisman or Axe Talisman is on the board (`er-mechanics-gear-synergy`
    `two_hand_check`): the AR rank, Heavy as the top physical infusion, and the grip comparison."""
    place, _, of = th["ar_rank"]
    gain = (th["moveset"]["ratio"] - 1) * 100
    what = "two-handed charged R2s deal" if th.get("charged_only") else "two-handed moveset deals"
    more = f"{gain:.0f}%" if gain >= 0.5 else f"{gain:.1f}%"
    return (f"Its best RL 150 build is {ordinal_n(place)} of {of} by AR, top {max(1, round(place / of * 100))}%. "
            f"Heavy is its top physical infusion: all STR, which two-handing counts at x1.5. Its {what} "
            f"{more} more damage per committed frame than one-handed")


def two_hand_build(inf: dict, best: dict | None) -> dict | None:
    """What `er-mechanics-gear-synergy.rank` needs of the weapon's RL 150 build for its two-handing
    gate: the AR rank among every weapon's best RL 150 build (the one the board's infusion intro
    states), the top physical infusion, and the best build's affinity and stats. None without a
    build or a rank."""
    rk = inf.get("rank_rl150")
    if not best or not rk:
        return None
    phys = inf["by_category"].get("physical") or {}
    return {"ar_rank": list(rk["ar_rank"]), "ar": rk["ar"], "top_physical": phys.get("affinity"),
            "affinity": best["affinity"], "stats": best["stats"]}


def crit_line(name: str, crit: dict, g: dict) -> str:
    place, tied, of = crit["rank"]
    rank = f"the highest of {of}" if place == 1 and not tied else crit["rank_text"]
    median = (crit["median_throwAtkRate"] + 100) * 0.01
    owner = f"{name}'" if name.endswith("s") else f"{name}'s"
    return (f"+{g['gain'] * 100:.0f}% critical damage. {owner} critical is x{crit['multiplier']:.2f}, {rank} "
            f"weapons that can crit; the median is x{median:.2f}." + costs(g["survivability_cost"], g["other_costs"]))


def cross_hand_rows(ch: dict | None, name: str, icons: dict) -> list[dict]:
    """The best cross-hand partner each way (`er-mechanics-gear-synergy.cross_hand`): an attack of
    the right weapon cancelled into the left one's off-hand L1, true when the L1 lands before the
    roll or guard the first hit's stagger allows."""
    out = []
    for side in ("offhands", "mains"):
        part = (ch or {}).get(side)
        if not part or not part["best"]:
            continue
        b = part["best"][0]
        openers = " or ".join(b["openers"])
        if side == "offhands":
            head = f"{b['name']} in the left hand: {name}'s {openers} into its off-hand L1"
        else:
            head = f"{b['name']} in the right hand: its {openers} into {name}'s off-hand L1"
        same = len(b["same"])
        text = (f"{head} is a true combo, {b['windup']:g} frames from the press and {b['margin']:g} "
                f"before the escape opens; "
                f"{part['pairs']} of {part['of']} weapons link at all"
                + (f", and {same} more share this L1." if same and side == "offhands" else "."))
        out.append({"icon_id": icons.get(("weapon", b["name"]), 0), "name": b["name"], "text": text})
    # Roll cover: the delayed L1 that catches a roll taken at the first frame the stagger allows,
    # the attacker running at him from the opener's recovery (`er-mechanics-combo.roll_cover`).
    for side in ("cover_offhands", "cover_mains"):
        part = (ch or {}).get(side)
        if not part or not part["best"]:
            continue
        b = part["best"][0]
        if side == "cover_offhands":
            head = f"{b['name']} in the left hand: after {name}'s {b['label']}"
        else:
            head = f"{b['name']} in the right hand: after its {b['label']}"
        run = f"run {b['run_m']:g} m and " if b["run_m"] else ""
        text = (f"{head}, {run}press L1 {b['press']:g} frames after the hit; it catches a roll taken at "
                f"the first chance in {b['caught']} of {b['cases']} cases and hits a defender who stays.")
        out.append({"icon_id": icons.get(("weapon", b["name"]), 0), "name": b["name"], "text": text})
    return out


def gear_section(gs: dict, name: str, subcat: dict, icons: dict | None = None,
                 own_icon: int = 0) -> list[dict]:
    """`icons` is `gear_icons()`, {(kind, name): iconId}; a row it has no entry for draws no icon.
    The powerstance row names no single weapon, so it shows the weapon's own (`own_icon`)."""
    icons = icons or {}
    out = []
    ps = gs.get("powerstance")
    if ps:
        # The best partner when it is another weapon (`best_partner`), with that weapon's icon.
        other = (ps.get("partner") or {}).get("best", {}).get("name")
        icon = icons.get(("weapon", other), own_icon) if other and other != name else own_icon
        out.append({"icon_id": icon, "name": ps["heading"], "text": ps["text"]})
    out += cross_hand_rows(gs.get("cross_hand"), name, icons)
    crit = gs["critical"]
    if crit.get("above_normal"):
        for g in crit["gear"]:
            out.append({"icon_id": icons.get((g["kind"], g["name"]), 0), "name": g["name"],
                        "text": crit_line(name, crit, g)})
    for r in gs["gear"]:
        out.append({"icon_id": icons.get((r["kind"], r["name"]), 0), "name": r["name"],
                    "text": gear_line(r, subcat)})
    for r in gs.get("ranged") or []:
        out.append({"icon_id": icons.get((r["kind"], r["name"]), 0), "name": r["name"],
                    "text": f"+{r['bowDistRate']}% range for its arrows and bolts."
                            + costs(r["survivability_cost"], r["other_costs"])})
    return out


#: Where each gear kind's icon is: the param, and its icon field (armor has a male and a female
#: field; the male one is what the inventory shows by default).
GEAR_ICON_FIELDS = {"talisman": ("EquipParamAccessory", "iconId"),
                    "armor": ("EquipParamProtector", "iconIdM"),
                    "weapon": ("EquipParamWeapon", "iconId")}
_GEAR_ICONS: dict = {}


def gear_icons() -> dict:
    """{(kind, name): iconId} over every named row of the three params, the lowest row id first
    when several rows share a name (an armor piece's altered rows, a weapon's infusions)."""
    if not _GEAR_ICONS:
        pr = _mod("er_param_read", "er-param-read.py")
        regulation = pr.load()
        for kind, (param, field) in GEAR_ICON_FIELDS.items():
            names = pr.row_names(param)
            for r in sorted(pr.rows(pr.param_bytes(regulation, param), [field], strict=False)[0],
                            key=lambda r: r["id"]):
                nm = names.get(r["id"])
                if nm and r[field] > 0:
                    _GEAR_ICONS.setdefault((kind, nm), r[field])
    return _GEAR_ICONS


# --------------------------------------------------------------------------------------------
# speed rows, from `er-mechanics-weapon-card.py`, and infusion rows

def speed_section(card: dict) -> list[dict]:
    out = []
    rt = card["rank_text"]
    f = card["r1_first_hit_frame"]
    if f is not None:
        text = f"R1 hits on frame {f:g} ({rt['r1_first_hit_frame']})"
        if card["r1_reach_m"] is not None:
            text += f" and reaches {card['r1_reach_m']:.1f} m ({rt['r1_reach_m']})"
        out.append({"key": f"{f:g} f", "text": text + "."})
    one, two = card["r1_stamina_one_handed"], card["r1_stamina_two_handed"]
    if one is not None:
        text = f"Stamina per R1 one-handed ({rt['r1_stamina_one_handed']})"
        if two is not None:
            text += f", {two} two-handed ({rt['r1_stamina_two_handed']})"
        out.append({"key": f"{one} sp", "text": text + "."})
    return out


ORDINAL = {1: "first", 2: "second", 3: "third", 4: "fourth", 5: "fifth"}


def parry_section(p: dict | None) -> tuple[str, list[dict]]:
    """How much of the moveset can be parried, and the multi-swing attacks that lock the attacker
    in long enough for a defender to roll one swing and parry the next (`parry_follow_up`)."""
    if p is None or p.get("exposure") is None:
        return "", []
    intro = f"{p['exposure']:.0%} of its attacks can be parried"
    if p.get("weighted") is not None:
        intro += (f", {p['reactive']:.0%} on reaction, and a raised Buckler lets {p['leak']:.0%} of its damage and "
                  f"status through; weighted by what each attack is worth, a defender parries {p['weighted']:.0%} of it")
    intro += "."
    best: dict = {}
    for f in p["follow"]:
        # One row per attack: of its one- and two-handed swings, the one with the most frames.
        label = f["label"].removeprefix("2H ")
        if label not in best or (f["presses"], f["gap"]) > (best[label]["presses"], best[label]["gap"]):
            best[label] = f
    rows = []
    for label, f in best.items():
        prev, this = ORDINAL.get(f["swing"] - 1, "earlier"), ORDINAL.get(f["swing"], "later")
        rows.append({"key": f"{f['presses']} f", "text": (
            f"{label}: the {this} swing starts {f['gap']:g} frames after the {prev} ends, with no cancel "
            f"between them; roll the {prev} and a Parry pressed on any of {f['presses']} frames catches the "
            f"{this}.")})
    many = "attacks" if p["multi"] > 1 else "attack"
    if rows:
        if len(rows) == p["multi"] == 1:
            who = "Its multi-swing attack locks"
        elif len(rows) == p["multi"]:
            who = f"All {word(len(rows))} of its multi-swing attacks lock"
        else:
            who = (f"{word(len(rows)).capitalize()} of its {word(p['multi'])} multi-swing attacks "
                   f"lock{'s' if len(rows) == 1 else ''}")
        intro += f" {who} it in long enough to roll one swing and parry the next."
    elif p["multi"]:
        intro += (f" Its {'' if p['multi'] == 1 else word(p['multi']) + ' '}multi-swing {many} "
                  f"come{'s' if p['multi'] == 1 else ''} too fast to roll one swing and parry the next.")
    return intro, rows


def infusion_section(inf: dict) -> tuple[str, list[dict]]:
    by = inf["by_category"]
    rows = [{"key": kind.capitalize(), "text": f"{by[kind]['affinity']}. {by[kind]['text']}"}
            for kind in ("physical", "elemental", "status") if kind in by]
    intro = inf["rank_text"] or "Not in the RL 150 ranking of every weapon's best build."
    return intro, rows


#: What `er-mechanics-class-best.py` ranks each kind by, as the board's intro names it.
MEASURE = {"sorcery": "sorcery scaling", "incantation": "incantation scaling", "ar": "attack rating",
           "ammo": "its own damage, which no stat scales,"}


def class_best_section(cb: dict | None, cls: str) -> tuple[str, list[dict]]:
    """The build section of a class the melee ranking leaves out: its rank within its class, and
    the build or the damage behind it."""
    if cb is None:
        return "No starting class can wield it at RL 150.", []
    measure = MEASURE[cb["spell_kind"] or cb["kind"]]
    if cb["rank"]:
        place, tied, of = cb["rank"]
        where = f"{'tied ' if tied else ''}{ordinal_n(place)} highest of the {of} {plural(cls)}"
        intro = f"Ranked by {measure} at RL 150 against every other {cls.lower()}: {where}."
    else:
        intro = f"The only {cls.lower()}, so there is nothing to rank it against."
    if cb["kind"] == "ammo":
        intro = intro.replace(" at RL 150", "")
        text = ", ".join(f"{k.capitalize()} {v:g}" for k, v in cb["damage"].items()) or "No damage"
        status = ", ".join(f"{STATUS_TEXT.get(k, k)} buildup {v:g}" for k, v in cb["status"].items())
        return intro, [{"key": "Damage", "text": text + "." + (f" {status.capitalize()}." if status else "")}]
    st = cb["stats"]
    stats = " / ".join(f"{STAT_LABEL[k]} {st[k]}" for k in STAT_LABEL if st[k] > 10)
    start = f"from {'an' if cb['class'][:1] in 'AEIOU' else 'a'} {cb['class']} start" + (f": {stats}" if stats else "")
    if cb["kind"] == "casting":
        text = f"{measure.capitalize()} {cb['value']:.0f} {start}."
    else:
        parts = " + ".join(f"{k} {v:.0f}" for k, v in cb["damage"].items())
        text = f"{cb['value']:.0f} AR" + (f" ({parts})" if len(cb["damage"]) > 1 else "") + f" {start}."
        status = ", ".join(f"{STATUS_TEXT.get(k, k)} buildup {v:.0f}" for k, v in cb["status"].items())
        if status:
            text += f" {status.capitalize()}."
    return intro, [{"key": cb["affinity"], "text": text}]


def ordinal_n(n: int) -> str:
    return f"{n}{'th' if 10 <= n % 100 <= 20 else {1: 'st', 2: 'nd', 3: 'rd'}.get(n % 10, 'th')}"


# --------------------------------------------------------------------------------------------
# the sources, one process's worth

def _mod(name: str, fname: str):
    s = importlib.util.spec_from_file_location(name, HERE / fname)
    m = importlib.util.module_from_spec(s)
    sys.modules[name] = m
    s.loader.exec_module(m)
    return m


class Sources:
    """The four scripts and the populations they rank against, built once per process."""

    def __init__(self):
        self.tw = _mod("er_mechanics_weapon_twins", "er-mechanics-weapon-twins.py")
        self.card = _mod("er_mechanics_weapon_card_gen", "er-mechanics-weapon-card.py")
        self.inf = _mod("er_mechanics_infusions", "er-mechanics-infusions.py")
        self.gs = _mod("er_mechanics_gear_synergy", "er-mechanics-gear-synergy.py")
        self.ashes = _mod("er_mechanics_ashes", "er-mechanics-ashes.py")
        self.ash_t = self.ashes.AshTables()
        self._memoize_optimizer()
        self.reg = self.tw.ATT.Regulation()
        self.rc = self.card.REACH.Reach()
        self.card_pop = self.card.population(self.rc)
        self.gd, self.gpop, self.gear, self.gtables = self.gs.build()
        self.sweep = self.inf.load_sweep()
        self.subcat = self.gs.TAL.SUBCAT
        self.cb = _mod("er_mechanics_class_best", "er-mechanics-class-best.py")
        self.cb_tables = self.cb.AR.Tables(None)
        self.crits = _mod("er_mechanics_crits", "er-mechanics-crits.py")
        self.crit_t = self.crits.Tables()
        self.skip_types = _sweep_skip_types((HERE / "er-builds-optimize.py").read_text())

    def _memoize_optimizer(self):
        """Output-identical caches over the infusion path: the corpus window of an RL is the same
        file read for every weapon, and `Builder.best` at RL 150 is asked twice per affinity."""
        opt = self.inf.OPT
        rows_of = opt.corpus_rows
        memo: dict = {}

        def corpus_rows(mirror, lo, hi):
            key = (str(mirror), lo, hi)
            if key not in memo:
                memo[key] = rows_of(mirror, lo, hi)
            return memo[key]

        opt.corpus_rows = corpus_rows
        best = self.inf.Builder.best

        def best_once(builder, rl, affinity, fl, dfn):
            cache = builder.__dict__.setdefault("_best", {})
            if (rl, affinity) not in cache:
                cache[(rl, affinity)] = best(builder, rl, affinity, fl, dfn)
            return cache[(rl, affinity)]

        self.inf.Builder.best = best_once

    def ash_summary(self, wid: int, name: str, build: dict | None) -> dict | None:
        """The weapon's own skill at its best RL 150 build (max upgrade): `er-mechanics-ashes.skill_option`
        against the RL 150 window's median defender, and the timed buffs it puts on its user."""
        A = self.ashes
        sid = self.ash_t.weapon_skill(wid)
        if sid not in self.ash_t.arts:
            return None
        out = {"name": self.ash_t.arts_name(sid), "fp": A.skill_fp(self.ash_t, sid)}
        if build is None:
            return out
        b = self.inf.Builder(name)
        _, dfn = b.setup(self.inf.RANK_RL)
        ctx = A.WeaponContext(name, build["affinity"], level=None,
                              stats={k: build["stats"][k] for k in self.inf.STATS}, two_handed=False)
        o = A.skill_option(self.ash_t, wid, sid, ctx, ctx.level, dfn, self.inf.OPT.DEF)
        out.update(classes=o["classes"], fp=o["fp"], hits=o["hits"], dmg=round(o["dmg"], 1),
                   best_hit=o["best_hit"], roll=o["roll"], parryable=o["parryable"],
                   affinity=build["affinity"], buffs=[buff_effect(self.ash_t.speffect_summary(r))
                                                      for r in o["buff_roots"]])
        return out

    def parry_summary(self, name: str, build: dict | None) -> dict:
        """`er-mechanics-crits` at the weapon's best RL 150 build (the reference attacker when it
        has none): the parryable share of the moveset, the share a defender parries on reaction,
        that share weighted by slot value and shield leak, how many slots swing more than once
        with the attacker locked in, and the swings a roll-then-parry catches."""
        C = self.crits
        ar = C.build_ar(self.crit_t, name, build["affinity"], build["stats"]) if build else \
            C.build_ar(self.crit_t, name)
        p = C.parryability(self.crit_t, name, ar, build["affinity"], build["stats"]) if build else \
            C.parryability(self.crit_t, name, ar)
        follow = [f for f in C.parry_follow_up(self.crit_t, name) if f["locked"]]
        return {"exposure": p["naive"], "reactive": p["reactive"], "weighted": p["weighted"],
                "leak": round(sum(s["leak"] or 0 for s in p["slots"]) / max(len(p["slots"]), 1), 3),
                "multi": len({f["label"].removeprefix("2H ") for f in follow}),
                "follow": [{k: f[k] for k in ("label", "swing", "gap", "presses")}
                           for f in follow if f["presses"]]}

    def raw(self, wid: int, name: str) -> dict:
        """What the four scripts print for one weapon, as `--json` would. This is what is cached,
        so a change to how a board is worded needs no recomputation."""
        if self.reg.find_weapon(name) != wid:
            raise ValueError(f"the name {name!r} resolves to row {self.reg.find_weapon(name)}, not {wid}")
        wep_type = self.reg.weapon[wid]["wepType"]
        two_hand = None
        if wep_type in self.skip_types:
            # A class the melee ranking leaves out is ranked within its class instead.
            build, best = {"class_best": self.cb.report(name, self.cb_tables)}, None
            if wep_type in self.cb.OPT.AMMO_WEP_TYPES:
                # Ammunition is not wielded: no moveset, no R1, no gear that engages one.
                out = {"twins": {"comparable": []}, **build, "card": None,
                       "gear": {"powerstance": None, "critical": {}, "gear": []}, "subcat": {}}
                return json.loads(json.dumps(out, default=str))
        else:
            inf = self.inf.report(name)
            best = max((x["rl150"] for x in inf["top"] if x["rl150"]), key=lambda x: x["damage"], default=None)
            build = {"infusions": {"by_category": inf["by_category"], "rank_text": inf["rank_text"]}}
            two_hand = two_hand_build(inf, best)
            fields = self.tw.build_fields(self.reg)[wid]
            if fields["gemMountType"] != 2 or fields["disableGemAttr"]:
                # Its own skill or no infusion: the board describes the skill instead.
                build["ash"] = self.ash_summary(wid, name, best)
        length = self.card.REACH.weapon_length(self.rc, wid)
        build["length"] = {"this": length, "peers": [
            dict(p, length_m=self.card.REACH.weapon_length(self.rc, p["id"]))
            for p in self.tw.moveset_peers(self.reg, wid)]}
        tw = self.tw.twins(self.reg, wid)
        for r in tw:
            r["advantages"] = self.tw.advantages(self.reg, wid, r["id"])
        card = self.card.speed_and_cost(name, self.rc, self.card_pop)
        gs = self.gs.rank(self.gd, self.gpop, self.gear, self.gtables, name, GEAR_TOP, build=two_hand)
        out = {"twins": {"comparable": tw}, **build, "parry": self.parry_summary(name, best),
               "card": card,
               "gear": {"powerstance": gs["powerstance"], "cross_hand": gs["cross_hand"],
                        "critical": gs["critical"], "gear": gs["gear"], "ranged": gs["ranged"]},
               "subcat": {str(k): v for k, v in self.subcat.items()}}
        return json.loads(json.dumps(out, default=str))


def board(raw: dict, name: str, row: dict, cls: str) -> dict:
    rule, pop = rule_of(row["gemMountType"], row["disableGemAttr"])
    unique_intro, unique = unique_section(raw["twins"], cls, pop)
    ln = length_line(raw.get("length"))
    if ln:
        unique = [ln] + unique
    heading = INFUSIONS_HEADING
    if "class_best" in raw:
        inf_intro, infusions = class_best_section(raw["class_best"], cls)
    elif raw.get("ash"):
        # Its own skill or no infusion: what the skill it comes with does, not an infusion list.
        heading = ASH_HEADING
        inf_intro, infusions = ash_section(raw["ash"])
    else:
        inf_intro, infusions = infusion_section(raw["infusions"])
    if raw["card"] is None:                                   # ammunition
        rule, unique_intro = "Ammunition; fired from a bow, crossbow or ballista", ""
    subcat = {int(k): v for k, v in raw["subcat"].items()}
    parry_intro, parry = parry_section(raw.get("parry"))
    return {"icon_id": row["iconId"], "class": cls.upper(), "name": name, "rule": rule,
            "unique_intro": unique_intro, "unique": unique, "infusions_heading": heading,
            "infusions_intro": inf_intro,
            "infusions": infusions, "speed": speed_section(raw["card"]) if raw["card"] else [],
            "parry_intro": parry_intro, "parry": parry,
            "gear": gear_section(raw["gear"], name, subcat, gear_icons(), row["iconId"])}


def placeholder_board(name: str, row: dict, cls: str) -> dict:
    """A `--partial` render's board for a weapon the run has not reached: its icon, class, name and
    rule, and one line saying the rest is still being generated."""
    rule, _ = rule_of(row["gemMountType"], row["disableGemAttr"])
    return {"icon_id": row["iconId"], "class": cls.upper(), "name": name, "rule": rule,
            "unique_intro": "Not generated yet: this preview was rendered before the run reached it.",
            "unique": [], "infusions_heading": INFUSIONS_HEADING, "infusions_intro": "", "infusions": [],
            "speed": [], "parry_intro": "", "parry": [], "gear": []}


#: The heading over the build section: an infusion list, or the skill a weapon comes with.
INFUSIONS_HEADING = "Top Infusions"
ASH_HEADING = "Ash of War"


def weapon_list() -> tuple[list[tuple[int, str, dict, str]], list[tuple[int, str, str]]]:
    """([(id, name, row, class)], [(id, name, why skipped)]): every base row the item list names."""
    pr = _mod("er_param_read", "er-param-read.py")
    catalog = Path.home() / ".cache" / "er-build-planner" / "catalog.json"
    real = set(json.loads(catalog.read_text())["armament"].values())
    rows = pr.rows(pr.param_bytes(pr.load(), "EquipParamWeapon"),
                   ["wepType", "iconId", "gemMountType", "disableGemAttr"], strict=False)[0]
    names = pr.row_names("EquipParamWeapon")
    types = {int(o["Key"]): o["Names"][0]["Text"] for o in json.loads(WEP_TYPE_ENUM.read_text())["Options"]}
    keep, skipped = [], []
    for r in rows:
        wid, nm = r["id"], names.get(r["id"])
        if wid % 10000 or not nm or nm.startswith("[") or wid not in real:
            continue
        cls = types.get(r["wepType"]) or UNNAMED_WEP_TYPES.get(r["wepType"])
        if cls is None:
            skipped.append((wid, nm, f"class {r['wepType']} has no name in Smithbox's WEP_TYPE"))
            continue
        keep.append((wid, nm, r, cls))
    return keep, skipped


#: Classes Smithbox's `WEP_TYPE` enum does not name: 33 is the bare-handed row, Unarmed.
UNNAMED_WEP_TYPES = {33: "Unarmed"}


def _sweep_skip_types(src: str) -> set[int]:
    """`SWEEP_SKIP_WEP_TYPES` read out of the optimizer's source, so the two never disagree."""
    m = re.search(r"^AMMO_WEP_TYPES = (\{[^}]*\})", src, re.M)
    s = re.search(r"^SWEEP_SKIP_WEP_TYPES = AMMO_WEP_TYPES \| (\{[^}]*\})", src, re.M)
    if not m or not s:
        raise SystemExit("er-builds-optimize.py no longer spells SWEEP_SKIP_WEP_TYPES the way this script reads it")
    return set(ast.literal_eval(m[1])) | set(ast.literal_eval(s[1]))


# --------------------------------------------------------------------------------------------
# inputs, cache and staleness

def sha256_file(p: Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def cache_key(root: Path = HERE) -> str:
    """Every script in `scripts/` (or `root`) but this one, whose wording a cached weapon does not
    depend on, each as `er_source_stamp.source_sha256` so a comment-only edit keeps the cache, and
    the layout version."""
    h = hashlib.sha256(f"layout {LAYOUT}\n".encode())
    for p in sorted(root.glob("*.py")):
        if p.resolve() != Path(__file__).resolve():
            h.update(p.name.encode() + b"\0" + bytes.fromhex(er_source_stamp.source_sha256(p)))
    return h.hexdigest()[:16]


def _ignored(path: str) -> bool:
    prefixes = {sys.prefix, sys.base_prefix, sys.exec_prefix, "/proc", "/dev", "/sys", "/usr", "/etc",
                str(CACHE_ROOT), TEMP_DIR}
    return any(path == p or path.startswith(p.rstrip("/") + "/") for p in prefixes) or "__pycache__" in path


def record_opened(sink: set):
    def hook(event, args):
        if event == "open" and args and isinstance(args[0], (str, bytes, os.PathLike)):
            try:
                p = os.path.realpath(os.fsdecode(args[0]))
            except (TypeError, ValueError):
                return
            mode = args[1] if len(args) > 1 else "r"
            if isinstance(mode, str) and any(ch in mode for ch in "wax+"):
                return
            if not _ignored(p) and os.path.isfile(p):
                sink.add(p)
    sys.addaudithook(hook)

    # A script loaded by path does not go through the hook (its source is read by `open_code`,
    # or not at all when `__pycache__` is current) and is often never put in `sys.modules`, so
    # the path it is loaded from is recorded where every one of these scripts asks for it.
    by_path = importlib.util.spec_from_file_location

    def spec_from_file_location(name, location=None, *args, **kwargs):
        if location is not None:
            sink.add(os.path.realpath(os.fspath(location)))
        return by_path(name, location, *args, **kwargs)

    importlib.util.spec_from_file_location = spec_from_file_location


def display_path(p: str) -> str:
    """Repository files repo-relative; others under the home directory as `~/...`."""
    try:
        return Path(p).relative_to(REPO_ROOT).as_posix()
    except ValueError:
        home = str(Path.home())
        return "~" + p[len(home):] if p.startswith(home + "/") else p


def here_path(p: str) -> Path:
    """A path a shard recorded, as it is in this checkout. The cache is shared across checkouts
    of the repository (the main tree and every `.claude/worktrees/<name>`), while a shard records
    real paths, so a repository file recorded by a run in another checkout is carried into this
    one by its path relative to that checkout's root. Measured 2026-10-03: a run in a worktree
    that was removed afterwards left `.../.claude/worktrees/agent-.../scripts/er-builds-embed.py`
    in the cache, and the next render in the main tree died on it. The other direction too: a
    render in `.worktrees/target-bars-pr` on 2026-10-04 recorded five main-tree scripts as data
    inputs, because the main tree's root is not this checkout's."""
    for marker in ("/.claude/worktrees/", "/.worktrees/"):
        if marker in p:
            rest = p.split(marker, 1)[1]
            if "/" in rest:
                return REPO_ROOT / rest.split("/", 1)[1]
    if MAIN_ROOT != REPO_ROOT and p.startswith(str(MAIN_ROOT) + "/"):
        return REPO_ROOT / Path(p).relative_to(MAIN_ROOT)
    return resolve_display(p)


def resolve_display(p: str) -> Path:
    if p.startswith("~/"):
        return Path.home() / p[2:]
    q = Path(p)
    return q if q.is_absolute() else REPO_ROOT / q


def selected_weapons(subset: Path | None) -> list[tuple[int, str, dict, str]]:
    """`weapon_list`'s weapons, only those in `subset` (a `--build` run's ids) when there is one."""
    keep, _ = weapon_list()
    if subset is not None:
        ids = set(json.loads(subset.read_text()))
        keep = [w for w in keep if w[0] in ids]
    return keep


def pending_weapons(cache: Path, subset: Path | None) -> int:
    """How many of the selected weapons have no result in `cache` yet."""
    return sum(not (cache / f"{w[0]}.json").exists() for w in selected_weapons(subset))


def run_shard(shard: int, of: int, cache: Path, subset: Path | None = None) -> int:
    opened: set = set()
    record_opened(opened)
    keep = selected_weapons(subset)
    mine = [w for i, w in enumerate(keep) if i % of == shard]
    # The first weapon of every class first, then the second of each, so a reader of a run still
    # in progress sees every class early.
    per_class: dict = {}
    order = {}
    for w in mine:
        per_class[w[3]] = per_class.get(w[3], 0) + 1
        order[w[0]] = (per_class[w[3]], w[0])
    todo = sorted((w for w in mine if not (cache / f"{w[0]}.json").exists()), key=lambda w: order[w[0]])
    print(f"shard {shard}/{of}: {len(mine)} weapons, {len(todo)} to compute", flush=True)
    src = Sources() if todo else None
    for i, (wid, name, row, cls) in enumerate(todo, 1):
        t = time.time()
        try:
            out = {"ok": True, "raw": src.raw(wid, name)}
        except (Exception, SystemExit) as e:                   # one weapon a source cannot evaluate
            out = {"ok": False, "why": f"{type(e).__name__}: {e}".splitlines()[0][:200]}
        tmp = cache / f"{wid}.json.tmp"
        tmp.write_text(json.dumps(out, indent=1, sort_keys=True))
        tmp.replace(cache / f"{wid}.json")
        print(f"shard {shard}: {i}/{len(todo)} {name} {'ok' if out['ok'] else out['why']} "
              f"{time.time() - t:.0f}s", flush=True)
    # The scripts themselves: `importlib` reads a module's source through `open_code`, which the
    # hook above does not see, and some are imported only part-way through a weapon.
    for m in list(sys.modules.values()):
        f = getattr(m, "__file__", None)
        if f and os.path.realpath(f).startswith(str(REPO_ROOT) + "/"):
            opened.add(os.path.realpath(f))
    # A union with the last run's: a resumed shard that computed nothing opened none of the
    # sources' data files, and those files are still what its cached weapons were read from.
    seen = cache / f"opened-{shard}.json"
    if seen.exists():
        opened |= set(json.loads(seen.read_text()))
    seen.write_text(json.dumps(sorted(opened)))
    return 0


# --------------------------------------------------------------------------------------------
# Rust

def rust_str(s: str) -> str:
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def rust_board(b: dict, indent: str = "") -> str:
    def lines(rows):
        return "&[" + ", ".join(f"Line {{ key: {rust_str(r['key'])}, text: {rust_str(r['text'])} }}" for r in rows) + "]"

    gear = "&[" + ", ".join(f"Gear {{ icon_id: {g['icon_id']}, name: {rust_str(g['name'])}, text: {rust_str(g['text'])} }}"
                            for g in b["gear"]) + "]"
    # The name, class, icon and rule stay in the board dict for `--only` and the selftest, but the
    # item list shows them itself, so the Rust board does not carry them.
    return (f"Board {{ unique_intro: {rust_str(b['unique_intro'])}, unique: {lines(b['unique'])}, "
            f"infusions_heading: {rust_str(b.get('infusions_heading', INFUSIONS_HEADING))}, "
            f"infusions_intro: {rust_str(b['infusions_intro'])}, infusions: {lines(b['infusions'])}, "
            f"speed: {lines(b['speed'])}, parry_intro: {rust_str(b.get('parry_intro', ''))}, "
            f"parry: {lines(b.get('parry', []))}, gear: {gear} }}")


def rustfmt(text: str) -> str:
    run = subprocess.run(["rustfmt", "--edition", "2024", "--emit", "stdout"], input=text,
                         capture_output=True, text=True, timeout=25, check=False)
    if run.returncode != 0:
        raise SystemExit(f"rustfmt refused the generated module:\n{run.stderr}")
    return run.stdout


def render_body(boards: list[tuple[int, dict]]) -> str:
    """One board per line, kept that way by `rustfmt::skip`: rustfmt would spread the table over
    31,000 lines, past `check-rust-file-sizes.py`'s limit, and a line per weapon also makes a
    regeneration's diff read weapon by weapon."""
    items = "".join(f"    ({wid}, {rust_board(b)}),\n" for wid, b in boards)
    src = ("use crate::board::{Board, Gear, Line};\n\n"
           "/// Every board, sorted by base weapon id so a lookup can binary-search it.\n"
           "#[rustfmt::skip]\n"
           f"pub static WEAPON_BOARDS: &[(u32, Board)] = &[\n{items}];\n")
    out = rustfmt(src)
    if out != src:
        raise SystemExit("rustfmt changed the generated module; the layout above no longer matches its output")
    return out


BEGIN = "// ---- generated body below; its sha256 is recorded above ----\n"
OUT_INPUTS = OUT_RS.with_suffix(".inputs")
REL_INPUTS = OUT_INPUTS.relative_to(REPO_ROOT).as_posix()


def render(boards, skipped, sources, data) -> tuple[str, str]:
    """(the Rust module, the input list beside it). The input list is its own file because it
    names every TAE and HKX file the attack scripts read, some 2,700 lines."""
    body = render_body(boards)
    inputs = "".join(f"source {h} {p}\n" for p, h in sources) + "".join(f"data {h} {p}\n" for p, h in data)
    head = [
        f"//! Generated by `{SELF_REL}`; do not edit by hand.",
        "//!",
        f"//! Regenerate: `python3 {SELF_REL} --jobs 3` (hours; each weapon is cached, so it resumes).",
        f"//! Stale?     `python3 {SELF_REL} --check` compares the inputs in `{OUT_INPUTS.name}`.",
        "//!",
        f"//! {len(boards)} weapons. Left out:",
    ]
    head += [f"//! - {wid} {nm}: {why}" for wid, nm, why in skipped] or ["//! - none"]
    head.append("")
    head.append(f"// inputs-sha256 {hashlib.sha256(inputs.encode()).hexdigest()}")
    head.append(f"// body-sha256 {hashlib.sha256(body.encode()).hexdigest()}")
    return "\n".join(head) + "\n" + BEGIN + body, inputs


def parse_header(text: str) -> tuple[str | None, str | None, str]:
    head, sep, body = text.partition(BEGIN)
    if not sep:
        return None, None, ""
    i = re.search(r"^// inputs-sha256 ([0-9a-f]{64})$", head, re.M)
    b = re.search(r"^// body-sha256 ([0-9a-f]{64})$", head, re.M)
    return i[1] if i else None, b[1] if b else None, body


def staleness(text: str, inputs: str) -> tuple[list[str], list[str], list[str]]:
    """(why the file is stale, which data files are absent here, which differ here).

    Only the committed half can make the file stale: the body and the repository sources. A data
    file lives outside the repository, under one machine's home directory, and is rewritten by
    runs in any checkout -- the RL 150 grease sweep was re-run from a newer branch on 2026-10-04,
    and every older branch's boards then failed this check with nothing on that branch changed. So
    a data file that differs here is reported beside the absent ones, never counted as stale."""
    inputs_sha, body_sha, body = parse_header(text)
    why, absent, moved = [], [], []
    if body_sha is None or inputs_sha is None:
        return ["no generated header"], absent, moved
    if hashlib.sha256(body.encode()).hexdigest() != body_sha:
        why.append("the body was edited after generation")
    if hashlib.sha256(inputs.encode()).hexdigest() != inputs_sha:
        why.append(f"{OUT_INPUTS.name} does not match the module it was written with")
    sources = re.findall(r"^source ([0-9a-f]{64}) (.+)$", inputs, re.M)
    data = re.findall(r"^data ([0-9a-f]{64}) (.+)$", inputs, re.M)
    if not sources:
        why.append("the header lists no source files")
    for h, p in sources:
        f = resolve_display(p)
        if not f.exists():
            why.append(f"source {p} is gone")
        elif sha256_file(f) != h:
            why.append(f"source {p} changed")
    for h, p in data:
        f = resolve_display(p)
        if not f.exists():
            absent.append(p)
        elif sha256_file(f) != h:
            moved.append(p)
    return why, absent, moved


def check() -> int:
    if not OUT_RS.exists():
        print(f"gen-r3-weapon-boards: {REL_OUT} does not exist; generate it", file=sys.stderr)
        return 1
    if not OUT_INPUTS.exists():
        print(f"gen-r3-weapon-boards: {REL_INPUTS} does not exist; generate it", file=sys.stderr)
        return 1
    why, absent, moved = staleness(OUT_RS.read_text(), OUT_INPUTS.read_text())
    if moved:
        print(f"gen-r3-weapon-boards: {len(moved)} data file(s) differ here from the generation, not "
              "counted as stale (regenerate if this copy is meant to be the input): "
              + ", ".join(moved[:5]) + (" ..." if len(moved) > 5 else ""))
    if absent:
        print(f"gen-r3-weapon-boards: {len(absent)} data file(s) absent here, not compared: "
              + ", ".join(absent[:5]) + (" ..." if len(absent) > 5 else ""))
    if why:
        print(f"gen-r3-weapon-boards: {REL_OUT} is stale:\n  " + "\n  ".join(why)
              + f"\nregenerate with: python3 {SELF_REL} --jobs 3", file=sys.stderr)
        return 1
    print(f"gen-r3-weapon-boards: {REL_OUT} is current")
    return 0


def _fold(name: str) -> str:
    return unicodedata.normalize("NFKD", name).encode("ascii", "ignore").decode().lower()


def build_weapon_ids(ref: str) -> set[int]:
    """Base weapon ids of every weapon in a build planner link's inventory, matched on the name
    with accents folded ("Miséricorde" is the row "Misericorde"). An unmatched name is printed."""
    embed = _mod("er_builds_embed", "er-builds-embed.py")
    names = {s["name"] for s in embed.fetch_build(ref)["inventory"]["slots"] if s.get("name")}
    keep, _ = weapon_list()
    by = {_fold(nm): wid for wid, nm, _, _ in keep}
    missing = sorted(n for n in names if _fold(n) not in by)
    if missing:
        print(f"not boards this script generates: {', '.join(missing)}", flush=True)
    return {by[_fold(n)] for n in names if _fold(n) in by}


def earlier_result(wid: int, cache: Path) -> dict | None:
    """The newest successful result for `wid` in any other cache directory: a `--build` run keeps
    every board it did not recompute, reworded by this script's current text rules."""
    dirs = sorted((d for d in CACHE_ROOT.iterdir() if d.is_dir() and d != cache),
                  key=lambda d: d.stat().st_mtime, reverse=True)
    for d in dirs:
        f = d / f"{wid}.json"
        if f.exists():
            got = json.loads(f.read_text())
            if got.get("ok"):
                return got
    return None


# --------------------------------------------------------------------------------------------
# Remote shards

#: Where the shards run by default: a machine reached over SSH that shares this user and home
#: directory, so every path a shard opens or records is the same on both. `local` keeps them here.
DEFAULT_HOST = os.environ.get("ER_R3_BOARDS_HOST", "zerk")
#: The remote interpreter: a venv beside the board cache, so numpy is installed there once and
#: nothing is added to the host's system Python.
REMOTE_VENV = "~/.cache/er-r3-boards-remote/venv"
SSH = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5"]
SSH_PROBE_SECONDS = 20
#: A result that failed because the host lacked a file: recomputed here rather than kept.
MISSING_FILE_MARKERS = ("FileNotFoundError", "No such file or directory")
#: A result that failed because the host ran short of memory: the weapon is not at fault, so it is
#: recomputed here too.
MEMORY_FAILURE_MARKERS = ("MemoryError",)

# How many shards a host is given, and how each one is held to its share.
#
# Measured 2026-10-13: `--jobs 6` on zerk (12 cores, 15 GiB, 8 GiB of it already in zram) set the
# kernel's OOM killer off twice. At 13:15:03 it took the Hyprland session; at 13:38:28 forty
# processes, pipewire, dbus-broker, Steam and the GitHub Actions runner among them. A shard is one
# Python process that forks a pool of one worker per core for the infusion section
# (`er-builds-optimize.optimize`), so six shards were six pools on twelve cores.

GIB = 1 << 30
#: One shard's budget, its pool included. The largest of those six shards reached 2.9 GB resident
#: and the rest about 0.5 GB; which one grows is not known before it starts, so each is sized for
#: the largest.
SHARD_MEMORY_BYTES = 3 * GIB
#: Memory kept for the host's own session. `MemAvailable` is read once, before hours of work, and
#: the session goes on allocating: a compositor and a browser grow with every window, Steam
#: updates, the Actions runner starts jobs of its own. `MemAvailable` also counts the page cache the
#: desktop reads its own files from as free, so spending all of it leaves the session paging. A
#: quarter of zerk's 15 GiB covers that.
DESKTOP_RESERVE_BYTES = 4 * GIB
#: Cores no shard is given, so input and audio still get a core when every pool is busy.
SPARE_CORES = 2
SHARD_NICE = 10
#: The kernel's OOM killer scores a process by its size plus this; 1000 makes a shard its first
#: choice whatever the session's processes weigh. A process may raise its own score unprivileged.
SHARD_OOM_SCORE_ADJ = 1000
#: What a remote shard's wrapper exits with when systemd recorded its scope as killed at the cap.
OOM_EXIT = 86
#: `systemd-run` properties of a shard's scope. No swap, so the cap is resident memory and a shard
#: cannot push the session's pages into zram; `OOMPolicy=kill` sets `memory.oom.group`, so the
#: kernel kills the whole shard at once. Killing one pool worker instead would leave
#: `multiprocessing.Pool.map` waiting for a result that never comes, or let the shard record that
#: weapon as failed.
SCOPE_PROPERTIES = f"-p MemoryMax={SHARD_MEMORY_BYTES} -p MemorySwapMax=0 -p OOMPolicy=kill"
#: Prints `MemAvailable` and the usable core count. Run under `sh`, since the remote login shell
#: may be fish.
CAPACITY_PROBE = "grep '^MemAvailable:' /proc/meminfo; nproc"


def meminfo_available(text: str) -> int | None:
    """`MemAvailable` in bytes from `/proc/meminfo` text, or None when it has no such line."""
    m = re.search(r"^MemAvailable:\s+(\d+) kB$", text, re.M)
    return int(m[1]) * 1024 if m else None


def parse_capacity(text: str) -> tuple[int, int] | None:
    """(available bytes, cores) from `CAPACITY_PROBE`'s output."""
    lines = text.strip().splitlines()
    available = meminfo_available(text)
    if available is None or not lines or not lines[-1].strip().isdigit():
        return None
    return available, int(lines[-1])


def grant_shards(requested: int, available: int, cores: int) -> tuple[int, str]:
    """(shards granted, why): what fits in `available` once the desktop reserve is set aside, at
    `SHARD_MEMORY_BYTES` each, and never more than `cores - SPARE_CORES`. Zero when not one fits."""
    by_memory = max(0, (available - DESKTOP_RESERVE_BYTES) // SHARD_MEMORY_BYTES)
    by_cores = max(0, cores - SPARE_CORES)
    granted = max(0, min(requested, by_memory, by_cores))
    why = (f"{available / GIB:.1f} GiB available less a {DESKTOP_RESERVE_BYTES // GIB} GiB desktop reserve "
           f"fits {by_memory} at {SHARD_MEMORY_BYTES // GIB} GiB each, and {cores} cores less "
           f"{SPARE_CORES} allow {by_cores}")
    return granted, why


def plan_shards(where: str, requested: int, capacity: tuple[int, int] | None,
                failure: str = "") -> tuple[int, str]:
    """(shards to run, the line that says so). `--jobs` is a request: the host's memory and cores
    decide. A host whose capacity could not be read gets what was requested, with a warning."""
    if capacity is None:
        return requested, f"{where}: warning: {failure}; running the {requested} requested shard(s) uncapped"
    granted, why = grant_shards(requested, *capacity)
    return granted, f"{where}: --jobs {requested} requested, {granted} granted: {why}"


def local_capacity() -> tuple[tuple[int, int] | None, str]:
    """(this machine's (available bytes, cores), or None and why it could not be read)."""
    try:
        available = meminfo_available(Path("/proc/meminfo").read_text())
    except OSError as e:
        return None, f"cannot read /proc/meminfo ({e})"
    if available is None:
        return None, "/proc/meminfo has no MemAvailable line"
    cores = len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else (os.cpu_count() or 1)
    return (available, cores), ""


def remote_capacity(host: str) -> tuple[tuple[int, int] | None, str]:
    """(`host`'s (available bytes, cores), or None and why it could not be read)."""
    try:
        got = _ssh(host, "sh -c " + shlex.quote(CAPACITY_PROBE))
    except (OSError, subprocess.TimeoutExpired) as e:
        return None, f"could not read {host}'s free memory ({type(e).__name__})"
    capacity = parse_capacity(got.stdout) if got.returncode == 0 else None
    if capacity is None:
        return None, f"could not read {host}'s free memory: {(got.stderr or got.stdout).strip()[:200]!r}"
    return capacity, ""


def scope_probe_script(unit: str) -> str:
    """A scope made the way a shard's is, printing the `memory.max` the kernel was given for it."""
    return (f"systemd-run --user --scope --quiet --unit={unit} {SCOPE_PROPERTIES} "
            "sh -c 'cat /sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max'")


def remote_scope_works(host: str) -> tuple[bool, str]:
    """(whether `host`'s user manager caps a shard's memory, the line that says how shards run).
    Asked once per run, by making a scope the way a shard's is made: the user manager may be
    absent over SSH, or not delegated the memory controller, so the cap would be a property nothing
    enforces. Measured on zerk on 2026-10-13: every transient scope and service was refused ("Unit
    ... not found") while `/run/user/1000`, where the manager writes them, was full."""
    unit = f"r3-boards-probe-{os.getpid()}.scope"
    try:
        got = _ssh(host, "sh -c " + shlex.quote(scope_probe_script(unit)))
        answer = got.stdout.strip() if got.returncode == 0 else (got.stderr.strip() or f"exit {got.returncode}")
    except (OSError, subprocess.TimeoutExpired) as e:
        answer = type(e).__name__
    if answer == str(SHARD_MEMORY_BYTES):
        return True, (f"remote {host}: each shard runs in a systemd user scope capped at "
                      f"{SHARD_MEMORY_BYTES // GIB} GiB with no swap, killed whole at the cap, at nice {SHARD_NICE}")
    # Without the scope nothing kills a shard whole: a pool worker the kernel kills leaves
    # `Pool.map` waiting on it (measured on Python 3.14.7), so that shard never exits.
    return False, (f"remote {host}: warning: systemd-run --user does not cap memory there ({answer[:200]!r}); "
                   f"shards run at nice {SHARD_NICE} and oom_score_adj {SHARD_OOM_SCORE_ADJ} only, and a shard "
                   "whose pool worker the kernel kills waits on it forever")


def shard_script(argv: list[str], unit: str | None) -> str:
    """The POSIX shell one remote shard runs under: first in line for the kernel's OOM killer, at
    nice `SHARD_NICE`, and with a `unit` in its own capped scope. It prints the shard's exit to the
    shard's log and exits with it, or with `OOM_EXIT` when systemd recorded the scope as killed at
    its cap."""
    run = f"nice -n {SHARD_NICE} " + " ".join(shlex.quote(a) for a in argv)
    head = [f"cd {shlex.quote(str(REPO_ROOT))} || exit 1", f"echo {SHARD_OOM_SCORE_ADJ} > /proc/self/oom_score_adj"]
    if unit is None:
        return "; ".join(head + [run, "rc=$?", 'echo "shard exit $rc"', "exit $rc"])
    return "; ".join(head + [
        f"systemd-run --user --scope --quiet --unit={unit} {SCOPE_PROPERTIES} {run}", "rc=$?",
        f"r=$(systemctl --user show -p Result --value {unit} 2>/dev/null)",
        f"systemctl --user reset-failed {unit} 2>/dev/null",
        'echo "shard exit $rc, scope result ${r:-gone}"',
        f'[ "$r" = oom-kill ] && exit {OOM_EXIT}', "exit $rc"])


def shard_outcome(rc: int, scoped: bool) -> str | None:
    """What happened to a remote shard that exited `rc`, or None when it finished."""
    if rc == 0:
        return None
    if rc == OOM_EXIT:
        return f"was killed at its {SHARD_MEMORY_BYTES // GIB} GiB memory cap"
    if rc == 128 + 9:
        return ("was killed by SIGKILL" if scoped else
                "was killed by SIGKILL, most likely by the kernel's OOM killer, which prefers shards")
    if rc == 255:
        return "exited 255, the status ssh gives a dropped connection"
    return f"exited {rc}"


def recompute_reason(result: dict) -> str | None:
    """Why a remote result is to be recomputed here rather than kept, or None to keep it."""
    why = result.get("why", "")
    if result.get("ok"):
        return None
    if any(m in why for m in MISSING_FILE_MARKERS):
        return "needed a file the host lacks"
    if any(m in why for m in MEMORY_FAILURE_MARKERS):
        return "ran out of memory there"
    return None


def _ssh(host: str, command: str) -> subprocess.CompletedProcess:
    return subprocess.run(SSH + [host, command], capture_output=True, text=True, timeout=SSH_PROBE_SECONDS)


def _run_to_exit(argv: list[str]) -> subprocess.CompletedProcess:
    """Run a step whose length is the work itself -- a first copy of every data file, a numpy
    install -- and finish when the process exits, the same way the shards are waited on."""
    proc = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    out, err = proc.communicate()
    return subprocess.CompletedProcess(argv, proc.returncode, out, err)


def remote_python(host: str) -> tuple[str | None, str]:
    """The host's interpreter for the shards, or None and why the host cannot take them."""
    try:
        probe = _ssh(host, 'printf %s "$HOME"')
    except (OSError, subprocess.TimeoutExpired) as e:
        return None, f"{host} unreachable ({type(e).__name__})"
    if probe.returncode != 0:
        return None, f"{host} unreachable: {probe.stderr.strip()[:200]}"
    if probe.stdout != str(Path.home()):
        return None, f"{host}'s home is {probe.stdout!r}, not {str(Path.home())!r}; paths would not match"
    venv = REMOTE_VENV
    setup = (f"test -x {venv}/bin/python || python3 -m venv {venv}; "
             f"{venv}/bin/python -c 'import numpy' 2>/dev/null || {venv}/bin/python -m pip install -q numpy; "
             f"{venv}/bin/python -c 'import numpy' && printf %s {venv}/bin/python")
    try:
        got = _run_to_exit(SSH + [host, setup])
    except OSError as e:
        return None, f"{host}: {e}"
    if got.returncode != 0 or not got.stdout:
        return None, f"{host} has no Python with numpy: {got.stderr.strip()[:200]}"
    return got.stdout.replace("~", str(Path.home()), 1), ""


def data_manifest(cache: Path) -> list[Path]:
    """The data files a shard opens: the last generation's recorded inputs, and whatever this
    cache's shards have recorded since. A file a shard needs that neither lists is caught after
    the run (`MISSING_FILE_MARKERS`) and its weapon recomputed here."""
    found: set = set()
    if OUT_INPUTS.exists():
        for line in OUT_INPUTS.read_text().splitlines():
            parts = line.split(" ", 2)
            if len(parts) == 3 and parts[0] == "data":
                found.add(resolve_display(parts[2]))
    for f in cache.glob("opened-*.json"):
        found |= {Path(p) for p in json.loads(f.read_text()) if not p.startswith(str(REPO_ROOT) + "/")}
    # The RL 150 sweep's name carries the code's cache tag (`er-builds-optimize.sweep_cache`), so
    # after a rename the last generation's record names the old file and every remote shard stops
    # at "no RL 150 sweep" (2026-10-14, the `-cond-floors` rename): name the one this code reads.
    found.add(Path(_mod("er_mechanics_infusions", "er-mechanics-infusions.py").sweep_path()))
    # The archive headers `er-item-name.py` stats (never opens) to decide whether its text cache is
    # current; without them on the host every shard warns that the game item text is stale.
    game_dir = Path(os.environ.get("ER_GAME_DIR", Path.home() / ".local/share/Steam/steamapps/common/ELDEN RING/Game"))
    if game_dir.is_dir():
        found |= set(game_dir.glob("*.bhd"))
    return sorted(p for p in found if p.is_file())


def rsync(args: list[str], mode: tuple = ("-a",)) -> None:
    run = _run_to_exit(["rsync", *mode, "--mkpath"] + args)
    if run.returncode != 0:
        raise SystemExit(f"rsync {' '.join(args[-2:])} failed: {run.stderr.strip()[:400]}")


def run_remote_shards(host: str, py: str, jobs: int, cache: Path, subset: Path | None,
                      scoped: bool = False) -> int:
    """Copy the scripts, the data and the cache to `host`, run the shards there with each one's
    output appended to the local `shard-<i>.log`, and copy the cache back. `scoped` runs each in
    its own memory-capped systemd scope (`remote_scope_works`). Returns the number of shards that
    failed. A shard writes a weapon's result only once the weapon is done, so the weapons a killed
    shard had not finished have none, and the local pass computes them."""
    print(f"remote {host}: copying scripts, data and cache", flush=True)
    rsync(["--delete", f"{REPO_ROOT / 'scripts'}/", f"{host}:{REPO_ROOT / 'scripts'}/"])
    with tempfile.NamedTemporaryFile("w", suffix=".files", delete=False) as listing:
        listing.write("".join(str(p).lstrip("/") + "\n" for p in data_manifest(cache)))
    try:
        # Files and their times only: rooted at `/`, the implied parent directories include
        # `/home`, whose times and modes the user cannot set.
        rsync([f"--files-from={listing.name}", "/", f"{host}:/"], mode=("-rlt", "--omit-dir-times"))
    finally:
        os.unlink(listing.name)
    rsync([f"{cache}/", f"{host}:{cache}/"])
    procs = []
    for i in range(jobs):
        argv = [py, "scripts/gen-r3-weapon-boards.py", "--shard", str(i), "--of", str(jobs),
                "--cache", str(cache)] + (["--subset", str(subset)] if subset else [])
        unit = f"r3-boards-{os.getpid()}-{i}.scope" if scoped else None
        log = open(cache / f"shard-{i}.log", "a")
        log.write(f"remote {host}: shard {i}\n")
        log.flush()
        cmd = "sh -c " + shlex.quote(shard_script(argv, unit))
        procs.append((subprocess.Popen(SSH + [host, cmd], stdout=log, stderr=subprocess.STDOUT), log))
    failed = 0
    for i, (p, log) in enumerate(procs):
        outcome = shard_outcome(p.wait(), scoped)
        log.close()
        if outcome:
            failed += 1
            print(f"remote {host}: shard {i} {outcome}; the weapons it had not finished are left to the "
                  f"local pass (see {cache}/shard-{i}.log)", flush=True)
    rsync([f"{host}:{cache}/", f"{cache}/"])
    for f in cache.glob("*.json"):
        if f.name.startswith(("opened-", "subset")):
            continue
        reason = recompute_reason(json.loads(f.read_text()))
        if reason:
            print(f"remote {host}: {f.stem} {reason}; recomputing it here", flush=True)
            f.unlink()
    print(f"remote {host}: done, {failed} shard(s) failed", flush=True)
    return failed


def generate(jobs: int, partial: bool = False, build: str | None = None,
             host: str = DEFAULT_HOST) -> int:
    """`partial` computes nothing: it renders the weapons the current cache already holds and lists
    the rest as not generated yet, so a run that is still going can be looked at in game. `build`
    computes only that build's weapons and takes every other board from `earlier_result`. `host`
    runs the shards on another machine first (`run_remote_shards`); the local pass after it then
    computes only what the host did not. `jobs` is a request: each host runs as many shards as
    `plan_shards` grants from its own free memory and cores."""
    key = cache_key()
    cache = CACHE_ROOT / key
    cache.mkdir(parents=True, exist_ok=True)
    print(f"cache {cache}", flush=True)
    subset = None
    if build:
        ids = build_weapon_ids(build)
        subset = cache / "subset.json"
        subset.write_text(json.dumps(sorted(ids)))
        print(f"build {build}: {len(ids)} weapons to compute", flush=True)
    if host != "local" and not partial:
        py, why = remote_python(host)
        if py is None:
            print(f"remote: {why}; computing here", flush=True)
        else:
            capacity, failure = remote_capacity(host)
            granted, line = plan_shards(f"remote {host}", jobs, capacity, failure)
            print(line, flush=True)
            if not granted:
                print(f"remote {host}: no room for one shard; computing here", flush=True)
            else:
                scoped, how = remote_scope_works(host)
                print(how, flush=True)
                if run_remote_shards(host, py, granted, cache, subset, scoped):
                    print(f"remote {host}: a shard failed; the local pass computes what is missing", flush=True)
    local_jobs = 0
    if not partial:
        capacity, failure = local_capacity()
        local_jobs, line = plan_shards("local", jobs, capacity, failure)
        print(line, flush=True)
        if not local_jobs:
            left = pending_weapons(cache, subset)
            if left:
                print(f"local: {left} weapon(s) left to compute and no room for one shard here; free memory "
                      "and run again", file=sys.stderr)
                return 1
            # A shard that computes nothing still records the inputs its cached weapons were read from.
            local_jobs = 1
            print("local: nothing left to compute, so one shard runs to record the inputs", flush=True)
    procs = []
    for i in range(local_jobs):
        log = open(cache / f"shard-{i}.log", "a")
        procs.append((subprocess.Popen([sys.executable, __file__, "--shard", str(i), "--of", str(local_jobs),
                                        "--cache", str(cache)] + (["--subset", str(subset)] if subset else []),
                                       stdout=log, stderr=subprocess.STDOUT), log))
    failed = 0
    for p, log in procs:
        failed |= p.wait() != 0
        log.close()
    if failed:
        print(f"a shard failed; see {cache}/shard-*.log", file=sys.stderr)
        return 1
    if cache_key() != key:
        print("scripts/ changed during the run; run again", file=sys.stderr)
        return 1
    keep, skipped = weapon_list()
    boards = []
    for wid, name, row, cls in keep:
        if build and not (cache / f"{wid}.json").exists():
            got = earlier_result(wid, cache)
            if got is None:
                skipped.append((wid, name, "not in the build, and no earlier result"))
                boards.append((wid, placeholder_board(name, row, cls)))
                continue
            try:
                boards.append((wid, board(got["raw"], name, row, cls)))
            except (KeyError, TypeError, ValueError) as e:
                skipped.append((wid, name, f"earlier result: {type(e).__name__}: {e}"))
            continue
        if partial and not (cache / f"{wid}.json").exists():
            # Still a board, so the view shows the weapon's icon and name rather than a blank page.
            skipped.append((wid, name, "not generated yet"))
            boards.append((wid, placeholder_board(name, row, cls)))
            continue
        got = json.loads((cache / f"{wid}.json").read_text())
        if not got["ok"]:
            skipped.append((wid, name, got["why"]))
            continue
        try:
            boards.append((wid, board(got["raw"], name, row, cls)))
        except ValueError as e:
            skipped.append((wid, name, f"ValueError: {e}"))
    opened: set = set()
    for f in cache.glob("opened-*.json"):
        opened |= {str(here_path(p)) for p in json.loads(f.read_text())}
    opened.add(str(Path(__file__).resolve()))
    sources, data = [], []
    for p in sorted(x for x in opened if not _ignored(x)):
        (sources if p.startswith(str(REPO_ROOT) + "/") else data).append((display_path(p), sha256_file(Path(p))))
    skipped.sort()
    rs, inputs = render(sorted(boards), skipped, sorted(sources), sorted(data))
    OUT_INPUTS.write_text(inputs)
    OUT_RS.write_text(rs)
    print(f"wrote {REL_OUT}: {len(boards)} boards, {len(skipped)} left out, "
          f"{len(sources)} source and {len(data)} data inputs")
    return 0


def only(name: str) -> int:
    keep, _ = weapon_list()
    hit = [w for w in keep if w[1].lower() == name.lower()]
    if not hit:
        raise SystemExit(f"{name!r} is not a weapon this script generates")
    wid, nm, row, cls = hit[0]
    b = board(Sources().raw(wid, nm), nm, row, cls)
    print(rustfmt(f"const _: Board = {rust_board(b)};\n"))
    return 0


# --------------------------------------------------------------------------------------------
# selftest: the text rules on a fixture shaped like Misericorde's `weapon-twins` and
# `gear-synergy` output, and the staleness check on a scratch file. No game data is read.

def _fixture_twins():
    def adv(what, this, other):
        return {"what": what, "this": this, "other": other}

    mv = [adv("R2 #1 charged motion value", 155, 150), adv("R2 #2 charged motion value", 155, 150)]
    f8 = adv("R2 #1 first hit frame", 8, 9)
    f26 = adv("R2 #1 charged first hit frame", 26, 27)
    rows = [("Main-gauche", 32, [adv("DEX requirement", 12, 15)] + mv),
            ("Dagger", 27, [f8, f26] + mv),
            ("Parrying Dagger", 27, [adv("DEX requirement", 12, 14), f8, f26] + mv),
            ("Celebrant's Sickle", 27, [f8, f26] + mv),
            ("Great Knife", 27, [adv("STR scaling", 15.0, 5.0), f8, f26] + mv),
            ("Wakizashi", 27, [adv("weight", 2.0, 3.0), adv("STR requirement", 7, 9),
                               adv("DEX requirement", 12, 13), f8, f26] + mv),
            ("Bloodstained Dagger", 27, [adv("STR requirement", 7, 9), f8, f26] + mv),
            ("Erdsteel Dagger", 27, [adv("FTH requirement", 0, 14)]),
            ("Fire Knight's Shortsword", 27, [adv("STR requirement", 7, 8), adv("DEX requirement", 12, 13)])]
    return {"comparable": [{"id": i, "name": n, "moveset_match": m, "slots": 36, "twin": False, "advantages": a}
                           for i, (n, m, a) in enumerate(rows)]}


def selftest() -> int:
    pop = rule_of(2, 0)[1]
    intro, rows = unique_section(_fixture_twins(), "Dagger", pop)
    assert intro == ("Against the nine other daggers that can be infused; none is a twin, and Main-gauche "
                     "shares the most of its moveset, 32 of 36 moves."), intro
    assert rows == [
        {"key": "155 MV", "text": "Charged R2s, against 150 on seven of the nine other daggers that can be infused."},
        {"key": "R2 f8", "text": "First R2 hits on frame 8, against 9 on six of the nine other daggers that can "
                                 "be infused."},
        {"key": "DEX 12", "text": "To wield it, against 13 to 15 on Main-gauche, Parrying Dagger, Wakizashi and "
                                  "Fire Knight's Shortsword."}], rows
    one = {"comparable": [dict(_fixture_twins()["comparable"][0], twin=True, moveset_match=36)]}
    assert unique_section(one, "Dagger", pop)[0] == ("Against the other dagger that can be infused; Main-gauche "
                                                     "is its twin, sharing all 36 moves."), unique_section(one, "Dagger", pop)
    assert unique_section({"comparable": []}, "Staff", rule_of(0, 1)[1]) == (
        "No other staff that cannot take ashes of war, so there is nothing to compare it against.", [])
    assert plural("Staff") == "staves" and plural("Dagger") == "daggers"
    assert slot_phrase(False, "jump R2", set(), False) == ("Jump R2", False)
    assert slot_phrase(True, "R1", {2}, False) == ("Second two-handed R1", False)

    subcat = {100: "charged heavy attack", 104: "final chain attack", 121: "backstep / rolling attack",
              122: "dash attack"}

    def ch(channel, gain, discount=1.0, engagement=1.0):
        return {"channel": channel, "gain": gain, "discount": discount, "engagement": engagement}

    leda = {"channels": [ch("move:121", 0.05, 0.4983), ch("move:122", 0.05)], "survivability_cost": 0.009,
            "other_costs": []}
    assert gear_line(leda, subcat) == ("+5% on dash attacks. +5% on backstep / rolling attacks, worth half for "
                                       "the setup they need. Costs 0.9% more damage taken."), gear_line(leda, subcat)
    assert gear_line({"channels": [ch("move:104", 0.45)], "survivability_cost": 0, "other_costs": []},
                     subcat) == "+45% on the final hit of a chain."
    ln = length_line({"this": 1.459, "peers": [{"name": "Star-Lined Sword", "length_m": 1.475},
                                                {"name": "Hand of Malenia", "length_m": 1.893},
                                                {"name": "Rivers of Blood", "length_m": 1.545},
                                                {"name": "Moonveil", "length_m": 1.541},
                                                {"name": "Dragonscale Blade", "length_m": 1.383}]})
    assert ln == {"key": "1.46 m", "text": "Reach from the grip, 5th longest of the six weapons sharing its moveset: "
                                           "Hand of Malenia 1.89, Rivers of Blood 1.54, Moonveil 1.54, Star-Lined "
                                           "Sword 1.48 and Dragonscale Blade 1.38 m."}, ln
    assert length_line({"this": 1.0, "peers": []}) is None and length_line(None) is None
    buff = buff_effect({"effects": {}, "duration_s": 0, "links": {"c": {
        "effects": {"magicAttackPower": 65, "wepParamChange": 1}, "duration_s": 60.0, "links": {"a": {
            "effects": {"freezeAttackPower": 35}, "duration_s": 30.0, "links": {}}}}}})
    assert buff == "+65 magic attack, 35 frost buildup a hit for 60 s", buff
    intro, rows = ash_section({"name": "Moonlight Greatsword", "fp": 32, "dmg": 0.0, "buffs": [buff, buff]})
    assert intro == "Moonlight Greatsword, 32 FP, the skill it comes with." and rows == [
        {"key": "Buff", "text": "+65 magic attack, 35 frost buildup a hit for 60 s."}], (intro, rows)
    intro, rows = ash_section({"name": "Corpse Piler", "fp": 17, "hits": 4, "dmg": 718.2, "best_hit": 235.7,
                               "affinity": "Standard", "roll": 38.0, "parryable": True, "buffs": []})
    assert rows[0]["key"] == "718 dmg" and rows[0]["text"].endswith("it can roll on frame 38. It can be parried."), rows
    twin = dict(ch("move:104", 0.45, engagement=0.913),
                detail={"grip_text": "powerstanced L1", "to_chain_s": 2.2, "period_s": 3.067})
    assert gear_line({"channels": [twin], "survivability_cost": 0, "other_costs": []}, subcat) == (
        "+45% on the final hit of a chain; its powerstanced L1 string reaches it in 2.2 s and repeats every "
        "3.1 s, more chain damage a second than 91% of weapons."), gear_line({"channels": [twin],
                                                                              "survivability_cost": 0,
                                                                              "other_costs": []}, subcat)
    succ = dict(ch("successive", 0.13, engagement=0.97), detail={"grip_text": "powerstanced R1", "net_per_s": 18.4})
    assert gear_line({"channels": [succ], "survivability_cost": 0, "other_costs": []}, subcat) == (
        "+13% on successive hits; its powerstanced R1 string outpaces the decay by 18.4 a second, faster "
        "than 97% of weapons.")
    assert gear_line({"channels": [ch("pierce", 0.15, engagement=0.389)], "survivability_cost": 0,
                      "other_costs": []}, subcat) == "+15% counter-hit damage; 39% of its hits pierce."
    assert setup_clause(0.4) == ", worth 40% for the setup they need"
    assert gear_line({"channels": [ch("ammo", 0.1)], "survivability_cost": 0, "other_costs": []},
                     subcat) == "+10% on arrows and bolts."
    # A bow's range row, and the powerstance row naming a better partner with its icon.
    gs_fix = {"critical": {}, "gear": [], "ranged": [
        {"name": "Arrow's Reach Talisman", "kind": "talisman", "bowDistRate": 65, "survivability_cost": 0,
         "other_costs": []}],
        "powerstance": {"heading": "Broadsword", "text": "Powerstance with Broadsword rather than a second "
                        "Longsword: 7% more damage vs average defences.", "partner": {"best": {"name": "Broadsword"}}}}
    rows = gear_section(gs_fix, "Longsword", subcat, {("weapon", "Broadsword"): 5, ("talisman", "Arrow's Reach Talisman"): 6}, 1)
    assert rows == [
        {"icon_id": 5, "name": "Broadsword", "text": "Powerstance with Broadsword rather than a second Longsword: 7% "
                                                     "more damage vs average defences."},
        {"icon_id": 6, "name": "Arrow's Reach Talisman", "text": "+65% range for its arrows and bolts."}], rows
    same = dict(gs_fix, ranged=[], powerstance={"heading": "A second colossal sword", "text": "x",
                                                "partner": {"best": {"name": "Greatsword"}}})
    assert gear_section(same, "Greatsword", subcat, {("weapon", "Greatsword"): 9}, 1)[0]["icon_id"] == 1
    # Two-handing gate input: the AR rank and the top physical infusion from the infusion report.
    inf = {"rank_rl150": {"ar_rank": [7, 0, 416], "ar": 955.6},
           "by_category": {"physical": {"affinity": "Heavy"}, "elemental": {"affinity": "Fire"}}}
    best = {"affinity": "Heavy", "stats": {"str": 80}}
    assert two_hand_build(inf, best) == {"ar_rank": [7, 0, 416], "ar": 955.6, "top_physical": "Heavy",
                                         "affinity": "Heavy", "stats": {"str": 80}}
    assert two_hand_build(dict(inf, by_category={"physical": {"affinity": "Keen"}}), best)["top_physical"] == "Keen"
    assert two_hand_build(dict(inf, rank_rl150=None), best) is None and two_hand_build(inf, None) is None
    th = {"ar_rank": [7, 0, 416], "moveset": {"ratio": 1.136}, "charged_only": False}
    two = {"channels": [ch("move:120", 0.1)], "survivability_cost": 0, "other_costs": [], "two_hand": th}
    assert gear_line(two, subcat) == (
        "+10% on two-handed attacks. Its best RL 150 build is 7th of 416 by AR, top 2%. Heavy is its top "
        "physical infusion: all STR, which two-handing counts at x1.5. Its two-handed moveset deals 14% more "
        "damage per committed frame than one-handed."), gear_line(two, subcat)
    axe = {"channels": [ch("move:100", 0.1)], "survivability_cost": 0, "other_costs": [],
           "two_hand": {"ar_rank": [101, 0, 416], "moveset": {"ratio": 1.003}, "charged_only": True}}
    assert gear_line(axe, subcat) == (
        "+10% on charged heavy attacks. Its best RL 150 build is 101st of 416 by AR, top 24%. Heavy is its top "
        "physical infusion: all STR, which two-handing counts at x1.5. Its two-handed charged R2s deal 0.3% "
        "more damage per committed frame than one-handed."), gear_line(axe, subcat)
    xh = cross_hand_rows({"offhands": {"pairs": 283, "of": 330, "best": [
        {"name": "Hand Axe", "openers": ["rolling R1"], "margin": 6.1, "windup": 21.0, "same": ["Icerind Hatchet"]}]},
        "mains": None}, "Zweihander", {("weapon", "Hand Axe"): 7})
    assert xh == [{"icon_id": 7, "name": "Hand Axe", "text": (
        "Hand Axe in the left hand: Zweihander's rolling R1 into its off-hand L1 is a true combo, 21 frames "
        "from the press and 6.1 before the escape opens; 283 of 330 weapons link at all, and 1 more share "
        "this L1.")}], xh
    assert cross_hand_rows(None, "Zweihander", {}) == []
    cov = cross_hand_rows({"cover_offhands": {"pairs": 300, "of": 330, "best": [
        {"name": "Hand Axe", "label": "jump R2", "caught": 5, "cases": 6, "run_m": 2.29, "press": 33.1,
         "same": []}]}}, "Halberd", {})
    assert cov == [{"icon_id": 0, "name": "Hand Axe", "text": (
        "Hand Axe in the left hand: after Halberd's jump R2, run 2.29 m and press L1 33.1 frames after the "
        "hit; it catches a roll taken at the first chance in 5 of 6 cases and hits a defender who stays.")}], cov
    crit = {"rank": [1, 0, 327], "rank_text": "1st highest of 327", "multiplier": 1.4, "median_throwAtkRate": 0}
    assert crit_line("Misericorde", crit, {"gain": 0.17, "survivability_cost": 0.0, "other_costs": []}) == (
        "+17% critical damage. Misericorde's critical is x1.40, the highest of 327 weapons that can crit; the "
        "median is x1.00.")
    assert crit_line("Hookclaws", crit, {"gain": 0.17, "survivability_cost": 0.0, "other_costs": []}).startswith(
        "+17% critical damage. Hookclaws' critical")
    card = {"r1_first_hit_frame": 10, "r1_reach_m": 3.04, "r1_stamina_one_handed": 9, "r1_stamina_two_handed": 12,
            "rank_text": {"r1_first_hit_frame": "tied 1st fastest of 451", "r1_reach_m": "tied 268th longest of 419",
                          "r1_stamina_one_handed": "tied 47th cheapest of 451",
                          "r1_stamina_two_handed": "tied 94th cheapest of 451"}}
    assert speed_section(card) == [
        {"key": "10 f", "text": "R1 hits on frame 10 (tied 1st fastest of 451) and reaches 3.0 m (tied 268th "
                                "longest of 419)."},
        {"key": "9 sp", "text": "Stamina per R1 one-handed (tied 47th cheapest of 451), 12 two-handed (tied 94th "
                                "cheapest of 451)."}]

    follow = {"label": "R2 #2 charged", "swing": 2, "gap": 13.4, "presses": 3}
    assert parry_section({"exposure": 0.83, "multi": 2, "follow": [follow, dict(follow, label="2H R2 #2 charged")]}) == (
        "83% of its attacks can be parried. One of its two multi-swing attacks locks it in long enough to roll "
        "one swing and parry the next.",
        [{"key": "3 f", "text": "R2 #2 charged: the second swing starts 13.4 frames after the first ends, with no "
                                "cancel between them; roll the first and a Parry pressed on any of 3 frames "
                                "catches the second."}]), parry_section({"exposure": 0.83, "multi": 2, "follow": [follow]})
    assert parry_section({"exposure": 1.0, "multi": 1, "follow": []})[0] == (
        "100% of its attacks can be parried. Its multi-swing attack comes too fast to roll one swing and "
        "parry the next.")
    assert parry_section(None) == ("", [])
    assert parry_section({"exposure": 0.8, "reactive": 0.622, "leak": 0.26, "weighted": 0.418, "multi": 0,
                          "follow": []})[0] == (
        "80% of its attacks can be parried, 62% on reaction, and a raised Buckler lets 26% of its damage and "
        "status through; weighted by what each attack is worth, a defender parries 42% of it.")

    staff = {"kind": "casting", "spell_kind": "sorcery", "value": 277.9, "affinity": "Standard",
             "class": "Astrologer", "stats": {"str": 8, "dex": 12, "int": 85, "fth": 7, "arc": 9},
             "rank": [19, 0, 20], "of": 20}
    assert class_best_section(staff, "Staff") == (
        "Ranked by sorcery scaling at RL 150 against every other staff: 19th highest of the 20 staves.",
        [{"key": "Standard", "text": "Sorcery scaling 278 from an Astrologer start: DEX 12 / INT 85."}])
    arrow = {"kind": "ammo", "spell_kind": None, "value": 45.0, "damage": {"physical": 45.0},
             "status": {"poison": 60.0}, "rank": [14, 1, 34], "of": 34}
    assert class_best_section(arrow, "Arrow") == (
        "Ranked by its own damage, which no stat scales, against every other arrow: tied 14th highest "
        "of the 34 arrows.", [{"key": "Damage", "text": "Physical 45. Poison or rot buildup 60."}])
    fist = {"kind": "ar", "spell_kind": None, "value": 32.3, "affinity": "Standard", "class": "Heavy Knight",
            "stats": {"str": 46, "dex": 46, "int": 7, "fth": 8, "arc": 9}, "damage": {"physical": 32.3},
            "status": {}, "rank": None, "of": 1}
    assert class_best_section(fist, "Unarmed") == (
        "The only unarmed, so there is nothing to rank it against.",
        [{"key": "Standard", "text": "32 AR from a Heavy Knight start: STR 46 / DEX 46."}])
    assert class_best_section(None, "Bow") == ("No starting class can wield it at RL 150.", [])

    assert rust_str('a "b" \\c') == '"a \\"b\\" \\\\c"'
    assert _sweep_skip_types("AMMO_WEP_TYPES = {81, 83}\nSWEEP_SKIP_WEP_TYPES = AMMO_WEP_TYPES | {0, 57}\n") == {
        0, 57, 81, 83}

    # Staleness on a scratch tree: current, then a changed source, a hand edit, an absent data file.
    import tempfile
    with tempfile.TemporaryDirectory() as tmp:
        src_file = Path(tmp) / "source.py"
        src_file.write_text("x = 1\n")
        body = "pub static X: u32 = 1;\n"
        inputs = f"source {sha256_file(src_file)} {src_file}\ndata {'0' * 64} {Path(tmp) / 'absent.bin'}\n"
        text = (f"// inputs-sha256 {hashlib.sha256(inputs.encode()).hexdigest()}\n"
                f"// body-sha256 {hashlib.sha256(body.encode()).hexdigest()}\n" + BEGIN + body)
        why, absent, moved = staleness(text, inputs)
        assert why == [] and absent == [str(Path(tmp) / "absent.bin")] and moved == [], (why, absent, moved)
        # A data file that moved is named, and the file is still current.
        data_file = Path(tmp) / "sweep.jsonl"
        data_file.write_text("a\n")
        with_data = inputs + f"data {sha256_file(data_file)} {data_file}\n"
        dtext = (f"// inputs-sha256 {hashlib.sha256(with_data.encode()).hexdigest()}\n"
                 f"// body-sha256 {hashlib.sha256(body.encode()).hexdigest()}\n" + BEGIN + body)
        assert staleness(dtext, with_data)[::2] == ([], []), staleness(dtext, with_data)
        data_file.write_text("b\n")
        assert staleness(dtext, with_data)[::2] == ([], [str(data_file)]), staleness(dtext, with_data)
        assert staleness(text.replace("= 1;", "= 2;"), inputs)[0] == ["the body was edited after generation"]
        assert staleness(text, inputs + "source x y\n")[0] == [
            f"{OUT_INPUTS.name} does not match the module it was written with"]
        src_file.write_text("x = 2\n")
        assert staleness(text, inputs)[0] == [f"source {src_file} changed"], staleness(text, inputs)
        assert staleness(body, inputs)[0] == ["no generated header"]
    assert render_body([(1, {"icon_id": 2, "class": "C", "name": "N", "rule": "R", "unique_intro": "U",
                             "unique": [], "infusions_intro": "I", "infusions": [], "speed": [], "gear": []})]
                       ).count("\n    (1, Board {") == 1

    # The board cache's key (`cache_key`) ignores a comment and moves on code, over a copy of
    # every script it reads.
    def key_check(ok, msg):
        assert ok, msg

    every = sorted((p.name for p in HERE.glob("*.py") if p.name != Path(__file__).name),
                   key=lambda n: (n != "er_corpus.py", n))
    er_source_stamp.stamp_selftest_check(key_check, cache_key, every, HERE, "the board cache's key")
    shard_selftest()
    print("selftest ok: unique, gear, crit and speed rows match the Misericorde board; staleness detected; "
          "shard grants match zerk's numbers")
    return 0


#: Bound on each `sh` the selftest runs: a syntax check, and one wrapper around a process that exits.
SH_SELFTEST_SECONDS = 10


def shard_selftest() -> None:
    """The shard grant on fake capacities, zerk's of 2026-10-13 among them, and the wrapper a
    remote shard runs under."""
    zerk = "MemTotal:       15728640 kB\nMemFree:          401204 kB\nMemAvailable:    7340032 kB\n"
    assert meminfo_available(zerk) == 7 * GIB and meminfo_available("MemTotal: 1 kB\n") is None
    assert parse_capacity("MemAvailable:    7340032 kB\n12\n") == (7 * GIB, 12)
    assert parse_capacity("12\n") is None and parse_capacity("MemAvailable: 7340032 kB\n") is None
    # zerk: 15 GiB, about 7 available, 12 cores, 6 requested.
    granted, line = plan_shards("remote zerk", 6, parse_capacity(zerk + "12\n"))
    assert granted == 1, line
    assert line == ("remote zerk: --jobs 6 requested, 1 granted: 7.0 GiB available less a 4 GiB desktop "
                    "reserve fits 1 at 3 GiB each, and 12 cores less 2 allow 10"), line
    assert grant_shards(6, int(7.9 * GIB), 12)[0] == 1
    assert grant_shards(6, int(6.9 * GIB), 12)[0] == 0          # not one fits beside the reserve
    assert grant_shards(6, 2 * GIB, 12)[0] == 0                 # less than the reserve itself
    assert grant_shards(6, 15 * GIB, 12)[0] == 3                # zerk with nothing else running
    assert grant_shards(6, 46 * GIB, 16)[0] == 6                # the request binds
    assert grant_shards(20, 64 * GIB, 16)[0] == 14              # the cores bind
    assert grant_shards(3, 64 * GIB, 2)[0] == 0
    assert plan_shards("local", 6, None, "cannot read /proc/meminfo") == (
        6, "local: warning: cannot read /proc/meminfo; running the 6 requested shard(s) uncapped")

    argv = ["/home/u/venv/bin/python", "scripts/gen-r3-weapon-boards.py", "--shard", "0", "--of", "1",
            "--cache", "/c d"]
    scoped = shard_script(argv, "r3-boards-1-0.scope")
    assert (f"systemd-run --user --scope --quiet --unit=r3-boards-1-0.scope -p MemoryMax={3 * GIB} "
            "-p MemorySwapMax=0 -p OOMPolicy=kill nice -n 10 /home/u/venv/bin/python "
            "scripts/gen-r3-weapon-boards.py --shard 0 --of 1 --cache '/c d'; rc=$?") in scoped, scoped
    assert f'[ "$r" = oom-kill ] && exit {OOM_EXIT}; exit $rc' in scoped, scoped
    assert "; echo 1000 > /proc/self/oom_score_adj; " in scoped, scoped
    plain = shard_script(argv, None)
    assert "systemd-run" not in plain and "; nice -n 10 /home/u/venv/bin/python " in plain, plain
    for script in (scoped, plain, scope_probe_script("r3-boards-probe-1.scope"), CAPACITY_PROBE):
        syntax = subprocess.run(["sh", "-n", "-c", script], capture_output=True, text=True,
                                timeout=SH_SELFTEST_SECONDS, check=False)
        assert syntax.returncode == 0, (script, syntax.stderr)
    # The plain wrapper passes the shard's exit status through and says it in the log.
    ran = subprocess.run(["sh", "-c", shard_script(["python3", "-c", "raise SystemExit(3)"], None)],
                         capture_output=True, text=True, timeout=SH_SELFTEST_SECONDS, check=False)
    assert ran.returncode == 3 and ran.stdout == "shard exit 3\n", (ran.returncode, ran.stdout, ran.stderr)
    assert shard_outcome(0, True) is None
    assert shard_outcome(OOM_EXIT, True) == "was killed at its 3 GiB memory cap"
    assert shard_outcome(137, False).endswith("by the kernel's OOM killer, which prefers shards")
    assert shard_outcome(255, True).startswith("exited 255") and shard_outcome(1, True) == "exited 1"
    assert recompute_reason({"ok": False, "why": "MemoryError: "}) == "ran out of memory there"
    assert recompute_reason({"ok": False, "why": "FileNotFoundError: [Errno 2] x"}) == "needed a file the host lacks"
    assert recompute_reason({"ok": False, "why": "KeyError: 3"}) is None and recompute_reason({"ok": True}) is None


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--check", action="store_true", help="exit 1 when the generated file is stale")
    ap.add_argument("--selftest", action="store_true")
    ap.add_argument("--only", metavar="WEAPON", help="print one weapon's board as Rust")
    ap.add_argument("--jobs", type=int, default=3,
                    help="shards requested (each also uses every core); each host grants what fits its "
                         f"free memory, less a {DESKTOP_RESERVE_BYTES // GIB} GiB reserve, at "
                         f"{SHARD_MEMORY_BYTES // GIB} GiB a shard, and its cores less {SPARE_CORES}")
    ap.add_argument("--partial", action="store_true",
                    help="render only the weapons already in the cache, computing nothing")
    ap.add_argument("--build", metavar="URL",
                    help="compute only the weapons a build planner link carries (a ?b= link or its id); "
                         "every other weapon is rendered from its newest earlier cached result")
    ap.add_argument("--host", default=DEFAULT_HOST,
                    help="run the shards on this SSH host first (same user and home directory); "
                         "'local' runs them here. Default %(default)s, or ER_R3_BOARDS_HOST")
    ap.add_argument("--shard", type=int, help=argparse.SUPPRESS)
    ap.add_argument("--of", type=int, help=argparse.SUPPRESS)
    ap.add_argument("--cache", type=Path, help=argparse.SUPPRESS)
    ap.add_argument("--subset", type=Path, help=argparse.SUPPRESS)
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if a.check:
        return check()
    if a.only:
        return only(a.only)
    if a.shard is not None:
        return run_shard(a.shard, a.of, a.cache, a.subset)
    return generate(max(1, a.jobs), a.partial, a.build, a.host)


if __name__ == "__main__":
    sys.exit(main())
