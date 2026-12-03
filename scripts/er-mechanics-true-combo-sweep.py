#!/usr/bin/env python3
"""List every measured true combo over a set of weapons, one JSON line per combo.

The output is the `--combos` input of `er-mechanics-class-roles.py`. Each line is
{weapon, grip, from, to, gap, escape, kind, ...}; `kind` says which model measured it:

- `chain`: `er-mechanics-combo.Model.same_links` (`same_rows`), in both grips, the follow-ups the
  behavior script plays straight from the attack: R1 #n -> #n+1, jump R1 -> R1 #2, and R2 #1 -> #2
  with its release lead-in (frame-advantage.md section 5). Two rows per link: the victim the first
  attack breaks and the one whose poise holds. `Model.verdict_side` walks the first attack's
  landing hits (a later locking hit restarts the clock), so a multi-hit opener can differ from
  frame-advantage's own `combo`, which counts from the first hit (selftest).
- `substart`: the same, for the follow-ups that pass through a SubStart clip (the R2s and movement
  attacks -> R1 #2, `substart_lead`). frame-advantage does not model these.
- `cross`: `Model.cross_links` (`cross_rows`), the right weapon one-handed with a left weapon whose
  L1 is its off-hand attack (`offhand` column): every opener -> off-hand L1 #1 and L1 #n -> R1 #1;
  L1 #n -> #n+1, which does not depend on the right weapon, once per left weapon (`offhand_rows`).
- `skill`: the weapon's own skill into the attack the behavior script plays out of it (`skill_links`,
  section "Skill links" below). Lines from a weapon that accepts ashes (`gemMountType` 2) carry
  `ash`: the link holds only while the default ash is mounted, a choice of the player's, so
  class-roles does not turn it into a weapon bonus.

- `special_r2`: with `--buffs`, the links of the R2 a heavy-special buff swaps in (Barbaric Roar,
  War Cry, Braggart's Roar two-handed, ...; `FA.heavy_special_speffects` reads which from the
  behavior script), for every such skill the weapon can mount: each hit of the swapped R2 into the
  next, into the R2 or R1 its state's `AttackCommonFunction` call plays, and each plain R1 #n into
  the swapped R2 #1 (through `HeavySpecial1SubStart` where the R1 hands `Heavy1SubStart`;
  `special_strings`), judged on `hold_walk` per victim-poise range. Every line carries the buff, so
  class-roles leaves it out as it leaves out an `ash` line.

Every line is a row of the true-combo table (section "the table" below, frame-advantage.md 5a):
the link, its prerequisites (buff, moveset, off-hand, victim poise, earlier hits, delay) and its
result (gap, escape, `FA.judge`'s verdict, hitstop, citations). `--all` writes the rows that are not
true as well; `--table WEAPON` prints one weapon's.

    python3 scripts/er-mechanics-true-combo-sweep.py WEAPONS.txt > combos.jsonl
    python3 scripts/er-mechanics-true-combo-sweep.py WEAPONS.txt --buffs --all > table.jsonl
    python3 scripts/er-mechanics-true-combo-sweep.py --table "Blood Pata" --buff "Barbaric Roar" --all
    python3 scripts/er-mechanics-true-combo-sweep.py --full DIR --buffs --all --jobs 4
    python3 scripts/er-mechanics-true-combo-sweep.py --coverage DIR
    python3 scripts/er-mechanics-true-combo-sweep.py --check-judge DIR
    python3 scripts/er-mechanics-true-combo-sweep.py --selftest

WEAPONS.txt holds weapon names separated by commas or newlines.

The records are made in this process from one load of the regulation and tables. Until
2026-10-20 each weapon grip was a `frame-advantage.py --json` child, which loads both again: about
1.9 s a grip against 0.01 s of measuring, so 316 grips took 1m58s on 8 threads and now take
seconds. `--selftest` checks a record against the child's own output.

Skill links
-----------

Route (`VERIFIED`, the compiled player behavior script `c0000.hks` 1.17, read with
`er-hks-disasm.py`; `ArtsRoutes` evaluates the state functions themselves, so nothing below is
copied into this file):

- A one-shot skill's opening plays in `SwordArtsOneShot` (`er-mechanics-ashes._opening`), its
  early release (SpEffect 100285, `ashes.skill_releases`) in `SwordArtsChargeCancelEarly`, a
  follow-up pressed in a 100050 / 100054 window in `SwordArtsOneShotComboEnd` and in a 100051 /
  100055 window in `SwordArtsOneShotComboEnd_2` (`SwordArtsOneShot_onUpdate` instrs 33-78).
- Each state's `onUpdate` loads its R1 / R2 targets and passes them to `ArtsCommonFunction(r1, r2,
  l1, l2, b1, b2, ...)` (its parameter names, src line 6820), which hands them to `ExecAttack`. The
  defaults are `W_AttackRightLight1`, `W_AttackRightHeavy1Start` and the `Both` pair
  (`SwordArtsOneShot_onUpdate` instrs 29-32). They are overridden by skill type (`c_SwordArtsID` =
  `SwordArtsParam.swordArtsTypeNew`, docs/er-mechanics/chainsaw/affected-class.md): R1 plays R1 #2
  (`W_AttackRightLight2`) for 15 types (instrs 89-150), the rolling R1 (`W_AttackRightLightStep`,
  `er-mechanics-attacks.SLOTS_ONE_HAND`) for 157 and 113 (instrs 79-88); and by the follow-up
  windows, inside which the button plays the follow-up instead. `SwordArtsChargeCancelEarly` and
  `ComboEnd` carry their own type lists. A press is therefore resolved per frame against the clip's
  active TimeAct SpEffects, not by a hand list.
- `W_Attack*Heavy1Start` plays the R2 #1 charge clip, which moves on to the hitting End clip at
  SpEffect 100280: the uncharged R2 pays `er-mechanics-attacks.release_lead_in`, as the chained
  R2 #2 does (frame-advantage.md section 5).

Timing: the press is the first real frame the button's input and cancel windows overlap
(`ATK.recovery_windows`, `_first_open`) at which the route gives that attack; the follow-up's hit
is the target row's first hit (`ATK.weapon_attacks`, real frames) plus the lead-in.

The defender (docs/er-mechanics/frame-advantage.md section 1, poise refill `VERIFIED`, `ExecDamage`
`COMMUNITY`): a skill hits several times, so the stagger that decides the link is found by walking
the hits (`stagger_walk`). PvP poise damage accumulates (`Model.pvp_poise`); a hit that empties the
pool breaks it, and the pool refills. Every hit's reaction level is `FA.reaction_level`; a level that
locks starts a new stagger at that hit (`ExecDamage` runs again inside a damage state), levels 1, 2,
3, 5, 8 add one to DamageCount and 4, 6, 7, 9, 10, 11 reset it, and the escape is the earlier of the
DamageCount roll gate and the guard (frame-advantage.md section 3). A counting hit whose AtkParam
carries `atkBehaviorId` (or `_2`) 9 adds nothing: `CalcDamageCount` returns early on `env(334, 9)`
(`VERIFIED`, installed 1.17.2 bytecode, `FA.raises_damage_count`), and a count of 0 gates as 1
(`ExecEvasion`). Level 0 leaves a running stagger alone. A hit that comes on or after the escape frame finds the victim gone, and nothing
after it counts. So which hit decides, and with which DamageCount, depends on the victim's poise:
the line carries `poise`, the menu-poise ranges (lo, hi] of victims it is true against, and
`stagger`, the share of the RL window's PvP builds inside them (`Model.poises`). It is written when
some victim poise makes it true, the skill counterpart of `chain`'s "on a break".

`INFERRED`, not traced: the pool does not refill between a skill's hits for any other reason (its
timer is 30 s, `er-mechanics-interrupt.poise_reset_seconds`); bullets are left out; the victim is
not pushed out of reach (`knockbackDist` is not applied); `robust` adds only the deciding hit's
hitstop, as `Model.link` does. Stance skills (`stance_entry`) and skills whose opening is not a
one-shot are left out: `DrawStanceRightAttackLight_onUpdate`'s branch to R1 #2 (src 11784) is not
traced.
"""
import argparse
import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
#: The child `--selftest` compares against; the cap only stops a hung one.
FRAME_ADVANTAGE_TIMEOUT_S = 30
TAE_FPS = 30


def _load(name, filename):
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, HERE / filename)
    m = importlib.util.module_from_spec(spec)
    sys.modules[name] = m
    spec.loader.exec_module(m)
    return m


class Advantage:
    """`er-mechanics-frame-advantage.py`'s module with its regulation and tables, loaded once.
    `reg` and `tables` may be handed in (`Sweep` shares `combo.Model`'s)."""

    def __init__(self, reg=None, tables=None):
        self.fa = _load("er_mechanics_frame_advantage", "er-mechanics-frame-advantage.py")
        self.reg = reg if reg is not None else self.fa.ATTACKS.Regulation(None)
        self.tables = tables if tables is not None else self.fa.Tables(self.reg, None)

    def record(self, weapon, grip):
        """What `frame-advantage.py <weapon> --grip <grip> --json` prints, parsed: the same
        `slot_profile` call and the same `json.dumps(..., default=str)` round trip."""
        fa, reg = self.fa, self.reg
        wid = reg.find_weapon(weapon)
        rows = fa.slot_profile(reg, self.tables, wid, grip, None, 0, 1)
        label = f'{reg.weapon_names.get(wid)} ({wid}) {"2H" if grip == "both" else "1H"}'
        return json.loads(json.dumps([{"weapon": wid, "name": label, "slots": rows}], indent=1, default=str))


def true_combos(weapon, grip, records, all_rows=False):
    """The `chain` lines of a frame-advantage record: its true links on a break, or with
    `all_rows` every link it judged (each carrying its `verdict`)."""
    out = []
    for rec in records:
        for slot in rec.get("slots", []):
            for c in slot.get("combos") or []:
                ob = c.get("on_break") or {}
                if ob.get("verdict") == "true" or (all_rows and ob):
                    line = {"weapon": weapon, "grip": grip, "from": slot.get("slot"),
                            "to": c.get("next"), "gap": ob.get("gap"), "escape": ob.get("escape"),
                            "kind": "chain"}
                    if all_rows:
                        line["verdict"] = ob.get("verdict")
                    out.append(line)
    return out


# ----------------------------------------------------------------------------- HKS routes

#: The SwordArts state each clip of a one-shot skill plays in (module docstring, "Route").
STATE_OPENING = "SwordArtsOneShot_onUpdate"
STATE_TAP = "SwordArtsChargeCancelEarly_onUpdate"
STATE_FOLLOW = {10: "SwordArtsOneShotComboEnd_onUpdate", 20: "SwordArtsOneShotComboEnd_2_onUpdate"}
#: `env(1116, id)`: `GetSpEffectID`, true while the character has SpEffect `id`.
ENV_HAS_SPEFFECT = 1116
#: `ArtsCommonFunction(r1, r2, l1, l2, b1, b2, ...)`: the argument positions of the right hand's
#: one-handed and two-handed R1 / R2 (its parameter names in c0000.hks).
ARTS_COMMON = "ArtsCommonFunction"
#: `AttackCommonFunction(r1, r2, l1, l2, b1, b2, guardcondition, use_atk_queue, comboCount,
#: gen_hand)` (dec.lua 5672): an attack state's follow-ups, at the same argument positions.
ATTACK_COMMON = "AttackCommonFunction"
ARTS_ARGS = {("one", "r1"): 0, ("one", "r2"): 1, ("both", "r1"): 4, ("both", "r2"): 5}
_UNKNOWN = object()


