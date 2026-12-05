"""Count what `_AimTable._aims` reads in a set, single process: per call the candidates whose worths
it reads afresh (`_worth` at line 'W = ...'), how many of those sit where the floor moves a press
(aim plus the earliest error at or under the floor), the members and gain rows of the table, and
the distinct table contents and floors. Prints a summary every `--every` s and stops after
`--seconds` s of the attack stage. Moves no number (it only reads)."""
import argparse
import collections
import importlib.util
import os
import sys
import threading
import time
from pathlib import Path

ap = argparse.ArgumentParser()
ap.add_argument('--scripts', required=True)
ap.add_argument('--seconds', type=float, default=900)
ap.add_argument('--every', type=float, default=120)
ap.add_argument('names', nargs='+')
a = ap.parse_args()
scripts = Path(a.scripts).resolve()
sys.path.insert(0, str(scripts))
spec = importlib.util.spec_from_file_location('er_mechanics_attack_similarity',
                                              scripts / 'er-mechanics-attack-similarity.py')
m = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = m
spec.loader.exec_module(m)
import numpy as np  # noqa: E402

c = m.Context(m.S.parse_stats(m.DEFAULT_STATS), m.DEFAULT_CATALYSTS, 150, False)
A = c.A
reads = collections.Counter()
ever_h = set()
he0, fr0 = A._homing_entries, A.forget_reads


def homing(part, reg, dist, moves, air, starts, keep=True, least=False):
    if not keep:
        t = time.perf_counter()
        try:
            return he0(part, reg, dist, moves, air, starts, keep, least)
        finally:
            reads['many_calls'] += 1
            reads['many_s'] += time.perf_counter() - t
    sig = A._part_sig({**part, 'index': None, 'rows': None})
    keys = [(sig, round(float(dist), 4), A._move_key(mv), air, starts.tobytes()) for mv in moves]
    if all(k in A._HOMING_TOUCH for k in keys):
        reads['hit'] += 1
        return he0(part, reg, dist, moves, air, starts, keep, least)
    again = any(k in ever_h for k in keys)
    t = time.perf_counter()
    got = he0(part, reg, dist, moves, air, starts, keep, least)
    dt = time.perf_counter() - t
    reads['flown'] += 1
    reads['flown_s'] += dt
    reads['flown_members'] += len(starts) * len(moves)
    if again:
        reads['reflown'] += 1
        reads['reflown_s'] += dt
    ever_h.update(keys)
    return got


def forget():
    reads['forget_reads'] += 1
    ever_h.clear()
    return fr0()


A._homing_entries, A.forget_reads = homing, forget
T = A._AimTable
st = collections.Counter()
contents, floors = set(), set()
u0_seen, tables = {}, set()
by_members = collections.Counter()
t0 = [None]
orig_aims, orig_worth = T._aims, T._worth
inside = [0]


def aims(self, ts, floor=None):
    if t0[0] is None:
        t0[0] = time.perf_counter()
    e = self.errors
    v, th = self._cands()
    js = [int(v.searchsorted(t, 'right')) for t in ts]
    sels = [th[j:] > t + e[0] for t, j in zip(ts, js)]
    live = [i for i, s in enumerate(sels) if s.any()]
    st['calls'] += 1
    st['ts'] += len(ts)
    st['live'] += len(live)
    if live:
        fk = None if floor is None else np.float64(floor).tobytes()
        ws = self._shared()
        got = ws.get(fk)
        j0 = min(js[i] for i in live)
        M = len(self.w)
        pos = self._gain_rows()[0]
        G = len(pos)
        key = id(ws)
        contents.add(key)
        floors.add((key, fk))
        st['floor_calls' if floor is not None else 'none_calls'] += 1
        if got is None or got[0] > j0:
            hi = len(v) if got is None else got[0]
            n = hi - j0
            st['fresh_reads'] += 1
            st['fresh_aims'] += n
            st['fresh_aims_x_members'] += n * M
            st['fresh_aims_x_gainrows'] += n * G
            if floor is not None:
                need = int(((v[j0:hi] + e.min()) <= floor).sum())
                st['fresh_aims_floor'] += n
                st['fresh_aims_floor_need'] += need
                st['fresh_aims_floor_need_x_gainrows'] += need * G
                st['fresh_aims_floor_x_gainrows'] += n * G
            by_members[M] += n * max(G, 1)
        st['u0_aims'] += len(live)
        st['u0_aims_x_gainrows'] += len(live) * G
        seen = u0_seen.setdefault((key, fk), set())
        rep = sum(1 for i in live if ts[i] in seen)
        st['u0_aims_seen_before'] += rep
        st['u0_calls_all_seen'] += int(rep == len(live))
        seen.update(ts[i] for i in live)
        tables.add(id(self))
    t = time.perf_counter()
    inside[0] += 1
    try:
        return orig_aims(self, ts, floor)
    finally:
        inside[0] -= 1
        st['aims_s_x1000'] += int(1000 * (time.perf_counter() - t))


def worth(self, A_, floor):
    t = time.perf_counter()
    try:
        return orig_worth(self, A_, floor)
    finally:
        st['worth_s_x1000'] += int(1000 * (time.perf_counter() - t))
        st['worth_calls'] += 1


T._aims, T._worth = aims, worth


def report(final=False):
    el = 0.0 if t0[0] is None else time.perf_counter() - t0[0]
    print(f'aimstats {el:.0f} s: ' + ' '.join(f'{k}={v}' for k, v in sorted(st.items()))
          + f' contents={len(contents)} content_floors={len(floors)} tables={len(tables)}', file=sys.stderr,
          flush=True)
    print(f'reads {el:.0f} s: ' + ' '.join(f'{k}={round(v, 2) if isinstance(v, float) else v}'
                                           for k, v in sorted(reads.items())), file=sys.stderr, flush=True)
    if final:
        print('members x gainrows weight of fresh aims: ' + str(sorted(by_members.items())[:40]), file=sys.stderr,
              flush=True)


def loop():
    while True:
        time.sleep(a.every)
        report()
        if t0[0] is not None and time.perf_counter() - t0[0] > a.seconds:
            report(True)
            os._exit(0)


threading.Thread(target=loop, daemon=True).start()
print('context built', file=sys.stderr, flush=True)
m.compute(c, {m.T._norm(x) for x in a.names}, 1, print, m.Timing(out=sys.stderr))
report(True)
