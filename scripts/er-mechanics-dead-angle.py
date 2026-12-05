#!/usr/bin/env python3
"""Dead angles: which attacks can hit a guarding player with the attacker's body outside the
guard arc, and what an unblocked hit buys over a blocked one (bd er-effects-rs-7qdi).

Labels as in `docs/er-mechanics/*.md`: `VERIFIED` = regulation value or code read out of the
executable (2.7.2.0 VAs in `eldenring-deobf-1.17.2.bin`, the named 1.16.2 dump's address in
parentheses), `TAE` = decoded TimeAct event, `MEASURED` = read out of a clip or model, or
computed by this tool from those, `INFERRED` = fits the data, consumer not traced,
`COMMUNITY` = outside claim.

The guard test (`VERIFIED`, 0x140449600 = 1.16.2 FUN_140448fc0, bd
no-stun-guarded-hit-code-paths-1171-2026-10-21):

    source  attacker: [hit+0x1d8] -> 0x1403f0e20, the same position getter the blocker's own
            position goes through (ChrIns+8 -> 0x1403f0e20); a bullet hit (hit+0x156 set) uses
            the bullet position at hit+0x190 instead
    facing  the blocker's facing (0x1403efce0), y zeroed, normalised
    dir     source - blocker position, y zeroed, normalised
    guarded when dot(facing, dir) >= cos(angle)            comiss/setae at 0x14044982f
            angle = guard weapon guardAngle (vtable +0x3d8) x 0.017453292 (0x1432a3bac),
            0 -> 1.5707964 (0x1429eb100)
    EquipParamWeapon.guardAngle is 60 on every row with a motion category, 0 on the 172 rows
    with none (`VERIFIED` regulation)

So the weapon, the hitbox and the swing direction do not enter the test. Only where the
attacker's body stands, against the blocker's facing, at the hit.

Model of one attack against a guarding defender (`INFERRED` where marked):

    attacker  the clip frame of `er-mechanics-reach` (metres, faces -Z at the clip start, right
              is -X). h(t) is that frame's world rotation; the character faces h + clip root yaw.
              Each step turns h toward a held stick heading psi* at the TimeAct rate
              (`er-mechanics-reach.turn_rate_at`, not locked on: lock-on-only 224 windows
              skipped, 720 deg/s default, 0 under JumpTable 7). Root motion is applied in the
              turned frame, A += R(h) d(root) (`INFERRED`: the engine's root-motion consumer was
              not traced). Hit spheres sit at A + R(h) (p - root).
    start     the attacker at the origin facing psi0, the defender d0 metres away at bearing 0,
              facing the attacker. psi0 and psi* each run over a 15 degree grid; a lock-on run
              (turn toward the defender at the locked rates, psi0 = 0) is the reference.
    defender  stands still and turns toward the attacker's position at omega_D. The rate is
              `INFERRED` 720 deg/s: its guard clips (a00 019000-019020) and idle clip carry no
              TAE 224 and no JumpTable 7, no guard state of c0000.hks reaches SetTurnSpeed
              (`scripts/er-hks-disasm.py --reaches SetTurnSpeed`; the move states' call is the
              NPC one, local `npc_turn_speed`), so ChrCtrlJointModifier falls back to its
              constructor's 720 (the same chain as the attacker's default, reach.md section 4).
              Whether a locked-on standing player turns toward the target through that path is
              also `INFERRED`. Every table is given for 0, 360 and 720 deg/s.
    hold45    the guarding defender as the locked-on turn path runs it (`VERIFIED` 1.17.2, bd
              er-effects-rs-7qdi part 4): while `stay_state` is set (act 9100, GuardCommonFunction)
              0x1403c4500 tests the yaw of (physics orientation + turn request - last goal),
              wrapped to [-pi, pi]; strictly inside -[jm+0x18]..+[jm+0x1c] (45/45, HKS act 2015
              every guard update) the goal is the current orientation and nothing turns. Outside,
              0x1403c41c0 sets the goal to orientation + the request's yaw clamped to
              rate x dt (0x1403c4140: TAE 224, act 2004, else turnVelocity 720; x dt at
              0x140188b80), so one frame turns min(|error|, 12 deg) at 60 Hz and may land back
              inside the band. The request is a delta from the current orientation (the
              dispatcher 0x1403c3f60 adds it to the same orientation); that it points at the
              lock-on target is `INFERRED` (its producer was not traced). Modelled: hold while
              |bearing - facing| < 45, else turn by the clamped step at 720 deg/s; the defender
              starts with the attacker anywhere inside the band (edges just inside, a 15 deg grid
              between) and the row keeps the worst start.
    push      the two push capsules (radius 0.4, `er-mechanics-reach.PUSH_CAPSULE_RADIUS`) keep
              the attacker's position 0.8 m from the defender's; by default the attacker slides
              around, `--push stop` drops an entering step instead (`INFERRED` both: the
              engine's character push was not traced, and the defender holds its ground).
              Point-blank angles against a turning defender depend on the choice (`--recheck`).
    contact   a sphere touches when |P - D| < its contact disc against the idle defender's
              all-direction hurtbox profile (`er-mechanics-reach.window_points`, `MEASURED`).
    angle     at the first contact: the angle between the defender's facing and the direction
              from it to the attacker's position. Above `GUARD_ANGLE_DEG` the hit is not
              guarded.

Usage:

    python3 scripts/er-mechanics-dead-angle.py Greatsword
    python3 scripts/er-mechanics-dead-angle.py Uchigatana --grip both --json
    python3 scripts/er-mechanics-dead-angle.py --all --out <file.jsonl>      # long: background it
    python3 scripts/er-mechanics-dead-angle.py --report <file.jsonl>
    python3 scripts/er-mechanics-dead-angle.py --all --push both --out <file.jsonl>   # slide + stop
    python3 scripts/er-mechanics-dead-angle.py --report <file.jsonl> --push stop --past  # all past 60, hold45
    python3 scripts/er-mechanics-dead-angle.py --recheck <file.jsonl> --top 25    # the leaders, push 'stop'
    python3 scripts/er-mechanics-dead-angle.py Dagger --push stop
    python3 scripts/er-mechanics-dead-angle.py --stun Greatsword --grip both
    python3 scripts/er-mechanics-dead-angle.py --stun-all --out <file.json>       # every weapon, counted
    python3 scripts/er-mechanics-dead-angle.py --selftest
"""
import argparse
import importlib.util
import json
import math
import os
import struct
import subprocess
import sys
import time

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)


def _load(name, filename):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, filename))
    module = importlib.util.module_from_spec(spec)
    # Registered first: a module that declares dataclasses (er-hks-disasm) looks itself up there.
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


REACH = _load('er_mechanics_reach', 'er-mechanics-reach.py')
ATK = REACH.ATK
FA = _load('er_mechanics_frame_advantage', 'er-mechanics-frame-advantage.py')

#: `EquipParamWeapon.guardAngle` of every weapon row with a motion category (`VERIFIED`
#: regulation, `guard_angles` checks it) and the code's fallback for 0 (0x1429eb100).
GUARD_ANGLE_DEG = 60.0
GUARD_ANGLE_FALLBACK_DEG = 90.0
#: Defender turn rates every table is computed for (deg/s); 720 is the `INFERRED` default.
DEFENDER_TURN_RATES = (0.0, 360.0, 720.0)
DEFENDER_TURN_DEFAULT = 720.0
#: The guarding defender's hold band (`VERIFIED`: HKS act 2015 writes 45/45 into the joint
#: modifier's +0x18/+0x1c every guard update; the ctor default is the same 0x3f490fdb, and
#: 0x1403c4648-0x1403c4666 skip the turn strictly inside it), its turn rate outside it, the
#: start errors tried inside it, and its key in the `by_omega` tables.
GUARD_HOLD_DEG = 45.0
GUARD_HOLD_RATE = DEFENDER_TURN_DEFAULT
HOLD_START_STEP_DEG = 5
HOLD_KEY = 'hold45'
#: Every defender model's key, the hold first.
DEFENDER_KEYS = (HOLD_KEY,) + tuple(str(int(o)) for o in sorted(DEFENDER_TURN_RATES, reverse=True))
#: The locked-on turn path's bytes (2.7.2.0), byte-checked by the selftest.
HOLD_EXE = {
    'jm_ctor_turn_velocity': (0x1403c3c7a, 'c7410800003444'),     # mov [rcx+8], 720.0
    'jm_ctor_band_right': (0x1403c3c92, 'c74118db0f493f'),        # mov [rcx+0x18], 0.7853982
    'jm_ctor_band_left': (0x1403c3c99, 'c7411cdb0f493f'),         # mov [rcx+0x1c], 0.7853982
    'band_low': (0x1403c4648, 'f30f104318'),                      # movss xmm0, [rbx+0x18]
    'band_high': (0x1403c465e, 'f30f10431c0f2fc10f8731010000'),   # [rbx+0x1c]; comiss; ja hold
    'step_times_dt': (0x140188b94, 'f3410f594808'),               # mulss xmm1, [r8+8]
}
#: Closest the two characters' positions get: two push capsules of radius 0.4 (`VERIFIED`
#: InitForPlayer immediates, `er-mechanics-reach.PUSH_CAPSULE_RADIUS`).
MIN_SEPARATION_M = 2 * REACH.PUSH_CAPSULE_RADIUS
#: Strategy grid: initial heading and held stick heading, degrees off the line to the defender.
HEADING_STEP_DEG = 15
#: Starting distances: from point-blank (`MIN_SEPARATION_M`) to the attack's reach, this step.
DISTANCE_STEP_M = 0.25
#: Simulation step in clip seconds: the game's 60 Hz update, the pose samples' rate too.
SIM_STEP_S = 1.0 / 60
#: Real-time table resolution used to turn `window_contacts` real seconds back into clip time.
REAL_TABLE_STEP_S = 1.0 / 600