class ArtsRoutes:
    """The R1 / R2 targets a SwordArts state's `onUpdate` hands `ArtsCommonFunction`, for a skill
    type and a set of active SpEffects, by running the function's bytecode up to that call: loads,
    moves, `env(1116, id)`, `EQ`/`LT`/`LE` with their skips, and jumps. Any other call returns
    something no comparison matches, so an untraced condition is never taken as true."""

    def __init__(self, path=None):
        self.hks = _load("er_hks_disasm", "er-hks-disasm.py")
        _data, _end, _hdr, main = self.hks.parse_file(path or self.hks.DEFAULT_FILE)
        self.hks.name_functions(main)
        self.fns = {f.name: f for f in self.hks.walk(main)}
        self._memo = {}

    def _rk(self, f, regs, v):
        if v & 0x100:
            k = f.consts[v & 0xFF]
            return str(k) if isinstance(k, str) else k
        return regs.get(v, _UNKNOWN)

    def args(self, state, arts_type, active=frozenset(), call=ARTS_COMMON, max_attack=None):
        """The argument list of the `call` (`ArtsCommonFunction`, or `ATTACK_COMMON` for an
        attack state) `state` reaches, or None. With `max_attack`, `IsEnableNextAttack(n, hand)`
        is `n < max_attack` (dec.lua 2290-2305, `GetAttackMaxNumber`); without it the call is
        unknown, so an R1 state takes its last-R1 branch."""
        key = (state, arts_type, frozenset(active), call, max_attack)
        if key in self._memo:
            return self._memo[key]
        f, H = self.fns[state], self.hks
        regs, pc, out = {}, 0, None
        for _ in range(100000):
            if pc >= len(f.instrs):
                break
            ins = f.instrs[pc]
            op, a = ins.name, ins.a
            if op in ("GETGLOBAL", "GETGLOBAL_MEM"):
                name = str(f.consts[ins.bx])
                regs[a] = {"c_SwordArtsID": arts_type, "TRUE": True, "FALSE": False}.get(name, ("g", name))
            elif op == "LOADK":
                k = f.consts[ins.bx]
                regs[a] = str(k) if isinstance(k, str) else k
            elif op == "MOVE":
                regs[a] = regs.get(ins.b, _UNKNOWN)
            elif op.startswith("CALL"):
                fn = regs.get(a)
                argv = [regs.get(a + 1 + i, _UNKNOWN) for i in range(max(ins.b - 1, 0))]
                if fn == ("g", call):
                    out = argv
                    break
                if fn == ("g", "env") and argv and argv[0] == ENV_HAS_SPEFFECT and len(argv) > 1:
                    regs[a] = argv[1] in active
                elif (fn == ("g", "IsEnableNextAttack") and max_attack is not None and argv
                      and isinstance(argv[0], (int, float)) and not isinstance(argv[0], bool)):
                    regs[a] = argv[0] < max_attack
                else:
                    regs[a] = _UNKNOWN
            elif op in ("EQ", "LT", "LE"):
                lhs, rhs = regs.get(ins.b, _UNKNOWN), self._rk(f, regs, ins.c)
                if lhs is _UNKNOWN or rhs is _UNKNOWN:
                    res = False
                elif op == "EQ":
                    res = lhs == rhs
                else:
                    num = all(isinstance(x, (int, float)) and not isinstance(x, bool) for x in (lhs, rhs))
                    res = num and (lhs < rhs if op == "LT" else lhs <= rhs)
                if res != bool(a):
                    pc += 1
            elif op == "JMP":
                pc = pc + 1 + ins.sbx
                continue
            elif op in H.END_OPS:
                break
            elif op in H.COND_OPS:
                raise ValueError(f"{state}: untraced condition {op} at instr {pc}")
            elif op != "DATA":
                regs[a] = _UNKNOWN
            pc += 1
        self._memo[key] = out
        return out

    def route(self, state, arts_type, active=frozenset(), call=ARTS_COMMON, max_attack=None):
        """{(grip, button): behavior event} for the right hand's R1 / R2, or None."""
        argv = self.args(state, arts_type, active, call, max_attack)
        if argv is None:
            return None
        return {k: argv[i] if i < len(argv) and isinstance(argv[i], str) else None for k, i in ARTS_ARGS.items()}


def target_slot(atk, event, grip):
    """(attacks-module slot, pays the R2 release lead-in) of a `W_Attack(Right|Both)<state>` event,
    or None for an event that is no attack slot (a skill follow-up state)."""
    m = re.fullmatch(r"W_Attack(?:Right|Both)(\w+)", event or "")
    if not m:
        return None
    state, lead = "AttackRight" + m.group(1), False
    hm = re.fullmatch(r"(AttackRightHeavy\d)Start", state)
    if hm:
        # The press plays the charge clip, then the End clip that hits at SpEffect 100280.
        state, lead = hm.group(1) + "End", True
    slot = next((s[0] for s in atk.SLOTS_ONE_HAND if s[4] == state), None)
    if slot is None:
        return None
    return ("2h_" if grip == "both" else "") + slot, lead


# ----------------------------------------------------------------------------- the defender

#: `ExecDamage` (`COMMUNITY`, frame-advantage.md section 1): levels that add one to DamageCount
#: (unless the hit's AtkParam carries atkBehaviorId 9, `stagger_walk`'s `raises`) and levels that
#: reset it.
COUNT_UP = frozenset({1, 2, 3, 5, 8})
COUNT_RESET = frozenset({4, 6, 7, 9, 10, 11})


def stagger_walk(hits, poise, react_of, raises=lambda row: True):
    """The stagger a string of `hits` [(real frame, atk row, PvP poise damage)] leaves a victim of
    menu `poise` in: (frame it started, escape frame, DamageCount) or None when nothing locked him,
    and None too when a hit came on or after the escape (he was gone before the string ended).
    `react_of(atk_row, broken, count)` is (level, escape frames from the hit, 0 if not locked);
    `raises(atk_row)` is False for a hit whose counting level leaves DamageCount as it was
    (`CalcDamageCount`'s `env(334, 9)` return, `FA.raises_damage_count`)."""
    cur, count, state = poise, 0, None
    for t, row, q in hits:
        if state is not None and t >= state[1]:
            return None
        cur -= q
        broken = cur <= 1e-6
        if broken:
            cur = poise
        level, esc = react_of(row, broken, count)
        if level in COUNT_UP:
            count += 1 if raises(row) else 0
        elif level in COUNT_RESET:
            count = 0
        if level in COUNT_UP or level in COUNT_RESET:
            esc = react_of(row, broken, count)[1]
        if esc > 0:
            state = (t, t + esc, count)
    return state


def poise_cases(hits):
    """Victim menu poises at which `stagger_walk` can change outcome: every sum of consecutive
    hits' poise damage. Between two neighbours nothing compares differently, so evaluating at
    each one covers the interval (previous, this]."""
    q = [h[2] for h in hits]
    sums = {round(sum(q[i:j]), 4) for i in range(len(q)) for j in range(i + 1, len(q) + 1)}
    return sorted(s for s in sums if s > 0)


def _fa():
    """`er-mechanics-frame-advantage`, the copy `er-mechanics-combo` registered when it is loaded."""
    return _load("er_mechanics_frame_advantage", "er-mechanics-frame-advantage.py")


def verdict(follow_t, state):
    """`FA.judge` of a follow-up hit at `follow_t` against a `stagger_walk` state."""
    if state is None:
        return "no"
    return _fa().judge(follow_t - state[0], state[1] - state[0])


def hold_walk(hits, poise, react_of, raises=lambda row: True):
    """`stagger_walk` that keeps going past an escape: per hit of `hits` [(real frame, atk row, PvP
    poise)] against a victim of menu `poise`, given that every earlier hit landed (he did not take
    an escape he had). Each entry is {'t', 'row', 'q', 'broken', 'level', 'state'}: `state` is the
    stagger after that hit, (start frame, escape frame, DamageCount, deciding atk row), or None.
    The link from hit k-1 to hit k is judged on entry k-1's `state` (`link_side`).

    Where the victim was free when a hit came (his stagger over, he did not leave), the walk starts
    a new stagger count from 0 (`INFERRED`: `DamageCommonFunction` clears `DamageCount` when he
    acts out of the damage state, frame-advantage.md section 3; whether a victim who stays put
    keeps it was not traced). While every link is held it is `stagger_walk` hit for hit (selftest)."""
    cur, count, state, out = poise, 0, None, []
    for t, row, q in hits:
        if state is not None and t >= state[1]:
            state, count = None, 0
        cur -= q
        broken = cur <= 1e-6
        if broken:
            cur = poise
        level, esc = react_of(row, broken, count)
        if level in COUNT_UP:
            count += 1 if raises(row) else 0
        elif level in COUNT_RESET:
            count = 0
        if level in COUNT_UP or level in COUNT_RESET:
            esc = react_of(row, broken, count)[1]
        if esc > 0:
            state = (t, t + esc, count, row)
        out.append({"t": t, "row": row, "q": q, "broken": broken, "level": level, "state": state})
    return out


def link_side(walk, k):
    """(gap, escape, verdict, deciding entry) of the link into hit `k` of a `hold_walk`: the gap
    and escape counted from the hit whose stagger holds the victim when hit `k` comes."""
    st = walk[k - 1]["state"]
    t = walk[k]["t"]
    if st is None:
        return round(t - walk[k - 1]["t"], 1), 0.0, "no", None
    dec = next(w for w in walk[:k] if w["t"] == st[0] and w["row"] == st[3])
    gap, esc = round(t - st[0], 1), round(st[1] - st[0], 1)
    return gap, esc, _fa().judge(gap, esc), dec


# ----------------------------------------------------------------------------- the sweep


