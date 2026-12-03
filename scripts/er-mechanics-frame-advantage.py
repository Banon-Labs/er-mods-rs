#!/usr/bin/env python3
"""Frame advantage, hitstun and true combos for player-vs-player hits.

Write-up: `docs/er-mechanics/frame-advantage.md`. Labels follow `docs/er-mechanics/*.md`:
`VERIFIED` = regulation value or code read out of the 2.7.2.0 executable (addresses below,
VAs in `eldenring-deobf-1.17.2.bin`),
`TAE` = decoded TimeAct or behavior-graph data, `COMMUNITY` = the curated decompile of
`c0000.hks` (ER 1.08.1, ividyon/EldenRingHKS via Smithbox) or another outside source,
`INFERRED` = consistent with the data but the consumer was not traced.

Which reaction a player defender plays (`VERIFIED`):

    HitChr 0x140444bd0: level = ChrIns::GetDamageLevel 0x1406914d0
        = AtkParam.dmgLevel, or remap(AtkParam.dmgLevel_vsPlayer) when that is nonzero
    ApplyDamage 0x140449e10: poise damage is applied first (FUN_140487230), then the reaction
        is written by FUN_140446160 -> actionFlag->damageLevel = FUN_140691550(level):
      poise holds (toughness slot 6 0x1404871e0: max > 0 and current > 0)
          -> v = SpEffectParam[ToughnessParam[row].spEffectId].dmgLv_*[level]   (row +0x148)
      poise broken
          -> v = category-1001 SpEffect override, 0 when there is none
      level = REMAP[v] if 0 < v < 13 else level            (FUN_140d25cc0, table 0x142bb5028)

ToughnessParam row 0 (no hyperarmor) and every weapon hyperarmor row name SpEffect 6352, which
maps small, middle, large, push and minimum to 0: with poise intact those hits leave only the
additive flinch. The HKS (`COMMUNITY`) plays `ExecAddDamage` for level 0 on an additive layer
and returns without changing state, so the defender is not interrupted. A broken poise refills
to max two toughness updates later (0x140487490, `field_0x2a` -> `field_0x2b`).

When the defender can act again (`TAE` windows, `COMMUNITY` gates): R1/R2/guard/move use the
same JumpTable input and cancel pairs as `er-mechanics-attacks.py`. Rolling out of small,
middle, large, push and minimum also needs `GetEventEzStateFlag(n)` (TAE event 227), with n
chosen by the HKS `DamageCount` of consecutive staggers: 1 -> flag 2, 2 -> 3, 3 -> 4, 4+ -> 5
(`ExecEvasion`, `VERIFIED` in the installed 1.17.2 bytecode: `DamageCount <= 1` takes flag 2, so a
count of 0 gates as 1).

A hit does not always raise `DamageCount` (`VERIFIED`, installed 1.17.2 `c0000.hks`,
`CalcDamageCount` instrs 5-20, src 4495-4497): when `env(334, 9)` is true the function sets
`UseChainRecover = 1` and returns, and only otherwise adds one (instrs 21-34). `env(334, n)` is
true when the received hit's AtkParam `atkBehaviorId` (+0x82) or `atkBehaviorId_2` (+0x194) is n
(HksEnv case 0x44, handler 0x140411c87, comparing `actionFlag+0x24` / `+0x25`, written at
0x140446285). `raises_damage_count` applies it; 1731 AtkParam_Pc rows carry 9 in the first field
and 13 in the second on regulation 1.17.3.

Usage:

    python3 scripts/er-mechanics-frame-advantage.py                 # the default weapon set
    python3 scripts/er-mechanics-frame-advantage.py Uchigatana --grip both
    python3 scripts/er-mechanics-frame-advantage.py --reactions
    python3 scripts/er-mechanics-frame-advantage.py Greatsword --grip both --json
    python3 scripts/er-mechanics-frame-advantage.py --selftest
"""
import argparse
import importlib.util
import json
import os
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)


def _load(name, filename):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


ATTACKS = _load('er_mechanics_attacks', 'er-mechanics-attacks.py')
TAE_SCAN = _load('er_tae_event_scan', 'er-tae-event-scan.py')
PR = ATTACKS.PR
FPS = ATTACKS.TAE_FPS

#: Installed compiled `c0000.hks` (the 1.17.2 extract, sha256 bb8e5e9d...; the July
#: `LOOK_HERE_ALL_ASSETS_20260713` copy is an older build), read by the selftest for the names
#: the 1.08.1 decompile relies on and for `CalcDamageCount`'s `env(334, 9)` bypass.
INSTALLED_HKS = os.environ.get(
    'ER_PLAYER_HKS',
    os.path.expanduser('~/er-extract/1172-20261021/action/script/c0000.hks'))

# 2.7.2.0 addresses in `eldenring-deobf-1.17.2.bin`. Names come from the named 1.16.2 Ghidra
# dump on :8765; each function here decodes to the same instructions as its 1.16.2 namesake
# (1.16.2 0x1406901d0, 0x140690250, 0x140445b20, 0x140486ba0, 0x1404878c0, 0x140486bf0,
# 0x140486e50), and the vtable is the one `.rdata` table holding slots 6 and 9 below.
GET_DAMAGE_LEVEL = 0x1406914d0       # CS::ChrIns::GetDamageLevel
REACTION_LEVEL = 0x140691550         # FUN_140691550, poise-dependent remap
REACTION_WRITER = 0x140446160        # writes actionFlag->damageLevel (+0x1c)
TOUGHNESS_HOLDS = 0x1404871e0        # toughness vtable slot 6
TOUGHNESS_SPEFFECT = 0x140487f00     # player toughness vtable slot 9
TOUGHNESS_DAMAGE = 0x140487230       # subtracts poise, sets the broken flags
TOUGHNESS_UPDATE = 0x140487490       # refill after a break
PLAYER_TOUGHNESS_VTABLE = 0x142a40f30
#: `FUN_140d25cc0`: SpEffect dmgLv_* value -> damage level. 0 means keep the level.
REMAP_TABLE_VA = 0x142bb5028
REMAP = (0, 0, 8, 1, 2, 3, 7, 4, 6, 9, 5, 10, 11)
#: Slot 9 fallback when the ToughnessParam row is missing: SpEffect base id and the
#: `toughnessDurablityUnk` thresholds (floats at 0x143b1e9f0, int base at 0x143b1ea00, the
#: targets of slot 9's `comiss` and `mov eax`).
FALLBACK_THRESHOLDS_VA, FALLBACK_BASE_VA = 0x143b1e9f0, 0x143b1ea00
FALLBACK_THRESHOLDS, FALLBACK_BASE = (30.0, 50.0, 70.0, 100.0), 6350
#: `SP_EFFECT_PARAM_ST` offset read by `FUN_140d53440` (`row + 0x148 + level`).
DMG_LV_OFFSET = 0x148
DMG_LV_FIELDS = ('dmgLv_None', 'dmgLv_S', 'dmgLv_M', 'dmgLv_L', 'dmgLv_BlowM', 'dmgLv_Push',
                 'dmgLv_Strike', 'dmgLv_BlowS', 'dmgLv_Min', 'dmgLv_Uppercut', 'dmgLv_BlowLL',
                 'dmgLv_Breath')

#: TAE event types read here.
TAE_JUMP_TABLE, TAE_EZSTATE_FLAG = 0, 227
JT_IFRAMES = 8
#: HKS `ExecEvasion` (decompile, `COMMUNITY`): consecutive-stagger count -> EzState flag the roll needs.
CHAIN_RECOVER_FLAG = {1: 2, 2: 3, 3: 4, 4: 5}
#: `CalcDamageCount` (module docstring): `env(ENV_ATK_BEHAVIOR, CHAIN_RECOVER_BEHAVIOR)` true means
#: the hit leaves `DamageCount` as it was.
ENV_ATK_BEHAVIOR, CHAIN_RECOVER_BEHAVIOR = 334, 9
ATK_BEHAVIOR_FIELDS = ('atkBehaviorId', 'atkBehaviorId_2')