#: Guard-flag (JumpTable 3), Disable Turning (7) and invincibility (8) ids (`TAE` meanings as in
#: er-mechanics-powerstance-guard / er-mechanics-reach / er-mechanics-frame-advantage).
JT_GUARD, JT_DISABLE_TURNING, JT_INVINCIBLE = 3, REACH.JT_DISABLE_TURNING, FA.JT_IFRAMES
#: A raised guard's clips and the guard reactions (`TAE` a00; the HKS states are GuardStart /
#: GuardOn / GuardEnd `_Upper` and GuardDamageSmall / Middle / Large, er-mechanics-powerstance-guard
#: `GUARD_REACTION_R1`).
GUARD_CLIPS = (19000, 19010, 19020)
GUARD_REACTION_CLIPS = {'small': 19200, 'middle': 19210, 'large': 19220}
#: Guard reaction (`VERIFIED` image, er-mechanics-powerstance-guard selftest): the 5x12 table at
#: 0x143b3b0d0 (1.16.2 0x143b340b0), row guardLevel, column damage level; 1 small, 3 middle, 4 large.
GUARD_REACTION_TABLE_VA = 0x143b3b0d0
GUARD_REACTION_NAME = {0: 'none', 1: 'small', 3: 'middle', 4: 'large'}
#: guardLevel by guard weapon class (`VERIFIED` regulation, powerstance-guard.md section 3):
#: 1 dagger / straight sword, 2 small shield and colossal weapons, 3 medium shield, 4 greatshield.
GUARD_LEVELS = (1, 2, 3, 4)

#: The 2.7.2.0 guard test, byte-checked by the selftest.
EXE = {
    'func': 0x140449600,
    'attacker_pos_call': 0x140449685,
    'blocker_pos_call': 0x14044975b,
    'bullet_pos': 0x1404496d7,
    'compare': 0x14044982f,
    'deg_to_rad': 0x1432a3bac,
    'fallback_rad': 0x1429eb100,
}
EXE_BYTES = {
    'func': bytes.fromhex('488bc448895818'),
    'bullet_pos': bytes.fromhex('0f108290010000'),
    'compare': bytes.fromhex('440f2fc0400f93c7'),
}
POSITION_GETTER = 0x1403f0e20
IMAGE_BASE = 0x140000000


# --------------------------------------------------------------------------- geometry

def _rot(h, x, z):
    """(x, z) of the clip frame turned right by h radians (forward (0, -1) -> (-sin h, -cos h))."""
    c, s = np.cos(h), np.sin(h)
    return x * c + z * s, -x * s + z * c


def _bearing(x, z):
    """Heading of the direction (x, z): 0 along -Z, positive to the right (-X)."""
    return np.arctan2(-x, -z)


def _wrap(a):
    return (a + np.pi) % (2 * np.pi) - np.pi


# --------------------------------------------------------------------------- one attack's motion

def _real_table(windows, t_end):
    """(clip times, real seconds) on a `REAL_TABLE_STEP_S` grid (integral of dt / play speed)."""
    n = max(2, int(math.ceil(t_end / REAL_TABLE_STEP_S)) + 2)
    clip = np.arange(n) * REAL_TABLE_STEP_S
    mids = (clip[:-1] + clip[1:]) / 2
    speed = np.array([REACH.speed_at(t, windows) for t in mids]) if windows else np.ones(n - 1)
    real = np.concatenate([[0.0], np.cumsum(REAL_TABLE_STEP_S / speed)])
    return clip, real


def _parse_hkx(name):
    cat, anim = name[1:].split('_')
    return int(cat), int(anim)


def motion_from_parts(events, contacts, root_at):
    """The simulation input of one attack.

    `events`: the TAE entry's events; `contacts`: `window_contacts` of its reach row
    ({window: [(real s, peak, ((x, z, disc), ...))]}); `root_at(t)`: (x, y, z, yaw) of the clip's
    root at clip second t. None when the attack has no contact sample."""
    samples = [(real_s, pts) for entries in contacts.values() for real_s, _, pts in entries if pts]
    if not samples:
        return None
    turns, disabled = REACH.turn_windows(events)
    windows = REACH.speed_windows(events)
    real_end = max(s for s, _ in samples)
    guess = real_end * 2.5 + 0.1
    clip_tab, real_tab = _real_table(windows, guess)
    # Group the per-shape entries of one instant into one sample, in clip time.
    by_t = {}
    for real_s, pts in samples:
        t = float(np.interp(real_s, real_tab, clip_tab))
        by_t.setdefault(round(t, 6), []).extend(pts)
    t_end = max(by_t)
    grid = set(np.round(np.arange(0.0, t_end + 1e-9, SIM_STEP_S), 6)) | set(by_t)
    times = np.array(sorted(grid))
    real = np.interp(times, clip_tab, real_tab)
    roots = [root_at(t) for t in times]
    mids = (times[:-1] + times[1:]) / 2
    rate_unlocked = np.radians([REACH.turn_rate_at(t, turns, disabled, 'unlocked') for t in mids])
    rate_locked = np.radians([REACH.turn_rate_at(t, turns, disabled, 'locked') for t in mids])
    index = {round(t, 6): k for k, t in enumerate(times)}
    sample_pts = {index[t]: np.array(p, dtype=float) for t, p in by_t.items()}
    rx = np.array([r[0] for r in roots])
    rz = np.array([r[2] for r in roots])
    # Farthest a sphere can get from the start position when the root path is straightened.
    arclen = np.concatenate([[0.0], np.cumsum(np.hypot(np.diff(rx), np.diff(rz)))])
    dmax = max(arclen[k] + float(np.max(np.hypot(p[:, 0] - rx[k], p[:, 1] - rz[k]) + p[:, 2]))
               for k, p in sample_pts.items())
    return {
        'times': times, 'real': real, 'root_x': rx, 'root_z': rz,
        'yaw': np.array([r[3] for r in roots]),
        'rate_unlocked': rate_unlocked, 'rate_locked': rate_locked,
        'samples': sample_pts, 'dmax': dmax,
        'first_window_real_frames': round(float(np.interp(min(by_t), clip_tab, real_tab)) * ATK.TAE_FPS, 1),
    }


def slot_motion(rc, wid, slot, label, judge, anim, grip, clip=None):
    """(reach row, motion) of one attack slot or skill clip, or (row, None) without contacts."""
    row = REACH.attack_reach(rc, wid, slot, label, judge, anim, grip, clip=clip)
    if row is None or not row.get('window_contacts') or not row.get('hkx'):
        return row, None
    if clip is not None:
        _, _, events = REACH.resolve_clip(*clip)
    else:
        _, _, events, _ = REACH._clip(rc.reg, wid, slot, anim, grip)
    if not events:
        return row, None
    pose = REACH._pose_module()
    hcat, hanim = _parse_hkx(row['hkx'])
    try:
        motion = motion_from_parts(events, row['window_contacts'],
                                   lambda t: pose.root_motion(hcat, hanim, t))
    except (OSError, ValueError, KeyError):
        return row, None
    return row, motion


# --------------------------------------------------------------------------- simulation

def _strategies(step=HEADING_STEP_DEG):
    grid = np.radians(np.arange(-180, 180, step))
    psi0, psi = np.meshgrid(grid, grid, indexing='ij')
    return psi0.ravel(), psi.ravel()


