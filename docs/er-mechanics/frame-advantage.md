# Frame advantage, hitstun and true combos (player vs player)

Labels, as in the other `docs/er-mechanics/*.md`: **VERIFIED** = a regulation value (installed
1.17.1 `regulation.bin`) or code read out of the executable. EXE addresses are 1.16.2 VAs from the
named Ghidra dump on :8765 (shift 0 against `eldenring-deobf.bin`); the running game is 2.7.2.0,
so find one on `eldenring-deobf-1.17.2.bin` by its bytes before using it there
(`docs/game-build.md`). **TAE** = decoded from the player TimeAct (`a00.tae` for reactions, the weapon
TAEs through `scripts/er-mechanics-attacks.py`) or the behavior graph `c0000.behbnd`
(`scripts/er-behbnd-attack-map.py`). **COMMUNITY** = the curated decompile of the player behavior
script `c0000.hks` for ER 1.08.1 (ividyon/EldenRingHKS, shipped in Smithbox's
`Documentation/ER/c0000.hks`), or another outside source. The installed script is compiled
HavokScript and was not decompiled here; the selftest only checks that the names the decompile
relies on are present in it. **INFERRED** = fits the data, consumer not traced. Nothing was
launched; no number here has runtime proof.

Tool: `python3 scripts/er-mechanics-frame-advantage.py` (section 8 for commands). Selftest 49/49
(2026-12-02). Every true-combo verdict is one row of the table in section 5a.

## 0. What an optimizer needs

1. **A hit that does not break poise causes no hitstun.** With poise intact, small, middle, large,
   push and minimum hits are remapped to level 0, and level 0 plays only an additive flinch that
   leaves the defender's current action running (VERIFIED remap, COMMUNITY HKS). The defender can
   act on the frame of the hit, and a defender mid-swing keeps swinging. Frame advantage on such a
   hit is minus the attacker's own remaining recovery.
2. **A few damage levels react even with poise intact** (VERIFIED, SpEffect 6352): exlarge plays
   small blow, small blow plays middle, ex blast plays exlarge, and fling, upper and breath play
   themselves. Greatsword and Giant-Crusher charged R2 #2 and the Giant-Crusher guard counter are
   fling (level 6), so they knock the defender down whatever their poise.
3. **On a poise break the defender plays the attack's own `dmgLevel`** (or `dmgLevel_vsPlayer` when
   set; 243 AtkParam_Pc rows set it, none of the slots below). Poise then refills to full two
   toughness updates later, so the next hit breaks only if it alone reaches the full pool.
4. **Rolling out of a stagger is gated by a consecutive-stagger count** (COMMUNITY HKS + TAE): the
   first small stagger can roll on frame 10, the second on 7, the third on 4, the fourth on 0.
   Middle: 25/10/5/0. Large: 35/15/5/0. A roll has i-frames from its first frame (TAE).
5. **No chain in the four weapons below is a true combo on a poise break.** The next R1 lands
   18 (Uchigatana), 12-18 (Erdsteel Dagger) or 37-39 (Greatsword, Giant-Crusher) frames after the
   first, and the defender can roll on frame 10 (small, minimum) or 35 (large). A chained R2 #2
   first plays its charge-start clip until SpEffect 100280 lets the release through (section 5),
   which adds 8-15 frames: Uchigatana 2H R2 #1 -> #2 is 35 against 25, Giant-Crusher 49.6 against
   35. Over the 324 RL 150 sweep rows, 2 R2 #1 -> #2 links are true or tie on a break (93 were
   before the lead-in was counted).
6. **Trades** are decided by poise alone: the side hit first is interrupted only if that hit breaks
   its poise, with the hyperarmor bonus added while its window covers that frame.

## 1. Which reaction a player defender plays

### The level written for the behavior script (VERIFIED, 1.16.2)

```
CSChrDamageModule::HitChr 0x1404445e0
  level = ChrIns::GetDamageLevel 0x1406901d0
        = AtkParam.dmgLevel, or FUN_140d22e90(AtkParam.dmgLevel_vsPlayer) when the defender
          is a player and dmgLevel_vsPlayer != 0
  -> ChrDamageModule::ApplyDamage 0x1404497d0
       FUN_140486bf0: toughness (poise) damage is applied here, before the reaction is chosen
       -> FUN_140446750 -> FUN_140445960 -> FUN_140445b20:
            actionFlag->damageLevel (+0x1c) = FUN_140690250(level)
            actionFlag->receivedDamageType (+0x34), guardLevel (+0x20)

FUN_140690250(level):
  if guarded or level == 0: keep level
  elif toughness slot 6 (0x140486ba0) is true        # max > 1.19e-7, current > 0, not dead
      v = FUN_1404f8700: for a player (ChrIns vtable +0x118),
          SpEffectParam[toughness slot 9 (0x1404878c0)].dmgLv_*[level]   # byte at row+0x148+level
  else                                               # poise broken
      v = FUN_1404f8640: the highest-priority SpEffect with spCategory 1001, else 0
  return REMAP[v] if 0 < v < 13 else level           # FUN_140d22e90, table at 0x142bafc88
REMAP = 0, 0, 8, 1, 2, 3, 7, 4, 6, 9, 5, 10, 11
```

- Toughness slot 9 returns `ToughnessParam[current row].spEffectId`. Only when the row is missing
  does it fall back to 6350 + tier, the tier chosen by `toughnessDurablityUnk` against
  30/50/70/100 (floats at 0x143b179f0, base at 0x143b17a00). VERIFIED.
- REGULATION: 58 of the 60 `ToughnessParam` rows, row 0 (no hyperarmor window) and every weapon
  hyperarmor row among them, name SpEffect **6352**. Rows 50 and 51 name 6353, which maps every
  level to 1 (none), so a window on those rows suppresses every reaction.
- The per-level byte is `SP_EFFECT_PARAM_ST.dmgLv_*`. The Smithbox paramdef puts `dmgLv_None` at
  +0x148, the offset the EXE reads (selftest checks both paramdef variants).

SpEffect 6352, i.e. what each level becomes while poise holds (VERIFIED):

| level | name (paramdef field) | 6352 value | plays with poise intact |
|---|---|---|---|
| 1 | small (`dmgLv_S`) | 1 | 0 none |
| 2 | middle (`dmgLv_M`) | 1 | 0 none |
| 3 | large (`dmgLv_L`) | 1 | 0 none |
| 4 | exlarge (`dmgLv_BlowM`) | 6 | 7 small blow |
| 5 | push | 1 | 0 none |
| 6 | fling (`dmgLv_Strike`) | 0 | 6 fling (kept) |
| 7 | small blow (`dmgLv_BlowS`) | 4 | 2 middle |
| 8 | minimum (`dmgLv_Min`) | 1 | 0 none |
| 9 | upper (`dmgLv_Uppercut`) | 0 | 9 upper (kept) |
| 10 | ex blast (`dmgLv_BlowLL`) | 7 | 4 exlarge |
| 11 | breath | 0 | 11 breath (kept) |

The level names 1..11 match the behavior-graph states `DamageLv1_Small` .. `DamageLv11_Breath`
(TAE) and the paramdef field order; the numeric constants themselves live in a script file that
is not in the extraction, so the pairing is COMMUNITY + TAE, not traced.

### Poise refill (VERIFIED, `FUN_140486bf0` / update `FUN_140486e50`)

When a hit takes current toughness to 0 or below it is clamped to 0, `field_0x2a` and
`field_0x2c` are set, and `FUN_14047e540` raises bit 3 of `actionFlag+0x2c` and sets the
knockback distance. The next update copies `field_0x2a` into `field_0x2b`; the update after
that sees `field_0x2b` and refills current toughness to max. Without a break, a separate timer
(`field_0x20`, reset by hits whose `+0x24` flag is set) refills to max when it runs out. So the
second hit of a string meets a full pool. The update runs once per character update (INFERRED:
once per frame).

### What the behavior script does with the level (COMMUNITY, `ExecDamage`)

- Level 0 -> `ExecAddDamage`: sets `AddDamageLv0_Blend` and fires `W_AddDamageLv0` with
  `ExecEventNoReset` on the additive state machine `AddDamageLv0_SM` (clips `a000_010000..2`), and
  returns FALSE, so the caller's state is not changed. Those clips carry no JumpTable events at all
  (TAE), so they cannot close any action window.
- Levels 1, 2, 3, 5, 8 (and weak point) call `CalcDamageCount` and fire `W_DamageLv<n>_...`.
  Levels 4, 6, 7, 9, 10, 11 call `ResetDamageCount` (`DamageCount = 0`, `UseChainRecover = 0`).
  The level numbers are the `DAMAGE_LEVEL_*` constants 0-11 of `common_define.hks` (NONE, SMALL,
  MIDDLE, LARGE, EXLARGE, PUSH, FLING, SMALL_BLOW, MINIMUM, UPPER, EX_BLAST, BREATH; the
  extracted 1.17.2 decompile, `~/er-extract/1172-20261021-hks-decompiled/common_define.dec.lua`).