#: Damage level -> (name, behavior-graph event, clips it plays, counts toward DamageCount).
#: Clip lists are `scripts/er-behbnd-attack-map.py` output for `c0000.behbnd` (`TAE`). The
#: level number <-> event pairing is the HKS `ExecDamage` branch (`COMMUNITY`), and it agrees
#: with the `Lv<n>` in every state name. Large plays `DamageLarge2` (5350..5353) instead when
#: `env(334, 3)` is true: an AtkParam `atkBehaviorId` / `atkBehaviorId_2` of 3 (the HksEnv case
#: `CHAIN_RECOVER_BEHAVIOR` reads). `reaction` takes it as `large2`; no caller passes it yet.
LEVELS = {
    0: ('none', 'W_AddDamageLv0 (additive)', (10000, 10001, 10002), False),
    1: ('small', 'W_DamageLv1_Small', tuple(5100 + 10 * d + i for d in range(4)
                                             for i in range(5)), True),
    2: ('middle', 'W_DamageLv2_Middle', tuple(5200 + 10 * d + i for d in range(4)
                                               for i in range(5)), True),
    3: ('large', 'W_DamageLv3_Large', tuple(5300 + 10 * d + i for d in range(4)
                                             for i in range(5)), True),
    4: ('exlarge', 'W_DamageLv4_ExLarge', (5450, 5460, 5470, 5480), False),
    5: ('push', 'W_DamageLv5_Push', (5500, 5510, 5520, 5530), True),
    6: ('fling', 'W_DamageLv6_Fling', (5700,), False),
    7: ('small blow', 'W_DamageLv7_SmallBlow', (5400, 5410, 5420, 5430), False),
    8: ('minimum', 'W_DamageLv8_Minimum', (5000, 5001, 5002), True),
    9: ('upper', 'W_DamageLv9_Upper', (5710, 5711, 5712), False),
    10: ('ex blast', 'W_DamageLV10_ExBlast', (5450, 5460, 5470, 5480), False),
    11: ('breath', 'W_DamageLv11_Breath', (5600, 5610, 5620, 5630), False),
}
LARGE2_CLIPS = (5350, 5351, 5352, 5353)
#: A standing roll (`a000_0271xx`) has i-frames (JumpTable 8) from its first frame.
ROLL_CLIP = 27100

#: Default table: (weapon name, grip, slots). `None` = every slot the weapon has.
DEFAULT_SET = [
    ('Greatsword', 'both', ('2h_r1_1', '2h_r1_2', '2h_r1_3', '2h_crouch_r1', '2h_r2_1',
                            '2h_r2_2', '2h_r2_1c', '2h_r2_2c')),
    ('Giant-Crusher', 'both', ('2h_r1_1', '2h_r1_2', '2h_r1_3', '2h_crouch_r1', '2h_r2_1',
                               '2h_r2_2', '2h_r2_1c', '2h_r2_2c')),
    ('Uchigatana', 'both', ('2h_r1_1', '2h_r1_2', '2h_r1_3', '2h_r1_4', '2h_r1_5',
                            '2h_crouch_r1', '2h_r2_1', '2h_r2_2')),
    ('Erdsteel Dagger', 'one', ('r1_1', 'r1_2', 'r1_3', 'r1_4', 'r1_5', 'r1_6', 'crouch_r1',
                                'r2_1', 'r2_2')),
]

_COMMON = None


def common_tae():
    """`a00.tae`: the common (non-weapon) player animations, damage reactions included."""
    global _COMMON
    if _COMMON is None:
        path = os.path.join(ATTACKS.PLAYER_TAE_DIR, 'a00.tae')
        _COMMON = TAE_SCAN.parse(path)[1] if os.path.exists(path) else None
    return _COMMON


def _frame(seconds):
    return round(seconds * FPS)


def ezstate_windows(events):
    """{flag: [(start, end)]} in frames from TAE event 227 (arg 0 = flag id)."""
    out = {}
    for e in events:
        if e.type == TAE_EZSTATE_FLAG:
            flag = struct.unpack_from('<i', e.params, 0)[0]
            out.setdefault(flag, []).append((_frame(e.start), _frame(min(e.end, 1e4))))
    return out


def clip_timing(anim):
    """Timing of one damage clip, in frames from its first frame, or None."""
    anims = common_tae()
    if anims is None or anim not in anims:
        return None
    events = anims[anim]
    windows = ATTACKS.recovery_windows(events, 0.0)
    first = {}
    for key, _, inputs, _ in ATTACKS.RECOVERY_ACTIONS:
        t = ATTACKS._first_open(windows[key], inputs is not None)
        first[key] = None if t is None else _frame(t)
    flags = ezstate_windows(events)
    roll = {}
    for count, flag in CHAIN_RECOVER_FLAG.items():
        opens = [s for s, e in flags.get(flag, []) if e > s]
        tae = first['dodge']
        roll[count] = None if not opens or tae is None else max(min(opens), tae)
    path = ATTACKS.hkx_path(0, anim)
    clip = ATTACKS.hkx_duration(path) if path else None
    return {
        'anim': f'a000_{anim:06d}',
        'r1': first['r1'], 'r2': first['r2'], 'guard': first['guard'], 'move': first['move'],
        'roll_tae': first['dodge'], 'roll_by_count': roll,
        'unresolved_early': {k: v['unresolved_early'] for k, v in windows.items()
                             if v['unresolved_early']},
        'len': _frame(clip[0]) if clip else None,
    }


def reaction(level, large2=False):
    """Defender timing for one damage level (all clips of the state, earliest per field)."""
    name, event, clips, counts = LEVELS[level]
    if level == 0:
        return {'level': 0, 'name': name, 'event': event, 'locks': False, 'counts': False,
                'r1': 0, 'r2': 0, 'guard': 0, 'move': 0, 'roll': {c: 0 for c in CHAIN_RECOVER_FLAG},
                'clips': [f'a000_{c:06d}' for c in clips], 'len': None, 'spread': {}}
    if level == 3 and large2:
        clips, event = LARGE2_CLIPS, 'W_DamageLarge2'
    timings = [t for t in (clip_timing(c) for c in clips) if t]
    if not timings:
        return None

    def earliest(values):
        values = [v for v in values if v is not None]
        return min(values) if values else None

    out = {'level': level, 'name': name, 'event': event, 'locks': True, 'counts': counts,
           'clips': [t['anim'] for t in timings],
           'len': earliest(t['len'] for t in timings)}
    spread = {}
    for key in ('r1', 'r2', 'guard', 'move'):
        values = [t[key] for t in timings if t[key] is not None]
        out[key] = min(values) if values else None
        if values and min(values) != max(values):
            spread[key] = (min(values), max(values))
    if counts:
        out['roll'] = {c: earliest(t['roll_by_count'][c] for t in timings)
                       for c in CHAIN_RECOVER_FLAG}
    else:
        # DamageCount is reset for these levels, so ExecEvasion skips the EzState gate.
        tae = earliest(t['roll_tae'] for t in timings)
        out['roll'] = {c: tae for c in CHAIN_RECOVER_FLAG}
    out['spread'] = spread
    out['unresolved_early'] = sorted({k for t in timings for k in t['unresolved_early']})
    return out


class Tables:
    """Regulation rows this module reads beyond `er-mechanics-attacks.Regulation`."""

    def __init__(self, reg, regulation=None):
        files = PR.load(regulation)

        def table(stem, fields=None):
            rows, _, _ = PR.rows(PR.param_bytes(files, stem), fields)
            return {r['id']: r for r in rows}

        self.reg = reg
        self.atk = table('AtkParam_Pc', ['dmgLevel', 'dmgLevel_vsPlayer', 'finalDamageRateId',
                                         *ATK_BEHAVIOR_FIELDS])
        self.final_rate = table('FinalDamageRateParam')
        self.toughness = table('ToughnessParam')
        wanted = {r['spEffectId'] for r in self.toughness.values()}
        wanted |= {FALLBACK_BASE + i for i in range(5)}
        sp = table('SpEffectParam', list(DMG_LV_FIELDS))
        self.dmg_lv = {i: tuple(sp[i][f] for f in DMG_LV_FIELDS) for i in wanted if i in sp}

    def toughness_speffect(self, row=0):
        r = self.toughness.get(row)
        return r['spEffectId'] if r and r['spEffectId'] >= 0 else None


def remap(value, level):
    """`FUN_140d25cc0`: a dmgLv_* value to a damage level; 0 or out of range keeps `level`."""
    return REMAP[value] if 0 < value < len(REMAP) else level


def hit_level(atk):
    """`ChrIns::GetDamageLevel` for a player defender."""
    vs_player = atk.get('dmgLevel_vsPlayer') or 0
    return remap(vs_player, atk['dmgLevel']) if vs_player else atk['dmgLevel']