#: How the attacker's position meets the defender's push capsule (`INFERRED` both ways): 'slide'
#: pushes it back out along the line between the two, keeping the sideways part of the step;
#: 'stop' drops a step that would enter. The point-blank angles differ between the two.
PUSH_MODES = ('slide', 'stop')


def hold_starts(band=GUARD_HOLD_DEG, step=HOLD_START_STEP_DEG):
    """Start errors (deg, attacker bearing off the defender's facing) inside the hold band: both
    edges just inside (the test is strict) and a `step` grid between."""
    edge = band - 1e-3
    return [-edge] + [float(x) for x in np.arange(-band + step, band - step / 2, step)] + [edge]


def hold_defenders(band=GUARD_HOLD_DEG, rate=GUARD_HOLD_RATE):
    """(rate deg/s, band deg, start error deg) of every hold start `simulate` runs."""
    return tuple((rate, band, s) for s in hold_starts(band))


def defender_turn(face, bearing, rate, band, dt):
    """The defender's facing after one update (radians; arrays broadcast). The error to the
    attacker's bearing, wrapped, holds when strictly inside +-band; outside, the facing moves by
    the error clamped to rate x dt (0x1403c4500 / 0x1403c41c0). band 0 never holds."""
    err = _wrap(bearing - face)
    return face + np.where(np.abs(err) < band, 0.0, np.clip(err, -rate * dt, rate * dt))


def simulate(m, distances, psi0, psi, omegas=DEFENDER_TURN_RATES, lock=False, positions=False,
             push='slide', holds=()):
    """Angle off the defender's facing at the first contact, (len(omegas) + len(holds),
    len(distances), len(psi0)) degrees, NaN where that start and strategy never touch the
    defender; and the real frame of that contact (len(distances), len(psi0)). With `positions`,
    also the attacker's (x, z) at the last step run, each (len(distances), len(psi0)). `push` is
    one of `PUSH_MODES`. `holds`: (rate deg/s, band deg, start error deg) defenders run after
    the plain `omegas` ones (`hold_defenders`)."""
    distances = np.asarray(distances, dtype=float)
    nd, ns = len(distances), len(psi0)
    n = nd * ns
    # State of the rows still running; `row` maps them to their output index. A row that has
    # touched the defender is finished and dropped (unless `positions` wants every row's end).
    row = np.arange(n)
    dz = -np.repeat(distances, ns)
    h = np.tile(np.asarray(psi0, dtype=float), nd)
    target = np.tile(np.asarray(psi, dtype=float), nd)
    ax, az = np.zeros(n), np.zeros(n)
    models = [(float(o), 0.0, 0.0) for o in omegas] + [tuple(float(v) for v in d) for d in holds]
    nm = len(models)
    om = np.radians([d[0] for d in models])[:, None]
    band = np.radians([d[1] for d in models])[:, None]
    # The attacker starts at bearing pi from the defender; a start error e puts the facing at pi - e.
    face = np.pi - np.radians([d[2] for d in models])[:, None] + np.zeros((nm, n))
    hit = np.zeros(n, dtype=bool)
    theta = np.full((nm, n), np.nan)
    when = np.full(n, np.nan)
    rates = m['rate_locked'] if lock else m['rate_unlocked']
    rx, rz, yaw, real = m['root_x'], m['root_z'], m['yaw'], m['real']
    last = max(m['samples'])
    for k in range(1, last + 1):
        dtr = real[k] - real[k - 1]
        step = rates[k - 1] * dtr
        aim = _bearing(-ax, dz - az) if lock else target
        h = h + np.clip(_wrap(aim - (h + yaw[k - 1])), -step, step)
        wx, wz = _rot(h, rx[k] - rx[k - 1], rz[k] - rz[k - 1])
        px_prev, pz_prev = ax, az
        ax = ax + wx
        az = az + wz
        ox, oz = ax, az - dz
        r = np.hypot(ox, oz)
        inside = r < MIN_SEPARATION_M - 1e-9
        if inside.any():
            if push == 'stop':
                ax = np.where(inside, px_prev, ax)
                az = np.where(inside, pz_prev, az)
            else:
                scale = MIN_SEPARATION_M / np.maximum(r[inside], 1e-9)
                ax[inside] = ox[inside] * scale
                az[inside] = dz[inside] + oz[inside] * scale
            ox, oz = ax, az - dz
        b = _bearing(ox, oz)
        face = defender_turn(face, b[None, :], om, band, dtr)
        pts = m['samples'].get(k)
        if pts is None:
            continue
        todo = ~hit[row]
        if not todo.any():
            break
        live = np.nonzero(todo)[0]
        px0 = pts[:, 0] - rx[k]
        pz0 = pts[:, 1] - rz[k]
        c, s = np.cos(h[live])[:, None], np.sin(h[live])[:, None]
        px = ax[live, None] + px0[None, :] * c + pz0[None, :] * s
        pz = az[live, None] - px0[None, :] * s + pz0[None, :] * c - dz[live, None]
        touch = (px * px + pz * pz < (pts[:, 2] ** 2)[None, :]).any(axis=1)
        if not touch.any():
            continue
        new = live[touch]
        theta[:, row[new]] = np.degrees(np.abs(_wrap(b[new][None, :] - face[:, new])))
        when[row[new]] = real[k] * ATK.TAE_FPS
        hit[row[new]] = True
        if not positions:
            keep = ~hit[row]
            row, dz, h, target, ax, az, face = (row[keep], dz[keep], h[keep], target[keep], ax[keep],
                                                az[keep], face[:, keep])
            if not len(row):
                break
    out = (theta.reshape(nm, nd, ns), when.reshape(nd, ns))
    if positions:
        out += ((ax.reshape(nd, ns), az.reshape(nd, ns)),)
    return out


def distances_for(m, step=DISTANCE_STEP_M):
    return np.round(np.arange(MIN_SEPARATION_M, m['dmax'] + step / 2, step), 3)


def _summary(t, lock_t, dist, psi0, psi, when, start=None):
    """One defender model's table out of its angles t (distances x strategies) and lock-on angles
    lock_t (distances); `start`, when given, is the hold start error (deg) behind each angle."""
    # Among equal angles the plainest strategy is named (smallest total heading).
    plain = 1e-6 * (np.abs(psi0) + np.abs(psi))
    per = []
    best = None
    for j, d in enumerate(dist):
        row = t[j]
        if np.all(np.isnan(row)):
            per.append(None)
            continue
        s = int(np.nanargmax(row - plain))
        v = round(float(row[s]), 1)
        per.append(v)
        if best is None or v > best['deg']:
            best = {'deg': v, 'dist_m': float(d), 'psi0_deg': round(math.degrees(psi0[s])),
                    'psi_deg': round(math.degrees(psi[s])), 'contact_frame_real': round(float(when[j, s]), 1)}
            if start is not None:
                best['start_deg'] = round(float(start[j, s]), 1)
    lk = [None if np.isnan(x) else round(float(x), 1) for x in lock_t]
    # The attacker facing the defender at the press (psi0 = 0), as a chain follow-up starts.
    facing = t[:, np.isclose(psi0, 0.0)]
    fbest = None
    if not np.all(np.isnan(facing)):
        j, s = np.unravel_index(int(np.nanargmax(facing)), facing.shape)
        fbest = {'deg': round(float(facing[j, s]), 1), 'dist_m': float(dist[j]),
                 'psi_deg': round(math.degrees(psi[np.isclose(psi0, 0.0)][s]))}
    return {
        'best': best, 'best_facing': fbest, 'per_distance': per,
        'past_guard_m': [float(d) for d, v in zip(dist, per) if v is not None and v > GUARD_ANGLE_DEG],
        'lock_on_max_deg': max((x for x in lk if x is not None), default=None),
    }


def _worst_start(theta, starts):
    """(angle, start error) of the worst hold start per cell: theta (starts, ...) degrees, NaN
    where the attack never touches (the same cells for every start)."""
    filled = np.where(np.isnan(theta), -np.inf, theta)
    k = np.argmax(filled, axis=0)
    worst = np.take_along_axis(theta, k[None], axis=0)[0]
    return worst, np.asarray(starts, dtype=float)[k]