class Sweep:
    """Every model a line needs, loaded once: `combo.Model` (regulation, frame-advantage tables,
    the RL window's poise corpus), frame-advantage's record over the same tables, the ash tables
    and the behavior script's routes."""

    def __init__(self, mirror=None):
        self.combo = _load("er_mechanics_combo", "er-mechanics-combo.py")
        kw = {} if mirror is None else {"mirror": mirror}
        self.model = self.combo.Model(**kw)
        self.adv = Advantage(self.model.reg, self.model.fa)
        self.fa, self.atk = self.combo.FA, self.combo.ATK
        self._ash, self._routes = None, None

    @property
    def ash(self):
        if self._ash is None:
            self.AS = _load("er_mechanics_ashes", "er-mechanics-ashes.py")
            self._ash = self.AS.AshTables(None)
        return self._ash

    @property
    def routes(self):
        if self._routes is None:
            self._routes = ArtsRoutes()
        return self._routes

    # -- skill ------------------------------------------------------------------------------
    def raises(self, row):
        """`stagger_walk`'s `raises`: whether a counting hit of AtkParam `row` adds to DamageCount."""
        return self.fa.raises_damage_count(self.model.fa, row)

    def _react(self):
        memo = {}

        def react_of(row, broken, count):
            key = (row, broken, min(max(count, 1), 4))
            if key not in memo:
                try:
                    level = self.fa.reaction_level(self.model.fa, row, broken)
                except KeyError:
                    memo[key] = (0, 0.0)
                    return memo[key]
                r = self.model.react(level)
                esc = 0.0
                if r and r["locks"]:
                    gates = [v for v in (r["roll"].get(key[2]), r["guard"]) if v is not None]
                    esc = float(min(gates) + self.model.delay) if gates else 0.0
                memo[key] = (level, esc)
            return memo[key]
        return react_of

    def _poise(self, wid, x):
        """A hit's poise damage: `anim_actions`' own, else (a literal behavior, whose judge
        `ATK.attack_numbers` would resolve again through the weapon's variation) the same formula
        on its AtkParam row: saWeaponDamage x saWeaponAtkRate x atkSuperArmorCorrection / 100, plus
        atkSuperArmor when isAddBaseAtk."""
        if x.get("poise") is not None:
            return x["poise"]
        reg = self.model.reg
        a, w = reg.atk.get(x["atk_row"]), reg.weapon[wid]
        if not a:
            return 0.0
        rf = reg.reinforce.get(w["reinforceTypeId"]) or {}
        return (w["saWeaponDamage"] * rf.get("saWeaponAtkRate", 1.0) * a["atkSuperArmorCorrection"] * 0.01
                + (a["atkSuperArmor"] if a["isAddBaseAtk"] else 0.0))

    def _clip(self, wid, sid, anim):
        """(events, clip-to-real, melee hits [(real frame, atk row, PvP poise)]) of a skill clip."""
        AS, t = self.AS, self.ash
        events = (AS.skill_tae(t, sid) or {}).get(anim)
        if not events:
            return None
        to_real = self.atk.clip_to_real(events)
        # Every damaging melee hit, a TAE 304 literal behavior (Kick's `pc-behavior 8`) included,
        # kept only when the hit priority records let it land on one victim
        # (`ATK.shared_landings`, as `ashes.record_mask`).
        acts = [x for x in AS.anim_actions(t, wid, events)
                if x.get("kind") == "melee" and x.get("atk_row") is not None]

        def start(x):  # clip seconds; a literal behavior event carries clip frames only
            return x["fr_s"][0] if x.get("fr_s") else x["frames"][0] / TAE_FPS
        lands = self.atk.shared_landings([(max(start(x), x["record_s"]) if x.get("record_s") is not None
                                           else start(x), x.get("record"), x.get("priority"), i)
                                          for i, x in enumerate(acts)])
        hits = []
        for x, ok in zip(acts, lands):
            if ok:
                q = self.model.pvp_poise({"atk_row": x["atk_row"], "poise_damage": self._poise(wid, x)})
                hits.append((round(to_real(start(x)) * TAE_FPS, 1), x["atk_row"], q))
        return events, to_real, sorted(hits)

    def presses(self, events, to_real, state, arts_type, wwr, grip):
        """{(button, target event): earliest real frame} the clip's R1 / R2 press plays that event."""
        AS = self.AS
        rec = self.atk.recovery_windows(events, wwr)
        sp = []
        for e in events:
            if e.type in AS.EV_SPEFFECT and len(e.params) >= 4:
                sp.append((e.start, e.end, int.from_bytes(e.params[:4], "little", signed=True)))
        out = {}
        for button in ("r1", "r2"):
            w = rec[button]
            pairs = [(max(i[0], c[0]), min(i[1], c[1])) for i in w["input"] for c in w["cancel"]]
            for lo, hi in sorted(p for p in pairs if p[0] < p[1]):
                cuts = sorted({lo} | {x for s, e, _ in sp for x in (s, e) if lo < x < hi})
                for c in cuts:
                    active = frozenset(i for s, e, i in sp if s <= c < e)
                    r = self.routes.route(state, arts_type, active)
                    ev = r and r.get((grip, button))
                    if ev:
                        f = self.atk.real_frame(to_real(c))
                        out[(button, ev)] = min(f, out.get((button, ev), f))
        return out

    def skill_links(self, weapon, grip, all_rows=False):
        """The `skill` lines of `weapon`'s own skill in `grip` (module docstring): the true one of
        each link, its victim-poise ranges merged, and with `all_rows` one more per range of victims
        it is not true against."""
        t = self.ash
        AS = self.AS
        wid = t.find_weapon(weapon)
        w = t.reg.weapon[wid]
        sid = w.get("swordArtsParamId")
        if not sid or sid not in t.arts:
            return []
        try:
            prof = AS.skill_profile(t, sid, wid, 0, grip)
        except SystemExit:
            return []
        if prof.get("stance_entry") or not prof.get("one_shot"):
            return []
        arts_type = t.arts[sid]["swordArtsTypeNew"]
        name = t.arts_name(sid)
        rows = self.model.rows(self.model.reg.find_weapon(weapon), grip)
        wwr = w["weaponWeightRate"]
        opening = AS.main_anim(prof)
        base = self._clip(wid, sid, opening)
        if base is None:
            return []
        # (label, state, clip, frame the clip starts, the opening's hits before it)
        clips = [("opening", STATE_OPENING, opening, 0.0, [])]
        for r in AS.skill_releases(t, sid, wid, 0, grip):
            clips.append(("tap", STATE_TAP, r["anim"], float(r["first"]),
                          [h for h in base[2] if h[0] < r["first"]]))
        for f in AS.skill_followups(t, sid, wid, 0, grip):
            step = 10 if f["speffect"] in (100050, 100054) else 20
            clips.append((f"follow {f['button']}", STATE_FOLLOW[step], f["anim"], float(f["first"]),
                          [h for h in base[2] if h[0] < f["first"]]))
        react_of = self._react()
        out = []

        def emit(label, target, pre, follow_t, extra):
            cases = poise_cases(pre)
            res = []
            prev = 0.0
            for p in cases:
                st = stagger_walk(pre, p, react_of, self.raises)
                res.append((prev, p, verdict(follow_t, st), st))
                prev = p
            # A victim of more poise than every case: no hit of the string breaks him.
            res.append((prev, None, "no", None))
            if all_rows:
                # One row per run of victim poise whose verdict, deciding hit and escape agree; the
                # true ones are the merged line below.
                runs = []
                for lo, hi, v, st in res:
                    sig = (v, st and st[0], st and st[1], st and st[2])
                    if v != "true" and runs and runs[-1][0] == sig:
                        runs[-1][2] = hi
                    elif v != "true":
                        runs.append([sig, lo, hi, st])
                for (v, _, _, _), lo, hi, st in runs:
                    gap = round(follow_t - (st[0] if st else pre[0][0]), 1)
                    esc = round(st[1] - st[0], 1) if st else 0.0
                    stop = (self.model.push.get(next(r for tt, r, _ in pre if tt == st[0]), (0.0, 0.0))[1] * TAE_FPS
                            if st else 0.0)
                    poises = self.model.poises
                    share = (round(sum(lo < x and (hi is None or x <= hi) for x in poises) / len(poises), 3)
                             if poises else None)
                    line = {"weapon": weapon, "grip": grip, "from": f"{name} {label}", "to": target, "gap": gap,
                            "escape": esc, "verdict": _fa().judge(gap, esc), "kind": "skill", "skill": name,
                            "clip": extra["clip"], "press": extra.get("press"),
                            "damage_count": st[2] if st else None, "hitstop": round(stop, 1),
                            "poise": [[round(lo, 1), None if hi is None else round(hi, 1)]], "stagger": share,
                            "poise_break": st is not None}
                    if w.get("gemMountType") == 2:
                        line["ash"] = name
                    out.append(line)
            true = [(lo, hi, st) for lo, hi, v, st in res if v == "true"]
            if not true:
                return
            ranges = []
            for lo, hi, _ in true:
                if ranges and ranges[-1][1] == lo:
                    ranges[-1][1] = hi
                else:
                    ranges.append([lo, hi])
            # The case the line's gap and escape describe: the model's victim when he is in a true
            # range, else the widest range.
            vp = self.model.victim_poise
            st = next((s for lo, hi, s in true if lo < vp <= hi), None) or max(true, key=lambda x: x[1] - x[0])[2]
            hitstop = self.model.push.get(next(r for tt, r, _ in pre if tt == st[0]), (0.0, 0.0))[1]
            gap, esc = round(follow_t - st[0], 1), round(st[1] - st[0], 1)
            poises = self.model.poises
            share = (round(sum(any(lo < x <= hi for lo, hi in ranges) for x in poises) / len(poises), 3)
                     if poises else None)
            line = {"weapon": weapon, "grip": grip, "from": f"{name} {label}", "to": target, "gap": gap,
                    "escape": esc, "kind": "skill", "skill": name, "clip": extra["clip"],
                    "press": extra.get("press"), "damage_count": st[2],
                    "robust": gap + round(hitstop * TAE_FPS, 1) < esc,
                    "poise": [[round(lo, 1), round(hi, 1)] for lo, hi in ranges], "stagger": share}
            if w.get("gemMountType") == 2:
                line["ash"] = name
            out.append(line)

        for label, state, anim, start, pre in clips:
            got = base if anim == opening else self._clip(wid, sid, anim)
            if got is None:
                continue
            events, to_real, own = got
            hits = pre + [(round(start + h[0], 1), h[1], h[2]) for h in own]
            if label != "opening" and own and pre:
                # The skill's own follow-up into the opening's stagger.
                emit("opening", f"{name} {label}", pre, round(start + own[0][0], 1), {"clip": anim})
            for (button, ev), press in sorted(self.presses(events, to_real, state, arts_type, wwr, grip).items()):
                ts = target_slot(self.atk, ev, grip)
                if ts is None or ts[0] not in rows:
                    continue
                row = rows[ts[0]]
                lead = row.get("release_lead_in") if ts[1] else 0.0
                if lead is None:
                    continue
                press_t = round(start + press, 1)
                pre_hits = [h for h in hits if h[0] < press_t]
                if not pre_hits:
                    continue
                follow_t = round(press_t + lead + row["hit_windows"][0][0], 1)
                emit(label, ts[0], pre_hits, follow_t, {"clip": anim, "press": press_t})
        return out


    # -- the swapped-in R2 of a heavy-special buff --------------------------------------------
    def special_types(self, weapon, grip):
        """{heavy-special type: [(skill name, SwordArtsParam id, [its SpEffects that swap])]} of the
        skills `weapon` can mount (`er-mechanics-ashes.mountable_skills` at its affinity, +25)
        whose own buff SpEffects (`ashes.skill_buffs`, linked rows followed) make `ExecAttack`
        swap the R2 in `grip` (`FA.heavy_special_type`)."""
        t, AS = self.ash, self.AS
        wid = self.model.reg.find_weapon(weapon)
        base, aff = wid - wid % 10000, (wid % 10000) // 100
        table = self.fa.heavy_special_speffects()
        key = "one" if grip == "one" else "both"
        out = {}
        for sid in AS.mountable_skills(t, base, aff, 25):
            ids = self._skill_speffects(sid, base, grip)
            kind = self.fa.heavy_special_type(ids, grip, table)
            if kind is not None:
                out.setdefault(kind, []).append((t.arts_name(sid), sid, sorted(i for i in ids if i in table[key])))
        return out

    def _skill_speffects(self, sid, wid, grip):
        if not hasattr(self, "_buff_ids"):
            self._buff_ids = {}
        if (sid, grip) not in self._buff_ids:
            AS, t = self.AS, self.ash
            ids = set()
            try:
                prof = AS.skill_profile(t, sid, wid, 0, grip)
                stack = list(AS.skill_buffs(t, prof))
            except SystemExit:
                stack = []
            while stack:
                s = stack.pop()
                ids.add(s["id"])
                stack.extend(s.get("links", {}).values())
            self._buff_ids[(sid, grip)] = frozenset(ids)
        return self._buff_ids[(sid, grip)]

    def special_strings(self, weapon, grip, kind):
        """The strings a heavy-special type plays: each swapped-in R2 (`FA.special_heavy_slots`) and,
        for its R1 and R2, the attack its state's `AttackCommonFunction` call hands `ExecAttack`
        (`ArtsRoutes` over the bytecode of `<state>_onUpdate`), with `FA.SPECIAL_SWAP` applied to the
        R2 because the buff is still on. [(string label, [(frame, atk row, PvP poise, hit label,
        attack label)], press frame, follow attack label, [(state, button, event)])] with frames
        from the first R2 press; a follow-up is a swapped-in R2 or a plain slot (`target_slot`, the
        plain R2 Start paying its `release_lead_in`)."""
        fa, m = self.fa, self.model
        wid = m.reg.find_weapon(weapon)
        slots = fa.special_heavy_slots(m.reg, wid, kind, grip)
        plain = m.rows(wid, grip)
        p = "2h_" if grip == "both" else ""
        by_event = {f"W_Attack{'Both' if grip == 'both' else 'Right'}HeavySpecial{s}": p + k
                    for k, s in (("r2_1", "1Start"), ("r2_2", "2Start"))}

        def special_hits(key):
            sl = slots[key]
            return [(h["frame"], h["atk_row"], m.pvp_poise({"atk_row": h["atk_row"], "poise_damage": h["poise_damage"]}),
                     f"{sl['label']} hit {i + 1}", sl["label"]) for i, h in enumerate(sl["hits"])]

        def plain_hits(row):
            q = m.pvp_poise(row)
            return [(t, row["atk_row"], q, f"{row['label']} hit {i + 1}", row["label"])
                    for i, t in enumerate(self.combo.landing_hits(row))]
        out = []
        for key, sl in slots.items():
            own = special_hits(key)
            out.append((sl["label"], own, None, None, []))
            r = self.routes.route(sl["state"] + "_onUpdate", None, frozenset(), ATTACK_COMMON)
            if not r:
                continue
            for button in ("r1", "r2"):
                ev = r.get((grip, button))
                press = sl["cancel_frame"].get(button)
                if not ev or press is None:
                    continue
                ev2 = fa.SPECIAL_SWAP.get(ev, ev) if button == "r2" else ev
                route = [(sl["state"], button, ev)] + ([("ExecAttack", button, ev2)] if ev2 != ev else [])
                if ev2 in by_event:
                    nk = by_event[ev2]
                    if nk not in slots:
                        continue
                    follow = [(press + h[0], *h[1:]) for h in special_hits(nk)]
                    label = slots[nk]["label"]
                else:
                    ts = target_slot(self.atk, ev2, grip)
                    if ts is None or ts[0] not in plain:
                        continue
                    row = plain[ts[0]]
                    lead = row.get("release_lead_in") if ts[1] else 0.0
                    if lead is None:
                        continue
                    follow = [(round(press + lead + h[0], 1), *h[1:]) for h in plain_hits(row)]
                    label = row["label"]
                pre = [h for h in own if h[0] < press]
                out.append((f"{sl['label']} > {label}", pre + follow, press, label, route))
        # R1 #n into the swapped-in R2 #1: the R2 its state's `AttackCommonFunction` call hands
        # `ExecAttack` (`W_Attack*Heavy1SubStart` after R1 #1, #3, #5 one-handed and most
        # two-handed R1s, `Heavy1Start` after the rest; `IsEnableNextAttack` taken as "an R1 #n+1
        # row exists", `INFERRED`: `GetAttackMaxNumber`'s category table, dec.lua 2307-2364, is
        # not read), rewritten while the buff is on (`FA.SPECIAL_SWAP`). Through SubStart the
        # `HeavySpecial1SubStart` clip plays first (`FA.special_substart`: EzState flag 0, else its
        # end), then R2 #1's Start clip up to the release lead-in and its End clip.
        target = slots.get(p + "r2_1")
        r1s = sorted(k for k in plain if re.fullmatch(re.escape(p) + r"r1_\d", k))
        sub = None
        for k in r1s if target else ():
            n, row = int(k[-1]), plain[k]
            state = f"Attack{'Both' if grip == 'both' else 'Right'}Light{n}_onUpdate"
            press = row["cancel_frame"].get("r2")
            if state not in self.routes.fns or press is None:
                continue
            r = self.routes.route(state, None, frozenset(), ATTACK_COMMON, max_attack=len(r1s))
            ev = r and r.get((grip, "r2"))
            ev2 = fa.SPECIAL_SWAP.get(ev, ev)
            if not ev or ev2 == ev:
                continue
            route = [(state[:-len("_onUpdate")], "r2", ev), ("ExecAttack", "r2", ev2)]
            lead = 0.0
            if ev2.endswith("HeavySpecial1SubStart"):
                sub = sub or fa.special_substart(m.reg, wid, kind, grip) or {}
                if not sub:
                    continue
                lead = float(sub["lead"])
                route.append(("SubStart", sub["clip"], lead))
            elif not ev2.endswith("HeavySpecial1Start"):
                continue
            follow = [(round(press + lead + h[0], 1), *h[1:]) for h in special_hits(p + "r2_1")]
            pre = [h for h in plain_hits(row) if h[0] < press]
            out.append((f"{row['label']} > {target['label']}", pre + follow, press, target["label"], route))
        return out

    def link_rows(self, weapon, grip, hits, string, base, all_rows=False, seen=None):
        """Table rows (`row`) for every link of a string of `hits` [(frame, atk row, PvP poise,
        hit label, attack label)], each judged on `hold_walk` (every earlier hit landed). One row
        per link and maximal victim-poise interval over which the verdict, the deciding hit and
        the escape are the same; `all_rows` keeps the intervals that are not true or tie too.
        `seen` (a set) skips a link already written for the same hits before it."""
        react_of, out = self._react(), []
        poises = self.model.poises
        for k in range(1, len(hits)):
            prefix = [h[:3] for h in hits[:k + 1]]
            key = (tuple(prefix), hits[k - 1][3], hits[k][3])
            if seen is not None:
                if key in seen:
                    continue
                seen.add(key)
            cases = poise_cases(prefix)
            cases = cases + [float("inf")]
            groups, prev = [], 0.0
            for pz in cases:
                probe = pz if pz != float("inf") else (cases[-2] if len(cases) > 1 else 0.0) + 1.0
                w = hold_walk(prefix, probe, react_of, self.raises)
                gap, esc, v, dec = link_side(w, k)
                sig = (v, dec and (dec["t"], dec["row"]), esc, dec and dec["state"][2] if dec else None)
                if groups and groups[-1][0] == sig:
                    groups[-1][2] = pz
                else:
                    groups.append([sig, prev, pz, gap, esc, v, dec, w])
                prev = pz
            for sig, lo, hi, gap, esc, v, dec, w in groups:
                if v not in ("true", "tie") and not all_rows:
                    continue
                stop = self.model.push.get(dec["row"], (0.0, 0.0))[1] * TAE_FPS if dec else 0.0
                share = (round(sum(lo < x <= hi for x in poises) / len(poises), 3) if poises else None)
                dec_label = next((h[3] for h in hits if dec and h[0] == dec["t"] and h[1] == dec["row"]), None)
                out.append(row(base, frm=hits[k - 1][3], to=hits[k][3], string=string, gap=gap, escape=esc,
                               verdict=v, hitstop=round(stop, 1),
                               poise=[round(lo, 1), None if hi == float("inf") else round(hi, 1)],
                               poise_break=bool(dec and dec["broken"]), stagger=share,
                               prior_hits="landed", damage_count=dec["state"][2] if dec else None,
                               deciding=dec_label,
                               cite={"deciding_atk_row": dec and dec["row"], "to_atk_row": hits[k][1],
                                     "from_atk_row": hits[k - 1][1]}))
        return out

    def special_rows(self, weapon, grip, kind, skills, all_rows=False):
        """The table rows of heavy-special type `kind` on `weapon` in `grip`: every link of every
        `special_strings` string, with the buff as a prerequisite (`skills` from `special_types`)."""
        wid = self.model.reg.find_weapon(weapon)
        slots = self.fa.special_heavy_slots(self.model.reg, wid, kind, grip)
        clips = {s["label"]: s["clip"] for s in slots.values()}
        base = self.base(weapon, grip, "special_r2",
                         buff={"skills": [s[0] for s in skills], "speffects": sorted({i for s in skills for i in s[2]}),
                               "heavy_special_type": kind},
                         moveset=f"{self.fa.HEAVY_SPECIAL_VAR} {kind}")
        out, seen = [], set()
        for string, hits, press, follow, route in self.special_strings(weapon, grip, kind):
            for r in self.link_rows(weapon, grip, hits, string, base, all_rows, seen):
                r["cite"].update(clips={a: c for a, c in clips.items() if a in string}, hks_route=route,
                                 press=press)
                out.append(r)
        return out

    def base(self, weapon, grip, kind, **prereq):
        """The prerequisite columns every table row carries (`row`)."""
        return base_columns(self.model, self.model.reg.find_weapon(weapon), grip, kind, weapon=weapon, **prereq)

    def table(self, weapon, grip, skills=True, buffs=False, all_rows=False):
        """Every table row of one weapon grip: `combos` (chain, substart, skill) plus, with `buffs`,
        the swapped-in R2 links of each heavy-special type a mountable skill grants."""
        out = [finish(self, r) for r in combos(self, (weapon, grip), skills, all_rows)]
        if buffs:
            try:
                for kind, skills_k in sorted(self.special_types(weapon, grip).items()):
                    out += self.special_rows(weapon, grip, kind, skills_k, all_rows)
            except Exception as e:
                print(f"{weapon} ({grip}): no heavy-special links ({e!r})", file=sys.stderr)
        return out

    # -- off-hand L1 ----------------------------------------------------------------------------
    def offhand_lefts(self):
        """Base weapons whose L1 in the left hand is an off-hand attack for some right weapon:
        a melee left category that neither guards nor shoots (`combo.left_mode` before the
        pairing test) and that has an L1 #1 row."""
        if not hasattr(self, "_lefts"):
            C, reg = self.combo, self.model.reg
            self._lefts = [w for w in all_weapons(reg)
                           if reg.weapon[w]["wepmotionCategory"] not in C.LEFT_NO_ATTACK
                           and reg.weapon[w]["wepmotionCategory"] not in C.psg().GUARD_LEFT_ONE_HAND
                           and self.model.offhand(w).get("left_1")]
        return self._lefts

    def cross_table(self, right, all_rows=False):
        """The `cross` rows of right weapon `right` (an id) with every off-hand left weapon
        (`offhand_lefts`, kept where `combo.left_mode` says L1 is the off-hand attack)."""
        out = []
        for left in self.offhand_lefts():
            out += [r for r in cross_rows(self.model, right, left) if all_rows or r["verdict"] in ("true", "tie")]
        return out

    def weapon_table(self, wid, skills=True, buffs=False, all_rows=False, offhand=True):
        """Every row whose first attack is `wid`'s: both grips (`table`), its cross rows into every
        off-hand left weapon, and its own off-hand L1 chain (`offhand_rows`) as a left weapon."""
        name = self.model.reg.weapon_names[wid]
        out = []
        for grip in ("one", "both"):
            out += self.table(name, grip, skills, buffs, all_rows)
        if offhand:
            out += self.cross_table(wid, all_rows)
            if wid in set(self.offhand_lefts()):
                out += [r for r in offhand_rows(self.model, wid) if all_rows or r["verdict"] in ("true", "tie")]
        return out