def raises_damage_count(tables, atk_row):
    """Whether a counting damage level from this AtkParam row adds one to the defender's
    `DamageCount`: False when either `atkBehaviorId` field is `CHAIN_RECOVER_BEHAVIOR` (module
    docstring). An unknown row counts, as every hit did before the bypass was read."""
    atk = tables.atk.get(atk_row) or {}
    return all(atk.get(f) != CHAIN_RECOVER_BEHAVIOR for f in ATK_BEHAVIOR_FIELDS)


def reaction_level(tables, atk_row, poise_broken, toughness_row=0):
    """Damage level the defender's HKS reads, for a player defender with no SpEffect overrides.

    `toughness_row` is the ToughnessParam row of the defender's current hyperarmor window
    (0 outside one). With poise broken, the category-1001 SpEffect override is taken as absent.
    """
    level = hit_level(tables.atk[atk_row])
    if level == 0 or poise_broken:
        return level
    sp = tables.toughness_speffect(toughness_row)
    table = tables.dmg_lv.get(sp)
    if table is None or level >= len(table):
        return level
    return remap(table[level], level)


def _first(cancel):
    """Earliest attacker action and its frame from a `cancel_frame` dict."""
    ready = {k: v for k, v in cancel.items() if v is not None}
    if not ready:
        return None, None
    key = min(ready, key=ready.get)
    return key, ready[key]


def advantage(slot, react, count=1, delay=0):
    """Frame advantage of one hit, measured from its first hit frame (positive = attacker first).

    Defender side: earliest of R1, guard and roll out of `react` (+ `delay` frames before the
    reaction starts). Attacker side: earliest of its own r1/r2/dodge/guard/move cancels.
    """
    if not slot.get('hit_windows'):
        return None
    h0 = slot['hit_windows'][0][0]
    key, att = _first(slot['cancel_frame'])
    if att is None:
        return None
    # Attack frames are real time to 0.1 (TAE 608 play speed, attacks.md s.4); keep the
    # differences at that precision.
    attacker = round(att - h0, 1)
    defender = {'r1': react['r1'], 'guard': react['guard'], 'roll': react['roll'][count]}
    defender = {k: (v + delay if react['locks'] else 0) for k, v in defender.items()
                if v is not None}
    d_key = min(defender, key=defender.get)
    return {'attacker_action': key, 'attacker_ready': attacker,
            'defender_action': d_key, 'defender_ready': defender[d_key],
            'defender': defender, 'advantage': round(defender[d_key] - attacker, 1),
            'roll_advantage': round(defender.get('roll', 0) - attacker, 1)}


#: Follow-ups the HKS plays by default (`COMMUNITY`, `AttackBoth/RightLight<n>_onUpdate`,
#: `AttackBoth/RightHeavy1End_onUpdate`): R1 #n -> R1 #n+1 and uncharged R2 #1 -> R2 #2.
#: The R2s and movement attacks -> R1 #2 go through `*SubStart` clips (030080.., 032080..) that
#: carry no hitbox; this module does not report them. `er-mechanics-combo.Model.same_links`
#: does, with the SubStart lead-in (`substart_lead`: EzState flag 0, else the clip's end), and
#: `er-mechanics-true-combo-sweep.py` writes both, and the weapon's skill into R1 / R2 #1.
#:
#: R2 #1 -> R2 #2 is not a direct link either. `AttackRightHeavy1End_onUpdate` sends R2 to
#: `W_AttackRightHeavy2Start` (c0000.hks line 7778), and `AttackRightHeavy2Start_onUpdate`
#: (line 7788) moves on to `W_AttackRightHeavy2End`, the clip that hits, only once R2 is up and
#: `GetGeneralTAEFlag(TAE_FLAG_CHARGING) == 1 or GetSpEffectID(100280)`. `combo` adds that
#: charge-start clip's lead-in (`er-mechanics-attacks.release_lead_in`: first frame of SpEffect
#: 100280 in the Start clip) to the gap; `R2_LEAD_IN_VIA` names the follow-ups that pay it.
#:
#: The flag half of the gate cannot open earlier (`VERIFIED`): `GetGeneralTAEFlag`
#: (HksEnv case, `FUN_140416d70`) tests bit n of `CSChrBehaviorDataModule+0x308`, which
#: `PreBehaviorSafe` clears every frame (`FUN_140414c70`) and whose only setter
#: (`0x140416ef0`, `bts`) is reached from `CSChrTaeAnimEvent::ExecuteThreadOne` for TAE event
#: 600 (`cmp eax, 0x258; je 0x14042ed44`), bit = the event's first argument. None of the 1164
#: player R2 Start/End clips (0305xx, 0325xx, 0405xx, 0425xx in every `a*.tae`) carries an event
#: 600 (`TAE`), so the flag is never set there and SpEffect 100280 is the only way through.
#: Both TAE 66 and 67 reach `CSChrTaeAnimEvent::AddSpEffect` (0x14042c5b0, 67 with
#: `doNotSync` set), so the event-67 windows the Start clips use do apply it.
R2_LEAD_IN_VIA = 'r2'
TAE_SET_GENERAL_FLAG = 600
SET_GENERAL_TAE_FLAG = 0x140416ef0   # bts [CSChrBehaviorDataModule+0x308], edx
GET_GENERAL_TAE_FLAG = 0x140416d70   # HksEnv GetGeneralTAEFlag -> bit test of +0x308
def follow_ups(keys):
    pairs = []
    for key in keys:
        base = key.replace('2h_', '')
        prefix = '2h_' if key.startswith('2h_') else ''
        if base.startswith('r1_'):
            nxt = f'{prefix}r1_{int(base[3:]) + 1}'
            pairs.append((key, nxt, 'r1'))
        elif base == 'r2_1':
            pairs.append((key, f'{prefix}r2_2', 'r2'))
    return [(a, b, via) for a, b, via in pairs if b in keys]


def combo(first, second, via, react, count=1, delay=0):
    """Whether `second` connects before the defender can leave the stagger `first` caused.

    The gap is counted from `first`'s first hit frame to `second`'s first hit frame. A roll
    has i-frames from its first frame, so the hit must land before the roll can start. `tie`
    = the same frame, where the order of the hit and the defender's HKS update decides.

    A follow-up entered through `R2_LEAD_IN_VIA` plays its charge-start clip before the clip
    its hit frames are measured in, so its `release_lead_in` is part of the gap and is
    reported as `lead_in`. When that lead-in is unknown (Start clip or SpEffect 100280 event
    absent) the link has no gap and None is returned rather than a verdict without it.
    """
    if not first.get('hit_windows') or not second.get('hit_windows'):
        return None
    ready = first['cancel_frame'].get(via)
    if ready is None:
        return None
    lead = 0
    if via == R2_LEAD_IN_VIA:
        lead = second.get('release_lead_in')
        if lead is None:
            return None
    gap = round(ready - first['hit_windows'][0][0] + lead + second['hit_windows'][0][0], 1)
    if not react['locks']:
        return {'gap': gap, 'lead_in': lead, 'escape': 0, 'escape_by': 'not locked',
                'verdict': 'no'}
    escapes = {'roll': react['roll'][count], 'guard': react['guard']}
    escapes = {k: v + delay for k, v in escapes.items() if v is not None}
    by = min(escapes, key=escapes.get)
    esc = escapes[by]
    return {'gap': gap, 'lead_in': lead, 'escape': esc, 'escape_by': by, 'verdict': judge(gap, esc)}


def judge(gap, escape):
    """The one true-combo verdict rule (section 5 of the write-up), which every link judged in
    `er-mechanics-combo`, `er-mechanics-true-combo-sweep` and this module goes through: 'true'
    when the follow-up's first hit comes `gap` frames after the deciding hit and before the
    defender's first escape frame `escape` (roll, i-frames from its first frame, or guard), 'tie'
    on that frame, 'no' after it or when nothing locked him (`escape` None or 0)."""
    if not escape:
        return 'no'
    return 'true' if gap < escape else ('tie' if gap == escape else 'no')


#: `judge_index`'s codes, in order: `JUDGE_VERDICTS[judge_index(g, e)] == judge(g, e)`.
JUDGE_VERDICTS = ('no', 'tie', 'true')


def judge_index(gap, escape):
    """`judge` over numpy arrays (or scalars): 0 'no', 1 'tie', 2 'true' (`JUDGE_VERDICTS`), for
    a consumer that judges many links at once (`er-mechanics-ash-interrupt.simulate`). An escape
    of 0 is 'no' as `judge`'s falsy one is (pass 0 for None). Equal to `judge` on every link of
    the true-combo table (`er-mechanics-true-combo-sweep.py --check-judge`)."""
    import numpy as np
    g, e = np.asarray(gap, float), np.asarray(escape, float)
    return np.where(e != 0, np.where(g < e, 2, np.where(g == e, 1, 0)), 0)