def dead_angle(m, omegas=DEFENDER_TURN_RATES, step_deg=HEADING_STEP_DEG, push='slide', hold=True):
    """Per defender model (each turn rate in `omegas`, and with `hold` the guarding defender's
    45 deg hold at `HOLD_KEY`, worst start inside the band): the largest angle off the
    defender's facing at the first contact, the start distance and headings that give it, and
    every distance whose best is past `GUARD_ANGLE_DEG`; plus the lock-on reference."""
    dist = distances_for(m)
    psi0, psi = _strategies(step_deg)
    holds = hold_defenders() if hold else ()
    theta, when = simulate(m, dist, psi0, psi, omegas, push=push, holds=holds)
    lock_theta, _ = simulate(m, dist, np.zeros(1), np.zeros(1), omegas, lock=True, push=push, holds=holds)
    out = {'distances': dist.tolist(), 'push': push, 'by_omega': {}}
    no = len(omegas)
    for i, om in enumerate(omegas):
        out['by_omega'][str(int(om))] = _summary(theta[i], lock_theta[i][:, 0], dist, psi0, psi, when)
    if holds:
        starts = [d[2] for d in holds]
        t, start = _worst_start(theta[no:], starts)
        lk, _ = _worst_start(lock_theta[no:], starts)
        out['by_omega'][HOLD_KEY] = _summary(t, lk[:, 0], dist, psi0, psi, when, start)
    out['hits_at_m'] = [float(d) for d, v in zip(dist, out['by_omega'][str(int(omegas[0]))]['per_distance'])
                        if v is not None]
    return out


# --------------------------------------------------------------------------- weapons

_RC = None


def reach_tables():
    global _RC
    if _RC is None:
        _RC = REACH.Reach()
    return _RC


def _slot_list(grip):
    for slot, label, judge, anim, _ in ATK.SLOTS_ONE_HAND:
        if grip == 'both':
            slot, label = '2h_' + slot, '2H ' + label
            judge, anim = judge + ATK.TWO_HAND_JUDGE_OFFSET, anim + ATK.TWO_HAND_ANIM_OFFSET
        yield slot, label, judge, anim


_ASH = None


def _ash():
    global _ASH
    if _ASH is None:
        mod = _load('er_mechanics_ashes', 'er-mechanics-ashes.py')
        _ASH = (mod, mod.AshTables())
    return _ASH


def skill_clip(wid, grip):
    """(skill name, TimeAct category, animation, judge) of the weapon's own skill's first melee hit
    in the opening it plays in `grip` (`er-mechanics-ashes.skill_profile` / `main_anim`), or None
    when that opening holds no melee hit (a projectile or buff skill)."""
    mod, t = _ash()
    sid = t.weapon_skill(wid)
    if sid is None or sid not in t.arts:
        return None
    prof = mod.skill_profile(t, sid, wid, grip=grip)
    anim = mod.main_anim(prof)
    melee = [x for x in prof['anims'].get(anim, []) if x.get('kind') == 'melee' and x.get('judge') is not None]
    if not melee:
        return None
    cat = mod.SKILL_TAE_BASE + t.arts[sid]['swordArtsTypeNew']
    return prof['name'], cat, anim, melee[0]['judge']


def _jobs(wid, grip, skills=True):
    """[(slot, label, judge, anim, skill clip or None)] of one weapon and grip."""
    jobs = [(slot, label, judge, anim, None) for slot, label, judge, anim in _slot_list(grip)]
    if skills:
        sk = skill_clip(wid, grip)
        if sk:
            sname, cat, anim, judge = sk
            tag = '2h_skill' if grip == 'both' else 'skill'
            jobs.append((tag, f"{'2H ' if grip == 'both' else ''}skill {sname}", judge, anim, (cat, anim)))
    return jobs


def weapon_rows(wid, grips=('one', 'both'), skills=True, omegas=DEFENDER_TURN_RATES, push='slide', only=None):
    """Every attack slot (and the weapon's own skill) of one weapon, measured by `dead_angle`.
    `only` (a set of slot keys) keeps those slots. push 'both' measures 'slide' into the row
    and 'stop' into row['by_push']['stop'] from the same motion."""
    pushes = PUSH_MODES if push == 'both' else (push,)
    rc = reach_tables()
    name = rc.reg.weapon_names.get(wid)
    out = []
    for grip in grips:
        for slot, label, judge, anim, clip in _jobs(wid, grip, skills):
            if only is not None and slot not in only:
                continue
            row, m = slot_motion(rc, wid, slot, label, judge, anim, grip, clip)
            if row is None or not row.get('hit_windows'):
                continue
            entry = {'weapon': name, 'wid': wid, 'grip': grip, 'slot': slot, 'label': label,
                     'anim': row.get('anim'), 'first_hit_frame_real': row.get('first_hit_frame_real')}
            if m is None:
                entry['error'] = row.get('world_reach_error') or 'no contact samples'
            else:
                entry.update(dead_angle(m, omegas, push=pushes[0]))
                for p in pushes[1:]:
                    entry.setdefault('by_push', {})[p] = {'by_omega': dead_angle(m, omegas, push=p)['by_omega']}
            out.append(entry)
    return out


def all_weapon_ids(rc):
    """Base weapons (affinity 0, named) with a motion category, one per (motion category, model,
    behavior variation, skill): two rows equal in all four measure the same."""
    seen, out = set(), []
    for wid in sorted(rc.reg.weapon):
        name = rc.reg.weapon_names.get(wid)
        w = rc.reg.weapon[wid]
        if wid % 10000 or not name or name.startswith('[') or not w['wepmotionCategory']:
            continue
        key = (w['wepmotionCategory'], rc.model.get(wid), w['behaviorVariationId'],
               rc.reg.weapon[wid].get('swordArtsParamId'))
        if key in seen:
            continue
        seen.add(key)
        out.append(wid)
    return out


# --------------------------------------------------------------------------- stun: blocked vs unblocked

def _jt_windows(events, jid):
    out = []
    for e in events:
        if e.type == ATK.TAE_JUMP_TABLE and struct.unpack_from('<i', e.params, 0)[0] == jid:
            gated = struct.unpack_from('<H', e.params, ATK.JUMP_TABLE_STATE_GATE_OFFSET)[0]
            if not gated:
                out.append((round(e.start * ATK.TAE_FPS), round(min(e.end, 1e3) * ATK.TAE_FPS)))
    return out


def guard_reaction_timing(name, category=0):
    """Escape frames and flags of one guard reaction clip (`TAE` a00 by default; a10-a16 hold the
    two-handed guard's copies): first roll / R1, the guard flag (JumpTable 3), Disable Turning (7)
    and invincibility (8) windows."""
    if name == 'none':
        return {'name': 'none', 'roll': 0, 'r1': 0, 'guard_flag': [], 'no_turn': [], 'iframes': []}
    anim = GUARD_REACTION_CLIPS[name]
    events = (ATK.tae_animations(category) or {}).get(anim) or []
    timing = FA.clip_timing(anim) if category == 0 else None
    return {'name': name, 'anim': f'a{category:03d}_{anim:06d}',
            'roll': timing['roll_tae'] if timing else None, 'r1': timing['r1'] if timing else None,
            'guard_flag': _jt_windows(events, JT_GUARD),
            'no_turn': _jt_windows(events, JT_DISABLE_TURNING),
            'iframes': _jt_windows(events, JT_INVINCIBLE)}


def guard_reaction_table(path=None):
    """The 5x12 guard reaction table read out of the image, or None without it."""
    path = path or ATK.DEOBF
    if not path or not os.path.exists(path):
        return None
    with open(path, 'rb') as fh:
        fh.seek(GUARD_REACTION_TABLE_VA - IMAGE_BASE)
        raw = struct.unpack('<60i', fh.read(240))
    return tuple(tuple(raw[r * 12:(r + 1) * 12]) for r in range(5))


_STUN = None


def _stun_tables():
    """(regulation, frame-advantage tables, guard reaction table, guard reaction timings), once."""
    global _STUN
    if _STUN is None:
        reg = reach_tables().reg
        _STUN = (reg, FA.Tables(reg), guard_reaction_table(),
                 {n: guard_reaction_timing(n) for n in ('none', 'small', 'middle', 'large')})
    return _STUN