# ----------------------------------------------------------------------------- the table
#
# One row per link under one set of conditions (user, 2026-12-02: "shouldn't we have a single
# source for truth to tell what true combos are and the pre-requisites? One row for each specific
# group of conditions?"). Every row carries these columns; `chain`, `substart` and `skill` rows keep
# their older keys beside them, which `er-mechanics-class-roles.load_combos` reads.
#
#   weapon, weapon_id, affinity, grip, kind, string, from, to   which link; `kind` chain, substart,
#                skill, special_r2 or cross; `grip` "left" for an off-hand L1 #n -> #n+1 row
#   buff         None, or {skills, speffects, heavy_special_type}: the buff that must be on
#   moveset      "plain", or the swapped-in moveset the buff gives
#   offhand, offhand_id   None (same weapon); a `cross` row names the left weapon, held with the
#                right one one-handed and not powerstanced (`combo.left_mode` 'offhand')
#   poise        [lo, hi] menu poise of the victims the row is about (hi None: no upper end)
#   poise_break  whether the deciding hit breaks that victim's poise
#   stagger      share of the RL window's PvP builds inside `poise` (`combo.Model.poises`)
#   prior_hits   "own hits" (the first attack's own landing hits, `combo.Model.verdict_side`),
#                "held" (`stagger_walk`: every earlier hit of the string held him), "landed"
#                (`hold_walk`: every earlier hit landed)
#   delay        frames between the hit and the reaction (`combo.Model.delay`, 0; never measured)
#   via, press, lead_in, first_hit, next_first_hit, deciding_hit   how the follow-up starts: the
#                button's route (r1, r2, substart, l1), the frame its clip starts, the lead-in before
#                its clip's hit frames, and the hit frames, from the first attack's clip start
#   gap, escape, escape_by, verdict (`FA.judge`), hitstop (frames of the deciding hit's
#   `hitStopTime`), gap_hitstop, robust (true even when only the attacker's clock stops for the
#   hitstop), knockback (m), reaction_level, clamped (the follow-up was pushed past the first hit)
#   cite         AtkParam rows, clips, behavior-script route
TABLE_COLUMNS = ("weapon", "weapon_id", "affinity", "grip", "kind", "string", "from", "to", "buff", "moveset",
                 "offhand", "offhand_id", "poise", "poise_break", "stagger", "prior_hits", "delay", "via",
                 "press", "lead_in", "first_hit", "next_first_hit", "deciding_hit", "deciding", "damage_count",
                 "gap", "escape", "escape_by", "verdict", "hitstop", "gap_hitstop", "robust", "knockback",
                 "reaction_level", "clamped", "cite")


def row(base, frm, to, gap, escape, verdict, hitstop, **kw):
    """One table row: `base` (prerequisites) plus the link and its result."""
    r = {**base, "string": kw.pop("string", None), "from": frm, "to": to, **kw, "gap": gap, "escape": escape,
         "verdict": verdict, "hitstop": hitstop, "gap_hitstop": round(gap + hitstop, 1),
         "robust": verdict == "true" and gap + hitstop < escape}
    r.setdefault("cite", {})
    for c in TABLE_COLUMNS:
        r.setdefault(c, None)
    return r


def finish(sweep, line):
    """A `combos` line with every `TABLE_COLUMNS` column filled: the prerequisites a chain,
    substart or skill line leaves implicit (no buff, plain moveset, same weapon), its victim-poise
    range (chain and substart: broken by the first hit alone, poise up to its PvP poise damage) and
    the deciding hit's hitstop."""
    m = sweep.model
    wid = m.reg.find_weapon(line["weapon"])
    out = {**sweep.base(line["weapon"], line["grip"], line["kind"]), **line}
    out.setdefault("string", None)
    out.setdefault("verdict", "true")
    rows = m.rows(wid, line["grip"])
    first = rows.get(line["from"])
    if line["kind"] in ("chain", "substart") and first is not None:
        q = round(m.pvp_poise(first), 1)
        out.setdefault("poise", [0.0, q])
        out.setdefault("poise_break", True)
        out.setdefault("stagger", m.stagger(first))
        out.setdefault("prior_hits", "one hit")
        stop = round(m.push.get(first["atk_row"], (0.0, 0.0))[1] * TAE_FPS, 1)
        out.setdefault("hitstop", stop)
        out.setdefault("cite", {"from_atk_row": first["atk_row"], "to_atk_row": (rows.get(line["to"]) or {}).get("atk_row"),
                                "from_clip": first.get("anim")})
    elif line["kind"] == "skill":
        out.setdefault("poise_break", True)
        out.setdefault("prior_hits", "held")
        out.setdefault("cite", {"clip": line.get("clip")})
    out.setdefault("hitstop", None)
    if out.get("hitstop") is not None:
        out.setdefault("gap_hitstop", round(out["gap"] + out["hitstop"], 1))
        out.setdefault("robust", out["verdict"] == "true" and out["gap_hitstop"] < out["escape"])
    for c in TABLE_COLUMNS:
        out.setdefault(c, None)
    return out