- `CalcDamageCount` does not always count (VERIFIED, installed 1.17.2 `c0000.hks`, sha256
  `bb8e5e9d...`, instrs 5-20, src 4495-4497): when `env(334, 9)` is true it sets
  `UseChainRecover = 1` and returns with `DamageCount` unchanged; otherwise it adds one and sets
  `UseChainRecover = 1` (instrs 21-34). `env(334, n)` is true when the received hit's AtkParam
  `atkBehaviorId` (+0x82) or `atkBehaviorId_2` (+0x194) equals n (HksEnv case 0x44, handler
  0x140411c87, comparing `actionFlag+0x24` / `+0x25`, which 0x140446285 writes). On regulation
  1.17.3, 1731 AtkParam_Pc rows carry 9 in `atkBehaviorId` and 13 in `atkBehaviorId_2`, among
  them Witching Hour Slash's two middle hits (700000273 / 274). `ExecEvasion` gates a count of 0
  as 1 (`DamageCount <= 1`), so such a hit keeps the gate the earlier hits set.
  `er-mechanics-frame-advantage.raises_damage_count` applies it; its selftest reads the bytecode.
- Large plays `W_DamageLarge2` (5350..) instead of `W_DamageLv3_Large` when `env(334, 3)` is
  true: an AtkParam `atkBehaviorId` or `atkBehaviorId_2` of 3 (the same HksEnv case). Both are in
  the table; no model picks `DamageLarge2` yet.
- `ExecDamage` is called from `ExecPassiveAction`, which every damage state runs first each update
  through `DamageCommonFunction`, so a hit taken during a stagger is evaluated again: a level-0
  hit (poise refilled) leaves the stagger running (it only plays the additive flinch), a new break
  restarts it. The escape clock therefore counts from the last hit that locked a damage state
  (VERIFIED in the installed 1.17.2 bytecode), which `er-mechanics-combo.Model.verdict_side` and
  the sweep's `stagger_walk` follow.
- Guarded hits branch to guard reactions (`GetGuardLevelAction`), not covered here.

## 2. Reaction timings (TAE, `a00.tae`; `--reactions`)

Frames at 30 fps from the reaction clip's first frame. R1/R2/guard/move use the same JumpTable
input/cancel pairs as the attacks doc (section 4 there). The roll additionally needs the HKS gate
in section 3. Every clip of a state was read; they agree except where a spread is shown.

| level | reaction | clips | clip len | R1 | R2 | guard | move | roll after 1st/2nd/3rd/4th consecutive stagger |
|---|---|---|---|---|---|---|---|---|
| 0 | none (additive flinch) | 010000..010002 | 15 | 0 | 0 | 0 | 0 | 0 (not locked) |
| 8 | minimum | 005000..005002 | 15 | 7 | 7 | 10 | 11 | 10 / 7 / 4 / 0 |
| 1 | small | 005100..005134 (20) | 34 | 7 | 7 | 10 | 15 | 10 / 7 / 4 / 0 |
| 2 | middle | 005200..005234 (20) | 57 | 24 | 24 | 25 | 28 | 25 / 10 / 5 / 0 |
| 3 | large | 005300..005334 (20) | 60 | 30 | 30 | 35 | 37 | 35 / 15 / 5 / 0 |
| 3 | large (`DamageLarge2`) | 005350..005353 | 74 | 40 | 40 | 41 | 57 | 40 / 15 / 5 / 0 |
| 5 | push | 005500..005530 | 55 | 35 | 35 | 40 | 43 | 35 / 15 / 5 / 0 |
| 7 | small blow | 005400..005430 | 105 | 93 | 93 | 95 | 95 | 36 |
| 4 | exlarge | 005450..005480 | 120 | 107 | 107 | 109 | 111 | 50 |
| 10 | ex blast | same clips as exlarge | 120 | 107 | 107 | 109 | 111 | 50 |
| 6 | fling | 005700 | 80 | 59 | 59 | 59 | 61 | 23 |
| 9 | upper | 005710..005712 | 109 | 89-99 | 89-99 | 89-99 | 91-101 | 63 |
| 11 | breath | 005600..005630 | 120 | 112-116 | 112-116 | 114-118 | 116-120 | 50 |