def stun_summary(ids, grips=('one', 'both')):
    """Every weapon's slots and chain follow-ups, counted: the guard reaction a blocked hit gives
    per guardLevel, the reaction an unblocked hit gives with poise intact and broken, and how many
    follow-ups connect before the defender can escape in each case. `examples` lists the
    follow-ups that are inescapable after a block (they land unblocked only from past the guard
    arc, which the blocker cannot turn to cover: JumpTable 7 over its guard reaction)."""
    from collections import Counter
    out = {'slots': 0, 'guarded': {gl: Counter() for gl in GUARD_LEVELS}, 'intact': Counter(),
           'broken': Counter(), 'follow_ups': 0, 'follow_intact': Counter(), 'follow_broken': Counter(),
           'follow_blocked_inescapable': Counter(), 'examples': [], 'errors': []}
    reg = reach_tables().reg
    for wid in ids:
        for grip in grips:
            try:
                rows, _ = stun_rows(wid, grip)
            except (KeyError, ValueError, TypeError, SystemExit) as err:
                out['errors'].append((wid, grip, repr(err)))
                continue
            for r in rows:
                out['slots'] += 1
                for gl in GUARD_LEVELS:
                    out['guarded'][gl][r['guarded'][gl]] += 1
                out['intact'][r['unblocked_intact']['name']] += 1
                out['broken'][r['unblocked_broken']['name']] += 1
                for c in r['combos']:
                    out['follow_ups'] += 1
                    out['follow_intact'][c['unblocked_intact']] += 1
                    out['follow_broken'][c['unblocked_broken']] += 1
                    for gl, v in c['blocked'].items():
                        if v and v['inescapable']:
                            out['follow_blocked_inescapable'][gl] += 1
                            out['examples'].append({'weapon': reg.weapon_names.get(wid), 'wid': wid, 'grip': grip,
                                                    'slot': r['slot'], 'next': c['next'], 'gap': c['gap'],
                                                    'guard_level': gl, 'reaction': v['reaction'],
                                                    'window': (v['iframes_to'], v['escape_roll'])})
    for k in ('guarded',):
        out[k] = {gl: dict(c) for gl, c in out[k].items()}
    for k in ('intact', 'broken', 'follow_intact', 'follow_broken', 'follow_blocked_inescapable'):
        out[k] = dict(out[k])
    return out


def stun_rows(wid, grip='one'):
    """Per attack slot: what a blocked hit and an unblocked (dead-angled) hit leave the defender in,
    and whether the chain follow-up connects before the defender can escape.

    Blocked: the guard reaction `table[guardLevel][level]` for each guardLevel, level =
    dmgLevel or the remapped dmgLevel_vsPlayer (`FA.hit_level`; guarded hits skip the poise step,
    bd no-stun-guarded-hit-code-paths). The defender keeps the guard flag through the reaction and
    cannot turn (JumpTable 3 and 7 over the whole clip, `TAE`), so a follow-up from the front is
    blocked again, and one from beyond the guard arc lands unblocked while the defender cannot
    roll before the reaction's roll frame.
    Unblocked: `FA.reaction_level` with poise intact (ToughnessParam row 0 -> SpEffect 6352, which
    maps small, middle, large, push and minimum to 0: an additive flinch, no hitstun) and broken
    (the raw level); `FA.combo` gives the follow-up's verdict."""
    reg, tables, table, timings = _stun_tables()
    prof = FA.slot_profile(reg, tables, wid, grip)
    out = []
    for e in prof:
        level = FA.hit_level(tables.atk[e['atk_row']])
        guarded = {}
        for gl in GUARD_LEVELS:
            v = table[gl][level] if table and 0 <= level < 12 else None
            guarded[gl] = GUARD_REACTION_NAME.get(v, 'none') if v is not None else None
        intact = FA.reaction(e['reaction_poise_intact']) if e['reaction_poise_intact'] is not None else None
        broken = FA.reaction(e['reaction_on_break']) if e['reaction_on_break'] is not None else None
        combos = []
        for c in e.get('combos', []):
            gap = (c['on_break'] or c['on_intact'] or {}).get('gap')
            blocked_next = {}
            for gl, name in guarded.items():
                tm = timings.get(name or 'none')
                if gap is None or tm is None:
                    blocked_next[gl] = None
                    continue
                inv = max((b for a, b in tm['iframes'] if a <= 0), default=0)
                esc = tm['roll']
                blocked_next[gl] = {
                    'reaction': name, 'escape_roll': esc, 'iframes_to': inv,
                    'inescapable': esc is not None and inv <= gap < esc,
                    'frozen_facing_to': max((b for a, b in tm['no_turn']), default=0),
                }
            combos.append({'next': c['next'], 'gap': gap,
                           'unblocked_intact': (c['on_intact'] or {}).get('verdict'),
                           'unblocked_broken': (c['on_break'] or {}).get('verdict'),
                           'unblocked_broken_escape': (c['on_break'] or {}).get('escape'),
                           'blocked': blocked_next})
        out.append({
            'slot': e['slot'], 'label': e['label'], 'atk_row': e['atk_row'],
            'dmg_level': e['dmg_level'], 'dmg_level_vs_player': e['dmg_level_vs_player'],
            'level': level, 'guarded': guarded,
            'unblocked_intact': {'level': e['reaction_poise_intact'], 'name': intact and intact['name'],
                                 'roll': intact and intact['roll'][1], 'r1': intact and intact['r1']},
            'unblocked_broken': {'level': e['reaction_on_break'], 'name': broken and broken['name'],
                                 'roll': broken and broken['roll'][1], 'r1': broken and broken['r1']},
            'combos': combos,
        })
    return out, timings


# --------------------------------------------------------------------------- output

def _dash(v):
    return '-' if v is None else v


def print_rows(rows, omegas=DEFENDER_TURN_RATES):
    if not rows:
        print('no attack with a placed hitbox')
        return
    print(f"{rows[0]['weapon']} ({rows[0]['wid']})")
    keys = [str(int(o)) for o in omegas]
    if any(HOLD_KEY in r.get('by_omega', {}) for r in rows):
        keys = [HOLD_KEY] + keys
    main = keys[0]
    head = ' '.join(f"{k if k == HOLD_KEY else 'w' + k:>18}" for k in keys)
    print(f"{'slot':34} {'hitR':>5} {'dmax':>5}  {head}  {'face0':>11}  {'lock':>5}  past {GUARD_ANGLE_DEG:.0f} "
          f"deg (m) under {main}")
    for r in rows:
        if 'error' in r:
            print(f"{r['label']:34} {_dash(r.get('first_hit_frame_real')):>5}  ({r['error']})")
            continue
        cells = []
        for k in keys:
            b = r['by_omega'][k]['best']
            cells.append(f"{b['deg']:6.1f}@{b['dist_m']:4.2f}m {b['psi0_deg']:4d}/{b['psi_deg']:<4d}" if b else f"{'-':>18}")
        f0 = r['by_omega'][str(int(omegas[0]))].get('best_facing')
        face = f"{f0['deg']:5.1f}@{f0['dist_m']:4.2f}" if f0 else '-'
        lock = r['by_omega'][main]['lock_on_max_deg']
        past = r['by_omega'][main]['past_guard_m']
        span = f"{past[0]:.2f}-{past[-1]:.2f}" if past else '-'
        print(f"{r['label']:34} {_dash(r.get('first_hit_frame_real')):>5} {r['distances'][-1]:5.2f}  "
              f"{' '.join(cells)}  {face:>11}  {_dash(lock):>5}  {span}")
    print(f"{HOLD_KEY} = the guarding defender holding its facing while the attacker is within "
          f"+-{GUARD_HOLD_DEG:.0f} deg of it and turning at {GUARD_HOLD_RATE:.0f} deg/s outside, worst start "
          f"inside the band. wN = defender turning at N deg/s. Cells: best angle off its facing at the "
          f"first contact @ start distance, initial heading / stick heading (deg off the line to the "
          f"defender). face0 = the best at w{int(omegas[0])} with the attacker facing the defender at the "
          f"press (a chain follow-up). lock = the attacker locked on, under {main}. Past "
          f"{GUARD_ANGLE_DEG:.0f} the hit is not guarded.")


def _tables(r, push='slide'):
    """The row's `by_omega` tables for one push mode ('stop' from a `--push both` sweep's
    row['by_push'], else the row's own), or None when the row lacks them."""
    if push != r.get('push', 'slide'):
        return (r.get('by_push') or {}).get(push, {}).get('by_omega')
    return r.get('by_omega')