def all_weapons(reg, affinities=False):
    """Every named base weapon (affinity 0, one per name), shields, staves and bows included: the
    weapons a full table run covers. A weapon whose attacks have no hit gives no rows. With
    `affinities`, every named affinity variant of them follows (Heavy, Keen, ... ids
    base + 100 x affinity): their clips are the base's, their AtkParam rows and poise damage
    can differ."""
    seen, out = set(), []
    for wid in sorted(reg.weapon):
        name = reg.weapon_names.get(wid)
        if wid % 10000 or not name or name.startswith("[") or name in seen:
            continue
        seen.add(name)
        out.append(wid)
    if affinities:
        bases = set(out)
        out += [w for w in sorted(reg.weapon) if w % 10000 and w - w % 10000 in bases
                and reg.weapon_names.get(w) and not reg.weapon_names[w].startswith("[")]
    return out


def base_columns(model, wid, grip, kind, weapon=None, **prereq):
    """The prerequisite columns every table row carries (`row`); `weapon` defaults to the
    regulation's name for `wid`."""
    return {"weapon": weapon or model.reg.weapon_names.get(wid), "weapon_id": wid,
            "affinity": (wid % 10000) // 100 or None, "grip": grip, "kind": kind, "buff": None,
            "moveset": "plain", "offhand": None, "offhand_id": None, "delay": model.delay, **prereq}


#: `combo.Model.link`'s `via` labels, and the table's: R1 straight from the attack's own cancel
#: (JumpTable 4/115), R2 #2 through its release lead-in, R1 #2 through the SubStart clip, the
#: off-hand L1 (JumpTable 16/117).
VIA = {"r1 (4/115)": "r1", "r2 (release lead-in)": "r2", "r1 via SubStart": "substart", "l1 (16/117)": "l1"}
#: The kind of a same-weapon row by its `via`.
SAME_KIND = {"r1": "chain", "r2": "chain", "substart": "substart"}


def model_link_rows(model, lk, base, first_rows, next_rows):
    """The two table rows of one `combo.Model.link` `lk`: the victim the first attack's hits break
    (`poise` [0, its PvP poise damage], the link's `on_break` side) and the victim whose poise
    holds ([that, None], `on_intact`). Each side's deciding hit, escape and DamageCount are
    `Model.verdict_side`'s walk over the first attack's landing hits; the verdict is `FA.judge` of
    that side's gap and escape, nothing else. `first_rows` / `next_rows` are the {slot: attack
    row} the link's two attacks come from (for the citations)."""
    judge = _fa().judge
    q = lk["pvp_poise"]
    share = lk.get("stagger")
    a, b = first_rows.get(lk["first"]) or {}, next_rows.get(lk["next"]) or {}
    cite = {"from_atk_row": a.get("atk_row"), "to_atk_row": b.get("atk_row"), "from_clip": a.get("anim"),
            "to_clip": b.get("anim"), "via": lk["via"]}
    out = []
    for side, brk in (("on_break", True), ("on_intact", False)):
        s = lk[side]
        esc = s.get("escape")
        out.append(row(base, frm=lk["first"], to=lk["next"], gap=s["gap"], escape=esc,
                       verdict=judge(s["gap"], esc), hitstop=lk["hitstop_frames"],
                       via=VIA.get(lk["via"], lk["via"]), press=lk["start"], lead_in=lk["lead_in"],
                       first_hit=lk["first_hit"], next_first_hit=lk["next_first_hit"],
                       deciding_hit=s.get("hit"), escape_by=s.get("escape_by"), knockback=lk["knockback_m"],
                       poise=[0.0, q] if brk else [q, None], poise_break=brk,
                       stagger=None if share is None else round(share if brk else 1.0 - share, 3),
                       prior_hits="own hits", damage_count=s.get("damage_count"),
                       reaction_level=s.get("level"), clamped=lk["clamped_to_hit"], cite=dict(cite)))
    return out


def same_rows(model, wid, grip, weapon=None):
    """The `chain` and `substart` rows of `wid` in `grip`: every `combo.Model.same_links` link (R1
    #n -> #n+1, jump R1 -> R1 #2, R2 #1 -> #2 with its release lead-in, the movement attacks and
    R2s -> R1 #2 through SubStart), both victim sides (`model_link_rows`)."""
    rows = model.rows(wid, grip)
    out = []
    for lk in model.same_links(wid, grip):
        kind = SAME_KIND[VIA[lk["via"]]]
        out += model_link_rows(model, lk, base_columns(model, wid, grip, kind, weapon), rows, rows)
    return out


def cross_rows(model, right, left):
    """The `cross` rows of right weapon `right` (one-handed) with `left` in the left hand, its
    `offhand` column: every right-hand opener -> off-hand L1 #1 and off-hand L1 #n -> R1 #1
    (`combo.Model.cross_links`), both victim sides. None when L1 is not the off-hand attack for
    that pair (`combo.Model.left_mode`: the pair powerstances, or the left hand guards or
    shoots). The L1 #n -> #n+1 links do not depend on the right weapon: `offhand_rows`."""
    if model.left_mode(right, left) != "offhand":
        return []
    rr, lr = model.rows(right), model.offhand(left)
    base = base_columns(model, right, "one", "cross", offhand=model.reg.weapon_names.get(left), offhand_id=left)
    out = []
    for lk in model.cross_links(right, left):
        if lk["first"].startswith("left") and lk["next"].startswith("left"):
            continue
        first_rows = lr if lk["first"].startswith("left") else rr
        next_rows = lr if lk["next"].startswith("left") else rr
        out += model_link_rows(model, lk, base, first_rows, next_rows)
    return out


def offhand_rows(model, left):
    """The `cross` rows off-hand L1 #n -> L1 #n+1 of `left` in the left hand (`Model.offhand_step`
    with no right weapon): `weapon` and `offhand` are both `left`, `grip` "left"; they hold with
    any right weapon for which L1 is the off-hand attack (`cite.requires`)."""
    lr = model.offhand(left)
    if lr.get("left_1") is None:
        return []
    name = model.reg.weapon_names.get(left)
    base = base_columns(model, left, "left", "cross", offhand=name, offhand_id=left)
    out = []
    for i in range(len(model.OFFHAND)):
        for lk in model.offhand_step(None, left, i):
            for r in model_link_rows(model, lk, base, lr, lr):
                r["cite"]["requires"] = "a right weapon for which L1 is this off-hand attack (combo.left_mode)"
                out.append(r)
    return out


def link_sides(rows):
    """{(from, to): {'on_break': row, 'on_intact': row}} of `model_link_rows` rows, in order."""
    out = {}
    for r in rows:
        out.setdefault((r["from"], r["to"]), {})["on_break" if r["poise_break"] else "on_intact"] = r
    return out


def side_entry(r):
    """A frame-advantage `combos` side ({'gap', 'lead_in', 'escape', 'escape_by', 'verdict',
    'damage_count'}) read off one table row; the verdict is the row's (`FA.judge`'s words)."""
    return {"gap": r["gap"], "lead_in": r.get("lead_in"), "escape": r["escape"], "escape_by": r.get("escape_by"),
            "verdict": r["verdict"], "damage_count": r.get("damage_count")}


#: The frame-advantage `combos` `via` of a table row's.
COMBO_VIA = {"r1": "r1", "r2": "r2", "substart": "substart", "l1": "l1"}


def slot_combos(rows, kinds=("chain",)):
    """{first slot: [combo entry]} from table rows of `kinds`, in the frame-advantage
    `slot_profile` shape the ranking reads (`er-builds-pvp.Mechanics.slots`): {'next', 'via',
    'on_break', 'on_intact'}, each side `side_entry`. `chain` alone gives the follow-ups the
    behavior script plays straight from the attack (R1 #n -> #n+1, R2 #1 -> #2, jump R1 -> R1 #2)."""
    out = {}
    for (frm, to), s in link_sides([r for r in rows if r["kind"] in kinds]).items():
        any_row = s.get("on_break") or s.get("on_intact")
        out.setdefault(frm, []).append({"next": to, "via": COMBO_VIA.get(any_row.get("via"), any_row.get("via")),
                                        **{k: side_entry(v) for k, v in s.items()}})
    return out


def check_judge(path):
    """`FA.judge_index` against `FA.judge` on every row of a table file (JSON lines, `.gz` read as
    such): the proof a numpy consumer's verdicts are the table's. Prints the count; 1 on a
    mismatch."""
    import gzip
    import numpy as np
    fa = _fa()
    gaps, escs, want = [], [], []
    files = sorted(Path(path).glob("*.jsonl.gz")) if Path(path).is_dir() else [Path(path)]
    for f in files:
        opener = gzip.open if f.suffix == ".gz" else open
        with opener(f, "rt") as fh:
            for line in fh:
                if not line.strip():
                    continue
                r = json.loads(line)
                gaps.append(r["gap"])
                escs.append(r["escape"] or 0.0)
                want.append((r["verdict"], fa.judge(r["gap"], r["escape"])))
    got = fa.judge_index(np.array(gaps, float), np.array(escs, float))
    own = sum(v != j for v, j in want)
    bad = sum(fa.JUDGE_VERDICTS[int(g)] != j for g, (_, j) in zip(got, want))
    print(f"{len(want)} rows: {own} whose verdict is not FA.judge of their gap and escape, "
          f"{bad} where FA.judge_index differs from FA.judge")
    return 1 if bad or own else 0


def combos(sweep, job, skills=True, all_rows=False):
    """The `chain`, `substart` and `skill` rows of one weapon grip: `same_rows` (both victim sides,
    with `all_rows` every one, else the true and tie ones) and `Sweep.skill_links`."""
    weapon, grip = job
    out = []
    try:
        wid = sweep.model.reg.find_weapon(weapon)
        out += [r for r in same_rows(sweep.model, wid, grip, weapon)
                if all_rows or r["verdict"] in ("true", "tie")]
    except Exception as e:
        print(f"{weapon} ({grip}): no same-weapon links ({e!r})", file=sys.stderr)
    if skills:
        try:
            out += sweep.skill_links(weapon, grip, all_rows)
        except Exception as e:
            print(f"{weapon} ({grip}): no skill links ({e!r})", file=sys.stderr)
    return out


def child_record(weapon, grip):
    proc = subprocess.run([sys.executable, str(HERE / "er-mechanics-frame-advantage.py"), weapon,
                           "--grip", grip, "--json"], capture_output=True, text=True, cwd=HERE.parent,
                          timeout=FRAME_ADVANTAGE_TIMEOUT_S)
    return json.loads(proc.stdout)


