#!/usr/bin/env python3
"""List every measured true combo over a set of weapons, one JSON line per combo.

The output is the `--combos` input of `er-mechanics-class-roles.py`. Each line is
{weapon, grip, from, to, gap, escape, kind, ...}; `kind` says which model measured it:

- `chain`: `er-mechanics-frame-advantage.py`'s `--json` record (`record`) for each weapon in both
  grips, the slot pairs whose `on_break.verdict` is "true": R1 #n -> #n+1 and R2 #1 -> #2 with its
  release lead-in (frame-advantage.md section 5). The first hit is taken to break poise.
- `substart`: `er-mechanics-combo.Model.same_links`, the follow-ups that pass through a SubStart
  clip (the R2s and movement attacks -> R1 #2, `substart_lead`) or come straight off a jump R1, in
  both grips, true on a break of their first hit. frame-advantage does not model these.
- `skill`: the weapon's own skill into the attack the behavior script plays out of it (`skill_links`,
  section "Skill links" below). Lines from a weapon that accepts ashes (`gemMountType` 2) carry
  `ash`: the link holds only while the default ash is mounted, a choice of the player's, so
  class-roles does not turn it into a weapon bonus.

    python3 scripts/er-mechanics-true-combo-sweep.py WEAPONS.txt > combos.jsonl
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


def true_combos(weapon, grip, records):
    """The `chain` lines of a frame-advantage record."""
    out = []
    for rec in records:
        for slot in rec.get("slots", []):
            for c in slot.get("combos") or []:
                ob = c.get("on_break") or {}
                if ob.get("verdict") == "true":
                    out.append({"weapon": weapon, "grip": grip, "from": slot.get("slot"),
                                "to": c.get("next"), "gap": ob.get("gap"), "escape": ob.get("escape"),
                                "kind": "chain"})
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

    def args(self, state, arts_type, active=frozenset()):
        """The argument list of the `ArtsCommonFunction` call `state` reaches, or None."""
        key = (state, arts_type, frozenset(active))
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
                if fn == ("g", ARTS_COMMON):
                    out = argv
                    break
                regs[a] = ((argv[1] in active) if fn == ("g", "env") and argv and argv[0] == ENV_HAS_SPEFFECT
                           and len(argv) > 1 else _UNKNOWN)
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

    def route(self, state, arts_type, active=frozenset()):
        """{(grip, button): behavior event} for the right hand's R1 / R2, or None."""
        argv = self.args(state, arts_type, active)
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


def verdict(follow_t, state):
    if state is None:
        return "no"
    return "true" if follow_t < state[1] else ("tie" if follow_t == state[1] else "no")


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

    # -- chain and substart ----------------------------------------------------------------
    def chain(self, weapon, grip):
        try:
            return true_combos(weapon, grip, self.adv.record(weapon, grip))
        except Exception as e:  # a weapon frame-advantage cannot read
            print(f"{weapon} ({grip}): no frame-advantage output ({e!r})", file=sys.stderr)
            return []

    def substart(self, weapon, grip, chain_pairs):
        """`Model.same_links` lines frame-advantage does not already give, true on a break."""
        wid = self.model.reg.find_weapon(weapon)
        out = []
        for lk in self.model.same_links(wid, grip):
            ob = lk["on_break"]
            if (lk["first"], lk["next"]) in chain_pairs or ob.get("verdict") != "true":
                continue
            out.append({"weapon": weapon, "grip": grip, "from": lk["first"], "to": lk["next"],
                        "gap": lk["gap"], "escape": ob["escape"], "kind": "substart", "via": lk["via"],
                        "robust": ob.get("robust"), "stagger": lk.get("stagger")})
        return out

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

    def skill_links(self, weapon, grip):
        """The `skill` lines of `weapon`'s own skill in `grip` (module docstring)."""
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


def combos(sweep, job, skills=True):
    weapon, grip = job
    out = sweep.chain(weapon, grip)
    pairs = {(c["from"], c["to"]) for c in out}
    try:
        out += sweep.substart(weapon, grip, pairs)
    except Exception as e:
        print(f"{weapon} ({grip}): no SubStart links ({e!r})", file=sys.stderr)
    if skills:
        try:
            out += sweep.skill_links(weapon, grip)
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
    son2 = {(x["clip"], x["to"]) for x in sw.skill_links("Sword of Night", "both")}
    check({(40000, "2h_r1_1"), (40000, "2h_r2_1")} <= son2, f"Sword of Night 2H: R1 and R2 #1 {sorted(son2)}")

    # Kick's hit is a TAE 304 literal behavior event, not an attack event: it still counts.
    uw = sw.ash.find_weapon("Unarmed")
    _, _, kick = sw._clip(uw, sw.ash.reg.weapon[uw]["swordArtsParamId"], 40000)
    check([h[0] for h in kick] == [17.1], f"Unarmed Kick: its one hit at real f17.1 {kick}")

    # Battle Axe 1H: charged R2 -> R1 #2 through SubStart, gap 33.9 against 35 (combo.Model).
    ba = sw.substart("Battle Axe", "one", set())
    b = next((x for x in ba if (x["from"], x["to"]) == ("r2_1c", "r1_2")), None)
    check(b and (b["gap"], b["escape"]) == (33.9, 35), f"Battle Axe charged R2 -> R1 #2 via SubStart {b}")
    b2 = next((x for x in sw.substart("Battle Axe", "both", set()) if x["from"] == "2h_r2_1c"), None)
    check(b2 and (b2["to"], b2["gap"], b2["escape"]) == ("2h_r1_2", 32.9, 35),
          f"Battle Axe 2H: the two-handed slots and SubStart clips (032080..) {b2}")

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
    return 0 if ok else 1


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("weapons", type=Path, nargs="?")
    ap.add_argument("--jobs", type=int, default=8, help="ignored: the sweep runs in this process")
    ap.add_argument("--no-skills", action="store_true", help="leave out the skill links (no ash tables)")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if a.weapons is None:
        ap.error("WEAPONS.txt is required")
    names = [w.strip() for w in a.weapons.read_text().replace(",", "\n").splitlines() if w.strip()]
    jobs = [(w, g) for w in names for g in ("one", "both")]
    # The weapon-grips done, `  i/N weapon grips` on stderr (`er-mechanics-progress.Count`): the
    # combos on stdout are a few lines for the whole sweep, so they say nothing of how far it is.
    progress = _load("er_mechanics_progress", "er-mechanics-progress.py")
    sweep = Sweep()
    tick = progress.Count(len(jobs), "weapon grips")
    for job in jobs:
        for r in combos(sweep, job, not a.no_skills):
            print(json.dumps(r), flush=True)
        tick()
    return 0


if __name__ == "__main__":
    sys.exit(main())