# ---------------------------------------------------------------- heavy specials: a buff swaps the R2
#
# `ExecAttack` (`VERIFIED`, installed 1.17.2 `c0000.hks`; decompile
# ~/er-extract/1172-20261021-hks-decompiled/c0000.dec.lua lines 1524-1553 one-handed, 1630-1693
# two-handed) sets `AttackRightHeavySpecialType` from the SpEffects the character has
# (`env(1116, id)`), and while any of them is on it rewrites the R2 event:
# `W_Attack(Right|Both)Heavy1Start` -> `...HeavySpecial1Start`, `Heavy1SubStart` ->
# `HeavySpecial1SubStart`, `Heavy2Start` -> `HeavySpecial2Start`. Which SpEffects, and which type
# each writes, is read out of the bytecode (`heavy_special_speffects`), not listed here. The states
# are selectors on the type in the behavior graph (`TAE`, `er-behbnd-cmsg-fallbacks.py --json`):
# type 0 plays the `...HeavySpecial<n><Start|End>_CMSG` nodes (one-handed animIds 030600, 030605,
# 030610, 030615), type 1 the `...HeavySpecialWarrior<n>..._CMSG` ones (030620..030635), and the
# two-handed `AttackBoth` nodes are +2000. Each node picks its clip by the weapon's category
# (offsetType 0xd, 0x10 two-handed) with the CMSG rule of docs/er-mechanics/chainsaw/cmsg-fallbacks.md
# section 1 (`VERIFIED`): own child, else `a000_`, else child 0 (a030 for type 0, a022 for type 1).
#
# The Start and End states gate the release exactly as the plain R2 does
# (`AttackRightHeavySpecial1Start_onUpdate`, dec.lua 8523-8542: R2 up and
# `GetGeneralTAEFlag(TAE_FLAG_CHARGING) == 1 or GetSpEffectID(100280)`), so an uncharged swapped
# R2 pays the Start clip's `release_lead_in` like section 5's R2 #2.
HEAVY_SPECIAL_VAR = 'AttackRightHeavySpecialType'
SPECIAL_STAGES = ('1Start', '1End', '2Start', '2End')
#: The swapped-in R2 slots: (slot, label, stage the slot's hits are in, stage whose
#: `release_lead_in` comes first or None for a held R2).
SPECIAL_SLOTS = (('r2_1', 'R2 #1', '1End', '1Start'), ('r2_1c', 'R2 #1 charged', '1Start', None),
                 ('r2_2', 'R2 #2', '2End', '2Start'), ('r2_2c', 'R2 #2 charged', '2Start', None))
#: The R2 events `ExecAttack` rewrites while a heavy-special SpEffect is on (dec.lua 1545-1552 and
#: 1683-1690), checked against the bytecode by the selftest.
SPECIAL_SWAP = {f'W_Attack{h}Heavy{s}': f'W_Attack{h}HeavySpecial{s}'
                for h in ('Right', 'Both') for s in ('1Start', '1SubStart', '2Start')}
#: CMSG resolver hand (er-behbnd-cmsg-fallbacks.WEAPON_HANDS): 0xd asks hand 1, the right hand;
#: 0x10 picks the hand by arm style, and a right-hand two-handed grip is taken as hand 1 too
#: (`INFERRED`: the arm-style switch was not traced).
RIGHT_HAND = 1

_HKS = None
_CMSG = None


def hks_module():
    """`er-hks-disasm` (its dataclasses look their module up in sys.modules)."""
    hks = sys.modules.get('er_hks_disasm')
    if hks is None:
        spec = importlib.util.spec_from_file_location('er_hks_disasm', os.path.join(HERE, 'er-hks-disasm.py'))
        hks = sys.modules['er_hks_disasm'] = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(hks)
    return hks


def hks_functions(path=None):
    """{name: function prototype} of the installed `c0000.hks`, parsed once."""
    global _HKS
    if _HKS is None:
        hks = hks_module()
        _data, _end, _hdr, main = hks.parse_file(path or INSTALLED_HKS)
        hks.name_functions(main)
        _HKS = {f.name: f for f in hks.walk(main)}
    return _HKS


def heavy_special_speffects(fns=None):
    """{'one': {SpEffect: type}, 'both': {...}, 'left_both': {...}}: the SpEffects `ExecAttack` checks
    before it writes `AttackRightHeavySpecialType`, read from the bytecode in order (a later match
    overwrites an earlier one, so `heavy_special_type` takes the last). 'one' is the one-handed R2
    branch; 'both' the two-handed branch under `c_Style == HAND_RIGHT_BOTH`, 'left_both' under
    `HAND_LEFT_BOTH`. An `env(1116, id)` call adds `id` to the pending condition; any other global
    clears it, except `TRUE` / `FALSE` / `env`, and a `SetVariable(HEAVY_SPECIAL_VAR, k)` gives the
    pending ids type `k`."""
    f = (fns or hks_functions())['ExecAttack']
    ins = f.instrs

    def k(i):
        return f.consts[ins[i].bx] if 0 <= i < len(ins) and ins[i].name == 'LOADK' else None
    out = {'one': {}, 'both': {}, 'left_both': {}}
    section, style, pending, cand = 'one', None, [], []
    for i, x in enumerate(ins):
        if x.name in ('GETGLOBAL', 'GETGLOBAL_MEM'):
            name = str(f.consts[x.bx])
            if name == 'SetVariable':
                cand = pending
            if name in ('HAND_RIGHT_BOTH', 'HAND_LEFT_BOTH'):
                style = name
            if name not in ('env', 'TRUE', 'FALSE'):
                pending = []
        elif x.name == 'LOADK':
            c = k(i)
            nxt = k(i + 1)
            if c == 1116 and isinstance(nxt, (int, float)) and not isinstance(nxt, bool):
                pending = pending + [int(nxt)]
            elif str(c) == HEAVY_SPECIAL_VAR and isinstance(nxt, (int, float)):
                key = section if section == 'one' else ('left_both' if style == 'HAND_LEFT_BOTH' else 'both')
                for sp in cand:
                    out[key][sp] = int(nxt)
                cand = []
            elif str(c) == 'W_AttackRightHeavySpecial1Start':
                section, style = 'both', None
            elif str(c) == 'W_AttackBothHeavySpecial1Start':
                break
    return out


def heavy_special_type(active, grip='one', table=None):
    """The `AttackRightHeavySpecialType` a set of active SpEffect ids makes `ExecAttack` write for
    the right weapon in `grip`, or None when none of them swaps the R2."""
    t = (table or heavy_special_speffects())['one' if grip == 'one' else 'both']
    got = None
    for sp, kind in t.items():
        if sp in active:
            got = kind
    return got


def cmsgs():
    """`er-behbnd-cmsg-fallbacks.Cmsgs` over the installed behavior graph, loaded once. Loading the
    module sets `ER_PLAYER_TAE_DIR` for its own TimeAct copy; the variable is put back so a child
    process of this one reads the same TimeAct this one does."""
    global _CMSG
    if _CMSG is None:
        saved = os.environ.get('ER_PLAYER_TAE_DIR')
        try:
            spec = importlib.util.spec_from_file_location('er_behbnd_cmsg_fallbacks',
                                                          os.path.join(HERE, 'er-behbnd-cmsg-fallbacks.py'))
            mod = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(mod)
        finally:
            if saved is None:
                os.environ.pop('ER_PLAYER_TAE_DIR', None)
            else:
                os.environ['ER_PLAYER_TAE_DIR'] = saved
        _CMSG = (mod, mod.Cmsgs())
    return _CMSG


def special_cmsg_name(kind, grip, stage):
    hand = 'Both' if grip == 'both' else 'Right'
    return f"Attack{hand}HeavySpecial{'Warrior' if kind == 1 else ''}{stage}_CMSG"


def special_state(grip, stage):
    """The behavior-script state that plays a stage (its `_onUpdate` holds the follow-ups)."""
    return f"Attack{'Both' if grip == 'both' else 'Right'}HeavySpecial{stage}"