def report(path, key=HOLD_KEY, top=60, push='slide', past_only=False):
    """Rank the attacks of an `--all` output for one push mode, best first by the `key` model
    (ties by the other models). `past_only` lists every attack past `GUARD_ANGLE_DEG` under
    `key` instead of the top `top`."""
    rows = []
    with open(path, encoding='utf-8') as fh:
        for line in fh:
            line = line.strip()
            if line:
                rows.extend(json.loads(line).get('rows', []))
    good = [(r, _tables(r, push)) for r in rows if 'by_omega' in r]
    good = [(r, t) for r, t in good if t]
    keys = [k for k in DEFENDER_KEYS if any(k in t for _, t in good)]
    print(f"push '{push}': {len(good)} attacks measured ({len(rows) - len(good)} without a placed hitbox "
          f"or without this push), {len({r['wid'] for r in rows})} weapons")
    for k in keys:
        n = sum(1 for _, t in good if k in t and t[k]['best'] and t[k]['best']['deg'] > GUARD_ANGLE_DEG)
        name = f"holding +-{GUARD_HOLD_DEG:.0f} deg, {GUARD_HOLD_RATE:.0f} deg/s outside" if k == HOLD_KEY else f"at {k:>3} deg/s"
        print(f"  defender {name}: {n} of {len(good)} attacks can land past {GUARD_ANGLE_DEG:.0f} deg")
    order = [key] + [k for k in keys if k != key]

    def deg(t, k, field='best'):
        b = t[k].get(field) if k in t else None
        return b['deg'] if b else -1.0

    def span(t, k):
        past = t[k]['past_guard_m'] if k in t else []
        return f"{past[0]:.2f}-{past[-1]:.2f}" if past else '-'
    good.sort(key=lambda rt: tuple(-deg(rt[1], k) for k in order))
    if past_only:
        good = [(r, t) for r, t in good if deg(t, key) > GUARD_ANGLE_DEG]
        print(f"\nEvery attack past {GUARD_ANGLE_DEG:.0f} deg under {key}, best first ({len(good)}):")
    else:
        good = good[:top]
        print(f"\nBest first under {key}, ties by {', '.join(order[1:])} (top {top}):")
    print(f"{'weapon':28} {'attack':32} " + ' '.join(f"{k:>6} {'at m':>5} {'past 60 (m)':>11}" for k in order)
          + f" {'start':>5} {'face0':>6}")
    for r, t in good:
        cells = []
        for k in order:
            b = t[k]['best'] if k in t else None
            cells.append(f"{b['deg'] if b else '-':>6} {b['dist_m'] if b else '-':>5} {span(t, k):>11}")
        hb = t.get(HOLD_KEY, {}).get('best') or {}
        print(f"{r['weapon'][:28]:28} {r['label'][:32]:32} {' '.join(cells)} {hb.get('start_deg', '-'):>5} "
              f"{deg(t, '0', 'best_facing'):>6}")


def _load_rows(path):
    rows = []
    with open(path, encoding='utf-8') as fh:
        for line in fh:
            if line.strip():
                rows.extend(json.loads(line).get('rows', []))
    return [r for r in rows if 'by_omega' in r]


def recheck(path, top=25):
    """The `report` leaders at 720 and at 360 deg/s, measured again with the 'stop' push: how much
    of each point-blank angle comes from sliding round the defender's push capsule."""
    good = _load_rows(path)

    def deg(r, k):
        b = r['by_omega'][k]['best']
        return b['deg'] if b else -1.0
    picks = []
    for k in ('720', '360'):
        for r in sorted(good, key=lambda r: -deg(r, k))[:top]:
            if (r['wid'], r['grip'], r['slot']) not in {(p['wid'], p['grip'], p['slot']) for p in picks}:
                picks.append(r)
    print(f"{'weapon':26} {'attack':30} " + ' '.join(f"{'w' + k + ' slide/stop':>18}" for k in ('720', '360', '0')))
    for r in picks:
        again = weapon_rows(r['wid'], (r['grip'],), skills='skill' in r['slot'], push='stop', only={r['slot']})
        a = again[0] if again and 'by_omega' in again[0] else None
        cells = []
        for k in ('720', '360', '0'):
            s = r['by_omega'][k]['best']
            t = a['by_omega'][k]['best'] if a else None
            cells.append(f"{(s['deg'] if s else '-'):>6}@{(s['dist_m'] if s else '-')!s:<4} / "
                         f"{(t['deg'] if t else '-'):>6}@{(t['dist_m'] if t else '-')!s:<4}")
        print(f"{r['weapon'][:26]:26} {r['label'][:30]:30} {' '.join(cells)}", flush=True)


def print_stun(rows, timings):
    print('Guard reactions (a00, TAE): ' + '; '.join(
        f"{n} {t.get('anim', '')} roll f{t['roll']} R1 f{t['r1']} guard flag {t['guard_flag']} "
        f"no turn {t['no_turn']} i-frames {t['iframes']}" for n, t in timings.items() if n != 'none'))
    print(f"{'slot':22} {'lvl':>3} {'blocked gl1/gl2/gl3/gl4':30} {'unblocked intact':18} {'unblocked broken':18}  follow-up")
    for r in rows:
        g = '/'.join(_dash(r['guarded'][gl]) for gl in GUARD_LEVELS)
        ui, ub = r['unblocked_intact'], r['unblocked_broken']
        fol = []
        for c in r['combos']:
            bl = ', '.join(f"gl{gl} {'inescapable' if v and v['inescapable'] else 'escapes'}"
                           f"{'' if not v else ' (roll f' + str(v['escape_roll']) + ')'}"
                           for gl, v in c['blocked'].items())
            fol.append(f"{c['next']} gap {c['gap']}: unblocked intact {c['unblocked_intact']}, broken "
                       f"{c['unblocked_broken']}; after a block {bl}")
        print(f"{r['label']:22} {r['level']:>3} {g:30} {str(ui['name']) + ' roll ' + str(ui['roll']):18} "
              f"{str(ub['name']) + ' roll ' + str(ub['roll']):18}  {' | '.join(fol)}")


# --------------------------------------------------------------------------- selftest

def guard_angles():
    """Counter of EquipParamWeapon.guardAngle split by whether the row has a motion category."""
    files = ATK.PR.load(None)
    rows, _, _ = ATK.PR.rows(ATK.PR.param_bytes(files, 'EquipParamWeapon'), ['guardAngle', 'wepmotionCategory'])
    with_cat = {}
    without = {}
    for r in rows:
        d = with_cat if r['wepmotionCategory'] else without
        d[r['guardAngle']] = d.get(r['guardAngle'], 0) + 1
    return with_cat, without


def _synthetic(root_fn, t_end, contact_t, pts, rate=0.0, step=SIM_STEP_S):
    """A hand-made motion: root (x, z) from `root_fn(t)`, constant turn rate, one contact sample."""
    times = np.round(np.arange(0.0, t_end + 1e-9, step), 6)
    if not np.any(np.isclose(times, contact_t)):
        times = np.sort(np.append(times, contact_t))
    k = int(np.argmin(np.abs(times - contact_t)))
    roots = [root_fn(t) for t in times]
    return {'times': times, 'real': times.copy(), 'root_x': np.array([r[0] for r in roots]),
            'root_z': np.array([r[1] for r in roots]), 'yaw': np.zeros(len(times)),
            'rate_unlocked': np.full(len(times) - 1, math.radians(rate)),
            'rate_locked': np.full(len(times) - 1, math.radians(rate)),
            'samples': {k: np.array(pts(roots[k]), dtype=float)}, 'dmax': 3.0,
            'first_window_real_frames': contact_t * 30}