def selftest():
    ok = True

    def check(cond, what):
        nonlocal ok
        print(f"{'ok' if cond else 'FAIL'}: {what}")
        ok &= bool(cond)

    # The defender walk on toy hits: escapes 10 at DamageCount 1, 5 at 2, level 2 for every hit.
    def toy(row, broken, count):
        return (2, (10.0 if count <= 1 else 5.0)) if broken else (0, 0.0)
    three = [(0.0, 1, 50.0), (6.0, 1, 50.0), (10.0, 1, 100.0)]
    check(poise_cases(three) == [50.0, 100.0, 150.0, 200.0], "poise cases are the consecutive sums")
    check(stagger_walk(three, 200.0, toy) == (10.0, 20.0, 1), "a pool the last hit empties: stagger from it")
    check(stagger_walk(three, 50.0, toy) == (10.0, 15.0, 3),
          "three breaks: DamageCount 3, its short gate counted from the last break")
    check(stagger_walk(three, 250.0, toy) is None, "a pool no hit empties: no stagger")
    check(stagger_walk([(0.0, 1, 50.0), (6.0, 1, 50.0), (12.0, 1, 100.0)], 50.0, toy) is None,
          "a re-break shortens the gate (f6 + 5): the f12 hit finds the victim gone")
    check(stagger_walk([(0.0, 1, 50.0), (10.0, 1, 50.0)], 50.0, toy) is None,
          "a hit on the escape frame finds the victim gone")
    check(stagger_walk(three, 50.0, toy, lambda row: False) == (10.0, 20.0, 0),
          "hits that leave DamageCount (env(334, 9)): three breaks keep the first gate, count 0")

    sw = Sweep()
    # Raptor Talons 2H holds the one true chain of the heavy kit (2h_r2_1 -> 2h_r2_2, 2026-10-19).
    for weapon, grip in (("Raptor Talons", "both"), ("Uchigatana", "one")):
        check(sw.adv.record(weapon, grip) == child_record(weapon, grip),
              f"{weapon} {grip}: the in-process record is the child's --json")
    got = true_combos("Raptor Talons", "both", sw.adv.record("Raptor Talons", "both"))
    check(got == [{"weapon": "Raptor Talons", "grip": "both", "from": "2h_r2_1", "to": "2h_r2_2", "gap": 24.9,
                   "escape": 25, "kind": "chain"}], f"Raptor Talons 2H chain {got}")

    # Routes, read out of the behavior script (module docstring).
    R = sw.routes
    d = R.route(STATE_OPENING, 327)
    check(d == {("one", "r1"): "W_AttackRightLight1", ("one", "r2"): "W_AttackRightHeavy1Start",
                ("both", "r1"): "W_AttackBothLight1", ("both", "r2"): "W_AttackBothHeavy1Start"},
          f"SwordArtsOneShot, Witching Hour Slash (327): R1 #1 and R2 #1 {d}")
    light2 = {t for t in range(0, 400) if R.route(STATE_OPENING, t)[("one", "r1")] == "W_AttackRightLight2"}
    check(light2 == {1, 2, 6, 7, 65, 130, 131, 170, 171, 191, 198, 243, 283, 300, 370},
          f"SwordArtsOneShot: R1 plays R1 #2 for 15 skill types {sorted(light2)}")
    step = {t for t in range(0, 400) if R.route(STATE_OPENING, t)[("both", "r1")] == "W_AttackBothLightStep"}
    check(step == {113, 157}, f"SwordArtsOneShot: R1 plays the rolling R1 for 113 and 157 {sorted(step)}")
    check(R.route(STATE_OPENING, 327, {100054})[("one", "r1")] == "W_SwordArtsOneShotComboEnd"
          and R.route(STATE_OPENING, 327, {100051})[("one", "r2")] == "W_SwordArtsOneShotComboEnd_2",
          "SwordArtsOneShot: a follow-up window turns the button into the follow-up")
    check(R.route(STATE_OPENING, 6, {100054})[("one", "r1")] == "W_AttackRightLight2",
          "SwordArtsOneShot: the type override comes after the window override (Stamp, 6)")
    tap = {t for t in range(0, 400) if R.route(STATE_TAP, t)[("one", "r1")] == "W_AttackRightLight2"}
    check(tap == {198, 283, 300, 370}, f"SwordArtsChargeCancelEarly: its own R1 #2 types {sorted(tap)}")
    ce = {t for t in range(0, 400) if R.route(STATE_FOLLOW[10], t)[("one", "r1")] == "W_AttackRightLightStep"}
    check(ce == {113}, f"SwordArtsOneShotComboEnd: rolling R1 for 113 only {sorted(ce)}")
    check(all(R.route(STATE_FOLLOW[20], t)[("one", "r2")] == "W_AttackRightHeavy1Start" for t in range(400)),
          "SwordArtsOneShotComboEnd_2: R2 #1 for every type")
    check(target_slot(sw.atk, "W_AttackBothHeavy1Start", "both") == ("2h_r2_1", True)
          and target_slot(sw.atk, "W_AttackRightLightStep", "one") == ("roll_r1", False)
          and target_slot(sw.atk, "W_SwordArtsOneShotComboEnd", "one") is None,
          "target slots: R2 Start pays the release lead-in, LightStep is the rolling R1")

    # Sword of Night: Witching Hour Slash's opening hits f54, f60 (AtkParam 700000273/274, PvP poise
    # 7 x 10 x saRate 2.7 = 189 each, level 2 middle, atkBehaviorId 9) and f73 (700000275, 351,
    # level 3 large, atkBehaviorId 0); R1 / R2 open at f86. The first two leave DamageCount at 0
    # (`CalcDamageCount`'s env(334, 9) return), so a victim they break is held to f79 / f85 at the
    # first gate (middle, 25) and the f73 hit reaches him: a break there restarts the stagger at
    # large, escape 35 (DamageCount 1), and R1 #1 (first hit f13) lands at gap 26, R2 #1 (lead-in 7,
    # hit f8) at 28. True for every victim the third hit breaks: poise <= 351, and 378 < poise <= 729
    # (the f73 hit is the first to empty the pool). A victim of 351-378 is broken at f60 only, freed
    # at f85, before the f86 press. The tap 040001 likewise, over the victim ranges its own hits give.
    son = sw.skill_links("Sword of Night", "one")
    by = {(x["clip"], x["to"]): x for x in son}
    o1, o2 = by.get((40000, "r1_1")), by.get((40000, "r2_1"))
    check(o1 and (o1["gap"], o1["escape"], o1["press"], o1["damage_count"]) == (26.0, 35.0, 86.0, 1),
          f"Sword of Night opening -> R1 #1: gap 26 against 35 {o1}")
    check(o2 and (o2["gap"], o2["escape"]) == (28.0, 35.0), f"Sword of Night opening -> R2 #1: gap 28 {o2}")
    check(o1 and o1["poise"] == [[0.0, 351.0], [378.0, 729.0]],
          f"Sword of Night: true for victims of up to 351 and of 378-729 poise {o1 and o1['poise']}")
    if sw.model.poises:
        check(o1 and o1["stagger"] == 1.0, f"Sword of Night: every build of the RL window's pool {o1}")
    _, _, opening_hits = sw._clip(sw.ash.find_weapon("Sword of Night"), 5260, 40000)
    check(stagger_walk(opening_hits, 84.0, sw._react(), sw.raises) == (73.0, 108.0, 1),
          f"Sword of Night vs an 84-poise victim: held by each hit, the third restarts it to f108 {opening_hits}")
    check(stagger_walk(opening_hits, 84.0, sw._react()) is None,
          "the same victim with every hit counting: DamageCount 2 at f60 frees him at f70, before f73")
    t1 = by.get((40001, "r1_1"))
    check(t1 and (t1["gap"], t1["escape"], t1["poise"]) == (26.0, 35.0, [[0.0, 175.5], [189.0, 364.5]]),
          f"Sword of Night tap -> R1 #1: gap 26 {t1}")
    check(not any("ash" in x for x in son), "Sword of Night: a fixed skill, no ash on its lines")
    son_all = sw.skill_links("Sword of Night", "one", all_rows=True)
    rest = [x for x in son_all if x.get("verdict") not in (None, "true")]
    o1_rest = [x["poise"][0] for x in rest if (x["clip"], x["to"]) == (40000, "r1_1")]
    check(len(son_all) == len(son) + len(rest) and [351.0, 378.0] in o1_rest and [729.0, None] in o1_rest
          and all(x["verdict"] == sw.fa.judge(x["gap"], x["escape"]) for x in rest),
          f"Sword of Night with every row: opening -> R1 #1 is not true for 351-378 and above 729 {o1_rest}")
    son2 = {(x["clip"], x["to"]) for x in sw.skill_links("Sword of Night", "both")}
    check({(40000, "2h_r1_1"), (40000, "2h_r2_1")} <= son2, f"Sword of Night 2H: R1 and R2 #1 {sorted(son2)}")

    # Kick's hit is a TAE 304 literal behavior event, not an attack event: it still counts.
    uw = sw.ash.find_weapon("Unarmed")
    _, _, kick = sw._clip(uw, sw.ash.reg.weapon[uw]["swordArtsParamId"], 40000)
    check([h[0] for h in kick] == [17.1], f"Unarmed Kick: its one hit at real f17.1 {kick}")

    # Battle Axe 1H: charged R2 -> R1 #2 through SubStart, gap 33.9 against 35 (combo.Model).
    m = sw.model
    axe = m.reg.find_weapon("Battle Axe")
    ba = same_rows(m, axe, "one")
    b = next((x for x in ba if (x["from"], x["to"], x["poise_break"]) == ("r2_1c", "r1_2", True)), None)
    check(b and (b["gap"], b["escape"], b["kind"], b["via"], b["verdict"]) == (33.9, 35, "substart", "substart", "true"),
          f"Battle Axe charged R2 -> R1 #2 via SubStart {b}")
    b2 = next((x for x in same_rows(m, axe, "both") if x["from"] == "2h_r2_1c" and x["poise_break"]), None)
    check(b2 and (b2["to"], b2["gap"], b2["escape"]) == ("2h_r1_2", 32.9, 35),
          f"Battle Axe 2H: the two-handed slots and SubStart clips (032080..) {b2}")
    bi = next((x for x in ba if (x["from"], x["to"], x["poise_break"]) == ("r2_1c", "r1_2", False)), None)
    check(bi and bi["poise"][0] == b["poise"][1] and bi["poise"][1] is None and bi["verdict"] == "no"
          and (bi["escape"] or 0) == 0, f"the same link against a victim whose poise holds: not locked, no {bi}")

    # The chain rows are `combo.Model.link`'s walk; frame-advantage's own `combo` counts from the first
    # hit. On a one-hit opener they agree (2964 of 2965 links over every base weapon, 2026-12-02; the
    # one that differs, Ghiza's Wheel R2 #1 -> #2, is decided by a later hit of its R2 and is "no"
    # either way).
    for weapon, grip in (("Raptor Talons", "both"), ("Uchigatana", "one"), ("Uchigatana", "both")):
        wid = m.reg.find_weapon(weapon)
        fa_rows = {(c["from"], c["to"]): c for c in true_combos(weapon, grip, sw.adv.record(weapon, grip), True)}
        tab = {(r["from"], r["to"]): r for r in same_rows(m, wid, grip) if r["kind"] == "chain" and r["poise_break"]}
        diff = [(k, (c["gap"], c["escape"], c["verdict"]), tab.get(k) and (tab[k]["gap"], tab[k]["escape"], tab[k]["verdict"]))
                for k, c in fa_rows.items() if not tab.get(k)
                or (round(c["gap"], 1), c["escape"], c["verdict"]) != (tab[k]["gap"], tab[k]["escape"], tab[k]["verdict"])]
        check(fa_rows and not diff, f"{weapon} {grip}: table chain rows = frame-advantage's on a break {diff}")
    rt = next((r for r in same_rows(m, m.reg.find_weapon("Raptor Talons"), "both")
               if (r["from"], r["to"], r["poise_break"]) == ("2h_r2_1", "2h_r2_2", True)), None)
    check(rt and (rt["gap"], rt["escape"], rt["verdict"], rt["via"], rt["lead_in"] is not None)
          == (24.9, 25, "true", "r2", True), f"Raptor Talons 2H R2 #1 -> #2: true by 0.1 frame {rt}")
    # The ranking's view of the same rows (`er-builds-pvp.Mechanics.slots`): Uchigatana 2H R1 #1 -> #2,
    # gap 18 against a roll at 10, no on either side.
    uc = slot_combos(same_rows(m, m.reg.find_weapon("Uchigatana"), "both")).get("2h_r1_1") or []
    check(uc and (uc[0]["next"], uc[0]["via"], uc[0]["on_break"]["verdict"], uc[0]["on_break"]["gap"],
                  uc[0]["on_break"]["escape"], uc[0]["on_intact"]["verdict"]) == ("2h_r1_2", "r1", "no", 18.0, 10, "no"),
          f"slot_combos: Uchigatana 2H R1 #1 -> #2 {uc}")

    # Off-hand L1 rows (`cross`): Greatsword one-handed rolling R1 -> Battle Axe L1 #1 is true on a break
    # (er-mechanics-combo selftest 4), and the row names its off-hand.
    gs = m.reg.find_weapon("Greatsword")
    cr = cross_rows(m, gs, axe)
    roll = next((r for r in cr if (r["from"], r["to"], r["poise_break"]) == ("roll_r1", "left_1", True)), None)
    check(roll and (roll["kind"], roll["grip"], roll["offhand"], roll["offhand_id"], roll["verdict"], roll["via"])
          == ("cross", "one", "Battle Axe", axe, "true", "l1"), f"Greatsword rolling R1 -> Battle Axe L1 #1 {roll}")
    check(roll and roll["press"] == m.rows(gs)["roll_r1"]["l1_start"], "cross row: the L1 clip starts at the L1 window")
    check(all(set(TABLE_COLUMNS) <= set(x) for x in cr) and not any(
        r["from"].startswith("left") and r["to"].startswith("left") for r in cr),
          "cross rows carry every column, and L1 #n -> #n+1 is not repeated per right weapon")
    oh = offhand_rows(m, axe)
    check(oh and {r["grip"] for r in oh} == {"left"} and {(r["from"], r["to"]) for r in oh} >= {("left_1", "left_2")},
          f"Battle Axe's own L1 #1 -> #2 rows, once, as a left weapon {[(r['from'], r['to']) for r in oh][:4]}")
    dag = m.reg.find_weapon("Dagger")
    check(m.left_mode(dag, dag) == "dual" and cross_rows(m, dag, dag) == [],
          "two daggers powerstance: L1 is the paired attack, no cross row")

    # An ash-capable weapon whose default skill is Stamp (Upward Cut), type 6: its opening's R1 is
    # aimed at R1 #2 (the presses, whatever the verdict), and its lines carry the ash.
    t = sw.ash
    stamp = sorted(t.reg.weapon_names[w] for w, r in t.reg.weapon.items()
                   if r.get("gemMountType") == 2 and r.get("swordArtsParamId") in t.arts
                   and t.arts[r["swordArtsParamId"]]["swordArtsTypeNew"] == 6 and t.reg.weapon_names.get(w)
                   and w % 10000 == 0)
    check(stamp, f"a weapon with Stamp (Upward Cut) by default {stamp[:3]}")
    if stamp:
        wid = t.find_weapon(stamp[0])
        sid = t.reg.weapon[wid]["swordArtsParamId"]
        prof = sw.AS.skill_profile(t, sid, wid, 0, "one")
        events, to_real, _ = sw._clip(wid, sid, sw.AS.main_anim(prof))
        pr = sw.presses(events, to_real, STATE_OPENING, 6, t.reg.weapon[wid]["weaponWeightRate"], "one")
        r1 = {ev for (b, ev) in pr if b == "r1"}
        check("W_AttackRightLight2" in r1 and "W_AttackRightLight1" not in r1,
              f"{stamp[0]}: Stamp's R1 plays R1 #2 {sorted(pr.items())}")
        lines = sw.skill_links(stamp[0], "one")
        check(all(x.get("ash") == x["skill"] for x in lines), f"{stamp[0]}: every skill line names its ash {lines}")
        check(not any(x["clip"] == prof["opening"] and x["to"] == "r1_1" for x in lines),
              f"{stamp[0]}: no opening line into R1 #1")
    # A skill that never reaches a true verdict: Reduvia's Blood Blade (a level-1 stagger, escape 10).
    check(sw.skill_links("Reduvia", "one") == [], "Reduvia: Reduvia Blood Blade into R1 / R2 is no true combo")

    # hold_walk: stagger_walk hit for hit while every link holds, and past an escape it goes on.
    for pz in (200.0, 50.0):
        w = hold_walk(three, pz, toy)
        check(w[-1]["state"][:3] == stagger_walk(three, pz, toy), f"hold_walk = stagger_walk while held (poise {pz})")
    w = hold_walk([(0.0, 1, 50.0), (10.0, 1, 50.0)], 50.0, toy)
    check(link_side(w, 1)[:3] == (10.0, 10.0, "tie") and w[1]["state"] == (10.0, 20.0, 1, 1),
          f"hold_walk: a hit on the escape frame is a tie, and he is held again from it {w}")
    check(link_side(hold_walk([(0.0, 1, 10.0), (5.0, 1, 10.0)], 50.0, toy), 1)[2] == "no",
          "hold_walk: a hit that breaks nothing locks nothing")

    # Heavy-special R2 routes, read out of each state's AttackCommonFunction call (dec.lua 8544-8575,
    # 9079-9102): R1 goes straight to R1 #1, not through SubStart, and R2 to the next R2 Start.
    r = R.route("AttackRightHeavySpecial1End_onUpdate", None, frozenset(), ATTACK_COMMON)
    check(r and (r[("one", "r1")], r[("one", "r2")]) == ("W_AttackRightLight1", "W_AttackRightHeavy2Start"),
          f"AttackRightHeavySpecial1End: R1 #1 and R2 #2 Start {r}")
    r = R.route("AttackBothHeavySpecial1End_onUpdate", None, frozenset(), ATTACK_COMMON)
    check(r and (r[("both", "r1")], r[("both", "r2")]) == ("W_AttackBothLight1", "W_AttackBothHeavy2Start"),
          f"AttackBothHeavySpecial1End: 2H R1 #1 and 2H R2 #2 Start {r}")
    r = R.route("AttackRightHeavySpecial2End_onUpdate", None, frozenset(), ATTACK_COMMON)
    check(r and r[("one", "r2")] == "W_AttackRightHeavy1Start", f"AttackRightHeavySpecial2End: R2 goes back to #1 {r}")

    # Blood Pata with Barbaric Roar (type 0), the user's question of 2026-12-02. One-handed R2 #1 hits
    # at f15 / f27 / f43 from the press (AtkParam 302122953 small, atkBehaviorId 9; 954 and 955
    # middle), 110 / 110 / 165 PvP poise (5 / 5 / 7.5 x 10 x saRate 2.2).
    types = sw.special_types("Blood Pata", "one")
    check({k: [s[0] for s in v] for k, v in types.items()} == {0: ["Barbaric Roar"], 1: ["War Cry"]},
          f"Blood Pata 1H: Barbaric Roar swaps type 0, War Cry type 1 {types}")
    check("Braggart's Roar" in [s[0] for s in sw.special_types("Blood Pata", "both").get(1, [])],
          "Blood Pata 2H: Braggart's Roar swaps the two-handed R2 (1861)")
    rows = sw.special_rows("Blood Pata", "one", 0, types[0], all_rows=True)

    def get(string, frm, to, pz):
        return next((x for x in rows if x["string"] == string and x["from"] == frm and x["to"] == to
                     and x["poise"][0] < pz and (x["poise"][1] is None or pz <= x["poise"][1])), None)
    a = get("R2 #1", "R2 #1 hit 1", "R2 #1 hit 2", 84)
    check(a and (a["gap"], a["escape"], a["verdict"]) == (12.0, 10.0, "no"),
          f"roar R2 #1 hit 1 -> 2: gap 12 against a small stagger's 10, not true {a}")
    b = get("R2 #1", "R2 #1 hit 2", "R2 #1 hit 3", 84)
    check(b and (b["gap"], b["escape"], b["verdict"], b["poise"], b["robust"]) == (16.0, 25.0, "true", [0.0, 220.0], True),
          f"roar R2 #1 hit 2 -> 3: true for victims up to 220 poise {b}")
    c = get("R2 #1 > R2 #2", "R2 #1 hit 3", "R2 #2 hit 1", 84)
    check(c and (c["gap"], c["escape"], c["verdict"], c["damage_count"]) == (32.0, 10.0, "no", 2),
          f"roar R2 #1 -> R2 #2: hit 3 is the third stagger (DamageCount 2), escape 10 {c}")
    check(c and c["cite"]["hks_route"][-1] == ("ExecAttack", "r2", "W_AttackRightHeavySpecial2Start"),
          f"roar R2 #1 -> R2 #2 goes through ExecAttack's swap {c and c['cite']}")
    d = get("R2 #1 > R1 #1", "R2 #1 hit 3", "R1 #1 hit 1", 84)
    check(d and d["verdict"] == "no" and d["buff"]["skills"] == ["Barbaric Roar"] and d["kind"] == "special_r2",
          f"roar R2 #1 -> R1 #1 (direct): not true, and the row names its buff {d}")
    check(all(set(TABLE_COLUMNS) <= set(x) for x in rows), "every special row has every table column")
    # R1 into the swapped-in R2 #1: R1 #1 hands `W_AttackRightHeavy1SubStart` (dec.lua 8299), which the
    # buff makes `HeavySpecial1SubStart`, so its clip plays before R2 #1's Start; R1 #2 hands
    # `Heavy1Start` (8311 / 8314), straight into `HeavySpecial1Start`.
    e = get("R1 #1 > R2 #1", "R1 #1 hit 1", "R2 #1 hit 1", 84)
    route = e and e["cite"]["hks_route"]
    check(e and route[1] == ("ExecAttack", "r2", "W_AttackRightHeavySpecial1SubStart") and route[2][0] == "SubStart"
          and e["verdict"] == "no", f"roar: R1 #1 -> R2 #1 through HeavySpecial1SubStart, not true {e}")
    e2 = get("R1 #2 > R2 #1", "R1 #2 hit 1", "R2 #1 hit 1", 50)
    check(e2 and e2["cite"]["hks_route"] == [("AttackRightLight2", "r2", "W_AttackRightHeavy1Start"),
                                             ("ExecAttack", "r2", "W_AttackRightHeavySpecial1Start")],
          f"roar: R1 #2 -> R2 #1 straight into HeavySpecial1Start {e2 and e2['cite']}")
    sub = sw.fa.special_substart(m.reg, m.reg.find_weapon("Blood Pata"), 0, "one")
    check(sub and sub["lead"] > 0 and e and e2 and e["gap"] - e2["gap"] != 0,
          f"the HeavySpecial1SubStart clip's lead {sub}")
    # The plain chain row of the old sweep keeps its keys and gains the table's columns.
    fin = finish(sw, got[0]) if got else None
    check(fin and (fin["verdict"], fin["buff"], fin["prior_hits"], fin["poise"][0]) == ("true", None, "one hit", 0.0)
          and set(TABLE_COLUMNS) <= set(fin), f"finish: Raptor Talons' chain row with every column {fin}")
    return 0 if ok else 1


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("weapons", type=Path, nargs="?")
    ap.add_argument("--jobs", type=int, default=4,
                    help="--full: worker processes (each loads the models once); a WEAPONS.txt sweep runs here")
    ap.add_argument("--no-skills", action="store_true", help="leave out the skill links (no ash tables)")
    ap.add_argument("--buffs", action="store_true",
                    help="add the links of the R2 a heavy-special buff (Barbaric Roar, War Cry, ...) swaps in, "
                         "for every such skill the weapon can mount")
    ap.add_argument("--all", action="store_true",
                    help="write every judged link, not only the true and tie ones (each row carries its verdict)")
    ap.add_argument("--table", metavar="WEAPON",
                    help="print the table for one weapon (name with affinity, e.g. 'Blood Pata') instead of a sweep")
    ap.add_argument("--buff", metavar="SKILL", help="with --table: only that skill's swapped-in R2 links")
    ap.add_argument("--grip", choices=("one", "both"), help="with --table: one grip (default both grips)")
    ap.add_argument("--json", action="store_true", help="with --table: JSON lines instead of the text table")
    ap.add_argument("--full", metavar="DIR", type=Path,
                    help="the whole table: every weapon (`all_weapons`), both grips, its cross rows with every "
                         "off-hand left weapon, one gzipped JSON-lines file per weapon in DIR; resumes from the "
                         "files already there (--buffs and --all as given)")
    ap.add_argument("--no-offhand", action="store_true", help="with --full: leave out the cross rows")
    ap.add_argument("--affinities", action="store_true",
                    help="with --full: every named affinity variant too (its cross rows left out)")
    ap.add_argument("--min-free-gib", type=float, default=FULL_MIN_FREE_GIB,
                    help="with --full: a worker waits before a weapon while less memory than this is available")
    ap.add_argument("--only", help="with --full: comma-separated weapon names (a timing sample)")
    ap.add_argument("--coverage", metavar="DIR", type=Path, help="counts over a --full directory")
    ap.add_argument("--check-judge", metavar="PATH", type=Path,
                    help="FA.judge_index against FA.judge on every row of a table file or --full directory")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if a.check_judge:
        return check_judge(a.check_judge)
    if a.coverage:
        return coverage(a.coverage)
    if a.full:
        return full_run(a.full, a.buffs, a.all, not a.no_offhand, a.jobs, a.min_free_gib, a.only, a.affinities)
    if a.table:
        return print_table(Sweep(), a.table, [a.grip] if a.grip else ["one", "both"], a.buff, a.all, a.json)
    if a.weapons is None:
        ap.error("WEAPONS.txt is required")
    names = [w.strip() for w in a.weapons.read_text().replace(",", "\n").splitlines() if w.strip()]
    jobs = [(w, g) for w in names for g in ("one", "both")]
    # The weapon-grips done, `  i/N weapon grips` on stderr (`er-mechanics-progress.Count`): the
    # combos on stdout are a few lines for the whole sweep, so they say nothing of how far it is.
    progress = _load("er_mechanics_progress", "er-mechanics-progress.py")
    sweep = Sweep()
    tick = progress.Count(len(jobs), "weapon grips")
    for weapon, grip in jobs:
        for r in sweep.table(weapon, grip, not a.no_skills, a.buffs, a.all):
            print(json.dumps(r), flush=True)
        tick()
    return 0