def _release_lead(events):
    """Real frames from a Start clip's first frame to its first SpEffect 100280 event, or None
    (`er-mechanics-attacks.release_lead_in` on the clip the CMSG chose)."""
    starts = [e.start for e in events if e.type in ATTACKS.R2_RELEASE_EVENT_TYPES and len(e.params) >= 4
              and struct.unpack_from('<i', e.params, 0)[0] == ATTACKS.R2_RELEASE_SPEFFECT]
    return ATTACKS.real_frame(ATTACKS.clip_to_real(events)(min(starts))) if starts else None


def special_stage(reg, weapon_id, kind, grip, stage, level=0):
    """One stage of heavy-special type `kind` on this weapon: {'cmsg', 'clip' (the child the CMSG
    picks), 'select' ('own', 'a000', 'child 0'), 'hits' [{'frame', 'atk_row', 'judge',
    'poise_damage'}] (every landing window of every damaging judge the clip opens, not
    SpEffect-gated, real frames from the clip start), 'cancel_frame', 'lead_in' (Start stages:
    `_release_lead`)}, or None when the graph has no such node or the clip has no TimeAct."""
    mod, cm = cmsgs()
    name = special_cmsg_name(kind, grip, stage)
    nodes = cm.by_name(name)
    if not nodes:
        return None
    node = nodes[0]
    w = reg.weapon[weapon_id]
    cat = mod.weapon_category(w, RIGHT_HAND, node['animId'])
    idx, how = mod.select(node, cat)
    clip = mod.child_clip(node['children'][idx]) if idx >= 0 else None
    if clip is None:
        return None
    ccat, canim = clip
    _, _, events = ATTACKS.resolve_events(ccat, canim)
    if events is None:
        return None
    judges = list(dict.fromkeys(
        struct.unpack_from('<i', e.params, 8)[0] for e in events
        if e.type == ATTACKS.TAE_ATTACK_BEHAVIOR
        and not struct.unpack_from('<H', e.params, ATTACKS.ATTACK_STATE_GATE_OFFSET)[0]))
    hits, tae = [], None
    for j in judges:
        n = ATTACKS.attack_numbers(reg, weapon_id, j, level)
        if not n or not n['can_hit_enemy'] or n['mv_phys'] + n['mv_mag'] + n['mv_fire'] \
                + n['mv_light'] + n['mv_holy'] <= 0:
            continue
        d = ATTACKS.tae_details(reg, weapon_id, canim, j, ccat)
        if not d or not d['hit_windows']:
            continue
        tae = tae or d
        hits += [{'frame': wd['frames'][0], 'atk_row': n['atk_row'], 'judge': j,
                  'poise_damage': n['poise_damage']} for wd in d['hit_window_detail'] if wd['hits']]
    if tae is None:
        windows = ATTACKS.recovery_windows(events, w['weaponWeightRate'])
        to_real = ATTACKS.clip_to_real(events)
        cancel = {}
        for key, _, inputs, _ in ATTACKS.RECOVERY_ACTIONS:
            t = ATTACKS._first_open(windows[key], inputs is not None)
            cancel[key] = None if t is None else ATTACKS.real_frame(to_real(t))
    else:
        cancel = tae['cancel_frame']
    return {'cmsg': name, 'state': special_state(grip, stage), 'clip': f'a{ccat:03d}_{canim:06d}',
            'select': how, 'category': cat, 'hits': sorted(hits, key=lambda h: h['frame']),
            'cancel_frame': cancel,
            'lead_in': _release_lead(events) if stage.endswith('Start') and stage != SPECIAL_SUBSTART else None,
            'sub_lead': _substart_lead(events, ccat, canim) if stage == SPECIAL_SUBSTART else None}


#: The SubStart stage an R1 enters the swapped R2 through (`R1 #1`, `#3`, `#5` one-handed and every
#: two-handed R1 but `#2` hand `W_Attack*Heavy1SubStart`, which `ExecAttack` rewrites to
#: `*HeavySpecial1SubStart`; dec.lua 8299-8356, 8827-8894, 1548-1549, 1687-1688).
SPECIAL_SUBSTART = '1SubStart'
#: `Attack(Right|Both)HeavySpecial1SubStart_onUpdate` moves on to `HeavySpecial1Start` on
#: `env(301, 0)` or `env(339, 1)` (dec.lua 8511-8521, 9055-9065), the condition the plain
#: `Heavy1SubStart` and `LightSubStart` use (8430-8452): EzState flag 0, else the clip's end, as
#: `er-mechanics-combo.substart_lead` reads it.
SUBSTART_FLAG_NEXT = 0


def _substart_lead(events, ccat, canim):
    """Frames a SubStart clip plays before its state moves on: the first open EzState flag 0
    window, else the clip's end (`er-mechanics-combo.substart_lead`'s rule)."""
    opens = [s for s, e in ezstate_windows(events).get(SUBSTART_FLAG_NEXT, []) if e > s]
    if opens:
        return float(min(opens))
    clip = ATTACKS.clip_length(ccat, canim)
    return float(ATTACKS.real_frame(clip[0])) if clip else None


def special_substart(reg, weapon_id, kind, grip='one'):
    """{'clip', 'select', 'lead'} of the `HeavySpecial1SubStart` clip heavy-special type `kind`
    plays for this weapon (its CMSG node, `special_stage`), or None."""
    st = special_stage(reg, weapon_id, kind, grip, SPECIAL_SUBSTART)
    if not st or st['sub_lead'] is None:
        return None
    return {'clip': st['clip'], 'select': st['select'], 'lead': st['sub_lead'], 'cmsg': st['cmsg']}


def special_heavy_slots(reg, weapon_id, kind, grip='one', level=0):
    """{slot: {'label', 'hits' [{'frame', ...}] from the R2 press, 'cancel_frame' from the press,
    'lead_in', 'stage', 'clip', 'state'}} of the R2s heavy-special type `kind` swaps in
    (`SPECIAL_SLOTS`, `2h_` keys two-handed). An uncharged R2 plays its Start clip up to the
    release lead-in, then the End clip; a held one is the Start clip's own swing. A slot whose
    clips or lead-in cannot be read is left out."""
    stages = {s: special_stage(reg, weapon_id, kind, grip, s, level) for s in SPECIAL_STAGES}
    p = '2h_' if grip == 'both' else ''
    out = {}
    for key, label, hit_stage, lead_stage in SPECIAL_SLOTS:
        st = stages.get(hit_stage)
        if not st or not st['hits']:
            continue
        lead = 0.0
        if lead_stage is not None:
            ls = stages.get(lead_stage)
            if not ls or ls['lead_in'] is None:
                continue
            lead = float(ls['lead_in'])
        out[p + key] = {'label': label, 'stage': hit_stage, 'state': st['state'], 'clip': st['clip'],
                        'cmsg': st['cmsg'], 'select': st['select'], 'lead_in': lead,
                        'lead_clip': stages[lead_stage]['clip'] if lead_stage else None,
                        'hits': [{**h, 'frame': round(lead + h['frame'], 1)} for h in st['hits']],
                        'cancel_frame': {k: (None if v is None else round(lead + v, 1))
                                         for k, v in st['cancel_frame'].items()}}
    return out


def slot_profile(reg, tables, weapon_id, grip='one', slots=None, delay=0, count=1):
    """Per-slot frame data a ranking can consume. One dict per attack slot."""
    rows = ATTACKS.weapon_attacks(reg, weapon_id, grip)
    by_key = {r['slot']: r for r in rows}
    keys = [k for k in (slots or by_key) if k in by_key]
    reactions = {}

    def react(level):
        if level not in reactions:
            reactions[level] = reaction(level)
        return reactions[level]

    out = []
    for key in keys:
        r = by_key[key]
        atk = tables.atk[r['atk_row']]
        broken = reaction_level(tables, r['atk_row'], True)
        intact = reaction_level(tables, r['atk_row'], False)
        fdr = tables.final_rate.get(atk['finalDamageRateId'], {})
        entry = {
            'slot': key, 'label': r['label'], 'anim': r['anim'], 'atk_row': r['atk_row'],
            'hit_windows': r.get('hit_windows'), 'cancel_frame': r.get('cancel_frame'),
            'hyperarmor': [{'frames': h['frames'], 'row': h['toughness_row'],
                            'bonus': h['poise_bonus']} for h in r.get('hyperarmor', [])],
            'poise_damage': r['poise_damage'],
            'pvp_sa_rate': fdr.get('saRate'),
            'dmg_level': atk['dmgLevel'], 'dmg_level_vs_player': atk['dmgLevel_vsPlayer'],
            'reaction_on_break': broken, 'reaction_poise_intact': intact,
            # False: the hit leaves DamageCount as it was, so `count` is the earlier hits' alone.
            'raises_damage_count': raises_damage_count(tables, r['atk_row']),
            'on_break': advantage(r, react(broken), count, delay) if react(broken) else None,
            'on_intact': advantage(r, react(intact), count, delay) if react(intact) else None,
        }
        out.append(entry)
    for a, b, via in follow_ups(keys):
        first = by_key[a]
        entry = next(e for e in out if e['slot'] == a)
        entry.setdefault('combos', []).append({
            'next': b, 'via': via,
            'on_break': combo(first, by_key[b], via, react(entry['reaction_on_break']),
                              count, delay),
            'on_intact': combo(first, by_key[b], via, react(entry['reaction_poise_intact']),
                               count, delay),
        })
    return out