- The TAE opens the roll input and cancel (JumpTable 25/26) from frame 0 in every small, middle,
  large, push and minimum clip; the later numbers come from the HKS gate. For levels that reset
  `DamageCount` the gate is off and the TAE window is the answer (the knockdown ones fire
  `W_EStepDown` for exlarge, per `ExecEvasion`'s `ESTEP_DOWN`).
- Every stagger clip also carries JumpTable 71 (`SetPoiseBrockenState` on the super-armor module)
  for its whole length, and JumpTable 111/112 (`EMERGENCYSTEP` input and cancel) on its first 3-5
  frames (0-3 in `005100`, 0-5 in `005300`).
  The emergency step needs `L1` held and `IsEmergencyEvasionPossible` (COMMUNITY
  `GetEvasionRequest`); what grants it was not traced, so it is not treated as an escape.
- Standing roll clips `a000_027100..027127` have JumpTable 8 (i-frames) from frame 0 (TAE), so the
  roll's first frame is already invulnerable.

## 3. Rolling out: the consecutive-stagger gate (COMMUNITY + TAE)

`ExecEvasion` (1.08.1 decompile), when the request is a roll and `UseChainRecover` is set:

```
DamageCount >= 4: needs env(GetEventEzStateFlag, 5)
DamageCount == 3: flag 4
DamageCount == 2: flag 3
DamageCount <= 1: flag 2
```

The flags are TAE event 227 (`EventEzStateFlag<HKS_env301>` in WitchyBND's template, arg 0 = flag
id). In `a000_005100` flag 2 opens on frame 10, 3 on 7, 4 on 4, 5 on 0 (TAE). `DamageCount` is
cleared by rolling, backstepping, jumping, by any action taken out of a damage state
(`DamageCommonFunction`), and by that function on every update its clip's move cancel is open
(`env(2000)`, instrs 238-248 of the installed 1.17.2 bytecode, `VERIFIED`; section 5a "Whole
strings"), so it counts staggers taken back to back, each before the last one's move cancel. The installed
1.17.1 `c0000.hks` contains `UseChainRecover`, `DamageCount`, `DamageCommonFunction`,
`ExecAddDamage`, `W_AddDamageLv0` and the stagger events (selftest). The ladder above is the
installed 1.17.2 `ExecEvasion` (src 3911-3929: `DamageCount <= 1` -> flag 2, `== 2` -> 3, `== 3`
-> 4, else 5); a hit with `atkBehaviorId` 9 does not move the count (section 1).

## 4. Frame advantage per attack slot

Definition used by the tool, measured from the attack's first hit frame:

```
attacker_ready = min(cancel_frame over r1, r2, dodge, guard, move) - first hit frame
defender_ready = delay + min(R1, guard, roll[count]) of the reaction clip    (0 if not locked)
advantage      = defender_ready - attacker_ready      (positive: the attacker acts first)
```

`delay` (frames between the hit and the reaction clip starting) is 0 by default and is not known
(section 9). Hitting later in the hit window raises the advantage one for one. `count` = which
consecutive stagger this is (default 1).

Columns: `hit` = hit window; `lvl` = AtkParam `dmgLevel`; `break`/`intact` = reaction level with
poise broken / holding; `att` = attacker_ready; `def` = defender_ready on a break (and the
action); `adv break`/`adv intact` = advantage. All regulation 1.17.1, `DamageCount` 1.

### Greatsword 4000000, two-handed

| slot | hit | lvl | break | intact | att | def (break) | adv break | adv intact |
|---|---|---|---|---|---|---|---|---|
| R1 #1 | 21-25 | 3 | 3 large | 0 | 16 | 30 R1 | +14 | -16 |
| R1 #2 | 22-26 | 3 | 3 | 0 | 17 | 30 | +13 | -17 |
| R1 #3 | 23-27 | 3 | 3 | 0 | 23 | 30 | +7 | -23 |
| crouch R1 | 14-16 | 3 | 3 | 0 | 16 | 30 | +14 | -16 |
| R2 #1 | 17-21 | 3 | 3 | 0 | 20 | 30 | +10 | -20 |
| R2 #2 | 21-23 | 3 | 3 | 0 | 22 | 30 | +8 | -22 |
| charged R2 #1 | 48-53 | 3 | 3 | 0 | 25 | 30 | +5 | -25 |
| charged R2 #2 | 60-63 | 6 | 6 fling | 6 fling | 23 | 23 roll | 0 | 0 |

### Giant-Crusher 23110000, two-handed

| slot | hit | lvl | break | intact | att | def (break) | adv break | adv intact |
|---|---|---|---|---|---|---|---|---|
| R1 #1 | 22-25 | 3 | 3 | 0 | 15 | 30 R1 | +15 | -15 |
| R1 #2 | 25-28 | 3 | 3 | 0 | 12 | 30 | +18 | -12 |
| R1 #3 | 27-30 | 3 | 3 | 0 | 21 | 30 | +9 | -21 |
| crouch R1 | 19-21 | 3 | 3 | 0 | 21 | 30 | +9 | -21 |
| R2 #1 | 32-34 | 3 | 3 | 0 | 17 | 30 | +13 | -17 |
| R2 #2 | 18-20 | 3 | 3 | 0 | 24 | 30 | +6 | -24 |
| charged R2 #1 | 58-60 | 6 | 6 fling | 6 fling | 18 | 23 roll | +5 | +5 |
| charged R2 #2 | 53-55 | 6 | 6 fling | 6 fling | 26 | 23 roll | -3 | -3 |

### Uchigatana 9000000, two-handed

| slot | hit | lvl | break | intact | att | def (break) | adv break | adv intact |
|---|---|---|---|---|---|---|---|---|
| R1 #1 | 14-17 | 1 | 1 small | 0 | 3 | 7 R1 | +4 | -3 |
| R1 #2 | 15-19 | 1 | 1 | 0 | 5 | 7 | +2 | -5 |
| R1 #3 | 13-17 | 1 | 1 | 0 | 5 | 7 | +2 | -5 |
| R1 #4 | 13-17 | 1 | 1 | 0 | 7 | 7 | 0 | -7 |
| R1 #5 | 17-20 | 1 | 1 | 0 | 14 | 7 | -7 | -14 |
| crouch R1 | 12-15 | 1 | 1 | 0 | 10 | 7 | -3 | -10 |
| R2 #1 | 13-16 | 2 | 2 middle | 0 | 11 | 24 R1 | +13 | -11 |
| R2 #2 | 9-13 | 2 | 2 | 0 | 18 | 24 | +6 | -18 |

### Erdsteel Dagger 1150000, one-handed

| slot | hit | lvl | break | intact | att | def (break) | adv break | adv intact |
|---|---|---|---|---|---|---|---|---|
| R1 #1 | 10-12 | 8 | 8 minimum | 0 | 4 | 7 R1 | +3 | -4 |
| R1 #2 | 8-10 | 8 | 8 | 0 | 4 | 7 | +3 | -4 |
| R1 #3 | 9-11 | 8 | 8 | 0 | 4 | 7 | +3 | -4 |
| R1 #4 | 8-10 | 8 | 8 | 0 | 4 | 7 | +3 | -4 |
| R1 #5 | 9-11 | 8 | 8 | 0 | 4 | 7 | +3 | -4 |
| R1 #6 | 14-16 | 1 | 1 small | 0 | 14 | 7 | -7 | -14 |
| crouch R1 | 10-12 | 8 | 8 | 0 | 7 | 7 | 0 | -7 |
| R2 #1 | 12-15 | 8 | 8 | 0 | 9 | 7 | -2 | -9 |
| R2 #2 | 5-8 | 8 | 8 | 0 | 16 | 7 | -9 | -16 |

- Crouch R1: Greatsword reads its own `a026_032310`; Giant-Crusher (`a031`), Uchigatana (`a029`)
  and Erdsteel Dagger (`a020`) have no crouch clip and use the rolling R1's, the attacks doc's
  fallback. Its row therefore equals the rolling R1 for those three.
- Clip sources for the R2s: Greatsword `a136`, Giant-Crusher `a197`, Erdsteel Dagger `a103` (each
  weapon's `spAtkcategory`); everything else from `wepmotionCategory` (a26, a31, a29, a20).
- The defender's earliest action after small, middle and large is R1, not the roll. An R1 out of a
  stagger has no i-frames, so for escaping the roll frame is what matters; `roll_advantage` in the
  JSON gives that difference.

## 5. True combos

A follow-up is a true combo when its first hit frame comes before the defender's first escape
(roll, which is invulnerable from its first frame, or guard) out of the reaction the first hit
caused. `gap` = frames from the first hit's first frame to the follow-up's first hit frame,
through the attacker's cancel into it. The follow-ups modelled are the ones the HKS plays by
default (COMMUNITY): R1 #n -> R1 #n+1 through the R1 cancel, uncharged R2 #1 -> R2 #2 through
the R2 cancel.

### The chained R2 #2 pays a release lead-in

R2 #1 -> R2 #2 does not go straight to the clip that hits. `AttackRightHeavy1End_onUpdate`
(COMMUNITY, Smithbox `c0000.hks` line 7778; the two-handed `AttackBothHeavy1End` likewise) sends
R2 to `W_AttackRightHeavy2Start`, and `AttackRightHeavy2Start_onUpdate` (line 7788) moves on to
`W_AttackRightHeavy2End` only when R2 is up and
`GetGeneralTAEFlag(TAE_FLAG_CHARGING) == 1 or GetSpEffectID(100280)`. The R2 #2 hit frames are
measured from the start of the End clip, so `gap` includes `lead_in` = the first frame of
SpEffect 100280 in the Start clip (`er-mechanics-attacks.release_lead_in`, real frames). A link
whose lead-in cannot be read (Start clip or its SpEffect event absent) gets no verdict (None)
instead of an optimistic one.

The flag half of the gate cannot open the release earlier (VERIFIED, 1.16.2, plus TAE):

- `GetGeneralTAEFlag` (the `HksEnv` case, `FUN_1404167b0`) tests bit n of
  `CSChrBehaviorDataModule+0x308`.
- `PreBehaviorSafe` clears that field every frame (`FUN_1404146b0`, `mov qword [rcx+0x308], 0`).
- Its only setter, `0x140416930` (`bts`), is reached from `CSChrTaeAnimEvent::ExecuteThreadOne`
  for TAE event 600 (`cmp eax, 0x258; je 0x14042e764`), with bit = the event's first argument
  (WitchyBND names it `EnableBehaviorFlags`, `Mask (0-63)`).
- None of the 1164 player R2 Start/End clips (0305xx, 0325xx, 0405xx, 0425xx in every `a*.tae`)
  carries an event 600, so whatever number `TAE_FLAG_CHARGING` is, the flag is never set in
  them. SpEffect 100280 is the only way through.
- The Start clips apply 100280 with TAE 67; 66 and 67 both reach
  `CSChrTaeAnimEvent::AddSpEffect` (0x14042bfd0, 67 with `doNotSync` set), so that window is the
  one that counts.

| string | gap (lead-in) | escape on break (1st stagger) | verdict |
|---|---|---|---|
| Greatsword 2H R1 #1 -> #2 | 37 | 35 (large: roll/guard) | no |
| Greatsword 2H R1 #2 -> #3 | 39 | 35 | no |
| Greatsword 2H R2 #1 -> #2 | 55.2 (14.2) | 35 | no |
| Giant-Crusher 2H R1 #1 -> #2 | 37.4 | 35 | no |
| Giant-Crusher 2H R1 #2 -> #3 | 39 | 35 | no |
| Giant-Crusher 2H R2 #1 -> #2 | 49.6 (14.6) | 35 | no |
| Uchigatana 2H R1 #1 -> #2, #2 -> #3, #3 -> #4 | 18 | 10 (small: roll) | no |
| Uchigatana 2H R1 #4 -> #5 | 24 | 10 | no |
| Uchigatana 2H R2 #1 -> #2 | 35 (15) | 25 (middle: roll/guard) | no |
| Erdsteel Dagger R1 #n -> #n+1 (n = 1..4) | 12-13 | 10 (minimum: roll) | no |
| Erdsteel Dagger R1 #5 -> #6 | 18 | 10 | no |
| Erdsteel Dagger R2 #1 -> #2 | 20 (8) | 10 | no |

Over the 324 rows of `er-builds-pvp.py --rl 150`, R2 #1 -> #2 on a break went from 80 true and 13
tie without the lead-in to 1 true and 1 tie with it, both Raptor Talons (2H 24.9 against 25, 1H
25 against 25). The 5 twinblade rows have no verdict either way.

- **On a non-break nothing is a true combo**: level 0 does not lock the defender at all. The only
  exceptions are the always-reacting levels of section 1 (fling, upper, breath, and exlarge /
  small blow / ex blast in their reduced form).
- `tie` = the follow-up lands on the same frame the roll can start; the order of the hit and the
  defender's behavior update on that frame decides, and it was not traced.
- If the follow-up also breaks poise (it has to reach the full pool again, section 1), the
  stagger restarts at that hit with `DamageCount` + 1 (+ 0 for an `atkBehaviorId` 9 hit, section
  1, whose slot record carries `raises_damage_count: false`), and the next gap is judged against
  the earlier gate (`--count 2`: small 7, middle 10, large 15). Back-to-back breaks therefore get
  easier to roll out of, which is what the gate exists for.
- Not modelled by `frame-advantage.py`: the R2s and movement attacks -> R1 #2, which the HKS sends
  through `*SubStart` clips (`030080..030091`, `032080..032091`) that carry no hitbox (TAE).
  `er-mechanics-combo.Model.same_links` models them, with the SubStart lead-in
  (`substart_lead`: the clip's EzState flag 0, else its end; its selftest checks the move to R1 #2),
  and `er-mechanics-true-combo-sweep.py` writes them as `substart` lines. Over the 605 base weapons
  (2026-12-01), 23 one-handed and 17 two-handed are true on a break, the axes', claws' and estocs'
  charged R2 -> R1 #2 among them: Battle Axe 33.9 against 35 one-handed, 32.9 two-handed.

### A weapon's skill into R1 / R2 #1

`er-mechanics-true-combo-sweep.py` (`skill` lines) measures a one-shot skill's opening, its early
release (SpEffect 100285) and its follow-ups into the attack the behavior script plays out of them.
The route is `VERIFIED` in the compiled `c0000.hks` (`er-hks-disasm.py --dump`), and the sweep runs
the state functions' bytecode rather than copying their lists:

- `SwordArtsOneShot_onUpdate` loads R1 #1 / R2 #1 Start for both grips (instrs 29-32) and passes them
  to `ArtsCommonFunction(r1, r2, l1, l2, b1, b2, ...)`, which calls `ExecAttack`.
- In a 100054 / 100055 window R1, and in 100050 / 100051 R2, plays the skill's follow-up instead
  (`W_SwordArtsOneShotComboEnd(_2)`, instrs 33-78).
- After those, R1 is overridden by skill type (`c_SwordArtsID` = `swordArtsTypeNew`): the rolling R1
  for 157 and 113 (instrs 79-88), R1 #2 for 1, 2, 6, 7, 65, 130, 131, 170, 171, 191, 198, 243, 283,
  300 and 370 (instrs 89-150). Stamp (Upward Cut) is type 6, so its opening's R1 is R1 #2.
- `SwordArtsChargeCancelEarly_onUpdate` (the tap) has its own R1 #2 list, 198, 283, 300 and 370, and
  `SwordArtsOneShotComboEnd_onUpdate` sends R1 to the rolling R1 for 113 only.
- The R2 target is a Start clip, so the R2 pays `release_lead_in` (above).

A skill hits more than once, and section 1 decides which hit the gap counts from: each hit is
evaluated again inside a stagger, a hit that empties the (refilled) pool restarts the stagger with
`DamageCount` + 1 (+ 0 when its AtkParam carries `atkBehaviorId` 9), and one that does not leaves it
running. So the verdict depends on the victim's poise. Sword of Night's Witching Hour Slash: its
opening hits at f54 and f60 for 189 PvP poise each (AtkParam 700000273 / 274: poise 7,
`FinalDamageRateParam` 10000 `saRate` 2.7, middle, `atkBehaviorId` 9, so neither moves
`DamageCount`) and at f73 for 351 (700000275, large, `atkBehaviorId` 0), and R1 / R2 open at f86.

| victim menu poise | what the hits do | R1 #1 (f99) / R2 #1 (f101) |
|---|---|---|
| up to 189 | break at f54 (escape f79), again at f60 (DamageCount still 0: escape 25, f85), again at f73 (large, DamageCount 1: escape 35, f108) | gap 26 / 28 against 35: true |
| 189 - 351 | break at f60 (escape f85), again at f73 (large, DamageCount 1: escape f108) | true |
| 351 - 378 | break at f60 (escape f85); f73 leaves the refilled pool | free at f85: no |
| 378 - 729 | break at f73 (large, escape 35, f108) | gap 26 / 28 against 35: true |
| over 729 | no break | no |

Two-handed, R1 #1 lands at gap 27, R2 #1 at 28, over the same ranges. Every build of the RL 140-160
pool is under 133.3 (`er-mechanics-combo.Model.poises`), so the link is true against all of them
(`stagger` 1.0). The tap 040001 is true for 0 - 175.5 and 189 - 364.5. The previous table, which let
every middle and large hit add to `DamageCount`, freed a victim of up to 351 at f70 or f88 and found
the link true against none of the pool; the bypass was read from the installed bytecode on
2026-12-01. Not established: whether the pool refills between a skill's hits for any reason other
than a break (`INFERRED` it does not; the refill timer is 30 s), bullets (left out; whether Witching
Hour Slash fires one was not read), knockback out of reach (not applied).

### A buff's swapped-in R2: Barbaric Roar, War Cry and the rest (2026-12-02)

**Route (VERIFIED, installed 1.17.2 `c0000.hks`, decompile
`~/er-extract/1172-20261021-hks-decompiled/c0000.dec.lua`).** On an R2 request `ExecAttack` (dec.lua
1524-1553 one-handed, 1630-1693 two-handed) looks up `env(1116, id)` for a list of SpEffects and
writes `AttackRightHeavySpecialType`; while any of them is on it rewrites `W_Attack*Heavy1Start` ->
`*HeavySpecial1Start`, `Heavy1SubStart` -> `HeavySpecial1SubStart` and `Heavy2Start` ->
`HeavySpecial2Start`. The list is read out of the bytecode by
`FA.heavy_special_speffects` (selftest 9): one-handed 1681 / 1686 (Barbaric Roar), 1716, 1721,
102101 -> type 0 and 1811 / 1816 (War Cry) -> type 1; two-handed the same plus Braggart's Roar 1861
-> type 1; a two-handed left weapon reads 1683 / 1688, 1813 / 1818 / 1863, 1718, 1723, 102106.
Barbaric Roar's cast applies 1680 and 1682, which cycle to 1681 / 1683 (`cycleOccurrenceSpEffectId`,
REGULATION).

The states play behavior-graph CMSG nodes (TAE, `er-behbnd-cmsg-fallbacks.py --json`): type 0
`AttackRightHeavySpecial1Start/1End/2Start/2End_CMSG` (animIds 030600 / 030605 / 030610 / 030615),
type 1 the `...HeavySpecialWarrior...` nodes (030620 .. 030635), two-handed `AttackBoth...` +2000.
Each picks its clip by the weapon category (`FUN_1403f1d40`: `spAtkcategory`, then
`wepmotionCategory`) with the CMSG rule (`chainsaw/cmsg-fallbacks.md` section 1, VERIFIED): own
child, else `a000_`, else child 0 (a030 for type 0, a022 for type 1). The Pata (`spAtkcategory` 220
has no 0306xx clip, `wepmotionCategory` 42 does) plays its own `a042_*` children. Start and End gate
the release exactly as the plain R2 does (dec.lua 8523-8542: R2 up and `TAE_FLAG_CHARGING` or
SpEffect 100280), so an uncharged swapped R2 pays its Start clip's lead-in.

What each state's `AttackCommonFunction` call hands on (dec.lua 8544-8575 one-handed, 9067-9102
two-handed; the sweep runs the bytecode, `ArtsRoutes` with `ATTACK_COMMON`):

| state | R1 plays | R2 plays (rewritten while the buff is on) |
|---|---|---|
| `HeavySpecial1Start` (charged R2 #1), `HeavySpecial1End` (R2 #1) | R1 #1 (`W_AttackRightLight1` / `W_AttackBothLight1`) | `Heavy2Start` -> `HeavySpecial2Start` (R2 #2) |
| `HeavySpecial2Start` (charged R2 #2), `HeavySpecial2End` (R2 #2) | R1 #1 | `Heavy1Start` -> `HeavySpecial1Start` (R2 #1) |

So the R1 after a swapped R2 is **R1 #1, played directly**; there is no SubStart clip on this route
(the plain R2's End sends R1 to `W_AttackRightLightSubStart`, dec.lua `AttackRightHeavy1End`).

**The buff changes no poise term (VERIFIED, REGULATION SpEffectParam, selftest 9).** 1681 and 1686
carry `physicsAttackPowerRate` 1.075, `changeStrengthPoint` 5 and a 40 s / 6 s duration;
`saAttackPowerRate`, `toughnessDamageCutRate`, `saReceiveDamageRate` are 1 and `changeSuperArmorPoint`,
`changeSaPoint` 0. What changes poise damage is that the swapped-in AtkParam rows replace the plain
R2's.

**Blood Pata (21511100) with Barbaric Roar.** Rows read from the regulation through the graph's
clips (`FA.special_heavy_slots`, selftest 9); PvP poise = `poise_damage` x 10 x `saRate`
(`saWeaponDamage` 5, `FinalDamageRateParam` 2200100 `saRate` 2.2 on the R2 rows, 2200105 2.75 on the
charged ones); hitstop = `hitStopTime` x 30 (0.03 s -> 0.9 f, 0.08 s -> 2.4 f).

| attack (clip) | hit (real frame from the press) | AtkParam | dmgLevel | `atkBehaviorId` 9 (no DamageCount) | PvP poise |
|---|---|---|---|---|---|
| 1H R2 #1 (a042_030600 lead-in 6, a042_030605) | 1 (f15) / 2 (f27) / 3 (f43) | 302122953 / 954 / 955 | 1 small / 2 middle / 2 middle | yes / no / no | 110 / 110 / 165 |
| 1H R2 #2 (a042_030610 lead-in 8, a042_030615) | 1 (f18) / 2 (f35) | 302122958 / 959 | 2 / 2 | yes / no | 110 / 132 |
| 1H charged R2 #1 (a042_030600) | f27 / f38 / f55 | 302122950 / 951 / 952 | 1 / 2 / 2 | yes / yes / no | 206 / 206 / 275 |
| 1H charged R2 #2 (a042_030610) | f28 / f47 | 302122956 / 957 | 2 / 2 | yes / no | 165 / 275 |
| 2H R2 #1 (a042_032600 lead-in 6, a042_032605) | f15 / f28 / f43 | 302122963 / 964 / 965 | 1 / 2 / 2 | yes / yes / no | 132 / 132 / 198 |
| 2H R2 #2 (a042_032610 lead-in 7, a042_032615) | f16 / f34 | 302122968 / 969 | 2 / 2 | yes / no | 132 / 154 |
| 2H charged R2 #1 (a042_032600) | f27 / f39 / f55 | 302122960 / 961 / 961 | 1 / 2 / 2 | yes / yes / yes | 247.5 each |
| 2H charged R2 #2 (a042_032610) | f29 / f47 | 302122966 / 967 | 2 / 2 | yes / no | 206 / 344 |

The links, from `er-mechanics-true-combo-sweep.py --table "Blood Pata" --buff "Barbaric Roar" --all`
(one row per link and victim-poise range; `prior_hits` "landed": every earlier hit landed, his
escape taken as not used). The defender pool is the RL 140-160 PvP corpus (`combo.Model.poises`):
966 builds, menu poise 5 to 133.3, median 84. Escapes are section 2's (small 10, middle 25 at the
first stagger, 10 at the second).

| grip | link | gap (+ hitstop) | escape | verdict | victim poise it holds for (pool share) |
|---|---|---|---|---|---|
| 1H | R2 #1 hit 1 -> hit 2 | 12 (+0.9) | 10 (small) | no | never (the hit breaks up to 110 but the small stagger lets go at f10) |
| 1H | R2 #1 hit 2 -> hit 3 | 16 (+0.9) | 25 (middle) | **true** | up to 220 (all of the pool) |
| 1H | R2 #1 -> R2 #2 (hit 3 -> next hit 1, press f57, lead-in 8) | 32 (+2.4) | 10 (third stagger: DamageCount 2) | no | never |
| 1H | R2 #1 -> R1 #1 (press f62) | 31 (+2.4) | 10 | no | never |
| 1H | R2 #2 hit 1 -> hit 2 | 17 (+0.9) | 25 | **true** | up to 110 (81.9%); after R2 #1 likewise |
| 1H | charged R2 #1 hit 1 -> 2, hit 2 -> 3 | 11 / 17 | 10 / 25 | no / **true** | - / up to 412.5 (all) |
| 1H | charged R2 #1 -> R2 #2, -> R1 #1 | 35 / 34 | 25 | no | never |
| 1H | R2 #2 -> R1 #1, -> R2 #1 | 33 / 36 | 25 | no | never |
| 2H | R2 #1 hit 1 -> hit 2 | 13 (+0.9) | 10 | no | never |
| 2H | R2 #1 hit 2 -> hit 3 | 15 (+0.9) | 25 (hit 2 carries `atkBehaviorId` 9, count stays 0) | **true** | up to 264 (all) |
| 2H | R2 #1 -> R2 #2 (press f57, lead-in 7) | 30 (+2.4) | 25 | no | never |
| 2H | R2 #1 -> 2H R1 #1 (press f62) | 35.2 (+2.4) | 25 | no | never |
| 2H | R2 #2 hit 1 -> hit 2 | 18 (+0.9) | 25 | **true** | up to 132 (99.8%) |
| 2H | charged R2 #1 hit 1 -> 2, hit 2 -> 3 | 12 / 16 | 10 / 25 | no / **true** | - / up to 495 (all) |
| 2H | charged R2 #1 -> R2 #2, -> 2H R1 #1 | 33 / 38.2 | 25 | no | never |
| 2H | R2 #2 -> 2H R1 #1, -> R2 #1 | 35.2 / 34 | 25 | no | never |

Every true link stays true with the deciding hit's hitstop added to the gap (`robust`). Answer to
"when will a single hit ensure the next hit, or all hits in the chain": a roar R2's first hit never
ensures its second (a small stagger, roll at f10, hit 2 at f11-13), its second hit ensures its third
against every build in the pool, R2 #2's first ensures its second against 81.9% (1H) / 99.8% (2H) of
the pool, and nothing ensures the next R2 or an R1. No whole string, from its first hit on, is
guaranteed at any poise. The Barbaric Roar R2 #1 -> R2 #2 and R2 -> R1 links are the "no" rows above,
not a modelling gap: the R2 #2 is entered through its Start clip like section 5's R2 #2, and the R1
is R1 #1 itself.

## 5a. The true-combo table (2026-12-02)

User, 2026-12-02: "shouldn't we have a single source for truth to tell what true combos are and the
pre-requisites? One row for each specific group of conditions?" `er-mechanics-true-combo-sweep.py`
is that producer: `Sweep.table(weapon, grip, skills, buffs, all_rows)` returns the rows, the sweep
writes them as JSON lines, `--table WEAPON [--buff SKILL] [--all] [--json]` prints one weapon's. One
row per link under one set of conditions, with these columns (`TABLE_COLUMNS`):

- which link: `weapon`, `weapon_id`, `affinity`, `grip`, `kind` (`chain`, `substart`, `route`,
  `guard_counter`, `both_l1`, `guard_r1`, `guard_attack`, `skill`, `special_r2`, `cross`,
  `powerstance`), `string`, `from`, `to`;
- prerequisites: `buff` (None, or the skills, SpEffects and `heavy_special_type` that must be on),
  `moveset` ("plain", the swapped-in one, or "powerstance"), `offhand` (None for a same-weapon
  link; the left weapon of a `cross` or `powerstance` row), `requires` (None, or the state the
  first attack needs: a blocked hit for the guard counter, a powerstanced pair, a two-handed
  spAtkcategory-249 weapon, a raised guard with L1 held and the left hand's guard style), `poise` (the
  victim menu-poise range [lo, hi]), `poise_break`, `stagger` (pool share inside `poise`),
  `prior_hits` ("one hit"; "own hits": only the first attack's own hits, so the victim meets it
  with full poise and DamageCount 0, i.e. any earlier step of its string missed; "landed": every
  earlier hit of the string landed, `hold_walk`; "held": the same, with no earlier hit on or after
  the escape of a stagger he was in, `stagger_walk`'s condition), `delay` (the hit-to-reaction
  frames, 0, never measured);
- results: `gap`, `escape`, `verdict`, `hitstop`, `gap_hitstop`, `robust`, `deciding`,
  `damage_count`, and `cite` (AtkParam rows, clips, behavior-script route, press frame).

The verdict comes from one rule, `FA.judge(gap, escape)`, which `FA.combo`,
`er-mechanics-combo.Model.verdict_side`, `combo.break_follow_p` and the sweep's `verdict` /
`link_side` call. Its numpy form `FA.judge_index` (codes into `FA.JUDGE_VERDICTS`) is checked
against `judge` on a grid (frame-advantage selftest 8) and on every row of the full table
(`er-mechanics-true-combo-sweep.py --check-judge DIR`).

Row kinds (2026-12-02 port): `chain` and `substart` are `combo.Model.same_links` (`same_rows`), two
rows per link (the victim the first attack breaks, `poise` [0, its PvP poise damage], and the one
whose poise holds), its walk over the first attack's landing hits (a later locking hit restarts the
clock). frame-advantage's own `combo` counts from the first hit; over every base weapon the two
agree on 2964 of 2965 R1 #n -> #n+1 / R2 #1 -> #2 links, and the one that differs (Ghiza's Wheel R2
#1 -> #2, decided by a later hit of its R2) is "no" both ways. `cross` is `Model.cross_links`
(`cross_rows`): the right weapon one-handed with a left weapon whose L1 is its off-hand attack
(`combo.left_mode` 'offhand'), columns `offhand` / `offhand_id`: every opener -> L1 #1 and L1 #n ->
R1 #1; L1 #n -> #n+1 does not depend on the right weapon and is written once per left weapon
(`offhand_rows`, `grip` "left"). `special_r2` also carries each plain R1 #n into the swapped R2 #1:
the R2 its state hands `ExecAttack` (`W_Attack*Heavy1SubStart` after one-handed R1 #1, and #3 / #5
when an R1 follows; after two-handed #1 and #6, and #3 / #4 / #5 when an R1 follows;
`Heavy1Start` otherwise; dec.lua 8294-8370, 8822-8898), rewritten while the buff is on, through the `HeavySpecial1SubStart` clip
(`FA.special_substart`: its CMSG node 030601 / 032601 / 030621, EzState flag 0 else its end, the
rule of the plain SubStart, dec.lua 8511-8521) where it is a SubStart. `IsEnableNextAttack` is taken
as "the weapon has an R1 #n+1 row" (`INFERRED`: `GetAttackMaxNumber`'s category table, dec.lua
2307-2364, is not read).

Whole strings (2026-12-03; user, of the cross row "off-hand L1' -> R1": "Does the first swing have
to miss from L1 to make the true combo work given you do poise damage?"). A `model_link_rows` row
("own hits") walks the first attack's own hits alone, so it is the case where every earlier step
of the string missed. A link whose first attack is a later step of a numbered string (R1 #n, R2
#2, off-hand L1 #n, two-handed L1 #n) now also has the rows where every earlier step landed
(`string_link_rows`, `prior_hits` "landed" / "held"): `cross` (off-hand L1 #n -> R1 #1 after L1 #1
.. #n-1, `cross_string_rows`; a right R1 #n / R2 #2 -> L1 #1 after its own string; L1 #n -> #n+1,
`offhand_string_rows`), `chain` / `substart` (`same_string_rows`) and `route` / `both_l1`
(`Sweep.route_rows`). Each step is the link the model already plays into it (`string_before`
over `Model.same_links`, `Model.offhand_step` or the route links), its hits cut at the press into
the next step. The walk is `hold_walk` over the whole string, per victim-poise range:

- Poise: each hit subtracts its PvP poise damage from the pool; a hit that empties it breaks it and
  the pool refills to full two toughness updates later; nothing else refills it inside a string
  (section 1 "Poise refill", `VERIFIED`; the no-break timer is 30 s,
  `er-mechanics-interrupt.poise_reset_seconds`, `VERIFIED`). So a step that breaks him alone
  leaves the next step a full pool, and a step that does not break him leaves its damage for the
  next.
- DamageCount: kept from hit to hit while each hit comes on or before the move cancel of the
  stagger clip playing, 0 after it. The installed 1.17.2 `DamageCommonFunction` calls
  `ResetDamageCount` whenever `env(2000)` (the move-cancel check) is true, with no input asked
  (instrs 238-248, src 6231-6232, `VERIFIED`, `er-hks-disasm.py --dump DamageCommonFunction`), and
  only after `ExecPassiveAction` has handled that update's hit (instrs 0-14), so a hit on the
  move-cancel frame counts on from the old count. That `env(2000)` is the TAE move-cancel window
  alone, with no stick input, is `COMMUNITY` (`IsMoveCancelPossible`). This replaces `hold_walk`'s
  earlier rule (count 0 from the escape frame), for every `hold_walk` row.

Rakshasa's Great Katana off-hand, R1 #1 of any right weapon (`--table "Alabaster Lord's Sword"
--pair "Rakshasa's Great Katana" --all`): L1 #1 deals 228.9 PvP poise (it breaks every build of the
pool, 5 to 133.3, alone), L1 #2 and #3 115 each, every hit middle (roll 25 / 10 / 5 at DamageCount
1 / 2 / 3, move cancel f28), and each L1 lands 28 frames after the one before, on that move cancel.

| link | earlier swings | victim poise | gap / escape | DamageCount | verdict (pool share) |
|---|---|---|---|---|---|
| L1 #2 -> R1 #1 | missed (own hits) | 0-115 | 24 / 25 | 1 | **true** (89.4%) |
| L1 #2 -> R1 #1 | missed (own hits) | 115- | 24 / 0 | - | no (10.6%) |
| L1 #2 -> R1 #1 | L1 #1 landed | 0-115 | 24 / 10 | 2 | no (89.4%) |
| L1 #2 -> R1 #1 | L1 #1 landed | 115-228.9 | 24 / 0 (L1 #2 cannot break the refilled pool) | - | no (10.6%) |
| L1 #3 -> R1 #1 | missed (own hits) | 0-115 | 23 / 25 | 1 | **true** (89.4%) |
| L1 #3 -> R1 #1 | missed (own hits) | 115- | 23 / 0 | - | no (10.6%) |
| L1 #3 -> R1 #1 | L1 #1, #2 landed | 0-115 | 23 / 5 | 3 | no (89.4%) |
| L1 #3 -> R1 #1 | L1 #1, #2 landed | 115-228.9 | 23 / 25 (L1 #2's 115 left on the refilled pool, L1 #3 breaks it; the count was reset at L1 #1's move cancel) | 1 | **true** (10.6%) |

So against the pool the earlier swings must miss for L1 #2 -> R1 to be true, and for L1 #3 -> R1
against 89.4% of it; against the other 10.6% (poise 115-133.3) L1 #3 -> R1 is true only when L1 #1
and #2 landed. Neither L1 -> L1 link is itself true (gap 28 against escape 25), so the "landed" rows
also assume he did not roll out between the swings. The DamageCount 2 / 3 rows sit on the move
cancel frame: an L1 pressed one frame after its earliest press lands after the move cancel, the
count is reset, and L1 #2 -> R1 is true again at DamageCount 1 (not in the table, which presses at
the earliest frame).

Every follow-up the behavior script hands (2026-12-03; user: "I was hoping at some stage we had
all forms of true combos tracked with their distinct enabling conditions"). The routes are read
from the installed 1.17.2 `c0000.hks` bytecode (`VERIFIED`, `er-hks-disasm.py`; "src" is the
chunk's own line info), not the Smithbox decompile:

- Each attack state's `onUpdate` hands its R1 / R2 / L1 to `AttackCommonFunction` (the jump
  landings to `EvasionCommonFunction`, one argument later); `ArtsRoutes.follow_ups` runs the
  bytecode up to that call. `ExecAttack` then rewrites the event for SpEffects the first attack's
  TimeAct has on at the press (`combo.exec_attack`, `combo.press_speffects`): the SubStart event
  keeps its clip only while one of 135-138 ("Light Sub Start Type 0-3") is on, else R1 #2 plays at
  once (src 1401-1411, 1509-1519); 133 / 134 switch R2 `Heavy1Start` and `Heavy1SubStart` (src
  1331-1343); 19903 / 19904 / 19915 send R1 to #3 / #4 / #2 and 19912 R2 to #2 (src 1423-1429,
  1477-1480), carried only by categories 60 and 249's clips (measured over every category's attack
  clips). Of the R2s and movement attacks only Short Spear-style clips (a022, a036, a056 with 135;
  a022, a038, a042, a050, a053 and a few special categories with 136; a033, a035, a039, a040 with
  138) keep the SubStart clip; the others play R1 #2 straight away, so their `substart` rows now
  carry `via` r1 and no lead-in (Battle Axe charged R2 -> R1 #2: gap 30.9 against 35, was 33.9).
- R2 #2 (End and charged Start) hands `W_AttackRightLight1` (src 8677): R2 #2 -> R1 #1 directly, a
  `chain` row; `combo.SUBSTART_OPENERS` had sent it to R1 #2 through SubStart. Both changes are in
  `combo.Model.same_links`, so every reader of `same_rows` sees them: `er-mechanics-exchange`'s
  follow-ups, and `er-builds-pvp`'s `slot_combos`, whose `chain` set gains R2 #2 -> R1 #1.
- `route` rows (`Sweep.route_rows`): every other R1 / R2 an attack state hands, judged by
  `combo.Model.link` on both victim sides as a chain row: R1 #last -> R1 #1, R1 #n -> R2 #1 (through
  the plain R2 SubStart clip, CMSG `AttackRightHeavy1SubStart_CMSG` 030501 / 032501, where the state
  hands `Heavy1SubStart`), movement and jump attacks -> R2 #1, R2 #2 -> R2 #1, charged R2 #1 ->
  R2 #2, jump R2 -> R1 #2.
- `guard_counter` rows: the guard counter (`counter`, `AttackRightHeavyCounter`) -> R1 #2 (SubStart
  event) and -> R2 #1. `ExecAttack` plays it on R2 only while SpEffect 173 / 174 ("Guard Counter")
  is on and the guard layer or SpEffect 102020 is active (src 1347-1370): `requires` says so.
- `powerstance` rows (`Sweep.dual_rows`, `--table WEAPON --pair LEFT`): a pair `combo.left_mode`
  calls 'dual'. `GetAttackRequest` makes L1 `ATTACK_REQUEST_DUAL_RIGHT`, and `ExecAttack` plays the
  L1 event a state hands as the paired attack (`LeftLight<n>` -> `DualLight<n>`, src 1660-1703).
  Strings: paired L1 #n -> #n+1 (`AttackDualLight<n>_onUpdate`, while `GetDualAttackMaxNumber`
  allows: taken as "a paired L1 #n+1 row exists", `INFERRED`), each paired attack -> R1 #1 / R2 #1,
  and every right-hand attack -> the paired L1 its L1 plays. Each hit is its `Source` hand's
  weapon's (AtkParam row, poise), real frames per judge (`ATK.tae_details`), judged on `hold_walk`.
- `both_l1` rows: the two-handed L1 #1-#5 (`er-mechanics-attacks.SLOTS_TWO_HAND_ONLY`,
  `AttackBothLeftSpecial1..5`, a249 032100..032140, judges 401..441). `GetAttackRequest` returns
  `ATTACK_REQUEST_BOTH_LEFT` only while two-handing a weapon of `spAtkcategory` 249 (dec.lua
  1289-1291 of the 1.17.2 decompile `~/er-extract/1172-20261021-hks-decompiled/c0000.dec.lua`:
  Rellana's Twin Blades alone), and `ExecAttack` plays #1 unless the state handed #2-#5 (dec.lua
  1622-1626): L1 #n -> #n+1, #5 -> #1, every two-handed attack -> L1 #1, L1 -> R1 #1 / R2 #1.
  `AttackBothLeft1..3` (the paired clips 034000..) is no attack: the l1 argument that names it is
  replaced in every `ExecAttack` branch that reads it.
- `guard_r1` rows: a two-handed dueling shield's R1 with the guard raised and L1 held plays
  `W_AttackBothLightGuard` (a057 032900, judge 200; dec.lua 1615-1619). Its state passes
  `TO_GUARDON` (= `TRUE` = 1), so its R1 is the guard R1 again while L1 stays held (a row with
  that in `requires`) and 2H R1 #1 once it is let go; its R2 is 2H R2 #1.
- `guard_attack` rows: the attack while guarding, a one-handed spear, rapier, great spear or heavy
  thrusting sword's R1 with the guard raised and L1 held (`ATTACK_REQUEST_ATTACK_WHILE_GUARD`,
  dec.lua 1206-1213, judge 170), one row set per guard style of the left hand: `ExecAttack` sets
  `IndexAttackWhileGuard` from `env(278, HAND_LEFT)`, 3 for a dueling shield, 2 plus
  `IsAttackWhileTorchGuard` for a torch (dec.lua 2254-2266), and the graph picks one of the CMSGs
  030900..030904. `INFERRED`: `env(278)` is `guardmotionCategory` (0 medium shields, 1
  greatshields, 2 small shields and weapons) and the selector maps 0 / 1 / 2 / torch / 3 to Normal /
  Heavy / Small / Torch / DuelingShield; the test that settles it is the `AttackRightWhileGuard`
  selector in `c0000.behbnd` and `HksEnv` case 278. Its state passes `TO_GUARDON`: R1 with L1 held
  plays it again.
- The staff rule (src 1419-1421): with a staff in the attacking hand an R1 other than #2 / #3 plays
  R1 #1 (`combo.exec_attack` `staff`). No staff has an R1 #4 or a movement R1 clip, so it changes
  no row today.
- Not modelled: the paired jump L1 (no `Jump_LandAttack_Dual` state), a paired L1 that keeps its
  SubStart clip (not located), the `env(271)` combo reset (src 1321-1328, env not traced), and which
  SubStart clip a type picks (the shortest).
- The new slots are rows of `er-mechanics-attacks.weapon_attacks`, so every reader of it (the
  frame-advantage profile, the ranking) sees Rellana's Twin Blades' two-handed L1s and the dueling
  shields' guard R1.

The consumers read the rows (or call the producer and `FA.judge`):

- `er-mechanics-exchange.follow_up`: the `on_break` row of the opponent's follow-up
  (`_follow_rows`, `same_rows`), its landing chance `combo.VERDICT_P[verdict]` and knockback. The
  old code read the one-handed SubStart clip for a two-handed weapon too; the row has the grip's.
- `er-mechanics-combo.paired_slots`: the `cross` rows (`cross_rows`, `link_sides`); roll-out-able
  is a row whose verdict is "no" with an escape above 0. Each side now carries its own gap (the
  intact side had the break side's).
- `er-builds-pvp.Mechanics.slots` (`combos`, `follow_up_gap`), and through it `chain`
  (`status.combo_land`) and the selftest's Uchigatana check: `slot_combos` over the `chain` rows.
  Jump R1 -> R1 #2, a `chain` row, now reaches the ranking's status chain; `slot_profile`'s own
  `combos` had only R1 #n -> #n+1 and R2 #1 -> #2.
- `er-mechanics-status.combo_land` and `er-mechanics-moveset._combo_land` map a row's verdict to a
  landing chance; they judge nothing.
- `er-mechanics-ashes._opener_row`: the gap of the link to the named follow-up (`_chain_gap`, the
  slot's table entry), not the smallest of the slot's gaps.
- `er-mechanics-ash-interrupt.simulate`: `FA.judge_index` of the follow-up hit against the stagger,
  counted from the first break.

Still reading `Model.cross_links` directly, not the rows (same links, same `FA.judge`):
`er-mechanics-combo-loadout`, `er-mechanics-disengage`, `er-mechanics-gear-synergy`,
`er-mechanics-offhand`, and `combo.sweep` / `print_pair`.

The whole table: `er-mechanics-true-combo-sweep.py --full DIR --buffs --all --affinities` writes one
gzipped JSON-lines file per weapon (resumable), `--coverage DIR` counts it.

## 6. Trades against hyperarmor

`trade(tables, first, second, offset, second_poise, first_poise)`: `first` starts on frame 0,
`second` on `offset`; whoever's first hit frame is earlier strikes. The struck side is interrupted
only if the hit breaks its poise (reaction level otherwise 0, section 1). Poise held = armor
poise + the hyperarmor bonus when the struck side's 795 window covers that frame of its own clip.
Poise dealt (VERIFIED multiply order in `FUN_140486bf0`, both sides players):

```
hit[+0x100] * hit[+0x244] * FinalDamageRateParam[atk.finalDamageRateId].saRate
            * (ToughnessParam[window row].unk1 while the struck side's window is active)
            * toughnessDamageCutRate * damageRatio
```

The tool takes `hit[+0x100]` = the attacks doc's `poise_damage` and `+0x244` = 1.0; both are
VERIFIED for a melee hit on a player (`FUN_140d24b10` stores `poise_damage` unscaled, and
`CalculateDamage` sets `+0x244` to 1.0, overridden only for arrows or `partsDmgType != 0`, which
no armor row sets). `saRate` is large on these rows: Longsword/Uchigatana R1 #1 2.2, chain R1s 1.35,
Greatsword/Giant-Crusher 2H R1 #1 3.5, R2 #1 3.85 (REGULATION). Examples with 51 menu poise on
both sides (5.1 internal):

| first (frame 0) | second | offset | hits first | struck side in HA | dealt / held | result |
|---|---|---|---|---|---|---|
| Greatsword 2H R1 #1 | Uchigatana 2H R1 #1 | 0 | Uchigatana, f14 | yes (GS f10-30, row 101) | 6.44 / 14.1 | trade |
| Greatsword 2H R1 #1 | Uchigatana 2H R1 #1 | 10 | Greatsword, f21 | no | 65.5 / 5.1 | Uchigatana interrupted |
| Uchigatana 2H R1 #1 | Giant-Crusher 2H R1 #1 | 0 | Uchigatana, f14 | yes (GC f10-42) | 6.44 / 15.0 | trade |

The 6.44 already includes the PvP hyperarmor factor `unk1` 0.45 of rows x1. A straight-sword R1
#1 deals 11.0 internal (110 menu) between players; the community "51 poise survives one R1"
breakpoint is PvE, and the community 1.17 PvP poise table gives the same 110 (VERIFIED 2026-10-01, bd `pvp-poise-units-resolved-51-is-pve-breakpoint-2026-10-01`).

## 7. API for the PvP ranking

```python
FA = _load('er_mechanics_frame_advantage', 'er-mechanics-frame-advantage.py')
reg = FA.ATTACKS.Regulation()
tables = FA.Tables(reg)
rows = FA.slot_profile(reg, tables, weapon_id, grip='both', slots=None, delay=0, count=1)
```

Each row: `slot`, `label`, `anim`, `atk_row`, `hit_windows`, `cancel_frame`, `hyperarmor`
(`frames`, `row`, `bonus`), `poise_damage`, `pvp_sa_rate`, `dmg_level`, `dmg_level_vs_player`,
`reaction_on_break`, `reaction_poise_intact`, `on_break` / `on_intact` (`attacker_ready`,
`defender_ready`, `defender_action`, `advantage`, `roll_advantage`, per-action `defender`), and
`combos` (`next`, `via`, `on_break` / `on_intact` with `gap`, `lead_in`, `escape`, `escape_by`,
`verdict`; `gap` already contains `lead_in`, so a consumer reads the verdict as given).
Also: `reaction(level, large2=False)`, `reaction_level(tables, atk_row, poise_broken,
toughness_row=0)`, `advantage(...)`, `combo(...)`, `trade(...)`, `pvp_poise_damage(...)`.

## 8. Commands

```bash
python3 /home/banon/projects/er-mods-rs/scripts/er-mechanics-frame-advantage.py --selftest
python3 /home/banon/projects/er-mods-rs/scripts/er-mechanics-frame-advantage.py            # section 4-5 tables
python3 /home/banon/projects/er-mods-rs/scripts/er-mechanics-frame-advantage.py --reactions
python3 /home/banon/projects/er-mods-rs/scripts/er-mechanics-frame-advantage.py Uchigatana --grip both --count 2
python3 /home/banon/projects/er-mods-rs/scripts/er-mechanics-frame-advantage.py Greatsword --grip both --json
python3 /home/banon/projects/er-mods-rs/scripts/er-mechanics-frame-advantage.py --trade Greatsword:both:2h_r1_1 Uchigatana:both:2h_r1_1 --offset 0 --poise 5.1 5.1
# the EXE reads behind section 1 (Ghidra MCP on :8765, 1.16.2):
python3 /home/banon/projects/er-mods-rs/scripts/ghidra/mcp_query.py getDecompiledCode --params '{"address":"0x140690250"}'
python3 /home/banon/projects/er-mods-rs/scripts/ghidra/mcp_query.py getDecompiledCode --params '{"address":"0x140445b20"}'
python3 /home/banon/projects/er-mods-rs/scripts/ghidra/mcp_query.py getDecompiledCode --params '{"address":"0x140486bf0"}'
# the behavior-graph clip lists (takes over two minutes):
python3 /home/banon/projects/er-mods-rs/scripts/er-behbnd-attack-map.py ~/er-extract/LOOK_HERE_WITCHY_RECURSIVE_20260713/sharded/chr/c0000-behbnd-dcx
```

Selftest (49 passed, 0 failed, 0 skipped, 2026-12-02):

| check | reference |
|---|---|
| `judge_index` equals `judge` on a grid of gaps and escapes | rule |
| `judge` before / on / after the escape; `heavy_special_speffects` read from `ExecAttack` (one-handed, two-handed with 1861, left two-handed); `SPECIAL_SWAP` against the bytecode's rewrite | installed 1.17.2 HKS bytecode |
| 1681 / 1686 change no poise term | REGULATION SpEffectParam |
| Blood Pata roar R2 #1 clip, lead-in, hit frames and rows; 2H rows; War Cry's Warrior node; Dueling Shield falls to child 0 a030 | behavior graph CMSG + TAE + REGULATION |
| remap table at 0x142bafc88, fallback thresholds and base at 0x143b179f0/0x143b17a00, player toughness vtable slots 6 and 9 | EXE `eldenring-deobf.bin` (1.16.2) |
| general TAE flag: setter bytes at 0x140416930, the getter's `test [rsi+0x308]`, event 600's jump to the setter, the per-frame clear | EXE `eldenring-deobf.bin` (1.16.2) |
| Greatsword 2H R2 #1 -> #2 gap includes R2 #2's lead-in; its Start clips carry no TAE 600; an R2 link with no lead-in has no verdict | attacks module + TAE |
| `dmgLv_*` sit at +0x148..0x153 in both paramdef variants | Smithbox paramdef against the offset the EXE reads |
| ToughnessParam row 0 -> 6352; 6352's twelve bytes; the derived intact remap | REGULATION 1.17.1 |
| installed `c0000.hks` contains the seven names the decompile's logic uses | installed HKS bytecode |
| `a000_005100` flags 2/3/4/5 open at 10/7/4/0; roll i-frames from frame 0; additive clips have no JumpTable events; small stagger R1 7, roll 10/7/4/0 | TAE `a00.tae` |
| event 227 is `EventEzStateFlag<HKS_env301>` | COMMUNITY: WitchyBND template |
| Uchigatana 2H R1 #1 -> #2 gap 18 against roll 10 | attacks module + reaction table |

## 9. Not established

- **Reaction start delay.** Whether the reaction clip starts on the hit frame or one frame later
  depends on the order of the damage step and the defender's behavior update; `--delay` shifts
  every defender number. No runtime measurement was made.
- **Same-frame order** for the `tie` verdict (hit against roll start).
- **The R2 release frame itself.** The lead-in ends on the first frame SpEffect 100280 is applied;
  whether `AttackRightHeavy2Start_onUpdate` sees it that frame or the next, and whether the End
  clip's frame 0 is that frame, depends on the TAE / HKS update order, which was not traced. The
  numeric value of `TAE_FLAG_CHARGING` (set in `common_define.hks`) was not decoded; it does not
  matter for R2, since no R2 clip sets any general TAE flag.
- **The HKS is the 1.08.1 decompile**, not the installed 1.17.1 script. The gate (`DamageCount` ->
  flag 2..5), the `ExecAddDamage` path and `DamageCommonFunction`'s action order are COMMUNITY. The
  installed file was only checked for names. Decompiling the installed HavokScript would settle it.
- The env id behind `GetDamageLevel` (236) reading `actionFlag->damageLevel`: the `HksEnv` case that
  returns that field was found (0x140410820, `case 9` of a sub-switch), but the sub-switch's base id
  was not decoded.
- `env(GetBehaviorID, 3)` (large vs `DamageLarge2`).
- The level-number constants (`DAMAGE_LEVEL_*`) are defined outside the extracted script; the
  mapping rests on the graph state names and the paramdef field order.
- Resolved 2026-10-01: poise units for the break test. `saRate` applies, and 51 is a PvE
  breakpoint (section 6). Still INFERRED: the menu's x1000 on the defender's pool, which a Frida
  read of `CSPlayerToughnessModule+0x18` at rest would close.
- Category-1001 SpEffects that override the level on a break (`FUN_1404f8640`); none are assumed.
- What grants `IsEmergencyEvasionPossible` (the frame 0-3 emergency step in every stagger).
- Guard as an escape: the guard-ready frame is used, but the guard's own time to become effective
  was not read.
- R1 -> R2 and crouch/rolling R1 follow-ups through the `*SubStart` clips.
- Heavy specials (section 5): R1 #n -> the swapped R2 #1 is walked (section 5a); the movement
  attacks' R2 into it, and a held (charged) swapped R2 out of an R1, are not; the two-handed CMSG
  hand (offsetType 0x10) is taken as the right
  hand, hand 1, without tracing the arm-style switch; when the buff runs out mid-string the next R2
  is the plain one, which the table does not model. The roar R2's rows assume the buff outlasts the
  string (1681 lasts 40 s).
- `hold_walk` (`prior_hits` "landed"): a victim who stays put keeps his `DamageCount` until the
  stagger clip's move cancel and has 0 after it (`DamageCommonFunction`'s `env(2000)` reset,
  `VERIFIED` bytecode, section 5a "Whole strings"); that `env(2000)` asks no stick input is
  `COMMUNITY`, and the update a TAE frame number falls on is the model's convention (the same one
  that makes a hit on the escape frame a tie). It only matters for rows after a link that was not
  true.
- The defender acting out of a stagger with an attack can trade with the follow-up; that
  interaction is not modelled beyond `trade()`.
- Guard and parry reactions (`W_GuardDamage*`, `W_Repelled_*`, `W_GuardBreak`).