# ----------------------------------------------------------------------------- the full table
#
# `--full DIR` writes every weapon's rows (`Sweep.weapon_table`) to DIR/w<id>.jsonl.gz, one file per
# weapon, renamed into place only once complete, with its log (rows, true rows, seconds, anything
# the producer printed) beside it. A restart skips the weapons whose file is there, so a run that
# is stopped loses at most the weapons in flight (AGENTS.md, long runs). DIR/meta.json holds the
# source stamp and flags: a DIR of other sources or flags is refused rather than mixed.

#: The scripts the rows come from (`er_source_stamp.sources_sha256`, comments left out).
TABLE_SOURCES = ("er-mechanics-true-combo-sweep.py", "er-mechanics-combo.py", "er-mechanics-frame-advantage.py",
                 "er-mechanics-attacks.py", "er-mechanics-ashes.py", "er-hks-disasm.py",
                 "er-behbnd-cmsg-fallbacks.py", "er-param-read.py", "er-mechanics-powerstance-guard.py")
#: A worker waits before its next weapon while less memory than this is available, and goes on once
#: it is back (the run pauses for the user's own programs instead of being killed by them).
FULL_MIN_FREE_GIB = 4.0
FULL_WAIT_S = 30
_WORKER = {}


def table_stamp():
    sys.path.insert(0, str(HERE))
    import er_source_stamp
    return er_source_stamp.sources_sha256([HERE / n for n in TABLE_SOURCES])[:16]