def pvp_poise_damage(tables, entry, defender_ha_row=None):
    """Poise damage one hit deals to a player defender, in the attacks module's units.

    `FUN_140487230`, both sides players, multiplies `hit[+0x100] * hit[+0x244]` by
    `FinalDamageRateParam[atk.finalDamageRateId].saRate` and, while the defender's window is
    active, by `ToughnessParam[row].unk1`. That `+0x100` is the attacks module's
    `poise_damage` is inferred; `+0x244` is taken as 1.0 (unknown), and armor/SpEffect
    `toughnessDamageCutRate` as 1.0.
    """
    rate = entry.get('pvp_sa_rate') or 1.0
    ha = 1.0
    if defender_ha_row is not None:
        ha = tables.toughness.get(defender_ha_row, {}).get('unk1', 1.0)
    return entry['poise_damage'] * rate * ha


def trade(tables, first, second, offset, second_poise, first_poise=None):
    """Two players swing: `first` starts on frame 0, `second` on frame `offset`.

    Entries are `slot_profile` dicts; poise values are armor poise in the attacks module's
    internal units (menu / 10). Whoever's first hit frame comes earlier strikes the other; the
    struck side is interrupted only if that hit breaks its poise (armor + hyperarmor bonus if
    its window covers that frame). Otherwise it only flinches (level 0 through SpEffect 6352)
    and its own attack still lands: a trade.
    """
    first_poise = second_poise if first_poise is None else first_poise
    t_first = first['hit_windows'][0][0]
    t_second = offset + second['hit_windows'][0][0]
    if t_first == t_second:
        return {'verdict': 'trade (same frame)', 'hit_frame': t_first}
    if t_first < t_second:
        hitter, struck, struck_start, poise, who = first, second, offset, second_poise, 'first'
    else:
        hitter, struck, struck_start, poise, who = second, first, 0, first_poise, 'second'
    t = min(t_first, t_second)
    local = t - struck_start
    window = next((h for h in struck.get('hyperarmor', [])
                   if h['frames'][0] <= local < h['frames'][1]), None)
    held = poise + (window['bonus'] if window else 0.0)
    dealt = pvp_poise_damage(tables, hitter, window['row'] if window else None)
    return {'hits_first': who, 'hit_frame': t, 'struck_anim_frame': local,
            'struck_in_hyperarmor': bool(window), 'poise_dealt': round(dealt, 3),
            'poise_held': round(held, 3),
            'verdict': 'struck side interrupted' if dealt >= held else 'trade (both hit)'}


def _dash(v):
    return '-' if v is None else v


def print_reactions():
    print('level name        clips                len  R1  R2 guard move  roll@count1/2/3/4')
    for level in sorted(LEVELS):
        for large2 in ((False, True) if level == 3 else (False,)):
            r = reaction(level, large2)
            if r is None:
                print(level, LEVELS[level][0], 'TAE absent')
                continue
            roll = '/'.join(str(_dash(r['roll'][c])) for c in CHAIN_RECOVER_FLAG)
            clips = r['clips'][0] + ('..' if len(r['clips']) > 1 else '')
            name = r['name'] + (' (Large2)' if large2 else '')
            print(f"{level:>5} {name:<11} {clips:<20} {_dash(r['len']):>4} {_dash(r['r1']):>3} "
                  f"{_dash(r['r2']):>3} {_dash(r['guard']):>5} {_dash(r['move']):>4}  {roll}"
                  + (f"  spread {r['spread']}" if r['spread'] else '')
                  + (f"  (counts)" if r['counts'] else ''))
    print('Frames from the reaction clip start at 30 fps. roll@count = first roll frame after '
          'the Nth consecutive stagger.')


def print_profile(name, rows):
    print(f'\n{name}')
    print(f"{'slot':14} {'hit':>7} {'lvl':>3} {'brk':>3} {'int':>3} {'att':>4} "
          f"{'defB':>5} {'advB':>5} {'advI':>5}  combos (gap/escape on break)")
    for e in rows:
        hit = e['hit_windows'][0] if e['hit_windows'] else None
        b, i = e['on_break'] or {}, e['on_intact'] or {}
        combos = '; '.join(f"->{c['next']} {c['on_break']['gap']}/{c['on_break']['escape']} "
                           f"{c['on_break']['verdict']}" for c in e.get('combos', [])
                           if c['on_break'])
        print(f"{e['slot']:14} {str(hit):>7} {e['dmg_level']:>3} "
              f"{e['reaction_on_break']:>3} {e['reaction_poise_intact']:>3} "
              f"{_dash(b.get('attacker_ready')):>4} {_dash(b.get('defender_ready')):>5} "
              f"{_dash(b.get('advantage')):>+5} {_dash(i.get('advantage')):>+5}  {combos}")


# ---------------------------------------------------------------- selftest


def _image(va, size, path=ATTACKS.DEOBF):
    with open(path, 'rb') as handle:
        handle.seek(va - 0x140000000)
        return handle.read(size)