def selftest():
    fails = []
    skips = []

    def check(name, got, want, ref):
        ok = got == want
        print(f"{'PASS' if ok else 'FAIL'} {name}: {got!r}" + ('' if ok else f" (want {want!r})") + f"  [{ref}]")
        if not ok:
            fails.append(name)

    # Geometry conventions.
    x, z = _rot(math.pi / 2, 0.0, -1.0)
    check('turning right 90 deg sends forward (-Z) to the right (-X)', (round(float(x), 6), round(float(z), 6)),
          (-1.0, 0.0), 'er-mechanics-reach clip frame')
    check('bearing of the right (-X) is +90 deg', round(math.degrees(float(_bearing(-1.0, 0.0)))), 90, 'definition')

    # A swing with no root motion cannot leave the guard arc, whatever the turning.
    still = _synthetic(lambda t: (0.0, 0.0), 0.5, 0.5, lambda r: [(r[0], r[1] - 1.0, 1.5)], rate=720.0)
    psi0, psi = _strategies(45)
    th, _ = simulate(still, [1.0, 1.5], psi0, psi, (0.0,))
    check('no root motion: angle 0 at every start and strategy, the defender not turning',
          float(np.nanmax(th)), 0.0, 'guard test reads the attacker position only (0x140449685 -> 0x1403f0e20)')
    # One metre of sideways root motion, no turning: 45 degrees at 1 m, analytically.
    side = _synthetic(lambda t: (-2.0 * t, 0.0), 0.5, 0.5, lambda r: [(r[0], r[1], 2.0)])
    th, _ = simulate(side, [1.0], np.zeros(1), np.zeros(1), (0.0, 720.0))
    check('1 m sideways at 1 m, defender still: atan(1/1) = 45 deg', round(float(th[0, 0, 0]), 3), 45.0, 'hand-solved')
    check('the same with the defender at 720 deg/s tracks it to under 1 deg', bool(th[1, 0, 0] < 1.0), True,
          '720 deg/s against at most 2 rad/s of bearing change')
    # A 2 m lunge straight at a defender 1 m away stops at 0.8 m.
    lunge = _synthetic(lambda t: (0.0, -4.0 * t), 0.5, 0.5, lambda r: [(r[0], r[1] - 0.5, 0.6)])
    _, _, (ax, az) = simulate(lunge, [1.0], np.zeros(1), np.zeros(1), (0.0,), positions=True)
    check('a 2 m lunge at 1 m stops 0.8 m from the defender', round(math.hypot(ax[0, 0], az[0, 0] + 1.0), 6),
          0.8, 'push capsules 2 x 0.4')
    _, _, (ax, az) = simulate(lunge, [1.0], np.zeros(1), np.zeros(1), (0.0,), positions=True, push='stop')
    gap = math.hypot(ax[0, 0], az[0, 0] + 1.0)
    check("push 'stop': the lunge ends within one step outside 0.8 m", 0.8 <= gap < 0.8 + 4.0 * SIM_STEP_S + 1e-9,
          True, 'the entering step is dropped')
    # Turning steers root motion: 1 m forward, turning right at 720 for the whole clip.
    fwd = _synthetic(lambda t: (0.0, -2.0 * t), 0.5, 0.5, lambda r: [(r[0], r[1], 0.1)], rate=720.0)
    _, _, (ax, az) = simulate(fwd, [10.0], np.zeros(1), np.array([math.pi / 2]), (0.0,), positions=True)
    check('turning toward +90 deg at 720 deg/s bends a 1 m forward root path to the right (x < -0.5)',
          bool(ax[0, 0] < -0.5), True, 'A += R(h) d(root)')

    # The guarding defender's 45 deg hold (0x1403c4500 / 0x1403c41c0).
    r720, b45, dt = math.radians(GUARD_HOLD_RATE), math.radians(GUARD_HOLD_DEG), SIM_STEP_S
    turned = [round(math.degrees(float(defender_turn(0.0, math.radians(e), r720, b45, dt))), 4)
              for e in (44.9, -44.9, 45.0, -45.0, 50.0, 170.0)]
    check('hold step: no turn strictly inside +-45, a 720 x 1/60 = 12 deg step from the edge out',
          turned, [0.0, 0.0, 12.0, -12.0, 12.0, 12.0], 'band test 0x1403c4648-0x1403c4666 strict; clamp rate x dt')
    check('band 0 is the plain tracker: a 5 deg error closes in one 720 deg/s step',
          round(math.degrees(float(defender_turn(0.0, math.radians(5.0), r720, 0.0, dt))), 4), 5.0,
          'clip(error, +-rate x dt)')
    st = [round(s, 3) for s in hold_starts()]
    check('hold starts: both band edges just inside, a 5 deg grid between', (st[:3], st[-3:], len(st)),
          ([-44.999, -40.0, -35.0], [35.0, 40.0, 44.999], 19), 'GUARD_HOLD_DEG / HOLD_START_STEP_DEG')
    # 0.5 m sideways at 1 m: atan(0.5) = 26.565 deg, inside the band.
    half = _synthetic(lambda t: (-1.0 * t, 0.0), 0.5, 0.5, lambda r: [(r[0], r[1], 2.0)])
    th, _ = simulate(half, [1.0], np.zeros(1), np.zeros(1), (0.0, 720.0),
                     holds=[(GUARD_HOLD_RATE, GUARD_HOLD_DEG, 0.0)])
    check('hold from a centred start: the attacker stays inside the band, the defender never turns (= still)',
          (round(float(th[2, 0, 0]), 3), round(float(th[0, 0, 0]), 3)), (26.565, 26.565), 'hand-solved')
    th, _ = simulate(half, [1.0], np.zeros(1), np.zeros(1), (720.0,), holds=hold_defenders())
    worst, start = _worst_start(th[1:], hold_starts())
    w = float(worst[0, 0])
    check('hold, attacker starting at the band edge on the side it moves to: one 12 deg step at once, 35.563 at contact',
          round(float(th[1, 0, 0]), 3), 35.563, 'the step lands back inside the band (sawtooth 33-45)')
    check('hold, worst start (-30, the attacker reaching the edge late): 44.566 deg, inside 45',
          (round(w, 3), float(start[0, 0])), (44.566, -30.0), 'theta stays under 45 + one frame of bearing')
    check('hold, worst start, beats the 720 deg/s tracker by more than 30 deg', bool(w - float(th[0, 0, 0]) > 30.0),
          True, 'the band is slack the tracker does not give')

    # The executable's guard test (2.7.2.0).
    img = ATK.DEOBF
    if img and os.path.exists(img):
        with open(img, 'rb') as fh:
            def read(va, n):
                fh.seek(va - IMAGE_BASE)
                return fh.read(n)
            for k, want in EXE_BYTES.items():
                check(f'image bytes at {k} 0x{EXE[k]:x}', read(EXE[k], len(want)).hex(), want.hex(),
                      '2.7.2.0 guard test (1.16.2 FUN_140448fc0)')
            for k in ('attacker_pos_call', 'blocker_pos_call'):
                b = read(EXE[k], 5)
                tgt = EXE[k] + 5 + struct.unpack('<i', b[1:])[0] if b[0] == 0xe8 else None
                check(f'{k} calls the shared position getter', hex(tgt) if tgt else None, hex(POSITION_GETTER),
                      'attacker and blocker positions come through one getter')
            check('deg -> rad factor (f32)', read(EXE['deg_to_rad'], 4), struct.pack('<f', math.pi / 180),
                  '0x1432a3bac')
            check('guardAngle 0 fallback (rad)', round(struct.unpack('<f', read(EXE['fallback_rad'], 4))[0], 6),
                  round(math.radians(GUARD_ANGLE_FALLBACK_DEG), 6), '0x1429eb100')
            for k, (va, want) in HOLD_EXE.items():
                check(f'image bytes at {k} 0x{va:x}', read(va, len(want) // 2).hex(), want,
                      '2.7.2.0 locked-on turn path (part 4)')
            check('joint modifier ctor: turnVelocity 720 and the band 45/45',
                  (struct.unpack('<f', read(0x1403c3c7d, 4))[0], round(math.degrees(struct.unpack('<f', read(0x1403c3c95, 4))[0]), 4),
                   round(math.degrees(struct.unpack('<f', read(0x1403c3c9c, 4))[0]), 4)),
                  (GUARD_HOLD_RATE, GUARD_HOLD_DEG, GUARD_HOLD_DEG), '0x1403c3c60')
        table = guard_reaction_table(img)
        pg = _load('er_mechanics_powerstance_guard', 'er-mechanics-powerstance-guard.py')
        check('guard reaction table equals er-mechanics-powerstance-guard', table, pg.GUARD_REACTION_TABLE,
              '0x143b3b0d0')
    else:
        skips.append('image checks (no eldenring-deobf-1.17.2.bin)')

    # Regulation: the guard angle.
    with_cat, without = guard_angles()
    check('guardAngle on rows with a motion category', sorted(with_cat), [int(GUARD_ANGLE_DEG)], 'EquipParamWeapon')
    check('guardAngle on rows without one', sorted(without), [0], 'EquipParamWeapon (ammunition)')

    # TAE: the guard and guard-reaction clips.
    anims = ATK.tae_animations(0)
    if anims:
        for a in GUARD_CLIPS:
            ev = anims.get(a) or []
            types = {e.type for e in ev}
            check(f'a000_{a:06d} has no turn event, no Disable Turning, no toughness window',
                  (REACH.TAE_SET_TURN_SPEED in types, bool(_jt_windows(ev, JT_DISABLE_TURNING)), ATK.TAE_TOUGHNESS in types),
                  (False, False, False), 'TAE a00')
        idle = {e.type for e in anims.get(0) or []}
        check('idle a000_000000 has no turn event', REACH.TAE_SET_TURN_SPEED in idle, False, 'TAE a00')
        want = {'small': [(0, 40)], 'middle': [(0, 65)], 'large': [(0, 65)]}
        for name, w in want.items():
            t = guard_reaction_timing(name)
            check(f'guard reaction {name}: guard flag and Disable Turning over the clip', (t['guard_flag'], t['no_turn']),
                  (w, w), 'TAE a00 0192x0')
        check('guard reaction roll frames small / middle / large',
              tuple(guard_reaction_timing(n)['roll'] for n in ('small', 'middle', 'large')), (5, 10, 47), 'TAE a00')
        check('the large guard reaction is invincible f0-25', guard_reaction_timing('large')['iframes'], [(0, 25)],
              'TAE a000_019220 JumpTable 8')
    else:
        skips.append('TAE checks (no a00.tae)')

    # HKS: no guard state reaches SetTurnSpeed; the move states' call is the NPC one.
    hks = _load('er_hks_disasm', 'er-hks-disasm.py')
    if os.path.exists(hks.DEFAULT_FILE):
        _d, _e, _h, main = hks.parse_file(hks.DEFAULT_FILE)
        hks.name_functions(main)
        reach_names = sorted(hks.reaching_callers(main, 'SetTurnSpeed'))
        check('no HKS guard function reaches SetTurnSpeed', [n for n in reach_names if 'Guard' in n], [],
              'er-hks-disasm --reaches SetTurnSpeed')
        by = {f.name: f for f in hks.walk(main)}
        check("Move_onUpdate's turn-speed local is npc_turn_speed", by['Move_onUpdate'].locals[1:2], ['npc_turn_speed'],
              'c0000.hks debug info')
    else:
        skips.append('HKS checks (no c0000.hks)')

    # Real attacks: the lock-on reference stays inside the arc, and a turning defender never
    # concedes more than a still one.
    rc = None
    try:
        rc = reach_tables()
    except (OSError, ValueError, SystemExit) as err:
        skips.append(f'regulation ({err})')
    if rc is not None and REACH._pose_module() is not None:
        wid = rc.reg.find_weapon('Greatsword')
        row, m = slot_motion(rc, wid, 'r1_1', 'R1 #1', 0, 30000, 'one')
        if m is None:
            skips.append('Greatsword R1 pose (not unpacked)')
        else:
            res = dead_angle(m)
            bests = [res['by_omega'][str(int(o))]['best']['deg'] for o in DEFENDER_TURN_RATES]
            check('Greatsword R1: best angle falls as the defender turns faster (0 >= 360 >= 720 deg/s)',
                  bests == sorted(bests, reverse=True), True, 'MEASURED')
            lk = res['by_omega'][str(int(DEFENDER_TURN_DEFAULT))]['lock_on_max_deg']
            check('Greatsword R1 locked on stays inside the guard arc at 720 deg/s', bool(lk is not None and lk < GUARD_ANGLE_DEG),
                  True, 'MEASURED')
            check('Greatsword R1 hits at point-blank', res['hits_at_m'][:1], [MIN_SEPARATION_M], 'MEASURED')
    else:
        skips.append('pose decoder or regulation absent')
    if rc is not None and anims:
        rows, _ = stun_rows(rc.reg.find_weapon('Greatsword'), 'both')
        r1 = next(r for r in rows if r['slot'] == '2h_r1_1')
        check('Greatsword 2H R1 #1 blocked by guardLevel 1/2/3/4', tuple(r1['guarded'][gl] for gl in GUARD_LEVELS),
              ('middle', 'middle', 'middle', 'small'), 'table 0x143b3b0d0, dmgLevel 3')
        check('Greatsword 2H R1 #1 unblocked: poise intact / broken', (r1['unblocked_intact']['name'],
              r1['unblocked_broken']['name']), ('none', 'large'), 'SpEffect 6352 remap; raw level')
        c = r1['combos'][0]
        check('Greatsword 2H R1 #1 -> #2 is no true combo, unblocked either way', (c['unblocked_intact'],
              c['unblocked_broken']), ('no', 'no'), 'er-mechanics-frame-advantage.combo')

    for s in skips:
        print(f'SKIP {s}')
    print(f"selftest: {'OK' if not fails else str(len(fails)) + ' FAILED'}"
          f" ({len(fails)} failed, {len(skips)} skipped)")
    return 1 if fails else 0


# --------------------------------------------------------------------------- main

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('weapon', nargs='?')
    ap.add_argument('--grip', choices=('one', 'both', 'all'), default='all')
    ap.add_argument('--no-skill', action='store_true')
    ap.add_argument('--json', action='store_true')
    ap.add_argument('--all', action='store_true', help='every base weapon (long; run it in the background)')
    ap.add_argument('--out', help='with --all: append one JSON line per weapon here')
    ap.add_argument('--limit', type=int, help='with --all: stop after this many weapons')
    ap.add_argument('--report', metavar='JSONL', help='rank the attacks of an --all output')
    ap.add_argument('--recheck', metavar='JSONL', help="measure the leaders of an --all output again with --push stop")
    ap.add_argument('--push', choices=PUSH_MODES + ('both',), default='slide',
                    help="body push; 'both' (measuring) stores 'stop' beside 'slide' in each row")
    ap.add_argument('--key', default=HOLD_KEY, help=f"with --report: the defender model to rank by ({', '.join(DEFENDER_KEYS)})")
    ap.add_argument('--past', action='store_true', help='with --report: every attack past 60 deg instead of --top')
    ap.add_argument('--top', type=int, default=60)
    ap.add_argument('--stun', action='store_true', help='blocked against unblocked stun for the weapon')
    ap.add_argument('--stun-all', action='store_true', help='the stun comparison counted over every base weapon')
    ap.add_argument('--selftest', action='store_true')
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if a.report:
        report(a.report, key=a.key, top=a.top, push='slide' if a.push == 'both' else a.push, past_only=a.past)
        return 0
    if a.recheck:
        recheck(a.recheck, top=a.top)
        return 0
    grips = ('one', 'both') if a.grip == 'all' else (a.grip,)
    if a.stun_all:
        summary = stun_summary(all_weapon_ids(reach_tables()), grips)
        if a.out:
            with open(a.out, 'w', encoding='utf-8') as fh:
                json.dump(summary, fh, indent=1)
        ex = summary.pop('examples')
        print(json.dumps(summary, indent=1))
        print(f'{len(ex)} follow-ups inescapable after a block; first 40:')
        for e in ex[:40]:
            print(f"  {e['weapon']} {e['grip']} {e['slot']} -> {e['next']} gap {e['gap']} gl{e['guard_level']} "
                  f"{e['reaction']} (lands unblocked only from past the arc; escape window f{e['window'][0]}-{e['window'][1]})")
        return 0
    if a.all:
        rc = reach_tables()
        ids = all_weapon_ids(rc)
        if a.limit:
            ids = ids[:a.limit]
        done = set()
        if a.out and os.path.exists(a.out):
            with open(a.out, encoding='utf-8') as fh:
                done = {json.loads(line)['wid'] for line in fh if line.strip()}
        print(f'{len(ids)} weapons, {len(done)} already in {a.out}', flush=True)
        for i, wid in enumerate(ids):
            if wid in done:
                continue
            t0 = time.time()
            try:
                rows = weapon_rows(wid, grips, skills=not a.no_skill, push=a.push)
                rec = {'wid': wid, 'weapon': rc.reg.weapon_names.get(wid), 'rows': rows}
            except Exception as err:  # noqa: BLE001 -- one weapon's failure is recorded, the sweep goes on
                rec = {'wid': wid, 'weapon': rc.reg.weapon_names.get(wid), 'rows': [], 'error': repr(err)}
            if a.out:
                with open(a.out, 'a', encoding='utf-8') as fh:
                    fh.write(json.dumps(rec) + '\n')
            n = sum(1 for r in rec['rows'] if 'by_omega' in r)
            print(f"[{i + 1}/{len(ids)}] {rec['weapon']} ({wid}): {n} attacks, {time.time() - t0:.1f} s"
                  + (f" ERROR {rec['error']}" if 'error' in rec else ''), flush=True)
        return 0
    if not a.weapon:
        ap.error('name a weapon, or pass --all, --report or --selftest')
    rc = reach_tables()
    wid = rc.reg.find_weapon(a.weapon)
    if a.stun:
        for g in grips:
            rows, timings = stun_rows(wid, g)
            if a.json:
                print(json.dumps({'grip': g, 'rows': rows, 'guard_reactions': timings}, indent=1))
            else:
                print(f"== {rc.reg.weapon_names.get(wid)} grip {g}")
                print_stun(rows, timings)
        return 0
    rows = weapon_rows(wid, grips, skills=not a.no_skill, push=a.push)
    if a.json:
        print(json.dumps(rows, indent=1))
    else:
        print_rows(rows)
    return 0


if __name__ == '__main__':
    sys.exit(main())