def mem_available_gib():
    try:
        with open("/proc/meminfo") as fh:
            for line in fh:
                if line.startswith("MemAvailable:"):
                    return int(line.split()[1]) / 2 ** 20
    except OSError:
        pass
    return None


def _worker_init(buffs, all_rows, offhand, min_free):
    _WORKER.update(sweep=Sweep(), buffs=buffs, all_rows=all_rows, offhand=offhand, min_free=min_free)


def _worker_run(job):
    """One weapon of `full_run`: its rows written to DIR/w<id>.jsonl.gz, its log beside it."""
    import contextlib
    import gzip
    import io
    import time
    wid, out = job
    out, w = Path(out), _WORKER
    waited = 0.0
    while (mem_available_gib() or w["min_free"]) < w["min_free"]:
        time.sleep(FULL_WAIT_S)
        waited += FULL_WAIT_S
    t0 = time.time()
    err = io.StringIO()
    failed = None
    with contextlib.redirect_stderr(err):
        try:
            # An affinity variant's cross rows are left out: its clips are the base weapon's, so
            # they would repeat the base's rows with other poise columns, for every left weapon.
            rows = w["sweep"].weapon_table(wid, True, w["buffs"], w["all_rows"], w["offhand"] and not wid % 10000)
        except Exception as e:  # noted in the log, and the weapon counts as done
            rows, failed = [], repr(e)
    path = out / f"w{wid}.jsonl.gz"
    tmp = out / f"w{wid}.tmp"
    with gzip.open(tmp, "wt", compresslevel=6) as fh:
        for r in rows:
            fh.write(json.dumps(r, default=str) + "\n")
    log = {"weapon_id": wid, "weapon": w["sweep"].model.reg.weapon_names.get(wid), "rows": len(rows),
           "true": sum(r["verdict"] == "true" for r in rows), "seconds": round(time.time() - t0, 1),
           "waited_s": waited, "failed": failed, "stderr": err.getvalue()}
    (out / f"w{wid}.log.json").write_text(json.dumps(log))
    tmp.replace(path)
    return log


def full_run(out, buffs, all_rows, offhand, jobs, min_free, only=None, affinities=False):
    """`--full`: every weapon of `all_weapons` through `Sweep.weapon_table` in `jobs` worker
    processes, resuming from DIR (section comment above)."""
    import multiprocessing as mp
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    reg = _fa().ATTACKS.Regulation(None)
    wids = all_weapons(reg, affinities)
    if only:
        names = {n.strip().lower() for n in only.split(",") if n.strip()}
        wids = [w for w in wids if reg.weapon_names[w].lower() in names]
    meta = {"stamp": table_stamp(), "buffs": buffs, "all": all_rows, "offhand": offhand, "affinities": affinities}
    mpath = out / "meta.json"
    if mpath.exists():
        old = json.loads(mpath.read_text())
        if {k: old.get(k) for k in meta} != meta:
            raise SystemExit(f"{out} holds a run of other sources or flags ({ {k: old.get(k) for k in meta} } "
                             f"against {meta}); give another DIR")
        wids = old.get("weapons") or wids
    else:
        mpath.write_text(json.dumps({**meta, "weapons": wids}))
    todo = [w for w in wids if not (out / f"w{w}.jsonl.gz").exists()]
    print(f"{len(wids)} weapons, {len(wids) - len(todo)} done, {len(todo)} to go, {jobs} workers", flush=True)
    if not todo:
        return 0
    progress = _load("er_mechanics_progress", "er-mechanics-progress.py")
    tick = progress.Count(len(todo), "weapons")
    ctx = mp.get_context("spawn")
    with ctx.Pool(max(1, jobs), initializer=_worker_init, initargs=(buffs, all_rows, offhand, min_free)) as pool:
        for log in pool.imap_unordered(_worker_run, [(w, str(out)) for w in todo]):
            print(f"{log['weapon']} ({log['weapon_id']}): {log['rows']} rows, {log['true']} true, "
                  f"{log['seconds']} s" + (f", waited {log['waited_s']} s for memory" if log["waited_s"] else "")
                  + (f", FAILED {log['failed']}" if log["failed"] else ""), flush=True)
            tick()
    return 0


def coverage(d):
    """`--coverage`: counts over a `--full` directory, and what it leaves out."""
    import collections
    import gzip
    d = Path(d)
    meta = json.loads((d / "meta.json").read_text())
    wids = meta.get("weapons") or []
    done = [w for w in wids if (d / f"w{w}.jsonl.gz").exists()]
    rows = true = tie = 0
    kinds, kinds_true = collections.Counter(), collections.Counter()
    grips, with_rows, with_true = set(), set(), set()
    buffs, types, pairs, pairs_true, lefts, buff_grips = set(), set(), set(), set(), set(), set()
    for w in done:
        with gzip.open(d / f"w{w}.jsonl.gz", "rt") as fh:
            for line in fh:
                r = json.loads(line)
                rows += 1
                kinds[r["kind"]] += 1
                with_rows.add(w)
                grips.add((w, r["grip"]))
                t = r["verdict"] == "true"
                true += t
                tie += r["verdict"] == "tie"
                if t:
                    kinds_true[r["kind"]] += 1
                    with_true.add(w)
                if r.get("buff"):
                    buffs.update(r["buff"].get("skills") or [])
                    types.add((r["grip"], r["buff"].get("heavy_special_type")))
                    buff_grips.add((w, r["grip"], r["buff"].get("heavy_special_type")))
                if r["kind"] == "cross":
                    if r["grip"] == "left":
                        lefts.add(w)
                    else:
                        pairs.add((w, r["offhand_id"]))
                        if t:
                            pairs_true.add((w, r["offhand_id"]))
    logs = [json.loads((d / f"w{w}.log.json").read_text()) for w in done if (d / f"w{w}.log.json").exists()]
    notes = collections.Counter()
    for lg in logs:
        for line in (lg.get("stderr") or "").splitlines():
            notes[re.sub(r"^.*?\): ", "", line)[:90]] += 1
    names = {lg["weapon_id"]: lg["weapon"] for lg in logs}
    out = {"stamp": meta["stamp"], "flags": {k: meta.get(k) for k in ("buffs", "all", "offhand", "affinities")},
           "weapons": len(wids), "base_weapons": sum(not w % 10000 for w in wids),
           "affinity_variants": sum(bool(w % 10000) for w in wids), "weapons_done": len(done),
           "weapons_with_rows": len(with_rows), "base_weapons_with_rows": sum(not w % 10000 for w in with_rows),
           "weapons_with_a_true_row": len(with_true), "weapon_grips_with_rows": len(grips),
           "buff_skills": len(buffs), "buff_skill_names": sorted(buffs),
           "heavy_special_types_by_grip": sorted(types, key=str),
           "weapon_grip_heavy_special_types": len(buff_grips),
           "offhand_pairs": len(pairs), "offhand_pairs_with_a_true_row": len(pairs_true),
           "offhand_left_weapons": len(lefts), "rows": rows, "true_rows": true, "tie_rows": tie,
           "rows_by_kind": dict(kinds), "true_rows_by_kind": dict(kinds_true),
           "failed": [(lg["weapon"], lg["failed"]) for lg in logs if lg.get("failed")],
           "weapons_without_rows": sorted(names.get(w, w) for w in done if w not in with_rows),
           "producer_notes": notes.most_common(25),
           "seconds": round(sum(lg["seconds"] for lg in logs), 1)}
    print(json.dumps(out, indent=1, default=str))
    return 0


def hit_facts(sweep, rows):
    """{atk row: (dmgLevel, reaction level on a break, raises DamageCount, PvP poise, hitstop frames)}
    for every AtkParam row the table rows cite."""
    m, fa = sweep.model, sweep.fa
    ids = set()
    for r in rows:
        ids |= {v for k, v in (r.get("cite") or {}).items() if k.endswith("atk_row") and v}
    out = {}
    for i in sorted(ids):
        atk = m.fa.atk.get(i) or {}
        fr = m.fa.final_rate.get(atk.get("finalDamageRateId", -1), {})
        out[i] = {"dmgLevel": atk.get("dmgLevel"), "on_break": fa.reaction_level(m.fa, i, True),
                  "raises_damage_count": fa.raises_damage_count(m.fa, i), "saRate": fr.get("saRate"),
                  "hitstop": round(m.push.get(i, (0.0, 0.0))[1] * TAE_FPS, 1)}
    return out


def print_table(sweep, weapon, grips, buff=None, all_rows=False, as_json=False):
    """The table of one weapon: its plain links and, per heavy-special type a mountable skill grants
    (or only `buff`'s), the swapped-in R2 links."""
    rows = []
    for grip in grips:
        if buff is None:
            rows += sweep.table(weapon, grip, True, True, all_rows)
            continue
        types = sweep.special_types(weapon, grip)
        for kind, skills in sorted(types.items()):
            if any(s[0].lower() == buff.lower() for s in skills):
                rows += sweep.special_rows(weapon, grip, kind, [s for s in skills if s[0].lower() == buff.lower()],
                                           all_rows)
        if not any(r["grip"] == grip for r in rows):
            print(f"{weapon} ({grip}): {buff} swaps no R2 here (mountable heavy-special skills: "
                  f"{ {k: [s[0] for s in v] for k, v in types.items()} })", file=sys.stderr)
    if as_json:
        for r in rows:
            print(json.dumps(r, default=str))
        return 0
    poises = sorted(sweep.model.poises)
    if poises:
        print(f"defender pool (RL 140-160 PvP corpus, {len(poises)} builds): menu poise "
              f"{poises[0]:g} to {poises[-1]:g}, median {poises[len(poises) // 2]:g}")
    facts = hit_facts(sweep, rows)
    print("\nhits (AtkParam row: dmgLevel / reaction on a break / adds to DamageCount / saRate / hitstop frames)")
    for i, f in facts.items():
        print(f"  {i}: {f['dmgLevel']} / {f['on_break']} / {f['raises_damage_count']} / {f['saRate']} / {f['hitstop']}")
    cur = None
    for r in rows:
        head = (r["grip"], r["kind"], r.get("string"))
        if head != cur:
            cur = head
            b = r.get("buff") or {}
            print(f"\n{weapon} {'2H' if r['grip'] == 'both' else '1H'} {r['kind']}"
                  + (f" [{', '.join(b.get('skills', []))} on: {r.get('moveset')}]" if b else "")
                  + (f"  string {r['string']}" if r.get("string") else ""))
        lo, hi = (r.get("poise") or [None, None])
        pz = f"poise {lo:g}-{'' if hi is None else f'{hi:g}'}" if lo is not None else ""
        print(f"  {r['from']} -> {r['to']}: gap {r['gap']} (+{r.get('hitstop')} hitstop) vs escape {r['escape']}"
              f" -> {r['verdict']}{' robust' if r.get('robust') else ''}  {pz}"
              + (f" stagger {r['stagger']}" if r.get("stagger") is not None else "")
              + (f"  decided by {r['deciding']} (DamageCount {r['damage_count']})" if r.get("deciding") else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