def selftest():
    failures, passes, skips = [], [], []

    def check(name, got, want, source):
        (passes if got == want else failures).append(
            f'{name}: got {got!r} want {want!r} [{source}]')

    # 1. Constants read out of the image rather than restated from this file.
    if os.path.exists(ATTACKS.DEOBF):
        src = 'EXE ' + os.path.basename(ATTACKS.DEOBF)
        check(f'remap table {REMAP_TABLE_VA:#x}', tuple(_image(REMAP_TABLE_VA, 13)), REMAP, src)
        check(f'fallback thresholds {FALLBACK_THRESHOLDS_VA:#x}',
              struct.unpack('<4f', _image(FALLBACK_THRESHOLDS_VA, 16)), FALLBACK_THRESHOLDS, src)
        check(f'fallback SpEffect base {FALLBACK_BASE_VA:#x}',
              struct.unpack('<i', _image(FALLBACK_BASE_VA, 4))[0], FALLBACK_BASE, src)
        vt = struct.unpack('<10Q', _image(PLAYER_TOUGHNESS_VTABLE, 80))
        check('player toughness vtable slot 6 is the poise-holds test', vt[6], TOUGHNESS_HOLDS, src)
        check('player toughness vtable slot 9 is the SpEffect-id getter', vt[9],
              TOUGHNESS_SPEFFECT, src)
        # The general TAE flag: one setter, reached only from TAE event 600, cleared per frame.
        check(f'{SET_GENERAL_TAE_FLAG:#x} sets bit edx of +0x308 (cmp edx,0x3f; ja; movsxd; mov;'
              ' bts; mov)',
              _image(SET_GENERAL_TAE_FLAG, 26).hex(),
              '83fa3f771548' '63c2' '488b9108030000' '480fabc2' '48899108030000', src)
        check('GetGeneralTAEFlag tests the same field (test [rsi+0x308], rax)',
              _image(GET_GENERAL_TAE_FLAG + 0x86, 7).hex(), '48858608030000', src)
        check('ExecuteThreadOne: event 600 (cmp eax,0x258) jumps to the setter branch',
              (_image(0x14042eabc, 5).hex(), _image(0x14042eac7, 2).hex(),
               0x14042eacd + struct.unpack('<i', _image(0x14042eac9, 4))[0],
               0x14042ed70 + struct.unpack('<i', _image(0x14042ed6c, 4))[0]),
              ('3d58020000', '0f84', 0x14042ed44, SET_GENERAL_TAE_FLAG), src)
        check('PreBehaviorSafe helper 0x140414c70 clears +0x308',
              _image(0x140414c9f, 11).hex(), '48c78108030000' '00000000', src)
    else:
        skips.append('EXE constants: ' + ATTACKS.DEOBF + ' absent')

    # 2. The paramdef puts dmgLv_None where FUN_140d53440 reads (row + 0x148 + level).
    for modern in (True, False):
        fields, _ = PR.layout(PR.paramdef('SP_EFFECT_PARAM_ST', modern))
        offs = {f['name']: f['off'] for f in fields}
        check(f'SpEffectParam dmgLv_* at 0x148.. (modern={modern})',
              [offs.get(n) for n in DMG_LV_FIELDS],
              list(range(DMG_LV_OFFSET, DMG_LV_OFFSET + 12)), 'Smithbox paramdef vs EXE offset')

    # 3. Regulation: the rows the remap depends on.
    reg = ATTACKS.Regulation()
    tables = Tables(reg)
    src = 'REGULATION 1.17.1'
    check('ToughnessParam row 0 spEffectId', tables.toughness_speffect(0), 6352, src)
    check('SpEffect 6352 dmgLv_*', tables.dmg_lv.get(6352),
          (0, 1, 1, 1, 6, 1, 0, 4, 1, 0, 7, 0), src)
    intact = {lv: remap(tables.dmg_lv[6352][lv], lv) for lv in range(12)}
    check('poise intact: small/middle/large/push/minimum -> none',
          [intact[lv] for lv in (1, 2, 3, 5, 8)], [0] * 5, 'derived from the two rows above')
    check('poise intact: exlarge -> small blow, small blow -> middle, ex blast -> exlarge',
          (intact[4], intact[7], intact[10]), (7, 2, 4), 'derived')

    # 3b. The DamageCount bypass: the fields `env(334, n)` compares, and the rows that carry 9.
    for modern in (True, False):
        fields, _ = PR.layout(PR.paramdef('ATK_PARAM_ST', modern))
        offs = {f['name']: f['off'] for f in fields}
        check(f'AtkParam atkBehaviorId / _2 at 0x82 / 0x194 (modern={modern})',
              [offs.get(n) for n in ATK_BEHAVIOR_FIELDS], [0x82, 0x194],
              'Smithbox paramdef vs HksEnv case 0x44 (actionFlag+0x24 / +0x25, 0x140446285)')
    check('AtkParam_Pc rows with atkBehaviorId 9 / atkBehaviorId_2 9',
          tuple(sum(r[f] == CHAIN_RECOVER_BEHAVIOR for r in tables.atk.values())
                for f in ATK_BEHAVIOR_FIELDS), (1731, 13), src)
    check("Witching Hour Slash's two middle hits leave DamageCount, its large third raises it",
          [raises_damage_count(tables, r) for r in (700000273, 700000274, 700000275)],
          [False, False, True], src)

    # 4. The installed compiled HKS still carries the names the 1.08.1 decompile uses, and
    #    CalcDamageCount returns before the increment when env(334, 9) is true.
    if os.path.exists(INSTALLED_HKS):
        with open(INSTALLED_HKS, 'rb') as handle:
            blob = handle.read()
        for name in (b'UseChainRecover', b'DamageCount', b'ExecAddDamage', b'W_AddDamageLv0',
                     b'W_DamageLv1_Small', b'W_DamageLv8_Minimum', b'DamageCommonFunction'):
            check(f'installed c0000.hks has {name.decode()}', name in blob, True,
                  'installed HKS bytecode')
        hks = sys.modules.get('er_hks_disasm')
        if hks is None:  # its dataclasses look their module up in sys.modules
            spec = importlib.util.spec_from_file_location(
                'er_hks_disasm', os.path.join(HERE, 'er-hks-disasm.py'))
            hks = sys.modules['er_hks_disasm'] = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(hks)
        _data, _end, _hdr, main = hks.parse_file(INSTALLED_HKS)
        hks.name_functions(main)
        calc = next((f for f in hks.walk(main) if f.name == 'CalcDamageCount'), None)

        def k(i):
            ins = calc.instrs[i]
            return (ins.name, calc.consts[ins.bx] if ins.name.startswith('LOADK') else None)
        check('CalcDamageCount: env(334, 9) == TRUE sets UseChainRecover and returns before the add',
              calc and [k(7), k(8), k(16), calc.instrs[19].name, k(23), calc.instrs[28].name],
              [('LOADK', ENV_ATK_BEHAVIOR), ('LOADK', CHAIN_RECOVER_BEHAVIOR),
               ('LOADK', 'UseChainRecover'), 'RETURN', ('LOADK', 'DamageCount'), 'ADD'],
              'installed HKS bytecode (er-hks-disasm), src 4495-4500')
    else:
        skips.append('installed HKS: ' + INSTALLED_HKS + ' absent')

    # 5. TimeAct: EzState flag windows and roll i-frames, and the event-227 name.
    anims = common_tae()
    if anims is None:
        skips.append('TAE: a00.tae absent under ' + ATTACKS.PLAYER_TAE_DIR)
    else:
        flags = ezstate_windows(anims[5100])
        check('a000_005100 roll flags 2/3/4/5 open at', tuple(min(s for s, _ in flags[f])
                                                            for f in (2, 3, 4, 5)),
              (10, 7, 4, 0), 'TAE a00.tae')
        iframes = [(_frame(e.start)) for e in anims[ROLL_CLIP] if e.type == TAE_JUMP_TABLE
                   and struct.unpack_from('<i', e.params, 0)[0] == JT_IFRAMES]
        check('a000_027100 i-frames start on frame 0', min(iframes), 0, 'TAE a00.tae')
        small = reaction(1)
        check('small stagger: R1 at 7, roll at 10/7/4/0 by count',
              (small['r1'], tuple(small['roll'][c] for c in (1, 2, 3, 4))), (7, (10, 7, 4, 0)),
              'TAE a00.tae + HKS gate')
        additive = [e for a in LEVELS[0][2] for e in anims[a] if e.type == TAE_JUMP_TABLE]
        check('additive flinch clips carry no JumpTable events', len(additive), 0, 'TAE a00.tae')
    template = ATTACKS.TAE_TEMPLATE_ER
    if os.path.exists(template):
        with open(template, encoding='utf-8') as handle:
            text = handle.read()
        check('template names event 227 EventEzStateFlag<HKS_env301>',
              'id="227" name="EventEzStateFlag&lt;HKS_env301&gt;"' in text, True,
              'COMMUNITY: WitchyBND TAE.Template.ER.xml')
    else:
        skips.append('TAE template absent')

    # 6. A worked example against the attacks module's own numbers.
    uchi = {e['slot']: e for e in slot_profile(reg, tables, 9000000, 'both', ('2h_r1_1', '2h_r1_2'))}
    c = uchi['2h_r1_1']['combos'][0]['on_break']
    check('Uchigatana 2H R1 #1 -> #2 on break: gap 18 vs roll at 10', (c['gap'], c['escape']),
          (18, 10), 'attacks module + reaction table')

    # 7. The chained R2 #2 pays its charge-start lead-in, and nothing sets the charging flag
    #    earlier than SpEffect 100280 does.
    gs_id = reg.find_weapon('Greatsword')
    gs_rows = {r['slot']: r for r in ATTACKS.weapon_attacks(reg, gs_id, 'both')}
    gs = {e['slot']: e for e in slot_profile(reg, tables, gs_id, 'both', ('2h_r2_1', '2h_r2_2'))}
    c = gs['2h_r2_1']['combos'][0]['on_break']
    r1, r2 = gs_rows['2h_r2_1'], gs_rows['2h_r2_2']
    lead = r2.get('release_lead_in')
    want = None if lead is None else round(r1['cancel_frame']['r2'] - r1['hit_windows'][0][0]
                                           + lead + r2['hit_windows'][0][0], 1)
    check('Greatsword 2H R2 #1 -> #2: gap includes the R2 #2 release lead-in',
          (c and c['lead_in'], c and c['gap']), (lead, want), 'attacks module')
    check('Greatsword 2H R2 #2 has a release lead-in', lead is not None and lead > 0, True,
          'TAE a136_030510')
    w = reg.weapon[gs_id]
    for start in (30500, 30510):
        cat = ATTACKS.motion_category(w, start, right_hand_fallback=False)
        _, _, events = ATTACKS.resolve_events(cat, start)
        check(f'Greatsword a{cat:03d}_{start:06d} carries no TAE {TAE_SET_GENERAL_FLAG}',
              sum(e.type == TAE_SET_GENERAL_FLAG for e in events or ()), 0, 'TAE')
    fake = {'hit_windows': [(10, 12)], 'cancel_frame': {'r2': 20}}
    check('an R2 follow-up with no known lead-in has no verdict',
          combo(fake, {'hit_windows': [(5, 6)]}, 'r2', reaction(1)), None, 'rule')

    # 8. The one verdict rule.
    check('judge: before / on / after the escape, and nothing locked',
          [judge(9, 10), judge(10, 10), judge(11, 10), judge(3, 0), judge(3, None)],
          ['true', 'tie', 'no', 'no', 'no'], 'rule')
    grid = [(g / 10, e / 10) for g in range(-20, 400, 7) for e in range(-10, 400, 9)] + [(5, 0), (5, None)]
    check('judge_index is judge, link by link, on a grid of gaps and escapes',
          [JUDGE_VERDICTS[int(judge_index(g, 0 if e is None else e))] for g, e in grid],
          [judge(g, e) for g, e in grid], 'rule')

    # 9. Heavy specials: the SpEffects ExecAttack checks, read from the installed bytecode, and the
    #    R2 events it rewrites while one is on.
    if os.path.exists(INSTALLED_HKS):
        src = 'installed HKS bytecode, ExecAttack (dec.lua 1524-1553, 1630-1693)'
        t = heavy_special_speffects()
        check('one-handed swap SpEffects and types', t['one'],
              {1681: 0, 1686: 0, 1811: 1, 1816: 1, 1716: 0, 1721: 0, 102101: 0}, src)
        check("two-handed adds Braggart's Roar 1861 (type 1); left-hand two-handed uses 1683/1688..",
              (t['both'].get(1861), 1861 in t['one'], t['left_both'].get(1683), t['left_both'].get(1813)),
              (1, False, 0, 1), src)
        check('heavy_special_type: Barbaric Roar 1681 -> 0, War Cry 1811 -> 1, Golden Vow 1730 -> None',
              (heavy_special_type({1680, 1681}), heavy_special_type({1810, 1811}), heavy_special_type({1730})),
              (0, 1, None), src)
        f = hks_functions()['ExecAttack']
        pairs = set()
        for i, x in enumerate(f.instrs[:-2]):
            nxt = f.instrs[i + 2]
            if x.name == 'EQ' and x.c & 0x100 and nxt.name == 'LOADK':
                pairs.add((str(f.consts[x.c & 0xFF]), str(f.consts[nxt.bx])))
        check('SPECIAL_SWAP is the rewrite ExecAttack makes (EQ src; JMP; LOADK dst)',
              sorted(p for p in pairs if p[0] in SPECIAL_SWAP and 'HeavySpecial' in p[1]),
              sorted(SPECIAL_SWAP.items()), src)
    else:
        skips.append('heavy specials: ' + INSTALLED_HKS + ' absent')
    sp, _, _ = PR.rows(PR.param_bytes(PR.load(None), 'SpEffectParam'),
                       ['saAttackPowerRate', 'toughnessDamageCutRate', 'saReceiveDamageRate',
                        'changeSuperArmorPoint', 'changeSaPoint', 'physicsAttackPowerRate', 'effectEndurance'])
    sp = {r['id']: r for r in sp}
    check('Barbaric Roar 1681 / 1686 change no poise term (saAttackPowerRate 1, cuts 1, no added poise)',
          [(sp[i]['saAttackPowerRate'], sp[i]['toughnessDamageCutRate'], sp[i]['saReceiveDamageRate'],
            sp[i]['changeSuperArmorPoint'], sp[i]['changeSaPoint']) for i in (1681, 1686)],
          [(1.0, 1.0, 1.0, 0.0, 0.0)] * 2, 'REGULATION SpEffectParam')
    try:
        cmsgs()
        have_graph = True
    except (OSError, ValueError) as e:
        have_graph = False
        skips.append(f'behavior graph: {e!r}')
    if have_graph and anims is not None:
        pata = reg.find_weapon('Blood Pata')
        one = special_heavy_slots(reg, pata, 0, 'one')
        r21 = one.get('r2_1') or {}
        check('Blood Pata roar R2 #1: a042_030605 (own child), lead-in 6 from a042_030600, hits at 15/27/43',
              (r21.get('clip'), r21.get('select'), r21.get('lead_in'),
               [(h['frame'], h['atk_row']) for h in r21.get('hits', [])]),
              ('a042_030605', 'own', 6.0, [(15.0, 302122953), (27.0, 302122954), (43.0, 302122955)]),
              'graph CMSG + TAE + REGULATION')
        two = special_heavy_slots(reg, pata, 0, 'both')
        check('Blood Pata 2H roar rows: R2 #1 963-965, R2 #2 968/969, charged 960/961',
              [sorted({h['atk_row'] for h in two[k]['hits']}) for k in ('2h_r2_1', '2h_r2_2', '2h_r2_1c')],
              [[302122963, 302122964, 302122965], [302122968, 302122969], [302122960, 302122961]],
              'graph CMSG + TAE + REGULATION')
        wc = special_heavy_slots(reg, pata, 1, 'one').get('r2_1') or {}
        check("War Cry (type 1) R2 #1 on the Pata: the Warrior node's a042_030625, lead-in 13",
              (wc.get('clip'), wc.get('lead_in')), ('a042_030625', 13.0), 'graph CMSG + TAE')
        ds = special_stage(reg, reg.find_weapon('Dueling Shield'), 0, 'one', '1End')
        check('a weapon category with no child of its own plays child 0 (Dueling Shield -> a030_030605)',
              ds and (ds['select'], ds['clip']), ('child 0', 'a030_030605'),
              'graph CMSG rule, docs/er-mechanics/chainsaw/cmsg-fallbacks.md section 3b')

    for line in passes:
        print('PASS', line)
    for line in skips:
        print('SKIP', line)
    for line in failures:
        print('FAIL', line)
    print(f'{len(passes)} passed, {len(failures)} failed, {len(skips)} skipped')
    return 1 if failures else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('weapon', nargs='?', help='EquipParamWeapon id or name (default: the set '
                    'in the write-up)')
    ap.add_argument('--grip', choices=('one', 'both'), default='one')
    ap.add_argument('--count', type=int, default=1, choices=(1, 2, 3, 4),
                    help='consecutive-stagger count for the roll gate (default 1)')
    ap.add_argument('--delay', type=int, default=0,
                    help='frames between the hit and the reaction clip starting (default 0)')
    ap.add_argument('--reactions', action='store_true', help='print the reaction table only')
    ap.add_argument('--trade', nargs=2, metavar=('FIRST', 'SECOND'),
                    help='two attacks as <weapon>:<one|both>:<slot>, e.g. '
                    'Greatsword:both:2h_r1_1 Uchigatana:both:2h_r1_1')
    ap.add_argument('--offset', type=int, default=0,
                    help='with --trade: frames after FIRST that SECOND starts')
    ap.add_argument('--poise', type=float, nargs=2, default=(5.1, 5.1),
                    metavar=('FIRST', 'SECOND'),
                    help='with --trade: armor poise of each side, internal units (menu / 10)')
    ap.add_argument('--regulation')
    ap.add_argument('--json', action='store_true')
    ap.add_argument('--selftest', action='store_true')
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if a.reactions:
        print_reactions()
        return 0
    reg = ATTACKS.Regulation(a.regulation)
    tables = Tables(reg, a.regulation)
    if a.trade:
        sides = []
        for spec in a.trade:
            name, grip, slot = spec.rsplit(':', 2)
            rows = slot_profile(reg, tables, reg.find_weapon(name), grip, (slot,))
            if not rows:
                raise SystemExit(f'{spec}: no such slot')
            sides.append(rows[0])
        out = trade(tables, sides[0], sides[1], a.offset, a.poise[1], a.poise[0])
        print(json.dumps(out, indent=1))
        return 0
    targets = ([(a.weapon, a.grip, None)] if a.weapon else DEFAULT_SET)
    result = []
    for name, grip, slots in targets:
        wid = reg.find_weapon(name)
        rows = slot_profile(reg, tables, wid, grip, slots, a.delay, a.count)
        label = f'{reg.weapon_names.get(wid)} ({wid}) {"2H" if grip == "both" else "1H"}'
        result.append({'weapon': wid, 'name': label, 'slots': rows})
        if not a.json:
            print_profile(label, rows)
    if a.json:
        print(json.dumps(result, indent=1, default=str))
    else:
        print('\nlvl = AtkParam dmgLevel; brk/int = reaction level with poise broken / intact; '
              'att = attacker frames from first hit to its first action; defB = defender frames '
              'to its first action on break; advB/advI = defB - att on break / poise intact.')
    return 0


if __name__ == '__main__':
    sys.exit(main())
